#!/usr/bin/env python3
"""Test native wallpaper loading, reloads and idle rendering in a private GPU instance.

No physical display, session bus, packages or personal desktop settings are changed.
All generated images, logs and runtime configuration stay outside the source tree.
"""
import argparse
import json
import os
from pathlib import Path
import re
import signal
import socket
import struct
import subprocess
import tempfile
import time
import zlib


def png(path, color):
    def chunk(kind, data):
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data) & 0xffffffff)
    rows = (b'\0' + bytes(color) * 4) * 4
    path.write_bytes(b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', 4, 4, 8, 6, 0, 0, 0))
                     + chunk(b'IDAT', zlib.compress(rows)) + chunk(b'IEND', b''))


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=root / 'target/release/lingxi')
    parser.add_argument('--image', type=Path, help='optional private image; never copied into Git')
    args = parser.parse_args()
    artifacts = Path(tempfile.mkdtemp(prefix='lingxi-wallpaper-smoke-'))
    records = {}
    env = os.environ.copy()
    for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'WAYLAND_SOCKET', 'LINGXI_SOCKET'):
        env.pop(key, None)
    env.update(XDG_RUNTIME_DIR=str(artifacts), XDG_CONFIG_HOME=str(artifacts / 'config'),
               XDG_CACHE_HOME=str(artifacts / 'cache'), XDG_DATA_HOME=str(artifacts / 'data'),
               DBUS_SESSION_BUS_ADDRESS='unix:path=/does/not/exist', RUST_LOG='lingxi=info,smithay=warn')
    image = artifacts / 'background.png'
    png(image, [200, 30, 40, 255])
    config = artifacts / 'lingxi.toml'

    def text(path):
        return '[animations]\nenabled = false\n[wallpaper]\npath = ' + json.dumps(str(path)) + '\nmode = "stretch"\n'

    def launch(seconds, tag, path):
        config.write_text(text(path))
        log = (artifacts / (tag + '.log')).open('w')
        process = subprocess.Popen([str(args.binary.resolve()), '--headless', '--size', '320x180',
                                    '--config', str(config), '--no-autostart', '--exit-after', str(seconds),
                                    '--snapshot', str(artifacts / (tag + '.ppm'))], env=env,
                                   stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                                   start_new_session=True)
        return process, log

    def stop(process):
        if process.poll() is None:
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)

    # No IPC requests during this phase: a static image must not schedule frames.
    idle, idle_log = launch(4, 'idle', args.image.resolve() if args.image else image)
    try:
        assert idle.wait(timeout=20) == 0
    finally:
        stop(idle)
        idle_log.close()
    output = (artifacts / 'idle.log').read_text()
    result = re.search(r'LINGXI_RESULT loops=(\d+) rendered=(\d+)', output)
    assert result, output
    loops, rendered = map(int, result.groups())
    assert rendered <= 3 and loops < 25, (loops, rendered, output)
    if not args.image:
        _, _, _, rgb = (artifacts / 'idle.ppm').read_bytes().split(b'\n', 3)
        assert rgb[:3] == bytes([200, 30, 40])
    records['idle'] = {'loops': loops, 'rendered': rendered}

    server, server_log = launch(14, 'reload', image)
    try:
        deadline = time.monotonic() + 10
        while True:
            candidates = list(artifacts.glob('lingxi-*.sock'))
            if candidates:
                ipc = candidates[0]
                break
            assert server.poll() is None and time.monotonic() < deadline
            time.sleep(0.025)

        def request(command):
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                client.settimeout(3)
                client.connect(str(ipc))
                client.sendall((json.dumps({'version': 1, 'command': command}) + '\n').encode())
                data = bytearray()
                while b'\n' not in data:
                    piece = client.recv(8192)
                    assert piece
                    data.extend(piece)
                reply = json.loads(data)
                assert reply['ok'], reply
                return reply['data']

        def until(predicate):
            deadline = time.monotonic() + 5
            while True:
                state = request('state')
                status = state['outputs'][0]['wallpaper']
                if predicate(state, status):
                    return state, status
                assert time.monotonic() < deadline, state
                time.sleep(0.025)

        state, status = until(lambda s, w: w['active_path'] == str(image) and not w['loading'])
        assert status['last_error'] is None
        original_path = status['active_path']
        # Load failure must keep the working wallpaper and expose the desired path.
        missing = artifacts / 'missing.jpg'
        config.write_text(text(missing))
        _, failed = until(lambda s, w: w['desired_path'] == str(missing) and w['last_error'] is not None)
        assert failed['active_path'] == original_path
        records['failed_replacement'] = failed
        # The watcher must refuse invalid settings without changing the active config.
        revision = request('config')['revision']
        config.write_text('[wallpaper]\nmode = "invalid"\n')
        state, _ = until(lambda s, w: s['config']['last_error'] is not None)
        assert state['config']['revision'] == revision
        config.write_text(text(image))
        _, recovered = until(lambda s, w: w['desired_path'] == str(image) and not w['loading'] and w['last_error'] is None)
        records['recovered'] = recovered
        # Normal same-path replacement requires explicit reload, without a new path.
        png(image, [20, 100, 220, 255])
        revision = request('config')['revision']
        request('reload')
        until(lambda s, w: s['config']['revision'] > revision and not w['loading'] and w['last_error'] is None)
        assert server.wait(timeout=20) == 0
        _, _, _, rgb = (artifacts / 'reload.ppm').read_bytes().split(b'\n', 3)
        assert rgb[:3] == bytes([20, 100, 220]), rgb[:3]
    finally:
        stop(server)
        server_log.close()
    records['artifacts'] = str(artifacts)
    (artifacts / 'summary.json').write_text(json.dumps(records, indent=2) + '\n')
    print(json.dumps(records), flush=True)


if __name__ == '__main__':
    main()
