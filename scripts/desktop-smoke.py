#!/usr/bin/env python3
"""Public IPC and native Alacritty trial in a private render-node compositor.

No physical display, input seat, existing applications or session bus are changed.
"""
import argparse
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=root / 'target/release/lingxi')
    args = parser.parse_args()
    binary = args.binary.resolve()
    trial = Path(tempfile.mkdtemp(prefix='lingxi-desktop-smoke-'))
    config = trial / 'lingxi.toml'
    config.write_text('[animations]\nenabled = false\n[wallpaper]\ncolor = [0.0,0.0,0.0]\n')
    env = os.environ.copy()
    for key in ('DISPLAY','WAYLAND_DISPLAY','WAYLAND_SOCKET','LINGXI_SOCKET'):
        env.pop(key,None)
    env.update(XDG_RUNTIME_DIR=str(trial), XDG_CONFIG_HOME=str(trial/'config'),
               XDG_CACHE_HOME=str(trial/'cache'), XDG_DATA_HOME=str(trial/'data'),
               DBUS_SESSION_BUS_ADDRESS='unix:path=/does/not/exist', RUST_LOG='lingxi=info,smithay=warn')
    processes, logs = [], []
    records = {}
    try:
        log = (trial/'compositor.log').open('w')
        logs.append(log)
        server = subprocess.Popen([str(binary),'--headless','--size','640x360','--config',str(config),
                                   '--no-autostart','--exit-after','12','--snapshot',str(trial/'desktop.ppm')],
                                  env=env,stdin=subprocess.DEVNULL,stdout=log,stderr=subprocess.STDOUT,
                                  start_new_session=True)
        processes.append(server)
        end = time.monotonic()+10
        while True:
            paths = list(trial.glob('lingxi-*.sock'))
            if paths:
                ipc = paths[0]
                break
            assert server.poll() is None and time.monotonic()<end
            time.sleep(.025)

        def request(command):
            with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as client:
                client.settimeout(3)
                client.connect(str(ipc))
                client.sendall((json.dumps({'version':1,'command':command})+'\n').encode())
                data=bytearray()
                while b'\n' not in data:
                    part=client.recv(8192)
                    assert part
                    data.extend(part)
                reply=json.loads(data)
                assert reply['ok'],reply
                return reply['data']

        def until(predicate):
            end=time.monotonic()+5
            while True:
                state=request('state')
                if predicate(state): return state
                assert time.monotonic()<end,state
                time.sleep(.025)

        def toggle():
            # Exercise the actual CLI parser and control transport too.
            result=subprocess.run([str(binary),'msg','--socket',str(ipc),'show-desktop'],
                                  capture_output=True,text=True,timeout=5)
            assert result.returncode==0,result.stderr

        wayland=next(p for p in trial.glob('wayland-*') if not p.name.endswith('.lock'))
        app_log=(trial/'alacritty.log').open('w')
        logs.append(app_log)
        app=subprocess.Popen(['alacritty','--config-file','/dev/null','-e','sh','-c','printf "Native desktop trial\\n"; sleep 30'],
                             env=dict(env,WAYLAND_DISPLAY=str(wayland)),stdin=subprocess.DEVNULL,
                             stdout=app_log,stderr=subprocess.STDOUT,start_new_session=True)
        processes.append(app)
        before=until(lambda s: len(s['windows'])==1 and s['windows'][0]['mapped'])
        window=before['windows'][0]
        toggle()
        hidden=until(lambda s:s['showing_desktop'])
        assert hidden['windows'][0]['id']==window['id']
        assert hidden['windows'][0]['mapped'] and not hidden['windows'][0]['visible']
        assert hidden['windows'][0]['geometry']==window['geometry']
        assert hidden['focused_window'] is None
        records['hidden']=hidden
        toggle()
        restored=until(lambda s:not s['showing_desktop'])
        assert restored['windows'][0]['visible']
        assert restored['focused_window']==window['id']
        assert restored['windows'][0]['geometry']==window['geometry']
        records['restored']=restored
        toggle()
        revision=request('config')['revision']
        config.write_text('[animations]\nenabled = false\n[wallpaper]\ncolor = [0.0,0.3,0.0]\n')
        reloaded=until(lambda s:s['config']['revision']>revision)
        assert reloaded['showing_desktop']
        assert not reloaded['windows'][0]['visible']
        records['reload_preserves_desktop']=True
        assert server.wait(timeout=20)==0
        _,_,_,pixels=(trial/'desktop.ppm').read_bytes().split(b'\n',3)
        assert all(pixels[i]==0 and pixels[i+1] in (76,77) and pixels[i+2]==0
                   for i in range(0,len(pixels),3)),pixels[:3]
        records['desktop_pixels_verified']=True
        records['artifacts']=str(trial)
        (trial/'summary.json').write_text(json.dumps(records,indent=2)+'\n')
        print(json.dumps({'artifacts':str(trial),'desktop_pixels_verified':True,
                          'window_and_focus_restored':True,'reload_preserves_desktop':True}),flush=True)
    finally:
        for process in reversed(processes):
            if process.poll() is None:
                os.killpg(process.pid,signal.SIGTERM)
                try: process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)
        for log in logs: log.close()


if __name__=='__main__': main()
