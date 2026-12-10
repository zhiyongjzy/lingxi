#!/usr/bin/env python3
"""Prepare signed Arch lock-client packages in an isolated validation directory.

Does not install packages, refresh pacman databases, run package scripts, or
change PAM/system/user desktop configuration. Host graphics libraries are used.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('--artifact-dir',type=Path,required=True)
options=parser.parse_args()
directory=options.artifact_dir.resolve()
directory.mkdir(mode=0o700,parents=True,exist_ok=False)
root=directory/'root';root.mkdir()
downloads=directory/'packages';downloads.mkdir()
gnupg=directory/'gnupg';gnupg.mkdir(mode=0o700)
keyring=directory/'archlinux.gpg'
source_keyring=Path('/usr/share/pacman/keyrings/archlinux.gpg')
if source_keyring.read_bytes().startswith(b'-----BEGIN'):
    subprocess.run(['gpg','--no-options','--batch','--homedir',str(gnupg),'--dearmor',
        '--output',str(keyring),str(source_keyring)],check=True)
else:
    keyring.write_bytes(source_keyring.read_bytes())
records=subprocess.check_output(['pacman','-Sp','--print-format','%n %l','hyprlock'],text=True).splitlines()
manifest=[]
for record in records:
    name,url=record.split(' ',1)
    if name=='wayland-protocols': continue  # Build-time protocol data is not required.
    if name not in {'hyprlock','hyprutils','hyprgraphics','hyprlang','sdbus-cpp'}:
        raise RuntimeError(f'Unexpected dependency {name}; inspect it before preparing the client')
    package=downloads/(name+'.pkg.tar.zst')
    signature=package.with_name(package.name+'.sig')
    # Read the current official download endpoint instead of using an outdated
    # local pacman database's mirror/version URL. No system DB is refreshed.
    url=subprocess.check_output(['curl','--fail','--location','--silent','--show-error','--max-time','90',
        '--output',str(package),'--write-out','%{url_effective}',
        f'https://archlinux.org/packages/extra/x86_64/{name}/download/'],text=True)
    subprocess.run(['curl','--fail','--location','--silent','--show-error','--max-time','90',
        '--output',str(signature),url+'.sig'],check=True)
    subprocess.run(['gpgv','--homedir',str(gnupg),'--keyring',str(keyring),str(signature),str(package)],check=True)
    # Verified distro packages are extracted under our new private root only.
    subprocess.run(['bsdtar','-xf',str(package),'-C',str(root)],check=True)
    manifest.append({'name':name,'url':url,'sha256':hashlib.sha256(package.read_bytes()).hexdigest()})
binary=root/'usr/bin/hyprlock'
launcher=root/'usr/bin/lingxi-hyprlock'
launcher.write_text(Path(__file__).with_name('hyprlock-private.sh').read_text())
launcher.chmod(0o755)
environment=dict(os.environ,LD_LIBRARY_PATH=str(root/'usr/lib'))
version=subprocess.check_output([str(binary),'--version'],env=environment,text=True)
(directory/'manifest.json').write_text(json.dumps({'packages':manifest,'version':version},indent=2)+'\n')
print(version.strip())
print(f'Binary: {binary}')
print(f'Launcher: {launcher}')
print(f'Private library path: {root / "usr/lib"}')
print('No system packages or desktop/PAM configuration changed.')
