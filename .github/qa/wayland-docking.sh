#!/bin/bash
set -euo pipefail
export XDG_RUNTIME_DIR="$(mktemp -d)"
export XDG_CONFIG_HOME="$(mktemp -d)" XDG_DATA_HOME="$(mktemp -d)" XDG_CACHE_HOME="$(mktemp -d)"
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
export XDG_CURRENT_DESKTOP=sway XDG_SESSION_TYPE=wayland VECTORCRAFT_NATIVE_WAYLAND=1
unset DISPLAY WAYLAND_SOCKET
out="$RUNNER_TEMP/wayland-docking-evidence"
mkdir -p "$out"
cleanup() { kill "${app_pid:-}" "${sway_pid:-}" 2>/dev/null || true; }
trap cleanup EXIT
echo 'output * mode 1600x1000' > "$RUNNER_TEMP/sway-docking.conf"
sway -c "$RUNNER_TEMP/sway-docking.conf" >"$out/sway.log" 2>&1 & sway_pid=$!
for i in $(seq 100); do compgen -G "$XDG_RUNTIME_DIR/sway-ipc*.sock" >/dev/null && break; sleep .2; done
export SWAYSOCK="$(find "$XDG_RUNTIME_DIR" -name 'sway-ipc*.sock' -print -quit)"
export WAYLAND_DISPLAY="$(basename "$(find "$XDG_RUNTIME_DIR" -type s -name 'wayland-*' -print -quit)")"
test -n "$SWAYSOCK" && test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
dbus-update-activation-environment WAYLAND_DISPLAY XDG_RUNTIME_DIR XDG_CURRENT_DESKTOP
curl -fsSL https://raw.githubusercontent.com/swaywm/wlr-protocols/b010a03648b88d143236de193bddbfea0c08bc84/unstable/wlr-virtual-pointer-unstable-v1.xml > "$RUNNER_TEMP/virtual-pointer.xml"
echo "3ff6d540be0bc5228195bf072bde42117ea17945a5c2061add5d3cf97d6bb524  $RUNNER_TEMP/virtual-pointer.xml" | sha256sum --check
wayland-scanner client-header "$RUNNER_TEMP/virtual-pointer.xml" "$RUNNER_TEMP/pointer.h"
wayland-scanner private-code "$RUNNER_TEMP/virtual-pointer.xml" "$RUNNER_TEMP/pointer.c"
cc -I"$RUNNER_TEMP" .github/qa/wayland-pointer.c "$RUNNER_TEMP/pointer.c" -lwayland-client -o "$RUNNER_TEMP/test-pointer"
export VECTORCRAFT_CONTROL_TOKEN="$(openssl rand -hex 32)"
target/debug/vectorcraft --new-instance --control 48572 >"$RUNNER_TEMP/vectorcraft-control-private.log" 2>&1 & app_pid=$!
python3 .github/qa/wayland-docking.py
