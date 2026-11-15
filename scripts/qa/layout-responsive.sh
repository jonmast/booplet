#!/usr/bin/env bash
# Headless responsive-layout test.
#
#   scripts/qa/layout-responsive.sh
#
# Guards the width policy of the compact shell:
#   * >= 640 px is the desktop layout (sidebar + chat) unless a *user* pinned
#     compact mode, and the layout is re-resolved on every width change — not
#     only at startup;
#   * < 640 px is the compact single-chat layout;
#   * only an explicit user action may persist a compact pin, a pin made while
#     the window was already narrow expires when the window grows, and the
#     BEEPER_PREVIEW hook never persists one;
#   * a v1 ui-state.json (whose pin could be written by BEEPER_PREVIEW) is
#     migrated to automatic instead of keeping compact mode forever.
#
# The app is driven through scripts/qa/session.sh, so it always runs against
# the mock backend in an isolated XDG_DATA_HOME. A frozen binary is used
# (snapshot-bin.sh); run that first when the sources changed.
set -euo pipefail

. "$(dirname -- "${BASH_SOURCE[0]}")/lib.sh"
ensure_tools

SESSION=${BLQA_LAYOUT_SESSION_PREFIX:-layout}
PRESET=${BLQA_LAYOUT_PRESET:-/tmp/blqa/layout-preset}
FAILS=0
CASES=0

q() { "$REPO_ROOT/scripts/qa/session.sh" "$@"; }

# Keyboard chords need the window to hold wl_keyboard focus and wtype needs a
# gap between events; the first chord after mapping is dropped otherwise.
focus() {
    eval "$(q env "$1")"
    swaymsg "[app_id=$BLQA_APP_ID] focus" >/dev/null 2>&1 || true
    sleep 0.4
}

pass() { CASES=$((CASES + 1)); printf 'ok   %-52s %s\n' "$1" "$2"; }
fail() {
    CASES=$((CASES + 1)); FAILS=$((FAILS + 1))
    printf 'FAIL %-52s %s\n' "$1" "$2" >&2
}

newest_line() {
    q log "$1" 600 2>/dev/null | grep 'LAYOUT apply' | grep -v 'width=0 ' | tail -n1 || true
}

# Expected `compact=<bool>` on the newest mode-resolution line.
expect_compact() {
    local name=$1 want=$2 what=$3 line
    line=$(newest_line "$name")
    if [ -z "$line" ]; then
        fail "$what" "no LAYOUT apply line in the app log"
        return
    fi
    if printf '%s' "$line" | grep -q " compact=$want "; then
        pass "$what" "$(printf '%s' "$line" | sed 's/^LAYOUT apply //')"
    else
        fail "$what" "wanted compact=$want, got: $line"
    fi
}

# Exact `key=value` in the newest mode-resolution line.
expect_field() {
    local name=$1 field=$2 want=$3 what=$4 line
    line=$(newest_line "$name")
    if printf '%s' "$line" | grep -qE " ${field}=${want}( |$)"; then
        pass "$what" "${field}=${want}"
    else
        fail "$what" "wanted ${field}=${want}, got: ${line:-<no trace>}"
    fi
}

# Somewhere in the log (transition history, not just the final state).
expect_seen() {
    local name=$1 pattern=$2 what=$3
    if q log "$name" 600 2>/dev/null | grep -q -- "$pattern"; then
        pass "$what" "$pattern"
    else
        fail "$what" "no '$pattern' in the log"
    fi
}

state_file() { printf '%s/%s/data/beeper-lite/ui-state.json' "$BLQA_ROOT" "$1"; }
state_field() {
    local file=$1 field=$2
    [ -f "$file" ] || { printf '<missing>'; return; }
    "$BLQA_JQ" -r ".${field} // \"<null>\"" "$file" 2>/dev/null || printf '<invalid>'
}

# Ctrl+Shift+M, retried: wtype drops modifier chords in the headless session.
chord() {
    local name=$1 want=$2 i
    for i in 1 2 3 4 5; do
        focus "$name"
        q key "$name" -M ctrl -s 60 -M shift -s 60 -k m -s 60 -m shift -s 60 -m ctrl \
            >/dev/null 2>&1 || true
        sleep 1.0
        newest_line "$name" | grep -q " compact=$want " && return 0
    done
    return 1
}

start() {
    local name=$1 size=$2; shift 2
    q stop "$name" >/dev/null 2>&1 || true
    q start "$name" --size "$size" --theme light --chats 40 -- BEEPER_LAYOUT_TRACE=1 "$@" >/dev/null
    sleep 2.5
}

# --- 1. start narrow, tile wide, back and forth -----------------------------
name="$SESSION-auto"
start "$name" 420x1000
expect_compact "$name" true "start at 420 px -> compact"
expect_field "$name" mode auto "start at 420 px -> automatic mode"

q resize "$name" 1920x1000 >/dev/null 2>&1; sleep 1.5
expect_compact "$name" false "420 -> 1920 px -> desktop layout"
expect_seen "$name" 'bp_compact=false' "breakpoint unapplied on widening"

q resize "$name" 800x1000 >/dev/null 2>&1; sleep 1.5
expect_compact "$name" false "1920 -> 800 px -> still desktop layout"

q resize "$name" 420x1000 >/dev/null 2>&1; sleep 1.5
expect_compact "$name" true "800 -> 420 px -> compact again"

q resize "$name" 1920x1000 >/dev/null 2>&1; sleep 1.5
expect_compact "$name" false "420 -> 1920 px -> desktop layout again"

# Hide/show: an output disable/enable remaps the window without the app
# choosing a size; the layout must be re-resolved on the remap.
eval "$(q env "$name")"
if swaymsg output "$BLQA_OUTPUT" disable >/dev/null 2>&1; then
    sleep 0.8
    swaymsg output "$BLQA_OUTPUT" enable >/dev/null 2>&1 || true
    sleep 1.5
    expect_compact "$name" false "hide/show at 1920 px -> desktop layout"
else
    fail "hide/show at 1920 px -> desktop layout" "could not toggle the output"
fi

# Moving to another output.
if swaymsg create_output >/dev/null 2>&1; then
    new=$("$BLQA_SWAY_DIR/bin/swaymsg" -t get_outputs | "$BLQA_JQ" -r \
        '[.[] | select(.name != "'"$BLQA_OUTPUT"'")][0].name // empty')
    if [ -n "$new" ]; then
        swaymsg output "$new" resolution 1920x1000 scale 1 >/dev/null 2>&1 || true
        swaymsg '[app_id=io.github.beeperlite.BeeperLite] move to output '"$new" \
            >/dev/null 2>&1 || true
        sleep 1.5
        expect_compact "$name" false "moved to another output -> desktop layout"
        swaymsg output "$new" disable >/dev/null 2>&1 || true
    else
        fail "moved to another output -> desktop layout" "no second output appeared"
    fi
else
    printf 'skip moved-to-another-output (headless output cannot be created)\n'
fi
q stop "$name" >/dev/null 2>&1 || true

# --- 2. start wide directly -------------------------------------------------
name="$SESSION-wide"
start "$name" 1920x1000
expect_compact "$name" false "start at 1920 px -> desktop layout"
expect_seen "$name" 'mode=auto' "start at 1920 px -> automatic mode"
q stop "$name" >/dev/null 2>&1 || true

# --- 3. saved narrow size at startup, compositor tiles it wide --------------
name="$SESSION-saved"
preset="$PRESET-saved"
rm -rf "$preset"; mkdir -p "$preset/beeper-lite"
printf '{"version":2,"mode":"auto","last_chat":null,"mru":[],"width":420,"height":1000}\n' \
    >"$preset/beeper-lite/ui-state.json"
start "$name" 1920x1000 BEEPERLITE_DATA_DIR="$preset/beeper-lite"
expect_compact "$name" false "saved 420 px reopened at 1920 px -> desktop"
q stop "$name" >/dev/null 2>&1 || true

# --- 4. a pin made while narrow must not latch ------------------------------
# BEEPER_PREVIEW=compact pins the layout with an explicit override at 420 px;
# it is transient (never persisted) and must expire when the window grows.
name="$SESSION-pin-narrow"
q stop "$name" >/dev/null 2>&1 || true
q start "$name" --size 420x1000 --theme light --chats 40 --preview compact \
    -- BEEPER_LAYOUT_TRACE=1 >/dev/null
sleep 3.2
expect_compact "$name" true "preview pin at 420 px -> compact"
if [ "$(state_field "$(state_file "$name")" mode)" = compact ]; then
    fail "preview pin is not persisted" "ui-state.json says mode=compact"
else
    pass "preview pin is not persisted" "mode=$(state_field "$(state_file "$name")" mode)"
fi
q resize "$name" 1920x1000 >/dev/null 2>&1; sleep 1.5
expect_compact "$name" false "narrow pin expires at 1920 px"
q stop "$name" >/dev/null 2>&1 || true

# --- 5. an explicit wide-window pin stays and is announced ------------------
name="$SESSION-pin-wide"
start "$name" 1920x1000
if chord "$name" true; then
    pass "Ctrl+Shift+M at 1920 px -> compact" "compact=true"
else
    fail "Ctrl+Shift+M at 1920 px -> compact" "wtype never delivered the chord"
fi
expect_field "$name" pinned true "pinned compact is announced"
sleep 1.2
file=$(state_file "$name")
got_mode=$(state_field "$file" mode); got_ver=$(state_field "$file" version)
if [ "$got_mode" = compact ] && [ "$got_ver" = 2 ]; then
    pass "user pin is persisted with the current schema" "mode=$got_mode version=$got_ver"
else
    fail "user pin is persisted with the current schema" \
        "mode=$got_mode version=$got_ver (wanted compact/2)"
fi
q resize "$name" 800x1000 >/dev/null 2>&1; sleep 1.5
expect_compact "$name" true "a wide-window pin survives a resize"
if chord "$name" false; then
    pass "Ctrl+Shift+M again -> desktop layout" "compact=false"
else
    fail "Ctrl+Shift+M again -> desktop layout" "wtype never delivered the chord"
fi
q stop "$name" >/dev/null 2>&1 || true

# --- 6. legacy v1 pin is migrated instead of keeping compact forever --------
name="$SESSION-legacy"
preset="$PRESET-legacy"
rm -rf "$preset"; mkdir -p "$preset/beeper-lite"
printf '{"height":901,"last_chat":null,"mode":"compact","mru":[],"width":1416}\n' \
    >"$preset/beeper-lite/ui-state.json"
start "$name" 1920x1000 BEEPERLITE_DATA_DIR="$preset/beeper-lite"
expect_compact "$name" false "v1 compact pin at 1920 px -> desktop layout"
got_mode=$(state_field "$preset/beeper-lite/ui-state.json" mode)
got_ver=$(state_field "$preset/beeper-lite/ui-state.json" version)
if [ "$got_mode" = auto ] && [ "$got_ver" = 2 ]; then
    pass "v1 pin reset and file rewritten" "mode=$got_mode version=$got_ver"
else
    fail "v1 pin reset and file rewritten" "mode=$got_mode version=$got_ver"
fi
q stop "$name" >/dev/null 2>&1 || true

printf '\n%d checks, %d failed\n' "$CASES" "$FAILS"
[ "$FAILS" -eq 0 ]
