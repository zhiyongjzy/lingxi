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
    parser.add_argument("--binary", type=Path, help="Also test the real session start CLI against private manager fixtures")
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
        cli = check_start_cli(root, args.binary.resolve()) if args.binary else None
        cleanup_cli = check_cleanup_cli(root, args.binary.resolve()) if args.binary else None
        queued_portals = check_queued_portal_shutdown(root, args.binary.resolve()) if args.binary else None
        assert control("show-environment").stdout == before_environment
        summary = {"trials": trials, "readiness_ordering": True, "user_environment_unchanged": True,
            "start_cli": cli, "cleanup_cli": cleanup_cli, "queued_portal_shutdown": queued_portals}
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


def check_start_cli(root, binary):
    """Invoke the real CLI without starting a real compositor or touching user services."""
    config_home, runtime, commands = root / "cli-config", root / "cli-runtime", root / "cli-bin"
    for directory in [config_home / "lingxi", runtime, commands]:
        directory.mkdir(parents=True)
    config = root / "cli.toml"
    profile = {"version": 1, "config": str(config), "compositor": str(binary),
        "editor": str(binary.parent / "lingxi-screenshot"), "backend": sys.executable, "library_dir": None}
    (config_home / "lingxi/session.json").write_text(json.dumps(profile))
    log = root / "cli-calls.jsonl"
    stub = commands / "systemctl"
    stub.write_text("#!" + sys.executable + "\n" + r'''
import json, os, sys
args = sys.argv[1:]
with open(os.environ["LINGXI_SMOKE_CALL_LOG"], "a") as f:
    f.write(json.dumps(args) + "\n")
state = os.environ["LINGXI_SMOKE_STATE"]
if args == ["--user", "show", "lingxi.service", "--property=LoadState", "--value"]:
    print("loaded")
elif args == ["--user", "show", "lingxi.service", "--property=ActiveState", "--value"]:
    print(state if state in ["inactive", "failed"] else "inactive")
elif args[:3] == ["--user", "is-active", "--quiet"]:
    raise SystemExit(0 if (args[3] == "graphical-session.target" and state == "graphical") or args[3] == "xdg-desktop-portal.service" else 3)
elif args == ["--user", "stop", "xdg-desktop-portal.service"]:
    pass
elif args == ["--user", "reset-failed", "lingxi.service"]:
    if state != "failed":
        print("Unit not loaded", file=sys.stderr)
        raise SystemExit(1)
elif args == ["--user", "import-environment", "XDG_SESSION_ID", "XDG_SEAT", "XDG_VTNR"]:
    assert os.environ["XDG_SESSION_ID"] == "test-local"
    assert os.environ["XDG_SEAT"] == "seat0" and os.environ["XDG_VTNR"] == "1"
elif args == ["--user", "--wait", "start", "lingxi.service"]:
    pass
else:
    print("Unexpected service-manager call", args, file=sys.stderr)
    raise SystemExit(1)
''')
    stub.chmod(0o700)
    results = []
    for scenario in ["inactive", "failed", "graphical", "unauthorized", "remote"]:
        config.write_text("[capture]\ntrusted_executables=" + json.dumps([] if scenario == "unauthorized" else [sys.executable]) + "\n")
        log.unlink(missing_ok=True)
        env = os.environ.copy()
        env.pop("SSH_CONNECTION", None)
        env.pop("SSH_TTY", None)
        if scenario == "remote":
            env["SSH_CONNECTION"] = "test-remote"
        env.update(XDG_CONFIG_HOME=str(config_home), XDG_RUNTIME_DIR=str(runtime),
            XDG_SESSION_ID="test-local", XDG_SEAT="seat0", XDG_VTNR="1",
            PATH=str(commands) + os.pathsep + env.get("PATH", "/usr/bin"),
            LINGXI_SMOKE_STATE=scenario, LINGXI_SMOKE_CALL_LOG=str(log))
        result = subprocess.run([str(binary), "session", "start"], env=env, text=True, capture_output=True, timeout=20)
        calls = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
        assert (result.returncode == 0) == (scenario in ["inactive", "failed"]), (scenario, result.stderr)
        reset = [call for call in calls if "reset-failed" in call]
        assert len(reset) == int(scenario == "failed"), (scenario, calls)
        mutations = [call for call in calls if "stop" in call or "start" in call or "import-environment" in call]
        if scenario in ["graphical", "unauthorized", "remote"]:
            assert not mutations, (scenario, calls)
        else:
            assert mutations == [["--user", "stop", "xdg-desktop-portal.service"],
                ["--user", "import-environment", "XDG_SESSION_ID", "XDG_SEAT", "XDG_VTNR"],
                ["--user", "--wait", "start", "lingxi.service"]], calls
        results.append({"scenario": scenario, "passed": True})
    return results


def check_cleanup_cli(root, binary):
    """Exercise the real cleanup entry with a private manager and environment."""
    root = root / "cleanup-cli"
    root.mkdir()
    commands = root / "bin"
    commands.mkdir()
    stub = r'''
import json, os, sys
from pathlib import Path
root = Path(os.environ["LINGXI_CLEANUP_ROOT"])
scenario = os.environ["LINGXI_CLEANUP_CASE"]
program, args = Path(sys.argv[0]).name, sys.argv[1:]
with (root / "calls.jsonl").open("a") as f:
    f.write(json.dumps([program, args]) + "\n")
if program == "dbus-update-activation-environment":
    if scenario == "cleanup-error":
        raise SystemExit(1)
    (root / "cleared").touch()
elif args == ["--user", "show", "lingxi.service", "--property=InvocationID,ActiveState"]:
    print("InvocationID=" + ("new" if scenario == "old-invocation" else "current"))
    print("ActiveState=" + ("active" if scenario == "running" else "deactivating"))
elif args == ["--user", "show-environment"]:
    count = int((root / "reads").read_text()) if (root / "reads").exists() else 0
    (root / "reads").write_text(str(count + 1))
    if scenario == "other-desktop" or (scenario == "handoff" and count >= 1):
        print("LINGXI_SESSION_ID=gnome\nXDG_CURRENT_DESKTOP=GNOME")
    elif scenario == "other-session":
        print("LINGXI_SESSION_ID=new\nXDG_CURRENT_DESKTOP=Lingxi")
    elif scenario != "cleared" and not (root / "cleared").exists():
        print("LINGXI_SESSION_ID=current\nXDG_CURRENT_DESKTOP=Lingxi")
elif args[:2] == ["--user", "unset-environment"]:
    (root / "cleared").touch()
elif args == ["--user", "--no-block", "--job-mode=replace", "stop", "graphical-session.target"]:
    pass
else:
    raise RuntimeError("Unexpected cleanup command: " + repr(args))
'''
    for name in ["systemctl", "dbus-update-activation-environment"]:
        path = commands / name
        path.write_text("#!" + sys.executable + "\n" + stub)
        path.chmod(0o700)
    trials = []
    for scenario in ["owned", "cleared", "other-session", "other-desktop", "old-invocation",
            "running", "handoff", "cleanup-error"]:
        for name in ["cleared", "calls.jsonl", "reads"]:
            (root / name).unlink(missing_ok=True)
        env = os.environ.copy()
        env.update(INVOCATION_ID="current", LINGXI_CLEANUP_ROOT=str(root), LINGXI_CLEANUP_CASE=scenario,
            PATH=str(commands) + os.pathsep + env.get("PATH", "/usr/bin"))
        result = subprocess.run([str(binary), "session", "cleanup"], env=env,
            text=True, capture_output=True, timeout=15)
        calls = [json.loads(line) for line in (root / "calls.jsonl").read_text().splitlines()]
        stops = [args for program, args in calls if "stop" in args]
        assert (result.returncode == 0) == (scenario != "cleanup-error"), (scenario, result.stderr)
        assert len(stops) == int(scenario in ["owned", "cleared", "cleanup-error"]), (scenario, calls)
        if stops:
            assert stops == [["--user", "--no-block", "--job-mode=replace", "stop", "graphical-session.target"]]
        if scenario in ["other-session", "other-desktop", "old-invocation", "running", "handoff"]:
            assert not any(program == "dbus-update-activation-environment" or "unset-environment" in args
                for program, args in calls), (scenario, calls)
        trials.append({"scenario": scenario, "passed": True})
    return trials


def check_queued_portal_shutdown(root, binary):
    """Reproduce the actual target/queued Portal conflict with private systemd units.

    The real cleanup CLI sees only a private environment and maps its unit names
    to our fixtures. No actual desktop target or activation environment is changed.
    """
    root = root / "queued-portal"
    root.mkdir()
    prefix = "lingxi-queued-" + os.urandom(6).hex()
    names = {key: prefix + suffix for key, suffix in {
        "host": "-host.service", "graph": "-graphical.target", "gtk": "-gtk.service"}.items()}
    commands, units = root / "bin", root / "units"
    commands.mkdir()
    units.mkdir()
    actor = root / "actor.py"
    actor.write_text(r'''
import signal, sys, time
from pathlib import Path
role, root = sys.argv[1], Path(sys.argv[2])
(root / (role + ".pid")).write_text(str(__import__("os").getpid()))
stopping = False
def stop(*_):
    global stopping
    stopping = True
signal.signal(signal.SIGTERM, stop)
while not stopping:
    time.sleep(.02)
''')
    stub = r'''
import json, os, subprocess, sys
from pathlib import Path
root = Path(os.environ["LINGXI_QUEUE_ROOT"])
program, args = Path(sys.argv[0]).name, sys.argv[1:]
with (root / "calls.jsonl").open("a") as f:
    f.write(json.dumps([program, args]) + "\n")
if program == "dbus-update-activation-environment":
    (root / "cleared").touch()
elif args == ["--user", "show-environment"]:
    if (root / "mode").read_text() == "owned" and not (root / "cleared").exists():
        print("LINGXI_SESSION_ID=" + os.environ["INVOCATION_ID"] + "\nXDG_CURRENT_DESKTOP=Lingxi")
elif args[:2] == ["--user", "unset-environment"]:
    (root / "cleared").touch()
else:
    mapping = {"lingxi.service": os.environ["LINGXI_QUEUE_HOST"],
        "graphical-session.target": os.environ["LINGXI_QUEUE_GRAPH"]}
    assert args == ["--user", "show", "lingxi.service", "--property=InvocationID,ActiveState"] or args == [
        "--user", "--no-block", "--job-mode=replace", "stop", "graphical-session.target"], args
    raise SystemExit(subprocess.run(["/usr/bin/systemctl", *[mapping.get(arg, arg) for arg in args]]).returncode)
'''
    for name in ["systemctl", "dbus-update-activation-environment"]:
        path = commands / name
        path.write_text("#!" + sys.executable + "\n" + stub)
        path.chmod(0o700)
    graph = Path("/usr/lib/systemd/user/graphical-session.target").read_text()
    graph = graph.replace("graphical-session.target", names["graph"])
    host = f'''[Unit]
BindsTo={names['graph']}
Before={names['graph']}
[Service]
Type=simple
Environment={unit_arg('PATH=' + str(commands) + ':/usr/bin')}
Environment={unit_arg('LINGXI_QUEUE_ROOT=' + str(root))}
Environment=LINGXI_QUEUE_HOST={names['host']}
Environment=LINGXI_QUEUE_GRAPH={names['graph']}
ExecStart={unit_arg(sys.executable)} {unit_arg(actor)} host {unit_arg(root)}
ExecStopPost={unit_arg(binary)} session cleanup
TimeoutStopSec=10
'''
    gtk = f'''[Unit]
PartOf={names['graph']}
After={names['graph']}
[Service]
Type=notify
ExecStart={unit_arg(sys.executable)} {unit_arg(actor)} gtk {unit_arg(root)}
TimeoutStartSec=30
TimeoutStopSec=5
'''
    for name, body in [(names["host"], host), (names["graph"], graph), (names["gtk"], gtk)]:
        (units / name).write_text(body)

    def control(*args, check=True):
        result = subprocess.run(["/usr/bin/systemctl", "--user", *args],
            text=True, capture_output=True, timeout=15)
        if check and result.returncode:
            raise RuntimeError(result.stderr + result.stdout)
        return result

    def state(name):
        return control("show", name, "--property=ActiveState", "--value").stdout.strip()

    def wait_for(predicate, description):
        until = time.monotonic() + 5
        while not predicate():
            if time.monotonic() >= until:
                raise RuntimeError("Timeout: " + description)
            time.sleep(.04)

    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", "/run/user/" + str(os.getuid()))) / "systemd/user"
    trials = []
    try:
        control("--runtime", "link", *map(str, sorted(units.iterdir())))
        for mode in ["owned", "cleared"]:
            for name in ["cleared", "calls.jsonl", "host.pid", "gtk.pid"]:
                (root / name).unlink(missing_ok=True)
            (root / "mode").write_text(mode)
            control("start", names["host"])
            wait_for(lambda: state(names["graph"]) == "active", "private graphical target")
            control("--no-block", "start", names["gtk"])
            wait_for(lambda: state(names["gtk"]) == "activating" and (root / "gtk.pid").exists(), "queued GTK start")
            jobs = control("list-jobs", "--no-pager").stdout
            assert names["gtk"] in jobs and "start" in jobs
            (root / (mode + "-jobs.txt")).write_text(jobs)
            control("stop", names["host"])
            wait_for(lambda: state(names["graph"]) == "inactive" and state(names["gtk"]) == "inactive",
                "target shutdown while GTK has a queued start")
            calls = [json.loads(line) for line in (root / "calls.jsonl").read_text().splitlines()]
            assert any("--no-block" in args and "--job-mode=replace" in args and "stop" in args
                for program, args in calls)
            trials.append({"environment": mode, "queued_start_replaced": True, "target_inactive": True})
    finally:
        control("--job-mode=replace", "stop", *names.values(), check=False)
        journal = subprocess.run(["journalctl", "--user", "--no-pager", *[
            arg for name in names.values() for arg in ["-u", name]]], text=True, capture_output=True, timeout=15)
        (root / "journal.log").write_text(journal.stdout)
        for name in names.values():
            link = runtime / name
            if link.is_symlink() and link.resolve() == (units / name).resolve():
                link.unlink()
        control("daemon-reload")
    return trials


if __name__ == "__main__":
    main()
