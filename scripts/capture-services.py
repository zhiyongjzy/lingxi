#!/usr/bin/env python3
"""Run staged capture services in an existing Lingxi session.

Invoke manually in a Lingxi terminal. Replaces the current user's Portal endpoint
while running, preserves installed GTK FileChooser, and cleans up owned children.
No package installation or personal/system config changes. This is a development
session helper; production packaging should use normal D-Bus/user services.
"""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import time


def manager_running(runtime):
    for process in Path("/proc").iterdir():
        if not process.name.isdigit():
            continue
        try:
            if process.stat().st_uid == os.getuid() and (process / "comm").read_text().strip() == "wireplumber":
                environ = (process / "environ").read_bytes().split(b"\0")
                if ("XDG_RUNTIME_DIR=" + str(runtime)).encode() in environ:
                    return True
        except (OSError, PermissionError):
            pass
    return False


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config-dir", type=Path, default=root / ".runtime-deps/capture-config")
    args = parser.parse_args()
    if not os.environ.get("WAYLAND_DISPLAY") or not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
        raise RuntimeError("Run this in a Lingxi terminal with its Wayland and D-Bus environment")
    config = json.loads((args.config_dir / "services.json").read_text())
    prefix = Path(config["prefix"])
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    env = os.environ.copy()
    env.update(XDG_CURRENT_DESKTOP="Lingxi", XDG_SESSION_TYPE="wayland", WINIT_UNIX_BACKEND="wayland", LD_LIBRARY_PATH=str(prefix / "usr/lib"), XDG_DESKTOP_PORTAL_DIR=config["definitions"])
    env.pop("DISPLAY", None)
    children = []
    stopping = False
    def stop(_signum, _frame):
        nonlocal stopping
        stopping = True
    signal.signal(signal.SIGINT, stop)
    signal.signal(signal.SIGTERM, stop)
    def launch(command, environment=env):
        child = subprocess.Popen(command, env=environment, start_new_session=True)
        children.append(child)
        return child
    try:
        if not (runtime / "pipewire-0").is_socket():
            launch(["pipewire"])
            deadline = time.monotonic() + 5
            while not (runtime / "pipewire-0").is_socket():
                if time.monotonic() >= deadline:
                    raise RuntimeError("PipeWire did not publish its socket")
                time.sleep(.05)
        if not manager_running(runtime):
            manager_env = env.copy()
            manager_env.update(WIREPLUMBER_CONFIG_DIR=str(prefix / "usr/share/wireplumber"), WIREPLUMBER_DATA_DIR=str(prefix / "usr/share/wireplumber"), WIREPLUMBER_MODULE_DIR=str(prefix / "usr/lib/wireplumber-0.5"))
            launch([str(prefix / "usr/bin/wireplumber")], manager_env)
        launch([config["backend"], "-r", "-c", config["wlr_config"]])
        launch([config["frontend"], "--replace"])
        print("Capture services running. Use browser screen sharing; Ctrl+C stops owned services.", flush=True)
        while not stopping:
            if any(child.poll() is not None for child in children):
                raise RuntimeError("A capture service exited; inspect its log above")
            time.sleep(.25)
    finally:
        for child in reversed(children):
            if child.poll() is not None:
                continue
            os.killpg(child.pid, signal.SIGTERM)
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait(timeout=3)


if __name__ == "__main__":
    main()
