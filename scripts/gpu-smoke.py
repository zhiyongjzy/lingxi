#!/usr/bin/env python3
"""Validate hardware EGL/Alacritty on isolated native and nested backends.

Optional baseline comparison uses the same terminal size, configuration, and
30 Hz text workload. No packages, user configuration, or physical seat changes.
"""
import argparse
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import time


def cpu_ticks(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(fields[11]) + int(fields[12])


def measure(processes, seconds):
    before = [cpu_ticks(p.pid) for p in processes]
    started = time.monotonic()
    time.sleep(seconds)
    elapsed = time.monotonic() - started
    scale = 100 / os.sysconf("SC_CLK_TCK") / elapsed
    return {"elapsed_seconds": round(elapsed, 3), "cpu_percent":
            [round((cpu_ticks(p.pid) - start) * scale, 2) for p, start in zip(processes, before)]}


def software(renderer):
    return any(term in renderer.lower() for term in
               ("llvmpipe", "softpipe", "swrast", "software rasterizer", "swiftshader"))


def same_device(left, right):
    return (Path(f"/sys/dev/char/{os.major(left)}:{os.minor(left)}/device").resolve() ==
            Path(f"/sys/dev/char/{os.major(right)}:{os.minor(right)}/device").resolve())


def trial(root, binary, directory, seconds, render_node, nested, require_hardware):
    directory.mkdir(mode=0o700)
    for name in ("runtime", "config", "cache", "data", "nested"):
        (directory / name).mkdir(mode=0o700)
    env = os.environ.copy()
    env.update({"XDG_RUNTIME_DIR": str(directory / "runtime"), "XDG_CONFIG_HOME": str(directory / "config"),
                "XDG_CACHE_HOME": str(directory / "cache"), "XDG_DATA_HOME": str(directory / "data"),
                "RUST_LOG": "lingxi=info,smithay=warn", "WINIT_UNIX_BACKEND": "wayland"})
    for key in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
        env.pop(key, None)
    handles, processes = [], []
    try:
        host_log = (directory / "host.log").open("w")
        handles.append(host_log)
        command = [str(binary), "--headless", "--no-autostart", "--config", str(root / "test-config.toml"),
                   "--exit-after", str(seconds + 15), "--snapshot", str(directory / "snapshot.ppm")]
        if render_node:
            command += ["--render-node", render_node]
        host = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=host_log,
                                text=True, start_new_session=True)
        processes.append(host)
        if not select.select([host.stdout], [], [], 12)[0]:
            raise RuntimeError("Headless backend did not publish a socket")
        ready = host.stdout.readline().strip()
        if not ready.startswith("LINGXI_WAYLAND_DISPLAY="):
            raise RuntimeError("Headless startup failed: " + ready)
        env["WAYLAND_DISPLAY"] = ready.split("=", 1)[1]
        compositor = host
        if nested:
            nested_env = env.copy()
            nested_env["WAYLAND_DISPLAY"] = str(directory / "runtime" / env["WAYLAND_DISPLAY"])
            nested_env["XDG_RUNTIME_DIR"] = str(directory / "nested")
            log = (directory / "nested.log").open("w")
            handles.append(log)
            compositor = subprocess.Popen([str(binary), "--winit", "--no-autostart", "--config", str(root / "test-config.toml")],
                                          env=nested_env, stdout=log, stderr=log, start_new_session=True)
            processes.append(compositor)
            deadline = time.monotonic() + 10
            while True:
                sockets = [p for p in (directory / "nested").glob("wayland-*") if p.is_socket()]
                if sockets:
                    break
                if compositor.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError("Nested Winit backend did not publish a socket")
                time.sleep(0.05)
            env["XDG_RUNTIME_DIR"] = str(directory / "nested")
            env["WAYLAND_DISPLAY"] = sockets[0].name
        probe = subprocess.run([sys.executable, str(root / "scripts/egl-probe.py")],
                               env=env, capture_output=True, text=True, timeout=12, check=True)
        gpu = json.loads(probe.stdout)
        (directory / "egl.json").write_text(json.dumps(gpu, indent=2) + "\n")
        if require_hardware:
            if software(gpu["egl"]["renderer"]) or not gpu["feedback"]:
                raise RuntimeError("Expected hardware EGL with device feedback: " + probe.stdout)
            node = gpu["egl"].get("render_node") or gpu["egl"].get("primary_node")
            if node and not same_device(os.stat(node).st_rdev, gpu["feedback"]["main_device"]):
                raise RuntimeError("EGL device and advertised main_device differ")
            if not gpu["feedback"]["formats"] or not gpu["feedback"]["tranches"]:
                raise RuntimeError("Empty hardware feedback")
        # The workload waits for markers so both samples start after startup.
        payload = """import pathlib,sys,time
base=pathlib.Path(sys.argv[1])
sys.stdout.write('\\x1b[2J\\x1b[H'+('Lingxi GPU validation\\n'*20));sys.stdout.flush()
while not (base/'start').exists(): time.sleep(0.02)
frame=0; deadline=time.monotonic()
while not (base/'stop').exists():
 frame+=1
 rows=[f'{frame:08d} / {row:02d} '+chr(65+frame%26)*65 for row in range(20)]
 sys.stdout.write('\\x1b[H'+'\\r\\n'.join(rows));sys.stdout.flush()
 deadline+=1/30;time.sleep(max(0,deadline-time.monotonic()))
time.sleep(600)
"""
        terminal_log = (directory / "alacritty.log").open("w")
        handles.append(terminal_log)
        terminal = subprocess.Popen(["alacritty", "-vv", "--config-file", "/dev/null", "--command",
                                     sys.executable, "-u", "-c", payload, str(directory)],
                                    env=env, stdout=terminal_log, stderr=terminal_log, start_new_session=True)
        processes.append(terminal)
        time.sleep(2)
        if any(p.poll() is not None for p in processes):
            raise RuntimeError("A validation process exited during startup")
        client_log = (directory / "alacritty.log").read_text()
        if gpu["egl"]["renderer"] not in client_log:
            raise RuntimeError("Alacritty did not report the expected renderer; inspect alacritty.log")
        idle = measure([terminal, compositor], 3)
        (directory / "start").touch()
        time.sleep(1)
        workload = measure([terminal, compositor], seconds)
        (directory / "stop").touch()
        if any(p.poll() is not None for p in processes):
            raise RuntimeError("A validation process exited during the CPU sample")
        result = {"binary": str(binary), "nested": nested, "renderer": gpu["egl"]["renderer"],
                  "feedback_device": (gpu["feedback"] or {}).get("main_device"),
                  "idle": idle, "text_30hz": workload,
                  "cpu_order": ["alacritty", "compositor"], "artifact_dir": str(directory)}
        # Keep the terminal alive until the host captures the offscreen scene.
        finished = host.communicate(timeout=seconds + 20)[0].strip()
        if host.returncode or "registered=1 mapped=1" not in finished:
            raise RuntimeError("Offscreen host did not retain its client: " + finished)
        result["host_result"] = finished
        (directory / "summary.json").write_text(json.dumps(result, indent=2) + "\n")
        print(json.dumps(result), flush=True)
        return result
    finally:
        for process in reversed(processes):
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=5)
        for handle in handles:
            handle.close()


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=root / "target/release/lingxi")
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--artifact-dir", type=Path, required=True)
    parser.add_argument("--render-node")
    parser.add_argument("--seconds", type=int, default=8)
    parser.add_argument("--nested", action="store_true")
    args = parser.parse_args()
    if not 3 <= args.seconds <= 30:
        parser.error("--seconds must be between 3 and 30")
    artifact = args.artifact_dir.resolve()
    artifact.mkdir(mode=0o700, parents=True, exist_ok=False)
    results = []
    if args.baseline:
        results.append(trial(root, args.baseline.resolve(), artifact / "baseline", args.seconds,
                             args.render_node, False, False))
    results.append(trial(root, args.binary.resolve(), artifact / "native", args.seconds,
                         args.render_node, False, True))
    if args.nested:
        results.append(trial(root, args.binary.resolve(), artifact / "nested", args.seconds,
                             args.render_node, True, True))
    (artifact / "summary.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
