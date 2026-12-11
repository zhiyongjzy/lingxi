#!/usr/bin/env bash
# Copy to ~/.config/lingxi/autostart.sh and make executable.
# Lingxi supplies its own Wayland socket before running this script.
set -euo pipefail

[[ ${LINGXI_AUTOSTART:-} == 1 ]] || exit 0
[[ -n ${WAYLAND_DISPLAY:-} && -n ${XDG_RUNTIME_DIR:-} ]] || exit 0

# Must identify the same executable as input_method.trusted_executables.
feibai_executable="$HOME/code/feibai/target/release/feibai"
[[ -x "$feibai_executable" ]] || exit 1

# Use Lingxi's socket, never an inherited connection or GNOME/IBus selection.
unset DISPLAY WAYLAND_SOCKET
export XDG_CURRENT_DESKTOP=Lingxi XDG_SESSION_TYPE=wayland

# The lock lasts for this input-method process, scoped to this Wayland display.
# A stale lock file is harmless; no process-name checks or global service edits.
lock_name=${WAYLAND_DISPLAY//\//_}
exec flock -n "$XDG_RUNTIME_DIR/lingxi-feibai-$lock_name.lock" "$feibai_executable"
