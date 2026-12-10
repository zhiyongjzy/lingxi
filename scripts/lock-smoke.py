#!/usr/bin/env python3
"""Exercise a real standard lock client and an app on a private Lingxi GPU instance.

Uses signal unlock only to test protocol/lifecycle; it does not validate a
user's password. No existing desktop, TTY, PAM or session services are changed.
"""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',type=Path,required=True)
    clients=parser.add_mutually_exclusive_group(required=True)
    clients.add_argument('--hyprlock',type=Path)
    clients.add_argument('--swaylock',type=Path)
    parser.add_argument('--client-libs',type=Path)
    parser.add_argument('--artifacts',type=Path,required=True)
    args=parser.parse_args()
    artifact=args.artifacts.resolve();artifact.mkdir(mode=0o700,parents=True,exist_ok=False)
    runtime=Path(tempfile.mkdtemp(prefix='lxlock-'))
    environment=os.environ.copy()
    for key in ['DISPLAY','WAYLAND_DISPLAY','WAYLAND_SOCKET','LINGXI_SOCKET']:
        environment.pop(key,None)
    environment.update(XDG_RUNTIME_DIR=str(runtime),XDG_CONFIG_HOME=str(artifact/'config'),
        XDG_CACHE_HOME=str(artifact/'cache'),XDG_DATA_HOME=str(artifact/'data'),
        XDG_STATE_HOME=str(artifact/'state'),DBUS_SESSION_BUS_ADDRESS='unix:path=/does/not/exist',
        RUST_LOG='lingxi=info,smithay=warn')
    if args.client_libs: environment['LD_LIBRARY_PATH']=str(args.client_libs.resolve())
    config=artifact/'lingxi.toml'
    command=([str(args.hyprlock.resolve()),'--config','{default-config}','--grace','0','--immediate-render','--no-fade-in']
        if args.hyprlock else [str(args.swaylock.resolve()),'--color','181c24','--indicator-idle-visible','--show-keyboard-layout'])
    valid_config='[animations]\nenabled=false\n[lock]\ncommand='+json.dumps(command)+'\npam_service="login"\n'
    config.write_text(valid_config)
    processes=[];logs=[];owned_pids={};records={}
    def identity(pid):
        try:return (Path('/proc')/str(pid)/'stat').read_text().rsplit(')',1)[1].split()[19]
        except (FileNotFoundError,ProcessLookupError):return None
    def remember(pid):
        if pid not in owned_pids:
            value=identity(pid)
            if value is not None:owned_pids[pid]=value
    try:
        log=(artifact/'compositor.log').open('w');logs.append(log)
        server=subprocess.Popen([str(args.binary.resolve()),'--headless','--size','1280x720',
            '--config',str(config),'--no-autostart','--exit-after','26','--snapshot',str(artifact/'locked.ppm')],
            env=environment,stdin=subprocess.DEVNULL,stdout=log,stderr=subprocess.STDOUT,start_new_session=True)
        processes.append(server)
        remember(server.pid)
        deadline=time.monotonic()+10
        while not list(runtime.glob('lingxi-*.sock')):
            assert server.poll() is None,'compositor startup failed'
            assert time.monotonic()<deadline,'no IPC socket'
            time.sleep(.025)
        ipc=next(runtime.glob('lingxi-*.sock'))

        def request(command):
            with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as client:
                client.settimeout(3);client.connect(str(ipc))
                client.sendall((json.dumps({'version':1,'command':command})+'\n').encode())
                data=bytearray()
                while b'\n' not in data:
                    chunk=client.recv(8192);assert chunk,'IPC closed before response';data.extend(chunk)
                return json.loads(data)

        def state():
            response=request('state');assert response['ok'],response
            value=response['data']
            if value['lock']['client_pid']:remember(value['lock']['client_pid'])
            return value

        def until(predicate,timeout=8):
            end=time.monotonic()+timeout
            while True:
                value=state()
                if predicate(value):return value
                assert time.monotonic()<end,('lock state timeout',value)
                time.sleep(.025)

        wayland=next(p for p in runtime.glob('wayland-*') if not p.name.endswith('.lock'))
        app_log=(artifact/'alacritty.log').open('w');logs.append(app_log)
        app=subprocess.Popen(['/usr/bin/alacritty','--title','Private lock test','-e','/bin/sh','-c',
            'printf "Private compositor application\\n"; exec sleep 40'],env=dict(environment,WAYLAND_DISPLAY=str(wayland)),
            stdin=subprocess.DEVNULL,stdout=app_log,stderr=subprocess.STDOUT,start_new_session=True)
        processes.append(app)
        remember(app.pid)
        initial=until(lambda s:len(s['windows'])==1 and s['windows'][0]['mapped']);records['initial']=initial
        window_id=initial['windows'][0]['id']
        temporary=artifact/'next.toml'
        temporary.write_text('[animations]\nenabled=false\n[lock]\ncommand=["/does/not/exist/locker"]\n');temporary.replace(config)
        changed=until(lambda s:s['config']['revision']>initial['config']['revision'])
        assert not request('lock')['ok']
        failed_start=state();assert not failed_start['locked'] and failed_start['lock']['last_error']
        assert failed_start['config']['last_error'] is None and failed_start['windows'][0]['visible']
        records['failed_start']=failed_start
        temporary.write_text(valid_config);temporary.replace(config)
        until(lambda s:s['config']['revision']>changed['config']['revision'])
        response=request('lock');assert response['ok'],response
        locked=until(lambda s:s['lock']['phase']=='locked' and len(s['lock']['ready_outputs'])==1)
        assert locked['locked'] and not locked['windows'][0]['visible'];records['locked']=locked
        first=locked['lock']['client_pid'];os.killpg(first,signal.SIGKILL)
        orphaned=until(lambda s:s['lock']['phase']=='orphaned')
        assert orphaned['locked'] and not orphaned['windows'][0]['visible'];records['orphaned']=orphaned
        recovered=until(lambda s:s['lock']['phase']=='locked' and s['lock']['client_pid']!=first and len(s['lock']['ready_outputs'])==1)
        assert recovered['locked'];records['recovered']=recovered
        assert not request('unlock')['ok'];assert state()['locked']
        # Both supported clients document SIGUSR1 unlock. This signals only the
        # test instance's locker and does not validate PAM/password authentication.
        assert request('lock')['ok']
        assert state()['lock']['client_pid']==recovered['lock']['client_pid']
        os.kill(recovered['lock']['client_pid'],signal.SIGUSR1)
        unlocked=until(lambda s:not s['locked']);records['signal_unlock']=unlocked
        assert unlocked['windows'][0]['id']==window_id and unlocked['windows'][0]['visible']
        assert request('lock')['ok']
        relocked=until(lambda s:s['lock']['phase']=='locked' and len(s['lock']['ready_outputs'])==1)
        records['relocked']=relocked
        assert relocked['windows'][0]['id']==window_id
        assert server.wait(timeout=35)==0,'compositor failed on normal exit'
        module_spec=importlib.util.spec_from_file_location('headless_smoke',Path(__file__).with_name('headless-smoke.py'))
        module=importlib.util.module_from_spec(module_spec);module_spec.loader.exec_module(module)
        module.png_from_ppm(artifact/'locked.ppm',artifact/'locked.png')
        records['authentication']='Not tested: SIGUSR1 used for isolated protocol unlock'
        (artifact/'summary.json').write_text(json.dumps(records,indent=2)+'\n')
        print(json.dumps({'artifacts':str(artifact),'windows_preserved':True,'crash_recovery':True,
            'signal_unlock':True,'snapshot':str(artifact/'locked.png'),'authentication':'not tested'}))
    finally:
        # Compare process start times: a reaped locker PID cannot authorize
        # cleanup of a process group whose PID was subsequently reused.
        for pid,started in owned_pids.items():
            if identity(pid)!=started:continue
            try:os.killpg(pid,signal.SIGTERM)
            except ProcessLookupError:pass
        for process in reversed(processes):
            try:process.wait(timeout=3)
            except subprocess.TimeoutExpired:process.kill();process.wait(timeout=3)
        for log in logs:log.close()
        for path in runtime.iterdir():
            if path.is_file() or path.is_socket():path.unlink(missing_ok=True)
        try:runtime.rmdir()
        except OSError:pass


if __name__=='__main__':main()
