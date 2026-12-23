#!/usr/bin/env python3
"""Exercise session units using mock processes and private unit names.

Uses the existing systemd user manager. No DRM device, real Portal unit or
desktop environment is replaced. Run on the test machine, as its desktop user.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time


FIXTURE = r'''
import os, signal, socket, subprocess, sys, time
from pathlib import Path
role, root = sys.argv[1], Path(sys.argv[2])
if sys.argv[3:5] == ["session", "cleanup"]:
    with (root / "cleanup").open("a") as f:
        f.write(os.environ["INVOCATION_ID"] + "\n")
    raise SystemExit(0)
(root / (role + ".pid")).write_text(str(os.getpid()))
stopping = False
def stop(*_):
    global stopping
    stopping = True
signal.signal(signal.SIGTERM, stop)
if role == "host":
    subprocess.Popen([sys.executable, __file__, "host-child", str(root)])
    while not stopping and not (root / "release-ready").exists():
        time.sleep(.02)
    if not stopping:
        address = os.environ["NOTIFY_SOCKET"]
        if address.startswith("@"):
            address = "\0" + address[1:]
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as s:
            s.sendto(b"READY=1", address)
elif role == "wlr":
    from gi.repository import Gio, GLib
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    result = bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus",
        "org.freedesktop.DBus", "RequestName",
        GLib.Variant("(su)", (os.environ["LINGXI_SMOKE_BUS_NAME"], 0)),
        None, Gio.DBusCallFlags.NONE, 4000, None).unpack()[0]
    assert result == 1, result
while not stopping:
    time.sleep(.02)
'''


def unit_arg(value):
    return '"' + str(value).replace("\\", "\\\\").replace('"', '\\"').replace("%", "%%").replace("$", "$$") + '"'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifact-dir", type=Path, required=True)
    parser.add_argument("--binary", type=Path, help="Also run the private D-Bus CLI regression suite with this binary")
    args = parser.parse_args()
    root = args.artifact_dir.resolve()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    repository = Path(__file__).resolve().parents[1]
    prefix = "lingxi-smoke-" + os.urandom(6).hex()
    names = {key: prefix + "-" + suffix for key, suffix in {
        "host": "host.service", "graph": "graphical.target", "pre": "pre.target",
        "front": "front.service", "wlr": "wlr.service", "audio": "audio.socket",
        "audio_service": "audio.service", "manager": "manager.service",
    }.items()}
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", "/run/user/" + str(os.getuid())))
    unit_directory = runtime / "systemd/user"
    fixture = root / "fixture.py"
    fixture.write_text(FIXTURE)
    units = root / "units"
    units.mkdir()

    def control(*args, check=True):
        result = subprocess.run(["systemctl", "--user", *args], text=True, capture_output=True, timeout=15)
        if check and result.returncode:
            raise RuntimeError(result.stderr + result.stdout)
        return result

    def state(name):
        return control("show", name, "--property=ActiveState", "--value").stdout.strip()

    def wait_for(predicate, description):
        deadline = time.monotonic() + 10
        while not predicate():
            if time.monotonic() >= deadline:
                raise RuntimeError("Timeout: " + description)
            time.sleep(.05)

    def command(role):
        return " ".join(map(unit_arg, [sys.executable, fixture, role, root]))

    host = (repository / "resources/session/lingxi.service.in").read_text()
    substitutions = {"graphical-session.target": names["graph"], "graphical-session-pre.target": names["pre"],
        "xdg-desktop-portal.service": names["front"], "pipewire.socket": names["audio"], "wireplumber.service": names["manager"],
        "@COMPOSITOR@": command("host"), "@CONFIG@": unit_arg(root / "lingxi.toml")}
    for before, after in substitutions.items():
        host = host.replace(before, after)
    backend = (repository / "resources/session/xdg-desktop-portal-wlr.service.in").read_text()
    backend = backend.replace("graphical-session.target", names["graph"])
    backend = backend.replace("org.freedesktop.impl.portal.desktop.wlr", "org.lingxi.SessionSmoke.x" + prefix.rsplit("-", 1)[1])
    backend = backend.replace("ConditionEnvironment=WAYLAND_DISPLAY", "ConditionPathExists=" + str(root / "release-ready"))
    backend = backend.replace("@BACKEND@", command("wlr"))
    backend = backend.replace("@LIBRARY_ENV@", "Environment=LINGXI_SMOKE_BUS_NAME=org.lingxi.SessionSmoke.x" + prefix.rsplit("-", 1)[1])
    contents = {names["host"]: host, names["wlr"]: backend,
        names["front"]: f"[Unit]\nPartOf={names['graph']}\nAfter={names['graph']} {names['wlr']}\nWants={names['wlr']}\n[Service]\nExecStart={command('front')}\n",
        names["manager"]: f"[Service]\nExecStart={command('manager')}\n",
        names["audio"]: f"[Socket]\nListenStream={root / 'mock-pipewire.sock'}\n",
        names["audio_service"]: f"[Service]\nExecStart={command('audio')}\n"}
    for name, source in [(names["graph"], "graphical-session.target"), (names["pre"], "graphical-session-pre.target")]:
        definition = Path("/usr/lib/systemd/user") / source
        contents[name] = definition.read_text().replace("graphical-session.target", names["graph"])
    for name, body in contents.items():
        (units / name).write_text(body)
    before_environment = control("show-environment").stdout
    trials = []
    waiter = None
    try:
        control("--runtime", "link", *map(str, sorted(units.iterdir())))
        for scenario in ["normal", "crash", "restart"]:
            for name in ["host.pid", "host-child.pid", "wlr.pid", "front.pid", "release-ready"]:
                (root / name).unlink(missing_ok=True)
            assert control("show", names["host"], "--property=LoadState", "--value").stdout.strip() == "loaded"
            if state(names["host"]) == "failed":
                control("reset-failed", names["host"])
            waiter = subprocess.Popen(["systemctl", "--user", "--wait", "start", names["host"]], text=True,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            wait_for(lambda: (root / "host.pid").exists(), "mock compositor start")
            time.sleep(.2)
            assert state(names["graph"]) != "active"
            assert not (root / "front.pid").exists() and not (root / "wlr.pid").exists()
            (root / "release-ready").touch()
            wait_for(lambda: all(state(names[key]) == "active" for key in ["host", "graph", "front", "wlr"])
                and all((root / (key + ".pid")).exists() for key in ["host", "host-child", "front", "wlr"]), "services after READY=1")
            pids = {key: int((root / (key + ".pid")).read_text()) for key in ["host", "host-child", "front", "wlr"]}
            invocation = control("show", names["host"], "--property=InvocationID", "--value").stdout.strip()
            if scenario == "crash":
                control("kill", "--kill-whom=main", "--signal=KILL", names["host"])
            else:
                control("stop", names["host"])
            stdout, stderr = waiter.communicate(timeout=12)
            (root / (scenario + "-start.log")).write_text(stdout + stderr)
            assert (waiter.returncode != 0) == (scenario == "crash")
            wait_for(lambda: all(state(names[key]) == "inactive" for key in ["graph", "front", "wlr"]), "graphical target and portal cleanup")
            wait_for(lambda: all(not Path("/proc", str(pid)).exists() for pid in pids.values()), "owned process reaping")
            assert state(names["manager"]) == "active" and state(names["audio"]) == "active"
            assert invocation in (root / "cleanup").read_text().splitlines()
            trials.append({"scenario": scenario, "invocation": invocation, "portals_reaped": True, "audio_preserved": True})
        assert len({trial["invocation"] for trial in trials}) == len(trials)
        assert control("show-environment").stdout == before_environment
        cli = None
        if args.binary:
            environment = dict(os.environ, LINGXI_SESSION_TEST_BINARY=str(args.binary.resolve()))
            result = subprocess.run(["cargo", "test", "--offline", "--locked", "--test", "session", "--", "--test-threads=2"],
                cwd=repository, env=environment, capture_output=True, text=True, timeout=180)
            (root / "cli-regression.log").write_text(result.stdout + result.stderr)
            if result.returncode:
                raise RuntimeError("Private D-Bus CLI regression failed; see cli-regression.log")
            cli = {"private_bus": True, "binary": str(args.binary.resolve()), "passed": True}
        assert control("show-environment").stdout == before_environment
        summary = {"trials": trials, "readiness_ordering": True, "user_environment_unchanged": True,
            "private_cli_regression": cli}
        (root / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
        print(json.dumps(summary), flush=True)
    finally:
        control("stop", *contents, check=False)
        if waiter is not None and waiter.poll() is None:
            waiter.communicate(timeout=12)
        (root / "journal.log").write_text(subprocess.run(["journalctl", "--user", "--no-pager", *[arg for name in contents for arg in ["-u", name]]],
            capture_output=True, text=True, timeout=15).stdout)
        for name in contents:
            link = unit_directory / name
            if link.is_symlink() and link.resolve() == (units / name).resolve():
                link.unlink()
        control("daemon-reload")


if __name__ == "__main__":
    main()
