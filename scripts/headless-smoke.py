#!/usr/bin/env python3
"""Run existing Firefox/Alacritty against an isolated Lingxi render-node backend.

No packages are installed, and no physical display or desktop session is changed.
All runtime/config/browser data and logs stay in the newly created artifact directory.
"""
import argparse
import json
import os
from pathlib import Path
import select
import signal
import struct
import subprocess
import tempfile
import time
import zlib


def png_from_ppm(source, destination):
    magic, dimensions, maximum, rgb = source.read_bytes().split(b"\n", 3)
    width, height = map(int, dimensions.split())
    if magic != b"P6" or maximum != b"255" or len(rgb) != width * height * 3:
        raise RuntimeError("Invalid captured framebuffer")

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    rows = b"".join(b"\0" + rgb[y * width * 3:(y + 1) * width * 3] for y in range(height))
    destination.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
                            + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=root / "target/release/lingxi")
    parser.add_argument("--seconds", type=int, default=30)
    parser.add_argument("--artifact-dir", type=Path)
    args = parser.parse_args()
    if not 15 <= args.seconds <= 300:
        parser.error("--seconds must be between 15 and 300")
    if args.artifact_dir:
        trial = args.artifact_dir.resolve()
        trial.mkdir(mode=0o700, parents=True, exist_ok=False)
    else:
        trial = Path(tempfile.mkdtemp(prefix="lingxi-smoke-"))
    for directory in ("runtime", "config", "cache", "data", "firefox"):
        (trial / directory).mkdir(mode=0o700)
    env = os.environ.copy()
    env.update({"XDG_RUNTIME_DIR": str(trial / "runtime"), "XDG_CONFIG_HOME": str(trial / "config"),
                "XDG_CACHE_HOME": str(trial / "cache"), "XDG_DATA_HOME": str(trial / "data"),
                "RUST_LOG": "lingxi=info,smithay=warn"})
    for variable in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
        env.pop(variable, None)
    (trial / "firefox/prefs.js").write_text('user_pref("browser.startup.homepage_override.mstone", "ignore");\n'
                                          'user_pref("browser.shell.checkDefaultBrowser", false);\n'
                                          'user_pref("datareporting.policy.dataSubmissionEnabled", false);\n')
    (trial / "page.html").write_text("<!doctype html><meta charset='utf-8'><title>Lingxi N100 validation</title>"
                                    "<body style='background:#202a36;color:#b8edff;font:28px sans-serif'>"
                                    "<h1>Lingxi / N100</h1><p>Independent Rust Wayland compositor</p>"
                                    "<p>Firefox on an isolated GPU backend.</p></body>")
    handles = []
    processes = []
    try:
        compositor_log = (trial / "compositor.log").open("w")
        handles.append(compositor_log)
        server = subprocess.Popen([str(args.binary.resolve()), "--headless", "--config", str(root / "test-config.toml"),
                                   "--exit-after", str(args.seconds), "--snapshot", str(trial / "snapshot.ppm")],
                                  env=env, stdout=subprocess.PIPE, stderr=compositor_log, text=True, start_new_session=True)
        processes.append(server)
        if not select.select([server.stdout], [], [], 12)[0]:
            raise RuntimeError("Compositor did not publish its socket")
        ready = server.stdout.readline().strip()
        print(ready, flush=True)
        if not ready.startswith("LINGXI_WAYLAND_DISPLAY="):
            raise RuntimeError("Compositor startup failed; inspect compositor.log")
        env["WAYLAND_DISPLAY"] = ready.split("=", 1)[1]
        env.update({"GDK_BACKEND": "wayland", "MOZ_ENABLE_WAYLAND": "1", "WINIT_UNIX_BACKEND": "wayland"})
        commands = (("terminal", ["alacritty", "--config-file", "/dev/null", "--command", "sh", "-c",
                                 "printf 'Lingxi N100 validation\nNative Wayland terminal\n'; sleep 600"]),
                    ("firefox", ["firefox", "--new-instance", "--no-remote", "--profile", str(trial / "firefox"),
                                "--offline", (trial / "page.html").as_uri()]))
        for name, command in commands:
            log = (trial / (name + ".log")).open("w")
            handles.append(log)
            processes.append(subprocess.Popen(command, env=env, stdout=log, stderr=log, start_new_session=True))
        time.sleep(min(10, args.seconds // 2))
        if any(process.poll() is not None for process in processes):
            raise RuntimeError("A trial process exited early; inspect logs")
        memory = next((line for line in (Path("/proc") / str(server.pid) / "status").read_text().splitlines()
                       if line.startswith("VmRSS:")), "")
        print(json.dumps({"artifact_dir": str(trial), "server_memory": memory}), flush=True)
        result = server.communicate(timeout=args.seconds + 15)[0].strip()
        if server.returncode != 0 or "registered=2 mapped=2" not in result:
            raise RuntimeError("Both native clients must remain mapped until capture: " + result)
        png_from_ppm(trial / "snapshot.ppm", trial / "snapshot.png")
        summary = {"artifact_dir": str(trial), "result": result, "server_memory": memory,
                   "snapshot_png_bytes": (trial / "snapshot.png").stat().st_size}
        (trial / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
        print(json.dumps(summary), flush=True)
    finally:
        # Only process groups created by this script are stopped. Existing user
        # applications and desktop sessions are never searched for or terminated.
        for process in reversed(processes):
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
        for handle in handles:
            handle.close()


if __name__ == "__main__":
    main()
