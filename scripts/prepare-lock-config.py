#!/usr/bin/env python3
"""Create a separate lock trial config without modifying the source config."""
import argparse
import json
import os
from pathlib import Path
import re
import tomllib

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('--source',type=Path,required=True)
parser.add_argument('--destination',type=Path,required=True)
parser.add_argument('--hyprlock',type=Path,required=True)
parser.add_argument('--pam-service',default='hyprlock')
args=parser.parse_args()
text=args.source.read_text();original=tomllib.loads(text)
if 'lock' in original: parser.error('Source already has [lock]; review it instead of appending another table')
if original.get('input',{}).get('experimental_internal_lock',False):
    text,count=re.subn(r'(?m)^(\s*experimental_internal_lock\s*=\s*)true(\s*(?:#.*)?)$',r'\1false\2',text)
    if count!=1:parser.error('Cannot safely change the legacy internal-lock setting in the copy')
command=[str(args.hyprlock.resolve()),'--config','{default-config}','--grace','0','--immediate-render','--no-fade-in']
text+='\n[lock]\ncommand='+json.dumps(command)+'\npam_service='+json.dumps(args.pam_service)+'\n'
tomllib.loads(text)
fd=os.open(args.destination,os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
with os.fdopen(fd,'w') as file:file.write(text)
print(args.destination.resolve())
