#!/usr/bin/env python3
"""Private GPU native-lock validation, without physical inputs or real password attempts."""
import argparse
import json
import os
from pathlib import Path
import select
import signal
import struct
import subprocess
import time
import zlib


def png(path):
    def chunk(kind, data):
        return struct.pack("!I", len(data)) + kind + data + struct.pack("!I", zlib.crc32(kind + data))
    rgba = bytes([180, 90, 40, 255]) * 64
    raw = b"".join(b"\0" + rgba for _ in range(64))
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack("!2I5B", 64, 64, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--artifact-dir", type=Path, required=True)
    args = parser.parse_args()
    binary = str(args.binary.resolve())
    artifact = args.artifact_dir.resolve()
    artifact.mkdir(mode=0o700, parents=True, exist_ok=False)
    runtime = artifact / "runtime"
    runtime.mkdir(mode=0o700)
    image = artifact / "generated-wallpaper.png"
    png(image)
    config = artifact / "lingxi.toml"
    config.write_text('[lock]\nbackend="native"\npam_service="login"\nbackground="wallpaper"\nbackground_dim=0.55\n[wallpaper]\npath=' + json.dumps(str(image)) + '\nmode="fill"\n')
    env = os.environ.copy()
    for key in ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY", "LINGXI_SOCKET", "DBUS_SESSION_BUS_ADDRESS"]:
        env.pop(key, None)
    env.update(XDG_RUNTIME_DIR=str(runtime), XDG_CONFIG_HOME=str(artifact), XDG_CACHE_HOME=str(artifact / "cache"))
    host = None

    def run(*command, ok=True):
        result = subprocess.run([binary, "msg", *command], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=4)
        if ok and result.returncode:
            raise RuntimeError(result.stderr.decode(errors="replace"))
        return result

    def state():
        return json.loads(run("--json", "state").stdout)

    try:
        with (artifact / "server.log").open("w") as log:
            host = subprocess.Popen([binary, "--headless", "--size", "640x480", "--config", str(config), "--no-autostart", "--exit-after", "6", "--snapshot", str(artifact / "locked.ppm")], env=env, stdout=subprocess.PIPE, stderr=log, text=True, start_new_session=True)
            if not select.select([host.stdout], [], [], 10)[0]:
                raise RuntimeError("No private compositor readiness")
            line = host.stdout.readline().strip()
            assert line.startswith("LINGXI_WAYLAND_DISPLAY="), line
            env["WAYLAND_DISPLAY"] = line.split("=", 1)[1]
            line = host.stdout.readline().strip()
            assert line.startswith("LINGXI_SOCKET="), line
            env["LINGXI_SOCKET"] = line.split("=", 1)[1]
            run("lock")
            deadline = time.monotonic() + 4
            while True:
                locked = state()
                if locked["locked"] and locked["lock"]["confirmed"]:
                    break
                assert time.monotonic() < deadline, locked
                time.sleep(.02)
            assert locked["lock"]["backend"] == "native"
            assert locked["lock"]["auth_pid"] is None
            assert locked["lock"]["client_pid"] is None
            assert run("screenshot", "--kind", "screen", "--no-edit", ok=False).returncode != 0
            changed = config.read_text().replace("background_dim=0.55", "background_dim=0.75")
            config.write_text(changed)
            assert run("reload", ok=False).returncode != 0
            assert state()["locked"]
            host.wait(timeout=10)
        data = (artifact / "locked.ppm").read_bytes()
        header = b"P6\n640 480\n255\n"
        assert data.startswith(header)
        pixels = data[len(header):]
        assert len(pixels) == 640 * 480 * 3
        expected = [81, 40, 18]
        assert all(abs(actual - want) <= 3 for actual, want in zip(pixels[:3], expected)), list(pixels[:3])
        center = pixels[(240 * 640 + 320) * 3:(240 * 640 + 320) * 3 + 3]
        assert center != pixels[:3], "Lock view did not render"
        result = {"native_lock": True, "all_outputs_confirmed": True, "idle_auth_processes": 0, "capture_denied": True, "locked_reload_denied": True, "wallpaper_dimmed": True, "view_rendered": True, "real_password_attempts": 0}
        (artifact / "result.json").write_text(json.dumps(result, indent=2) + "\n")
        print(json.dumps(result))
    finally:
        if host is not None and host.poll() is None:
            os.killpg(host.pid, signal.SIGTERM)
            try:
                host.wait(timeout=3)
            except subprocess.TimeoutExpired:
                os.killpg(host.pid, signal.SIGKILL)
                host.wait(timeout=3)


if __name__ == "__main__":
    main()
