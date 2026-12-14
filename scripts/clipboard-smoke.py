#!/usr/bin/env python3
"""Check existing wl-clipboard tools on a private GPU compositor, never the live clipboard."""
import argparse
import json
import os
from pathlib import Path
import select
import shutil
import signal
import subprocess
import time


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
    tools = [shutil.which(name) for name in ["wl-copy", "wl-paste"]]
    if not all(tools):
        raise RuntimeError("Install wl-clipboard separately before running this check")
    tools = [str(Path(path).resolve()) for path in tools]
    config = artifact / "lingxi.toml"
    config.write_text("[clipboard]\ntrusted_executables = " + json.dumps(tools) + "\n")
    env = os.environ.copy()
    for key in ["WAYLAND_DISPLAY", "DISPLAY", "LINGXI_SOCKET", "DBUS_SESSION_BUS_ADDRESS"]:
        env.pop(key, None)
    env.update(XDG_RUNTIME_DIR=str(runtime), XDG_CONFIG_HOME=str(artifact), XDG_CACHE_HOME=str(artifact / "cache"))
    processes = []

    def stop(process):
        if process.poll() is None:
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=3)

    def run(command, data=None):
        result = subprocess.run(command, input=data, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=8)
        if result.returncode:
            raise RuntimeError(f"{command}: {result.stderr.decode(errors='replace')}")
        return result.stdout

    def state():
        return json.loads(run([binary, "msg", "--json", "state"]))["clipboard"]

    def wait_cached(mime):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            snapshot = state()
            if snapshot["cached"] and mime in snapshot["mime_types"]:
                return snapshot
            time.sleep(.02)
        raise RuntimeError("Clipboard was not cached: " + mime)

    try:
        with (artifact / "server.log").open("w") as log:
            host = subprocess.Popen([binary, "--headless", "--size", "640x480", "--no-autostart", "--config", str(config)], env=env, stdout=subprocess.PIPE, stderr=log, text=True, start_new_session=True)
            processes.append(host)
            if not select.select([host.stdout], [], [], 12)[0]:
                raise RuntimeError("No private compositor readiness")
            ready = host.stdout.readline().strip()
            assert ready.startswith("LINGXI_WAYLAND_DISPLAY="), ready
            env["WAYLAND_DISPLAY"] = ready.split("=", 1)[1]
            ready = host.stdout.readline().strip()
            assert ready.startswith("LINGXI_SOCKET="), ready
            env["LINGXI_SOCKET"] = ready.split("=", 1)[1]
            expected = "你好，灵犀 / private clipboard".encode()
            source = subprocess.Popen([tools[0], "--foreground", "--type", "text/plain"], env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
            processes.append(source)
            source.stdin.write(expected)
            source.stdin.close()
            wait_cached("text/plain")
            stop(source)
            assert run([tools[1], "--no-newline", "--type", "text/plain"]) == expected
            with (artifact / "watch.log").open("wb") as watch_log:
                watcher = subprocess.Popen([tools[1], "--type", "text", "--watch", "cat"], env=env, stdout=watch_log, stderr=watch_log, start_new_session=True)
                processes.append(watcher)
                time.sleep(.1)
                assert watcher.poll() is None, "Data-control watch failed"
                run([tools[0], "--type", "text/plain"], b"private watched copy")
                wait_cached("text/plain")
                deadline = time.monotonic() + 5
                while b"private watched copy" not in (artifact / "watch.log").read_bytes():
                    assert time.monotonic() < deadline, "Watcher missed new copy"
                    time.sleep(.02)
                stop(watcher)
            run([binary, "msg", "screenshot", "--kind", "screen", "--no-edit"])
            screenshot = wait_cached("image/png")
            png = run([tools[1], "--type", "image/png"])
            assert png.startswith(b"\x89PNG\r\n\x1a\n")
            (artifact / "clipboard.png").write_bytes(png)
            run([tools[0], "--clear"])
            assert not state()["cached"]
            result = {"text_survives_source_exit": True, "data_control_watch": True, "screenshot_png": True, "clear": True, "screenshot_bytes": screenshot["bytes"]}
            (artifact / "result.json").write_text(json.dumps(result, indent=2) + "\n")
            print(json.dumps(result))
    finally:
        for process in reversed(processes):
            stop(process)


if __name__ == "__main__":
    main()
