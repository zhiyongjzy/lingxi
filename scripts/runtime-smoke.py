#!/usr/bin/env python3
"""Measure isolated idle wakeups and actual frame-only Wayland client progress.

The client maps one SHM window, then requests callbacks without changing pixels.
No physical display, user session, packages, or personal startup script is used.
"""
import argparse
import array
import json
import os
from pathlib import Path
import re
import select
import signal
import socket
import struct
import subprocess
import time


class Client:
    def __init__(self, path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(8)
        self.sock.connect(str(path))
        self.buffer = b""
        self.next_id = 2
        self.callbacks = set()
        self.wm = self.xdg = self.surface = None
        registry = self.alloc()
        sync = self.alloc()
        self.send(1, 1, struct.pack("=I", registry))
        self.send(1, 0, struct.pack("=I", sync))
        globals_ = {}
        while True:
            obj, opcode, payload = self.event()
            if obj == registry and opcode == 0:
                name, length = struct.unpack_from("=II", payload)
                interface = payload[8:8 + length - 1].decode()
                version = struct.unpack_from("=I", payload, 8 + (length + 3) // 4 * 4)[0]
                globals_[interface] = name, version
            if obj == sync and opcode == 0:
                break

        def bind(interface, version):
            name, supported = globals_[interface]
            obj = self.alloc()
            self.send(registry, 0, struct.pack("=I", name) + self.string(interface)
                      + struct.pack("=II", min(version, supported), obj))
            return obj

        compositor = bind("wl_compositor", 5)
        shm = bind("wl_shm", 1)
        self.wm = bind("xdg_wm_base", 6)
        self.surface = self.alloc()
        self.send(compositor, 0, struct.pack("=I", self.surface))
        self.xdg = self.alloc()
        self.send(self.wm, 2, struct.pack("=II", self.xdg, self.surface))
        top = self.alloc()
        self.send(self.xdg, 1, struct.pack("=I", top))
        self.send(top, 2, self.string("Lingxi frame-only validation"))
        self.send(self.surface, 6)
        while True:
            obj, opcode, payload = self.event()
            if obj == self.xdg and opcode == 0:
                self.send(self.xdg, 4, payload)
                break
            self.handle(obj, opcode, payload)
        width = height = 64
        size = width * height * 4
        fd = os.memfd_create("lingxi-frame-only", os.MFD_CLOEXEC)
        try:
            os.ftruncate(fd, size)
            os.pwrite(fd, b"\x20\x80\xe0\xff" * (width * height), 0)
            pool = self.alloc()
            self.send(shm, 0, struct.pack("=II", pool, size), fd)
        finally:
            os.close(fd)
        buffer = self.alloc()
        self.send(pool, 0, struct.pack("=IIIIII", buffer, 0, width, height, width * 4, 0))
        self.send(self.surface, 1, struct.pack("=Iii", buffer, 0, 0))
        self.send(self.surface, 2, struct.pack("=iiii", 0, 0, width, height))

    def alloc(self):
        value = self.next_id
        self.next_id += 1
        return value

    @staticmethod
    def string(value):
        raw = value.encode() + b"\0"
        return struct.pack("=I", len(raw)) + raw + b"\0" * (-len(raw) % 4)

    def send(self, obj, opcode, payload=b"", fd=None):
        wire = struct.pack("=II", obj, ((len(payload) + 8) << 16) | opcode) + payload
        if fd is None:
            self.sock.sendall(wire)
        else:
            written = self.sock.sendmsg([wire], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [fd]))])
            if written < len(wire):
                self.sock.sendall(wire[written:])

    def event(self):
        while True:
            if len(self.buffer) >= 8:
                obj, word = struct.unpack_from("=II", self.buffer)
                size, opcode = word >> 16, word & 65535
                if size < 8:
                    raise RuntimeError("Invalid Wayland message size")
                if len(self.buffer) >= size:
                    payload, self.buffer = self.buffer[8:size], self.buffer[size:]
                    if obj == 1 and opcode == 0:
                        raise RuntimeError("Wayland protocol error: " + repr(payload))
                    return obj, opcode, payload
            data = self.sock.recv(65536)
            if not data:
                raise RuntimeError("Wayland connection closed before the test finished")
            self.buffer += data

    def handle(self, obj, opcode, payload):
        if obj == self.wm and opcode == 0:
            self.send(self.wm, 3, payload)
        elif obj == self.xdg and opcode == 0:
            self.send(self.xdg, 4, payload)

    def request_frame(self):
        callback = self.alloc()
        self.callbacks.add(callback)
        self.send(self.surface, 3, struct.pack("=I", callback))
        self.send(self.surface, 6)

    def run(self, seconds):
        self.request_frame()
        started = time.monotonic()
        count = 0
        while True:
            obj, opcode, payload = self.event()
            if obj in self.callbacks and opcode == 0:
                self.callbacks.remove(obj)
                count += 1
                if time.monotonic() - started >= seconds:
                    return count
                self.request_frame()
            else:
                self.handle(obj, opcode, payload)

    def close(self):
        self.sock.close()


def case(root, binary, directory, callbacks, check):
    directory.mkdir(mode=0o700)
    for name in ("runtime", "config", "cache", "data"):
        (directory / name).mkdir(mode=0o700)
    env = os.environ.copy()
    env.update({"XDG_RUNTIME_DIR": str(directory / "runtime"), "XDG_CONFIG_HOME": str(directory / "config"),
                "XDG_CACHE_HOME": str(directory / "cache"), "XDG_DATA_HOME": str(directory / "data"),
                "RUST_LOG": "lingxi=info,smithay=warn"})
    for key in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
        env.pop(key, None)
    client = None
    with (directory / "server.log").open("w") as log:
        server = subprocess.Popen([str(binary), "--headless", "--no-autostart", "--config", str(root / "test-config.toml"),
                                   "--exit-after", "8"], env=env, stdout=subprocess.PIPE, stderr=log,
                                  text=True, start_new_session=True)
        try:
            if not select.select([server.stdout], [], [], 12)[0]:
                raise RuntimeError("Server did not publish its socket")
            ready = server.stdout.readline().strip()
            if not ready.startswith("LINGXI_WAYLAND_DISPLAY="):
                raise RuntimeError("Unexpected readiness line: " + ready)
            count = 0
            if callbacks:
                client = Client(directory / "runtime" / ready.split("=", 1)[1])
                count = client.run(3)
                if count < 30:
                    raise RuntimeError("Frame-only callbacks stalled: " + str(count))
            result = server.communicate(timeout=15)[0].strip()
            if server.returncode:
                raise RuntimeError("Server failed: " + result)
            counters = {key: int(value) for key, value in re.findall(r"(\w+)=(\d+)", result)}
            if check:
                if callbacks:
                    if counters["rendered"] > 8 or counters["no_damage"] < count - 8:
                        raise RuntimeError("Frame-only commits generated unexpected redraws: " + result)
                    if counters["loops"] > count * 5 + 50:
                        raise RuntimeError("Frame scheduling spun between deadlines: " + result)
                elif counters["loops"] > 3 or counters["rendered"] != 1:
                    raise RuntimeError("Idle runtime still polls or redraws: " + result)
            summary = {"binary": str(binary), "case": "frame_only" if callbacks else "idle",
                       "callbacks_received": count, "counters": counters, "artifact_dir": str(directory)}
            (directory / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
            print(json.dumps(summary), flush=True)
            return summary
        finally:
            if client:
                client.close()
            if server.poll() is None:
                os.killpg(server.pid, signal.SIGTERM)
                try:
                    server.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(server.pid, signal.SIGKILL)
                    server.wait(timeout=5)


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=root / "target/release/lingxi")
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--artifact-dir", type=Path, required=True)
    args = parser.parse_args()
    artifact = args.artifact_dir.resolve()
    artifact.mkdir(mode=0o700, parents=True, exist_ok=False)
    results = []
    for name, binary, check in (("baseline", args.baseline, False), ("current", args.binary, True)):
        if not binary:
            continue
        for callbacks in (False, True):
            results.append(case(root, binary.resolve(), artifact / (name + ("-frames" if callbacks else "-idle")), callbacks, check))
    (artifact / "summary.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
