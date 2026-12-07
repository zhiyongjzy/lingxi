#!/usr/bin/env python3
"""Exercise a private compositor/app through its public IPC and config file.

No connection to the user's Wayland socket, session bus, display or input seat.
Requires an existing Lingxi binary, Alacritty and readable GPU render node.
"""
import argparse
import json
import math
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--alacritty", default="/usr/bin/alacritty")
    args = parser.parse_args()
    artifact = args.artifacts.resolve()
    artifact.mkdir(mode=0o700, parents=True, exist_ok=False)
    # Unix socket paths have a small OS limit; artifact paths can be much longer.
    runtime = Path(tempfile.mkdtemp(prefix="lingxi-review-"))
    config = artifact / "lingxi.toml"
    original = "[general]\ngaps_outer = 10\n[animations]\nenabled = false\n"
    config.write_text(original)
    env = os.environ.copy()
    for key in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "LINGXI_SOCKET"):
        env.pop(key, None)
    env.update(
        XDG_RUNTIME_DIR=str(runtime),
        XDG_CONFIG_HOME=str(artifact / "config"),
        XDG_CACHE_HOME=str(artifact / "cache"),
        XDG_DATA_HOME=str(artifact / "data"),
        XDG_STATE_HOME=str(artifact / "state"),
        DBUS_SESSION_BUS_ADDRESS="unix:path=/does/not/exist",
    )
    processes = []
    logs = []
    records = {}
    try:
        server_log = (artifact / "compositor.log").open("w")
        logs.append(server_log)
        server = subprocess.Popen(
            [str(args.binary.resolve()), "--headless", "--size", "1280x720",
             "--config", str(config), "--no-autostart", "--exit-after", "28",
             "--snapshot", str(artifact / "final.ppm")],
            env=env, stdin=subprocess.DEVNULL, stdout=server_log, stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        processes.append(server)
        ipc = None
        deadline = time.monotonic() + 10
        while ipc is None:
            assert server.poll() is None, "compositor exited before publishing IPC"
            candidates = list(runtime.glob("lingxi-*.sock"))
            if candidates:
                ipc = candidates[0]
                break
            assert time.monotonic() < deadline, "no IPC socket appeared"
            time.sleep(0.025)

        def request(command, raw=None):
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                client.settimeout(2)
                client.connect(str(ipc))
                client.sendall(raw if raw is not None else
                    (json.dumps({"version": 1, "command": command}) + "\n").encode())
                data = bytearray()
                while b"\n" not in data:
                    chunk = client.recv(8192)
                    assert chunk, "IPC closed before replying"
                    data.extend(chunk)
                    assert len(data) <= 1_048_576, "oversized reply"
                reply = json.loads(data)
                assert reply.get("version") == 1
                return reply

        def state():
            reply = request("state")
            assert reply["ok"], reply
            return reply["data"]

        def until(predicate, timeout=5):
            end = time.monotonic() + timeout
            while True:
                value = state()
                if predicate(value):
                    return value
                assert time.monotonic() < end, ("state did not reach expectation", value)
                time.sleep(0.025)

        def replace(text):
            temporary = artifact / "lingxi-next.toml"
            temporary.write_text(text)
            temporary.replace(config)

        before_app = state()
        wayland = next(path for path in runtime.glob("wayland-*") if not path.name.endswith(".lock"))
        app_env = dict(env, WAYLAND_DISPLAY=str(wayland))
        app_log = (artifact / "alacritty.log").open("w")
        logs.append(app_log)
        app = subprocess.Popen(
            [args.alacritty, "--title", "Lingxi IPC transaction trial",
             "-e", "/bin/sh", "-c", "printf 'Private IPC trial\\n'; exec sleep 40"],
            env=app_env, stdin=subprocess.DEVNULL, stdout=app_log, stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        processes.append(app)
        initial = until(lambda s: len(s["windows"]) == 1 and s["windows"][0]["mapped"])
        window_id = initial["windows"][0]["id"]
        output_key = initial["outputs"][0]["key"]
        initial_revision = initial["config"]["revision"]
        records["initial"] = initial

        valid = (
            "[general]\ngaps_outer = 20\n[animations]\nenabled = false\n"
            f"[[outputs]]\nname = {json.dumps(output_key)}\n"
            "scale = 1.25\nposition = [-400, 90]\ntransform = 'normal'\n"
        )
        replace(valid)
        changed = until(lambda s: s["config"]["revision"] > initial_revision
            and math.isclose(s["outputs"][0]["scale"], 1.25))
        assert changed["windows"][0]["id"] == window_id
        assert changed["windows"][0]["mapped"] and changed["windows"][0]["visible"]
        assert changed["active_workspace"] == initial["active_workspace"]
        geometry = changed["outputs"][0]["geometry"]
        assert geometry == {"x": -400, "y": 90, "width": 1024, "height": 576}, geometry
        accepted_revision = changed["config"]["revision"]
        records["accepted"] = changed

        replace("[general\ninvalid =\n")
        rejected = until(lambda s: bool(s["config"]["last_error"]))
        assert rejected["config"]["revision"] == accepted_revision
        assert rejected["outputs"] == changed["outputs"]
        assert rejected["windows"][0]["id"] == window_id
        assert not request("reload")["ok"]
        records["bad_syntax"] = rejected

        replace(valid + "mode = '800x600'\n")
        unsupported = until(lambda s: s["config"]["last_error"] is not None
            and "mode" in s["config"]["last_error"].lower())
        assert unsupported["config"]["revision"] == accepted_revision
        assert unsupported["outputs"] == changed["outputs"]
        assert not request("reload")["ok"]
        records["bad_mode"] = unsupported

        assert not request("state", b"not-json\n")["ok"]
        assert not request("state", b"x" * 4097 + b"\n")["ok"]
        cli = subprocess.run(
            [str(args.binary.resolve()), "msg", "--socket", str(ipc), "--json", "state"],
            env=env, capture_output=True, text=True, timeout=5,
        )
        assert cli.returncode == 0, cli.stderr
        assert json.loads(cli.stdout)["windows"][0]["id"] == window_id
        replace(original)
        restored = until(lambda s: s["config"]["revision"] > accepted_revision
            and s["config"]["last_error"] is None and s["outputs"][0]["scale"] == 1)
        assert restored["windows"][0]["id"] == window_id
        records["restored"] = restored
        assert server.wait(timeout=32) == 0, "compositor did not exit normally"
        assert not ipc.exists(), "normal exit left its owned IPC socket behind"
        records["before_app"] = before_app
        records["normal_exit"] = True
        records["runtime_dir"] = str(runtime)
        (artifact / "states.json").write_text(json.dumps(records, indent=2))
        print(json.dumps({"passed": True, "artifact_dir": str(artifact), "window_id": window_id}))
    finally:
        for process in reversed(processes):
            if process.poll() is None:
                try:
                    os.killpg(process.pid, signal.SIGTERM)
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=3)
                except ProcessLookupError:
                    pass
        for log in logs:
            log.close()
        try:
            runtime.rmdir()
        except OSError:
            pass


if __name__ == "__main__":
    main()
