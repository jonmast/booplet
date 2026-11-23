#!/usr/bin/env bash
# Measure a Rune window's idle CPU on a private headless sway.
#
#   scripts/qa/rune-idle.sh [seconds] [binary]
#
# The smoke run could not sample idle CPU because it never had a window
# surface. This script starts a *private* headless sway (WLR_BACKENDS=headless,
# its own XDG_RUNTIME_DIR, never the user's compositor), opens the app in it,
# lets it settle, then reads the process's own CPU time from /proc over N
# seconds of no input. Output is one line of numbers:
#
#   window=yes seconds=60 cpu_ms=0 idle=%0.000
#
# Mock data only (BOOPLET_MOCK=1 is forced by the session dir): a resting window
# is the same poll + render path with or without a live backend, and this runs
# no account code.
set -euo pipefail
cd "$(dirname "$0")/../.."

SECONDS_IDLE=${1:-60}
BIN=${2:-${CARGO_TARGET_DIR:-target}/debug/booplet-rune}
[ -x "$BIN" ] || { echo "rune-idle: $BIN is not executable" >&2; exit 1; }

. scripts/qa/lib.sh
qa_root_init
ensure_tools

DIR=$(mktemp -d /tmp/blqa/rune-idle.XXXXXX)
cleanup() {
    [ -n "${APP_PID:-}" ] && kill "$APP_PID" 2>/dev/null || true
    [ -n "${SWAY_PID:-}" ] && kill "$SWAY_PID" 2>/dev/null || true
    rm -rf "$DIR"
}
trap cleanup EXIT INT TERM

mkdir -p "$DIR"/{runtime,config,data,cache,state,home}
chmod 700 "$DIR" "$DIR/runtime"

cat >"$DIR/sway.conf" <<EOF
output * bg #202020 solid_color
default_border none
default_floating_border none
xwayland disable
EOF

export XDG_RUNTIME_DIR="$DIR/runtime"
export XDG_CONFIG_HOME="$DIR/config" XDG_DATA_HOME="$DIR/data"
export XDG_CACHE_HOME="$DIR/cache" XDG_STATE_HOME="$DIR/state"
export HOME="$DIR/home"
unset WAYLAND_DISPLAY SWAYSOCK
export WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1
export WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman WLR_NO_HARDWARE_CURSORS=1
export BOOPLET_MOCK=1
export BOOPLET_NOW=1763251200

"$BLQA_SWAY_DIR/bin/sway" -c "$DIR/sway.conf" >"$DIR/sway.log" 2>&1 &
SWAY_PID=$!
SOCK=""
for _ in $(seq 1 300); do
    SOCK=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -type s -name 'sway-ipc.*.sock' -print -quit 2>/dev/null)
    [ -n "$SOCK" ] && break
    sleep 0.02
done
[ -n "$SOCK" ] || { echo "rune-idle: sway IPC did not appear" >&2; exit 1; }
export SWAYSOCK="$SOCK"
WD=""
for _ in $(seq 1 300); do
    WD=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -type s -name 'wayland-*' -print -quit 2>/dev/null)
    [ -n "$WD" ] && break
    sleep 0.02
done
[ -n "$WD" ] || { echo "rune-idle: wayland socket did not appear" >&2; exit 1; }
export WAYLAND_DISPLAY="${WD##*/}"

"$BIN" >"$DIR/app.log" 2>&1 &
APP_PID=$!

# Wait for a mapped window (or report that this build cannot make one).
WINDOW=no
for _ in $(seq 1 300); do
    if "$BLQA_SWAY_DIR/bin/swaymsg" -t get_tree 2>/dev/null | grep -q '"app_id"'; then
        WINDOW=yes
        break
    fi
    kill -0 "$APP_PID" 2>/dev/null || break
    sleep 0.05
done

# Settle: the first frames, layout and any entry motion.
sleep 3

cpu_ms() {
    awk '{print $14 + $15}' "/proc/$APP_PID/stat" 2>/dev/null || echo 0
}
HZ=$(getconf CLK_TCK)
BEFORE=$(cpu_ms)
sleep "$SECONDS_IDLE"
AFTER=$(cpu_ms)

TICKS=$((AFTER - BEFORE))
CPU_MS=$((TICKS * 1000 / HZ))
IDLE=$(awk -v ms="$CPU_MS" -v s="$SECONDS_IDLE" 'BEGIN { printf "%.3f", (ms / (s * 1000)) * 100 }')
echo "window=$WINDOW seconds=$SECONDS_IDLE cpu_ms=$CPU_MS idle=%$IDLE"
if [ "$WINDOW" != yes ]; then
    echo "rune-idle: no window surface; see $DIR/app.log (removed)" >&2
    exit 2
fi
