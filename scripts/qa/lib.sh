#!/usr/bin/env bash
# Shared helpers for the booplet headless-Wayland QA harness.
# Sourced by snapshot-bin.sh / session.sh / rune-snap.sh. Not meant to be run
# directly.

set -euo pipefail

REPO_ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
BLQA_ROOT=${BLQA_ROOT:-/tmp/blqa}
BLQA_BIN="$BLQA_ROOT/bin"
BLQA_APP_ID="io.github.booplet.Booplet"

msg() { printf 'blqa: %s\n' "$*" >&2; }
die() { printf 'blqa: error: %s\n' "$*" >&2; exit 1; }

qa_root_init() {
    umask 077
    mkdir -p "$BLQA_BIN"
    chmod 700 "$BLQA_ROOT" 2>/dev/null || true
}

session_name_ok() {
    [[ ${1:-} =~ ^[A-Za-z0-9][A-Za-z0-9_.-]{0,39}$ ]]
}

session_dir() { printf '%s/%s\n' "$BLQA_ROOT" "$1"; }

# ---------------------------------------------------------------------------
# Tools: resolve nixpkgs store paths once and cache them in tools.env.
# The scripts never use an ad-hoc nix-shell for GTK; only QA tools come from
# `nix shell`-style store paths. The app itself is always the frozen snapshot.
# ---------------------------------------------------------------------------

build_tools_env() {
    local tmp="$BLQA_ROOT/tools.env.tmp.$$"
    : >"$tmp"
    local sway grim wtype jq dbus wlrproto waylanddev wayland waylandscanner gcc attr path
    for attr in sway grim wtype jq dbus wlr-protocols wayland.dev wayland wayland-scanner gcc; do
        path=$(nix build --no-link --print-out-paths "nixpkgs#$attr" 2>/dev/null \
            | grep -v -- '-man$' | head -n1 || true)
        [ -n "$path" ] || { rm -f "$tmp"; die "could not resolve nixpkgs#$attr"; }
        case "$attr" in
            sway) sway=$path ;;
            grim) grim=$path ;;
            wtype) wtype=$path ;;
            jq) jq=$path ;;
            dbus) dbus=$path ;;
            wlr-protocols) wlrproto=$path ;;
            wayland.dev) waylanddev=$path ;;
            wayland) wayland=$path ;;
            wayland-scanner) waylandscanner=$path ;;
            gcc) gcc=$path ;;
        esac
    done
    cat >>"$tmp" <<EOF
BLQA_SWAY_DIR=$(printf %q "$sway")
BLQA_GRIM=$(printf %q "$grim/bin/grim")
BLQA_WTYPE=$(printf %q "$wtype/bin/wtype")
BLQA_JQ=$(printf %q "$jq/bin/jq")
BLQA_DBUS_RUN=$(printf %q "$dbus/bin/dbus-run-session")
BLQA_WLR_PROTOCOLS=$(printf %q "$wlrproto")
BLQA_WAYLAND_DEV=$(printf %q "$waylanddev")
BLQA_WAYLAND_OUT=$(printf %q "$wayland")
BLQA_WAYLAND_SCANNER=$(printf %q "$waylandscanner/bin/wayland-scanner")
BLQA_CC=$(printf %q "$gcc/bin/gcc")
BLQA_TOOL_PATH=$(printf %q "$sway/bin:$grim/bin:$wtype/bin:$jq/bin:$dbus/bin")
EOF
    mv -f "$tmp" "$BLQA_ROOT/tools.env"
}

ensure_tools() {
    qa_root_init
    (
        flock 9
        if [ ! -s "$BLQA_ROOT/tools.env" ]; then
            msg "resolving QA tools from nixpkgs (one-time)…"
            build_tools_env
        fi
        # shellcheck disable=SC1090
        . "$BLQA_ROOT/tools.env"
        for p in "$BLQA_GRIM" "$BLQA_WTYPE" "$BLQA_JQ" "$BLQA_DBUS_RUN" "$BLQA_WAYLAND_SCANNER" "$BLQA_CC"; do
            [ -x "$p" ] || { msg "cached tool vanished: $p"; build_tools_env; break; }
        done
    ) 9>"$BLQA_ROOT/.tools.lock"
    # shellcheck disable=SC1090
    . "$BLQA_ROOT/tools.env"
}

# Minimal persistent wlroots virtual pointer. Sway's headless seat starts with
# no pointer devices and therefore advertises no pointer capability; without
# this device swaymsg's `seat - cursor set/press/release` is silently ignored.
ensure_pointerd() {
    local src="$REPO_ROOT/scripts/qa/pointerd.c"
    local out="$BLQA_BIN/pointerd"
    if [ -x "$out" ] && [ "$out" -nt "$src" ]; then
        return 0
    fi
    ensure_tools
    (
        flock 9
        if [ -x "$out" ] && [ "$out" -nt "$src" ]; then
            exit 0
        fi
        msg "building headless virtual-pointer helper…"
        local build proto tmp
        build=$(mktemp -d "$BLQA_ROOT/.pointerd.XXXXXX")
        proto="$BLQA_WLR_PROTOCOLS/share/wlr-protocols/unstable/wlr-virtual-pointer-unstable-v1.xml"
        [ -f "$proto" ] || die "wlr-virtual-pointer protocol XML not found at $proto"
        "$BLQA_WAYLAND_SCANNER" client-header "$proto" "$build/wlr-virtual-pointer-unstable-v1-client-protocol.h"
        "$BLQA_WAYLAND_SCANNER" private-code "$proto" "$build/wlr-virtual-pointer-unstable-v1-protocol.c"
        cp "$src" "$build/pointerd.c"
        "$BLQA_CC" -O2 -Wall -o "$build/pointerd" \
            "$build/pointerd.c" "$build/wlr-virtual-pointer-unstable-v1-protocol.c" \
            -I"$build" -I"$BLQA_WAYLAND_DEV/include" \
            -L"$BLQA_WAYLAND_OUT/lib" -lwayland-client \
            -Wl,-rpath,"$BLQA_WAYLAND_OUT/lib"
        tmp="$BLQA_BIN/.pointerd.$$"
        cp "$build/pointerd" "$tmp"
        chmod 755 "$tmp"
        mv -f "$tmp" "$out"
        rm -rf "$build"
    ) 9>"$BLQA_ROOT/.pointerd.lock"
}

# ---------------------------------------------------------------------------
# Session helpers
# ---------------------------------------------------------------------------

load_session() {
    local name=${1:-}
    session_name_ok "$name" || die "invalid session name '$name'"
    BLQA_DIR=$(session_dir "$name")
    [ -f "$BLQA_DIR/env.sh" ] || die "no such running session: $name"
    # shellcheck disable=SC1090
    . "$BLQA_DIR/env.sh"
    # tool store paths (BLQA_SWAY_DIR, BLQA_JQ, …) for this invocation
    if [ -f "$BLQA_ROOT/tools.env" ]; then
        # shellcheck disable=SC1090
        . "$BLQA_ROOT/tools.env"
    fi
}

# Read key=value pairs written by start/stop. Values are shell-quoted.
load_meta() {
    local dir=$1
    [ -f "$dir/session.meta" ] || return 1
    # shellcheck disable=SC1090
    . "$dir/session.meta"
}

proc_alive() { [ -n "${1:-}" ] && kill -0 "$1" 2>/dev/null; }

# PIDs whose environment points at this session's runtime dir. Used as a
# safety-net so stop never leaves dbus/sway/app orphans behind.
pids_for_session_dir() {
    local dir=$1 pid envf
    # One grep over /proc instead of one process per PID. environ entries are
    # NUL-separated; -a keeps grep from treating them as binary.
    while IFS= read -r envf; do
        pid=${envf#/proc/}
        pid=${pid%/environ}
        [ "$pid" = "$$" ] && continue
        printf '%s\n' "$pid"
    done < <(grep -aslF "XDG_RUNTIME_DIR=$dir/runtime" /proc/[0-9]*/environ 2>/dev/null || true)
}

stop_session() {
    local name=$1 dir app= sway= pointerd= wrapper= pgid=
    local app_pid= sway_pid= pointerd_pid= wrapper_pid= pgid=
    session_name_ok "$name" || return 1
    dir=$(session_dir "$name")
    if [ -d "$dir" ]; then
        load_meta "$dir" || true
        # meta variables may have been provided by load_meta
        app=${app_pid:-}; sway=${sway_pid:-}; pointerd=${pointerd_pid:-}
        wrapper=${wrapper_pid:-}; pgid=${pgid:-}
        [ -n "$app" ] || app=$(cat "$dir/app.pid" 2>/dev/null || true)
        [ -n "$sway" ] || sway=$(cat "$dir/sway.pid" 2>/dev/null || true)
        [ -n "$pointerd" ] || pointerd=$(cat "$dir/pointerd.pid" 2>/dev/null || true)
        [ -n "$wrapper" ] || wrapper=$(cat "$dir/wrapper.pid" 2>/dev/null || true)
        [ -n "$pgid" ] || pgid=$(cat "$dir/pgid" 2>/dev/null || true)
    fi

    # Graceful app shutdown first (lets GTK tear down its Wayland connection).
    if proc_alive "$app"; then
        kill -TERM "$app" 2>/dev/null || true
        for _ in $(seq 1 10); do proc_alive "$app" || break; sleep 0.05; done
    fi
    for p in "$pointerd" "$sway"; do
        proc_alive "$p" && kill -TERM "$p" 2>/dev/null || true
    done
    sleep 0.15
    for p in "$app" "$pointerd" "$sway"; do
        proc_alive "$p" && kill -KILL "$p" 2>/dev/null || true
    done

    # Kill the detached session (dbus-run-session + wrapper + any helpers).
    # Only signal the group if its leader still looks like our launcher, so a
    # recycled PGID can never hit an unrelated process.
    if [ -n "$pgid" ] && [ "$pgid" != "$$" ] && [ "$pgid" -gt 1 ] 2>/dev/null \
        && proc_alive "$pgid" \
        && tr '\0' ' ' <"/proc/$pgid/cmdline" 2>/dev/null | grep -q 'dbus-run-session'; then
        kill -TERM -- "-$pgid" 2>/dev/null || true
        sleep 0.1
        kill -KILL -- "-$pgid" 2>/dev/null || true
    fi
    if proc_alive "$wrapper"; then kill -KILL "$wrapper" 2>/dev/null || true; fi

    if [ -d "$dir" ]; then
        # Portals this session's private bus activated (if any) must not
        # outlive it. Match on the bus address so the user's own portals and
        # other sessions are untouched.
        if [ -s "$dir/dbus.addr" ]; then
            "$REPO_ROOT/scripts/qa/kill-leaked-portals.sh" "$(cat "$dir/dbus.addr")" \
                >/dev/null 2>&1 || true
        fi
        local pid
        while read -r pid; do
            [ -n "$pid" ] || continue
            kill -KILL "$pid" 2>/dev/null || true
        done < <(pids_for_session_dir "$dir")
        rm -rf -- "$dir"
    fi
}

geometry_parts() {
    # WxH -> W H (logical)
    local g=${1:-}
    [[ $g =~ ^([0-9]+)x([0-9]+)$ ]] || return 1
    printf '%s %s\n' "${BASH_REMATCH[1]}" "${BASH_REMATCH[2]}"
}

scale_px() {
    # logical * scale -> rounded integer physical pixels
    awk -v v="$1" -v s="$2" 'BEGIN { printf "%d", int(v * s + 0.5) }'
}

# ---------------------------------------------------------------------------
# Sandbox HOME for offscreen binary runs
# ---------------------------------------------------------------------------
# The Rune renderer is not only a framebuffer: fontconfig and Mesa write their
# caches under XDG_CACHE_HOME, Rune keeps some per-user state, and the app's own
# stores (settings, ui-state) live in Booplet's data dir. A snapshot run must
# not read or write the developer's real ~/.cache, ~/.local/share/booplet or
# ~/.config, so every binary invocation gets a throwaway tree instead.
#
# Create it *after* `nix develop` and after any cargo build: nix and cargo need
# the real HOME for their caches and config. Then run binaries normally and
# clean up on exit:
#
#   trap qa_sandbox_home_cleanup EXIT
#   qa_sandbox_home >/dev/null
#   "$BIN" --snap …
#
# The tree is 0700 and lives under TMPDIR; the path is also left in
# QA_SANDBOX_ROOT. Calling it twice is a no-op that returns the same path.
QA_SANDBOX_ROOT=""

qa_sandbox_home() {
    if [ -n "$QA_SANDBOX_ROOT" ]; then
        printf '%s\n' "$QA_SANDBOX_ROOT"
        return 0
    fi
    local root
    root=$(mktemp -d "${TMPDIR:-/tmp}/booplet-qa-home.XXXXXX") \
        || die "could not create a sandbox HOME"
    mkdir -p "$root/home" "$root/config" "$root/cache" "$root/data" \
        "$root/state" "$root/booplet-data" || {
        rm -rf -- "$root"
        die "could not populate the sandbox HOME at $root"
    }
    chmod 700 "$root" "$root/home" "$root/booplet-data"
    export HOME="$root/home"
    export XDG_CONFIG_HOME="$root/config"
    export XDG_CACHE_HOME="$root/cache"
    export XDG_DATA_HOME="$root/data"
    export XDG_STATE_HOME="$root/state"
    export BOOPLET_DATA_DIR="$root/booplet-data"
    QA_SANDBOX_ROOT=$root
    printf '%s\n' "$root"
}

qa_sandbox_home_cleanup() {
    [ -n "$QA_SANDBOX_ROOT" ] || return 0
    rm -rf -- "$QA_SANDBOX_ROOT"
    QA_SANDBOX_ROOT=""
}
