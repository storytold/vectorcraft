#!/bin/bash
set -euo pipefail
mkdir -p /tmp/pen-qa
export XDG_RUNTIME_DIR="$(mktemp -d)"
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
export XDG_CURRENT_DESKTOP=sway XDG_SESSION_TYPE=wayland
echo 'output * mode 1600x1000' > "$RUNNER_TEMP/sway.conf"
sway -c "$RUNNER_TEMP/sway.conf" >/tmp/pen-qa/sway.log 2>&1 &
for i in $(seq 100); do compgen -G "$XDG_RUNTIME_DIR/sway-ipc*.sock" >/dev/null && break; sleep .2; done
export SWAYSOCK="$(ls "$XDG_RUNTIME_DIR"/sway-ipc*.sock | head -1)"
export WAYLAND_DISPLAY="$(basename "$(find "$XDG_RUNTIME_DIR" -type s -name 'wayland-*' | head -1)")"
dbus-update-activation-environment WAYLAND_DISPLAY XDG_RUNTIME_DIR XDG_CURRENT_DESKTOP
export VECTORCRAFT_CONTROL_TOKEN="$(openssl rand -hex 32)"
vectorcraft --control 48572 >/tmp/pen-qa/app.log 2>&1 &
curl -fsSL https://raw.githubusercontent.com/swaywm/wlr-protocols/master/unstable/wlr-virtual-pointer-unstable-v1.xml > "$RUNNER_TEMP/virtual-pointer.xml"
wayland-scanner client-header "$RUNNER_TEMP/virtual-pointer.xml" "$RUNNER_TEMP/pointer.h"
wayland-scanner private-code "$RUNNER_TEMP/virtual-pointer.xml" "$RUNNER_TEMP/pointer.c"
cc -I"$RUNNER_TEMP" .github/qa/wayland-pointer.c "$RUNNER_TEMP/pointer.c" -lwayland-client -o "$RUNNER_TEMP/test-pointer"
/usr/bin/python3 .github/qa/wayland-pen.py
