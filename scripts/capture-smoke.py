#!/usr/bin/env python3
"""Real public Portal/PipeWire regression on a private D-Bus and GPU compositor.

No physical inputs, desktop replacement, system services or global configuration.
Requires an existing Alacritty, PipeWire and prepared private capture runtime.
"""
import argparse
import json
import os
from pathlib import Path
import select
import shutil
import signal
import subprocess
import sys
import time


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifact-dir", type=Path, required=True)
    parser.add_argument("--binary", type=Path, default=root / "target/debug/lingxi")
    parser.add_argument("--session-assets", action="store_true", help="Test session install assets and D-Bus backend activation")
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    artifact = args.artifact_dir.resolve()
    prefix = root / ".runtime-deps/prefix"
    if not args.inside:
        artifact.mkdir(mode=0o700, parents=True, exist_ok=False)
        for name in ["runtime", "config", "data", "cache", "state"]:
            (artifact / name).mkdir(mode=0o700)
        if args.session_assets:
            config = artifact / "lingxi.toml"
            config.write_text("[capture]\ntrusted_executables=[]\n")
            install_env = os.environ.copy()
            install_env.update(XDG_CONFIG_HOME=str(artifact / "config"), XDG_DATA_HOME=str(artifact / "data"), XDG_STATE_HOME=str(artifact / "state"))
            installed = subprocess.run([str(args.binary.resolve()), "session", "install", "--apply", "--config", str(config),
                "--portal-backend", str(prefix / "libexec/xdg-desktop-portal-wlr"), "--backend-library-dir", str(prefix / "usr/lib")],
                env=install_env, capture_output=True, text=True, timeout=20)
            (artifact / "session-install.log").write_text(installed.stdout + installed.stderr)
            if installed.returncode:
                raise RuntimeError("Session asset installation failed: " + installed.stdout + installed.stderr)
        else:
            definitions = artifact / "portal-definitions"
            definitions.mkdir()
            shutil.copy(prefix / "share/xdg-desktop-portal/portals/wlr.portal", definitions)
            (definitions / "lingxi-portals.conf").write_text("[preferred]\ndefault=wlr\norg.freedesktop.impl.portal.ScreenCast=wlr\n")
        env = os.environ.copy()
        env.update(XDG_RUNTIME_DIR=str(artifact / "runtime"), XDG_CONFIG_HOME=str(artifact / "config"), XDG_DATA_HOME=str(artifact / "data"), XDG_CACHE_HOME=str(artifact / "cache"), XDG_STATE_HOME=str(artifact / "state"), XDG_CURRENT_DESKTOP="Lingxi", XDG_SESSION_TYPE="wayland", LD_LIBRARY_PATH=str(prefix / "usr/lib"))
        if args.session_assets:
            env.pop("XDG_DESKTOP_PORTAL_DIR", None)
        else:
            env["XDG_DESKTOP_PORTAL_DIR"] = str(definitions)
        for key in ["WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS"]:
            env.pop(key, None)
        command = ["dbus-run-session", "--", sys.executable, __file__, "--inside", "--artifact-dir", str(artifact), "--binary", str(args.binary.resolve())]
        if args.session_assets:
            command.append("--session-assets")
        raise SystemExit(subprocess.run(command, env=env).returncode)
    from gi.repository import Gio, GLib
    processes, handles, auto_services = [], [], []
    env = os.environ.copy()
    def start(name, command, stdout=None):
        log = (artifact / (name + ".log")).open("w")
        handles.append(log)
        process = subprocess.Popen(command, env=env, stdout=stdout if stdout is not None else log, stderr=log, text=True, start_new_session=True)
        processes.append(process)
        return process
    try:
        wlr = prefix / "libexec/xdg-desktop-portal-wlr"
        config = artifact / "lingxi.toml"
        base_config = config.read_text() if args.session_assets else "[capture]\ntrusted_executables = [" + json.dumps(str(wlr)) + "]\n"
        if not args.session_assets:
            config.write_text(base_config)
        host = start("lingxi", [str(args.binary.resolve()), "--headless", "--no-autostart", "--config", str(config)], subprocess.PIPE)
        if not select.select([host.stdout], [], [], 12)[0]:
            raise RuntimeError("No compositor socket")
        ready = host.stdout.readline().strip()
        assert ready.startswith("LINGXI_WAYLAND_DISPLAY="), ready
        env["WAYLAND_DISPLAY"] = ready.split("=", 1)[1]
        env["WINIT_UNIX_BACKEND"] = "wayland"
        env["LINGXI_SOCKET"] = host.stdout.readline().strip().split("=", 1)[1]
        # Copy the normal server configuration and isolate permissions to this private core.
        pipewire_config = artifact / "pipewire.conf"
        content = Path("/usr/share/pipewire/pipewire.conf").read_text()
        content = content.replace("# access.force", "access.force")
        pipewire_config.write_text(content)
        start("pipewire", ["pipewire", "-c", str(pipewire_config)])
        env["WIREPLUMBER_CONFIG_DIR"] = str(prefix / "usr/share/wireplumber")
        env["WIREPLUMBER_DATA_DIR"] = str(prefix / "usr/share/wireplumber")
        env["WIREPLUMBER_MODULE_DIR"] = str(prefix / "usr/lib/wireplumber-0.5")
        start("wireplumber", [str(prefix / "usr/bin/wireplumber")])
        chooser = artifact / "chooser.py"
        chooser.write_text("import pathlib,sys\np=pathlib.Path(" + repr(str(artifact / "selection")) + ")\nmode=p.read_text().strip()\nlines=sys.stdin.read().splitlines()\nselected=next((s for s in lines if s.startswith(mode+':')),None)\nif selected: print(selected)\n")
        wlr_config = artifact / "config/xdg-desktop-portal-wlr/Lingxi" if args.session_assets else artifact / "wlr.ini"
        wlr_config.write_text("[screencast]\nchooser_type=dmenu\nchooser_cmd=" + sys.executable + " " + str(chooser) + "\nmax_fps=30\n")
        portal_config = artifact / "config/xdg-desktop-portal"
        portal_config.mkdir(exist_ok=True)
        if args.session_assets:
            # Only the private bus receives this environment. There is no --systemd export.
            subprocess.run(["dbus-update-activation-environment", "WAYLAND_DISPLAY=" + env["WAYLAND_DISPLAY"],
                "XDG_CURRENT_DESKTOP=Lingxi", "XDG_SESSION_TYPE=wayland"], env=env, check=True)
        else:
            (portal_config / "lingxi-portals.conf").write_text("[preferred]\ndefault=wlr\norg.freedesktop.impl.portal.ScreenCast=wlr\n")
            env["XDG_DESKTOP_PORTAL_DIR"] = str(artifact / "portal-definitions")
            start("wlr", [str(wlr), "-c", str(wlr_config), "-l", "DEBUG"])
            start("portal", [str(prefix / "usr/lib/xdg-desktop-portal"), "--replace", "--verbose"])
        terminal = start("alacritty", ["alacritty", "--config-file", "/dev/null", "--command", sys.executable, "-u", "-c", "import time\ni=0\nwhile True:\n i+=1;print('\\x1b[2J\\x1b[H' + str(i)*120,flush=True);time.sleep(.1)"])
        time.sleep(2)
        connection = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        interface = "org.freedesktop.portal.ScreenCast"
        activation = None
        if args.session_assets:
            def property(interface_name, name):
                return connection.call_sync("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
                    "org.freedesktop.DBus.Properties", "Get", GLib.Variant("(ss)", (interface_name, name)),
                    None, Gio.DBusCallFlags.NONE, 12000, None).unpack()[0]
            sources = property(interface, "AvailableSourceTypes")
            filechooser = property("org.freedesktop.portal.FileChooser", "version")
            assert sources == 3 and filechooser >= 4, (sources, filechooser)
            for name in ["org.freedesktop.portal.Desktop", "org.freedesktop.impl.portal.desktop.wlr", "org.freedesktop.impl.portal.desktop.gtk"]:
                pid = connection.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
                    "GetConnectionUnixProcessID", GLib.Variant("(s)", (name,)), None, Gio.DBusCallFlags.NONE, 4000, None).unpack()[0]
                assert Path("/proc", str(pid)).stat().st_uid == os.getuid()
                assert ("XDG_RUNTIME_DIR=" + str(artifact / "runtime")).encode() in Path("/proc", str(pid), "environ").read_bytes().split(b"\0")
                auto_services.append(pid)
            activation = {"mode": "SessionAssets", "dbus_activation": True, "source_types": sources, "filechooser_version": filechooser}
        response = {}
        def responded(_connection, _sender, object_path, _iface, _signal, parameters, _data):
            response[object_path] = parameters.unpack()
        subscription = connection.signal_subscribe(None, "org.freedesktop.portal.Request", "Response", None, None, Gio.DBusSignalFlags.NONE, responded, None)
        def call(method, signature, values):
            return connection.call_sync("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", interface, method, GLib.Variant(signature, values), None, Gio.DBusCallFlags.NONE, 12000, None).unpack()
        def request(method, signature, values):
            path = call(method, signature, values)[0]
            deadline = time.monotonic() + 12
            while path not in response:
                while GLib.MainContext.default().pending():
                    GLib.MainContext.default().iteration(False)
                if time.monotonic() >= deadline:
                    raise RuntimeError("No Portal response: " + method)
                time.sleep(.01)
            return response.pop(path)
        consumer = artifact / "capture-consumer"
        flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "libpipewire-0.3"], text=True).split()
        subprocess.run(["cc", "-O2", "-Wall", "-Wextra", str(root / "scripts/capture-consumer.c"), "-o", str(consumer), *flags], check=True)
        summaries = [activation] if activation else []
        for iteration, mode in enumerate(["Monitor", "Window", "DMAMonitor", "DMAWindow", "Cancel", "Rotate", "Monitor", "Long", "Lock"]):
            (artifact / "selection").write_text("Window" if mode == "DMAWindow" else mode if mode in ["Monitor", "Window", "Cancel"] else "Monitor")
            code, result = request("CreateSession", "(a{sv})", ({"handle_token": GLib.Variant("s", "create" + str(iteration)), "session_handle_token": GLib.Variant("s", "session" + str(iteration))},))
            assert code == 0, (code, result)
            session = result["session_handle"]
            code, result = request("SelectSources", "(oa{sv})", (session, {"handle_token": GLib.Variant("s", "sources" + str(iteration)), "types": GLib.Variant("u", 3), "cursor_mode": GLib.Variant("u", 2), "multiple": GLib.Variant("b", False)}))
            if mode == "Cancel":
                assert code != 0, (code, result)
                summaries.append({"mode": mode, "cancelled": True})
                continue
            assert code == 0, (code, result)
            code, result = request("Start", "(osa{sv})", (session, "", {"handle_token": GLib.Variant("s", "start" + str(iteration))}))
            assert code == 0, (code, result)
            node, metadata = result["streams"][0]
            reply, fd_list = connection.call_with_unix_fd_list_sync("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", interface, "OpenPipeWireRemote", GLib.Variant("(oa{sv})", (session, {})), None, Gio.DBusCallFlags.NONE, 12000, None, None)
            fd = fd_list.get(reply.unpack()[0])
            try:
                consumer_env = env.copy()
                consumer_env["LINGXI_TEST_FRAMES"] = str(300 if mode == "Long" else 40 if mode == "Rotate" else 10)
                if mode == "Lock":
                    consumer_env["LINGXI_TEST_EXPECT_STOP"] = "1"
                if mode.startswith("DMA"):
                    consumer_env["LINGXI_TEST_DMABUF"] = "1"
                consumer_process = subprocess.Popen([str(consumer), str(fd), str(node)], pass_fds=(fd,), env=consumer_env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                try:
                    if mode in ["Rotate", "Lock"]:
                        time.sleep(1)
                        if mode == "Rotate":
                            config.write_text(base_config + '\n[[outputs]]\nname="lingxi-headless"\ntransform="90"\nscale=1.25\n')
                        subprocess.run([str(args.binary.resolve()), "msg", "--socket", env["LINGXI_SOCKET"], "reload" if mode == "Rotate" else "lock"], env=env, check=True, capture_output=True, text=True)
                    stdout, stderr = consumer_process.communicate(timeout=45 if mode == "Long" else 15)
                except subprocess.TimeoutExpired as error:
                    (artifact / (mode.lower() + str(iteration) + "-consumer.log")).write_bytes(error.stderr or b"")
                    consumer_process.kill()
                    consumer_process.wait()
                    raise
                (artifact / (mode.lower() + str(iteration) + "-consumer.log")).write_text(stderr)
                if consumer_process.returncode:
                    raise RuntimeError("Consumer failed: " + stdout + stderr)
                summary = {"mode": mode, "metadata": metadata, **json.loads(stdout)}
                if mode == "Rotate":
                    assert summary["format_changes"] > 0 and summary["width"] == 720 and summary["height"] == 1280, summary
                if mode == "Lock":
                    assert summary["stopped"], summary
                if mode.startswith("DMA"):
                    assert summary["dmabuf_frames"] == summary["frames"], summary
                summaries.append(summary)
            finally:
                os.close(fd)
            if mode != "Lock":
                connection.call_sync("org.freedesktop.portal.Desktop", session, "org.freedesktop.portal.Session", "Close", None, None, Gio.DBusCallFlags.NONE, 12000, None)
            if mode == "Rotate":
                config.write_text(base_config)
                subprocess.run([str(args.binary.resolve()), "msg", "--socket", env["LINGXI_SOCKET"], "reload"], env=env, check=True, capture_output=True, text=True)
        connection.signal_unsubscribe(subscription)
        (artifact / "summary.json").write_text(json.dumps(summaries, indent=2) + "\n")
        print(json.dumps(summaries), flush=True)
        for process in processes:
            if process.poll() is not None:
                raise RuntimeError("Service exited during trial")
    finally:
        for pid in reversed(auto_services):
            try:
                os.kill(pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
        for process in reversed(processes):
            try:
                os.killpg(process.pid, signal.SIGTERM)
                process.wait(timeout=4)
            except ProcessLookupError:
                pass
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=4)
        for log in handles:
            log.close()


if __name__ == "__main__":
    main()
