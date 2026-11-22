#!/usr/bin/env bash
# Shared helpers for the Booplet QA scripts. Sourced by rune-snap.sh and
# rune-idle.sh. Not meant to be run directly.

set -euo pipefail

REPO_ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
BLQA_ROOT=${BLQA_ROOT:-/tmp/blqa}
BLQA_BIN="$BLQA_ROOT/bin"

msg() { printf 'blqa: %s\n' "$*" >&2; }
die() { printf 'blqa: error: %s\n' "$*" >&2; exit 1; }

qa_root_init() {
    umask 077
    mkdir -p "$BLQA_BIN"
    chmod 700 "$BLQA_ROOT" 2>/dev/null || true
}

# ---------------------------------------------------------------------------
# Tools: resolve nixpkgs store paths once and cache them in tools.env.
# The scripts never use an ad-hoc nix-shell; only QA tools come from
# `nix build`-style store paths.
# ---------------------------------------------------------------------------

build_tools_env() {
    local tmp="$BLQA_ROOT/tools.env.tmp.$$"
    : >"$tmp"
    local sway path
    path=$(nix build --no-link --print-out-paths "nixpkgs#sway" 2>/dev/null \
        | grep -v -- '-man$' | head -n1 || true)
    [ -n "$path" ] || { rm -f "$tmp"; die "could not resolve nixpkgs#sway"; }
    sway=$path
    cat >>"$tmp" <<EOF
BLQA_SWAY_DIR=$(printf %q "$sway")
BLQA_TOOL_PATH=$(printf %q "$sway/bin")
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
        [ -x "$BLQA_SWAY_DIR/bin/sway" ] || { msg "cached sway vanished"; build_tools_env; }
    ) 9>"$BLQA_ROOT/.tools.lock"
    # shellcheck disable=SC1090
    . "$BLQA_ROOT/tools.env"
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
