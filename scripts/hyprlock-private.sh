#!/bin/sh
# Validation bundle launcher. Set libraries for this child only, then replace
# the wrapper so Lingxi supervises the actual lock client with the same PID.
task_client_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd) || exit 1
export LD_LIBRARY_PATH="$task_client_root/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec "$task_client_root/bin/hyprlock" "$@"
