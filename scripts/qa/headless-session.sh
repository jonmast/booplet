#!/usr/bin/env bash
# Internal: one detached headless QA session (sway + pointer helper + app).
# Launched by session.sh through `dbus-run-session`, so it owns a private
# session bus and can never reach the user's Secret Service / keyring.
set -uo pipefail

: "${BLQA_SESSION_DIR:?}"
DIR=$BLQA_SESSION_DIR
umask 077

echo $$ >"$DIR/wrapper.pid"
ps -o pgid= -p $$ | tr -d ' ' >"$DIR/pgid"

export PATH="$BLQA_TOOL_PATH:${PATH:-/run/current-system/sw/bin:/usr/bin:/bin}"
export XDG_RUNTIME_DIR="$DIR/runtime"
unset WAYLAND_DISPLAY SWAYSOCK I3SOCK
export XDG_CONFIG_HOME="$DIR/config"
export XDG_DATA_HOME="$DIR/data"
export XDG_CACHE_HOME="$DIR/cache"
export XDG_STATE_HOME="$DIR/state"
export HOME="$DIR/home"
export XDG_CURRENT_DESKTOP=sway XDG_SESSION_TYPE=wayland XDG_SESSION_DESKTOP=sway
export GDK_BACKEND=wayland
# Never let GTK ask the (private, activation-free) bus for a portal: the
# in-process GtkFileDialog implementation stays on the headless display.
export GDK_DEBUG=no-portals
export GTK_USE_PORTAL=0
export GSETTINGS_BACKEND=memory
export GTK_A11Y=none NO_AT_BRIDGE=1
# Headless pixman has no usable EGL/Vulkan device; cairo is deterministic and
# avoids a slow failed GL probe. Override with `-- GSK_RENDERER=ngl` if needed.
export GSK_RENDERER=cairo
export WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1
export WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman WLR_NO_HARDWARE_CURSORS=1
export XCURSOR_THEME="${XCURSOR_THEME:-Adwaita}"
export XCURSOR_SIZE="${XCURSOR_SIZE:-24}"
export BOOPLET_MOCK=1
unset BOOPLET_MOCK_CHATS BOOPLET_THEME BOOPLET_PREVIEW BOOPLET_BENCH BOOPLET_AUTH_PREVIEW
# Optional caller extras (-- KEY=VAL …), applied before the forced BOOPLET_MOCK.
if [ -f "$DIR/extra.env" ]; then
    # shellcheck disable=SC1091
    . "$DIR/extra.env"
fi

printf '%s\n' "${DBUS_SESSION_BUS_ADDRESS:-}" >"$DIR/dbus.addr"

"$BLQA_SWAY_DIR/bin/sway" -c "$DIR/sway.conf" >"$DIR/sway.log" 2>&1 &
SWAY_PID=$!
echo "$SWAY_PID" >"$DIR/sway.pid"

SOCK=""
for _ in $(seq 1 300); do
    SOCK=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -type s -name 'sway-ipc.*.sock' -print -quit 2>/dev/null)
    [ -n "$SOCK" ] && break
    sleep 0.02
done
if [ -z "$SOCK" ]; then
    echo "sway IPC socket did not appear" >&2
    exit 1
fi
export SWAYSOCK="$SOCK"
printf '%s\n' "$SOCK" >"$DIR/swaysock"

WD=""
for _ in $(seq 1 300); do
    WD=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -type s -name 'wayland-*' -print -quit 2>/dev/null)
    [ -n "$WD" ] && break
    sleep 0.02
done
if [ -z "$WD" ]; then
    echo "Wayland socket did not appear" >&2
    exit 1
fi
export WAYLAND_DISPLAY="${WD##*/}"
printf '%s\n' "$WAYLAND_DISPLAY" >"$DIR/wayland_display"

OUT=""
for _ in $(seq 1 300); do
    OUT=$("$BLQA_SWAY_DIR/bin/swaymsg" -t get_outputs 2>/dev/null \
        | "$BLQA_JQ" -r '.[0].name // empty' 2>/dev/null)
    [ -n "$OUT" ] && break
    sleep 0.02
done
if [ -z "$OUT" ]; then
    echo "headless output did not appear" >&2
    exit 1
fi
printf '%s\n' "$OUT" >"$DIR/output"

if ! "$BLQA_SWAY_DIR/bin/swaymsg" output "$OUT" \
        resolution "${BLQA_PHYS_WIDTH}x${BLQA_PHYS_HEIGHT}" scale "$BLQA_SCALE" >/dev/null; then
    echo "failed to set output resolution" >&2
    exit 1
fi

"$BLQA_POINTERD" >"$DIR/pointerd.log" 2>&1 &
POINTERD_PID=$!
echo "$POINTERD_PID" >"$DIR/pointerd.pid"

for _ in $(seq 1 300); do
    if "$BLQA_SWAY_DIR/bin/swaymsg" -t get_seats 2>/dev/null \
        | "$BLQA_JQ" -e '.[0].capabilities % 2 == 1' >/dev/null 2>&1; then
        break
    fi
    sleep 0.02
done
if ! "$BLQA_SWAY_DIR/bin/swaymsg" -t get_seats 2>/dev/null \
    | "$BLQA_JQ" -e '.[0].capabilities % 2 == 1' >/dev/null 2>&1; then
    echo "seat never advertised pointer capability; pointerd failed" >&2
    : >"$DIR/window.failed"
    exit 1
fi

START_NS=$(date +%s%N)
BOOPLET_MOCK=1 \
BOOPLET_MOCK_CHATS="$BLQA_CHATS" \
BOOPLET_THEME="$BLQA_THEME" \
BOOPLET_PREVIEW="$BLQA_PREVIEW" \
    "$BLQA_APP_BIN" >"$DIR/app.log" 2>&1 &
APP_PID=$!
echo "$APP_PID" >"$DIR/app.pid"

MAPPED=0
for _ in $(seq 1 1500); do
    if ! kill -0 "$APP_PID" 2>/dev/null; then
        break
    fi
    if "$BLQA_SWAY_DIR/bin/swaymsg" -t get_tree 2>/dev/null \
        | "$BLQA_JQ" -e --argjson p "$APP_PID" \
            'any(.. | objects; (.pid? == $p) and (.visible? == true) and ((.rect.width? // 0) > 0))' \
            >/dev/null 2>&1; then
        MAPPED=1
        break
    fi
    sleep 0.02
done

if [ "$MAPPED" = 1 ]; then
    END_NS=$(date +%s%N)
    echo $(((END_NS - START_NS) / 1000000)) >"$DIR/startup_ms"
    "$BLQA_SWAY_DIR/bin/swaymsg" "[app_id=$BLQA_APP_ID] focus" >/dev/null 2>&1 || true
    : >"$DIR/window.ready"
else
    : >"$DIR/window.failed"
    echo "app window was not mapped" >&2
fi

wait -n "$SWAY_PID" "$APP_PID" 2>/dev/null
kill -TERM "$APP_PID" "$POINTERD_PID" "$SWAY_PID" 2>/dev/null || true
wait 2>/dev/null || true
