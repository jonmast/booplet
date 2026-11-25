#!/usr/bin/env bash
# Render the Rune port's golden snapshots, a motion sheet and a traced motion
# run, then lint the trace.
#
#   scripts/qa/rune-snap.sh                 # all widths/scales + scenes + lint
#   RUNE_SNAP_STRICT=1 scripts/qa/rune-snap.sh
#       also fail when docs/qa/rune/ changed (commit the goldens to accept them)
#   RUNE_SNAP_STRICT=1 RUNE_SNAP_TOLERANCE=0.002 scripts/qa/rune-snap.sh
#       as above, but allow up to 0.2% of a PNG's pixels to differ (GPU-driver
#       antialiasing noise, e.g. lavapipe in CI; see rune-snap-strict.sh)
#
# Everything is offscreen (`--snap`, `--strip`, `--trace`): no compositor, no
# display, no live account. Output goes to docs/qa/rune/ (committed so a layout
# or motion change shows up as an image diff). The binary runs with a throwaway
# HOME/XDG tree (scripts/qa/lib.sh `qa_sandbox_home`), so fontconfig/Mesa caches
# and the app's own stores never touch the developer's real dotfiles.
set -euo pipefail
cd "$(dirname "$0")/../.."

# The devshell supplies LD_LIBRARY_PATH (fontconfig, vulkan, xkbcommon) and the
# Vulkan ICDs; without it the headless renderer finds no GPU adapter. Re-exec
# there once, so callers do not have to remember `nix develop -c`.
if [[ "${RUNE_SNAP_IN_SHELL:-0}" != "1" ]]; then
  # A pinned copy (RUNE_BIN=/tmp/…/rune-bin-<sha>) survives the re-exec; the
  # default is resolved inside the shell, where CARGO_TARGET_DIR points at the
  # shared (main-checkout) target dir even from a worktree.
  exec nix develop -c env RUNE_SNAP_IN_SHELL=1 \
    RUNE_BIN="${RUNE_BIN:-}" "$0" "$@"
fi

# Freeze the mock clock: inbox relative times and day dividers otherwise change
# between runs, so not even a no-op run would produce identical goldens.
export BOOPLET_NOW=${BOOPLET_NOW:-1763251200}

OUT=${RUNE_SNAP_OUT:-docs/qa/rune}
THEME=${RUNE_SNAP_THEME:-dark}
BIN=${RUNE_BIN:-${CARGO_TARGET_DIR:-target}/debug/booplet-rune}
mkdir -p "$OUT"

if [[ "${RUNE_SNAP_NO_BUILD:-0}" != "1" ]]; then
  cargo build -p booplet-rune
fi
if [[ ! -x "$BIN" ]]; then
  echo "rune-snap: $BIN is not executable (build it or set RUNE_BIN)" >&2
  exit 1
fi

# The offscreen renderer writes fontconfig/Mesa caches and (in principle) the
# app's own stores under HOME/XDG. Point all of that at a throwaway tree for the
# binary runs below; the sandbox is created here, after the nix re-exec and the
# cargo build, because nix and cargo need the real HOME for their caches. A
# failed run leaves the developer's ~/.cache and ~/.local/share/booplet alone.
# shellcheck source=lib.sh
# shellcheck disable=SC1091
. scripts/qa/lib.sh
trap qa_sandbox_home_cleanup EXIT
qa_sandbox_home >/dev/null
echo "rune-snap: sandbox HOME $QA_SANDBOX_ROOT (removed on exit)"

snap() {
  local name=$1; shift
  "$BIN" --snap "$OUT/$name" --theme "$THEME" "$@"
}

# The light palette has its own text-field goldens: its cards are white, so a
# field that forgets `.color(sk.text)` is invisible there while every dark
# golden stays green (QA round 1, P1-2). `tests/theme_inputs.rs` asserts the ink;
# these stills are the human check on the composer, switcher, find bar, global
# search and the wizard's form.
light_snap() {
  local name=$1; shift
  "$BIN" --snap "$OUT/$name" --theme light "$@"
}

scripts/qa/check-text-input.sh
scripts/qa/check-element-keys.sh
scripts/qa/check-orphan-modules.sh

# The responsive matrix: narrow (400), at the breakpoint (700), desktop (1000)
# and wide (1400), at 1x, 1.5x and 2x. WIDE_AT is 700 (sidebar 320 + chat 380;
# the icon rail is gone), so 400 exercises the compact layout and 700/1000 show
# the presence-mounted sidebar.
for w in 400 700 1000 1400; do
  for s in 1 1.5 2; do
    snap "wide-${w}-${s}x.png" --size "${w}x800" --scale "$s" --at 0.4
  done
done

# Scenes that exercise the layers and the text paths. Emoji is rendered at 2x
# so a fontconfig packaging regression is a diff, not tofu nobody notices.
snap "scene-switcher.png" --size 1000x800 --scale 2 --at 0.4 --scene switcher
snap "scene-new-chat.png" --size 1000x800 --scale 2 --at 0.4 --scene new-chat
snap "scene-new-chat-lookup.png" --size 1000x800 --scale 2 --at 0.4 --scene new-chat-lookup
snap "scene-forward.png" --size 1000x800 --scale 2 --at 0.4 --scene forward
snap "scene-favourites-drag.png" --size 1000x800 --scale 2 --at 0.4 --scene favourites-drag
snap "scene-history.png" --size 1000x800 --scale 1.5 --at 0.2 --scene history
snap "scene-typing.png" --size 400x800 --scale 1.5 --at 0.2 --scene typing
snap "scene-lightbox.png" --size 1200x800 --scale 1.5 --at 0.6 --scene lightbox
snap "scene-emoji.png" --size 900x760 --scale 2 --at 0.1 --scene lab

# P1-2 — the light palette with typed text. Every one of these scenes has a
# non-empty field, so an ink regression shows as a blank card, not a subtle tint.
light_snap "scene-typing-light-400.png" --size 400x800 --scale 1.5 --at 0.2 --scene typing
light_snap "scene-switcher-light-1000.png" --size 1000x800 --scale 2 --at 0.4 --scene switcher
light_snap "scene-new-chat-light-1000.png" --size 1000x800 --scale 2 --at 0.4 --scene new-chat
light_snap "scene-find-light-1000.png" --size 1000x800 --scale 1.5 --at 0.5 --scene find
light_snap "scene-search-light-1000.png" --size 1000x800 --scale 1.5 --at 0.4 --scene search
light_snap "scene-accounts-invalid-light-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-invalid

# P1 — the inbox. There is no icon rail: the chips carry the filter and network
# counts, so the 400 frame is the compact inbox, 700 is the wide shell at its
# breakpoint, and 1000/1400 show the pane itself.
snap "scene-inbox-unread-400.png" --size 400x800 --scale 1.5 --at 0.4 --scene inbox-unread
snap "scene-inbox-network-700.png" --size 700x800 --scale 1.5 --at 0.4 --scene inbox-network
snap "scene-inbox-unread-1000.png" --size 1000x800 --scale 1.5 --at 0.4 --scene inbox-unread
snap "scene-inbox-pinned-1400.png" --size 1400x800 --scale 1.5 --at 0.4 --scene inbox-pinned
snap "scene-inbox-archive-1000.png" --size 1000x800 --scale 1.5 --at 0.3 --scene inbox-archive
snap "scene-inbox-zero-1000.png" --size 1000x800 --scale 1.5 --at 0.3 --scene inbox-zero
# Hover is paint-only (Rune `hover_group` + `group_opacity`), so no scene can
# set it: the still moves the pointer over the second row with a script, which
# is the same path a real pointer takes and commits no view pass (P2-1).
snap "scene-inbox-hover-1000.png" --size 1000x800 --scale 2 --at 0.4 \
  --script scripts/qa/rune-inbox-hover.json
snap "scene-inbox-disconnected-1000.png" --size 1000x800 --scale 1.5 --at 0.2 --scene inbox-disconnected
# D1 — the favourites grid: nine unarchived pins across two lines, with an
# unread, a mention, a muted chat and the open chat's ring. At 400 the shell is
# compact and has no inbox at all (as the former GTK compact mode did), so that
# frame is the compact-layout evidence, not a second grid.
snap "scene-inbox-favourites-1000.png" --size 1000x800 --scale 1.5 --at 0.4 --scene inbox-favourites
snap "scene-inbox-favourites-1400.png" --size 1400x800 --scale 1.5 --at 0.4 --scene inbox-favourites
snap "scene-inbox-favourites-400.png" --size 400x800 --scale 1.5 --at 0.4 --scene inbox-favourites
# E — the compact shell's two pages at 400: the inbox root page and the chat
# covering it (the fixture opens on a chat, exactly as a wide window does).
snap "scene-compact-inbox-400.png" --size 400x800 --scale 1.5 --at 0.4 --scene inbox-compact
snap "scene-compact-chat-400.png" --size 400x800 --scale 1.5 --at 0.4 --scene wide

# P3 — the composer's emoji picker and `:shortcode`. The stills show the panel attached to
# the composer (same width, 8 pt above its top edge), a filtered grid with the draft intact,
# a skin tone + category, the completion popup at the caret, and the reply/edit bar.
snap "scene-emoji-picker.png" --size 1000x800 --scale 2 --at 0.6 --scene emoji
snap "scene-emoji-picker-400.png" --size 400x800 --scale 1.5 --at 0.6 --scene emoji
snap "scene-emoji-search.png" --size 1000x800 --scale 2 --at 0.6 --scene emoji-search
snap "scene-emoji-tone.png" --size 1000x800 --scale 1.5 --at 0.6 --scene emoji-tone
snap "scene-emoji-shortcode.png" --size 700x800 --scale 2 --at 0.4 --scene shortcode
snap "scene-emoji-reply.png" --size 1000x800 --scale 1.5 --at 0.5 --scene reply
snap "scene-emoji-edit.png" --size 700x800 --scale 1.5 --at 0.5 --scene edit
snap "scene-emoji-attach.png" --size 1000x800 --scale 1.5 --at 0.5 --scene attach
snap "scene-emoji-staged.png" --size 700x800 --scale 1.5 --at 0.5 --scene attach-staged
snap "scene-emoji-counter.png" --size 700x800 --scale 1.5 --at 0.3 --scene counter
# B — attachments: a staged photo with its caption and thumbnail, and a staged
# file with its real name and size. The scenes run the fixture picker; the snap
# tooling never constructs the real one.
snap "scene-attach-photo-400.png" --size 400x800 --scale 1.5 --at 0.6 --scene attach-photo
snap "scene-attach-photo-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene attach-photo
snap "scene-attach-file-400.png" --size 400x800 --scale 1.5 --at 0.6 --scene attach-file
snap "scene-attach-file-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene attach-file
snap "scene-attach-menu-1000.png" --size 1000x800 --scale 1.5 --at 0.4 --scene attach

# A contact sheet of the motion script (Ctrl+K → switch → type → send) and the
# trace the lint reads. `--strip` writes one PNG of every `--every`-th frame.
"$BIN" --script scripts/qa/rune-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --strip "$OUT/motion-sheet.png" --every 4 --cols 8 --duration 6.0
"$BIN" --script scripts/qa/rune-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/motion.jsonl" --duration 4.5

python3 scripts/qa/rune-motion-lint.py "$OUT/motion.jsonl" --width 1000 --height 800

# The inbox reorder: hover a row, pin it, and let the rows that it passes slide
# to their new places. The lint checks the same invariants (in-window, ≤1.2 s,
# at rest) and `tests/inbox.rs` asserts the per-frame geometry.
"$BIN" --script scripts/qa/rune-inbox-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/inbox-motion.jsonl" --duration 2.4
python3 scripts/qa/rune-motion-lint.py "$OUT/inbox-motion.jsonl" --width 1000 --height 800

# D1 — the favourites strip: pin a row (a new favourite joins the strip) and
# open it (its ring). The strip is the cropped sidebar; the lint is the budget
# half (in-window, ≤1.2 s per run, at rest at the tail). `tests/inbox.rs` proves
# the cell glide when a newer pin lands in front of the others.
"$BIN" --script scripts/qa/rune-favourites-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --strip "$OUT/favourites-motion-strip.png" --every 6 --cols 6 \
  --crop 48,60,320,700 --duration 2.8
"$BIN" --script scripts/qa/rune-favourites-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/favourites-motion.jsonl" --duration 2.8
python3 scripts/qa/rune-motion-lint.py "$OUT/favourites-motion.jsonl" --width 1000 --height 800

# E — the compact layout's page stack at 400: Back to the inbox, open a chat,
# Back again. The lint checks the push's travel stays inside the window and the
# app rests afterwards.
"$BIN" --script scripts/qa/rune-compact-motion.json --size 400x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/compact-motion.jsonl" --duration 3.2
python3 scripts/qa/rune-motion-lint.py "$OUT/compact-motion.jsonl" --width 400 --height 800

# The emoji picker's attachment: the script taps the emoji button at 0.3 s (a scene-mounted
# picker lands in the first commit, which Rune cuts rather than springs) and closes it with
# Escape at 1.4 s. The strip is cropped to the composer + panel so the growth out of the
# button is legible; the trace lint asserts the anchor, the pivot (bottom edge fixed, right
# edge nearly so), no off-window frame, and a settled window after the close.
"$BIN" --script scripts/qa/rune-emoji-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --strip "$OUT/emoji-motion-strip.png" --every 3 --cols 6 \
  --crop 350,500,650,300 --duration 2.6
"$BIN" --script scripts/qa/rune-emoji-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/emoji-motion.jsonl" --duration 2.6
python3 scripts/qa/rune-emoji-lint.py "$OUT/emoji-motion.jsonl" --width 1000 --height 800
python3 scripts/qa/rune-motion-lint.py "$OUT/emoji-motion.jsonl" --width 1000 --height 800

# B — the attachment row: open the menu and pick the fixture. The trace proves
# the staged row's insert spring stays inside the composer, runs within the
# budget and leaves the window at rest. (Removal is the same spring reversed;
# it is not traced because growing the composer's viewport makes the virtual
# timeline animate its off-screen rows, which the lint reports as off-window.)
"$BIN" --script scripts/qa/rune-attach-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --strip "$OUT/attach-motion-strip.png" --every 5 --cols 6 \
  --crop 560,520,440,280 --duration 2.0
"$BIN" --script scripts/qa/rune-attach-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/attach-motion.jsonl" --duration 2.0
python3 scripts/qa/rune-motion-lint.py "$OUT/attach-motion.jsonl" --width 1000 --height 800

# P4 — accounts and the login wizard, at a desktop width and at 400.
snap "scene-accounts-1200.png" --size 1200x800 --scale 1.5 --at 0.6 --scene accounts
snap "scene-accounts-400.png" --size 400x800 --scale 1.5 --at 0.6 --scene accounts
snap "scene-accounts-attention-1200.png" --size 1200x800 --scale 1.5 --at 0.6 --scene accounts-attention
snap "scene-accounts-attention-400.png" --size 400x800 --scale 2 --at 0.6 --scene accounts-attention
snap "scene-accounts-empty-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene accounts-empty
snap "scene-accounts-networks-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-networks
snap "scene-accounts-flows-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-flows
snap "scene-accounts-qr-1200.png" --size 1200x800 --scale 1.5 --at 0.6 --scene wizard-qr
snap "scene-accounts-qr-400.png" --size 400x800 --scale 2 --at 0.6 --scene wizard-qr
snap "scene-accounts-code-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-code
snap "scene-accounts-form-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-form
snap "scene-accounts-invalid-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-invalid
snap "scene-accounts-cookies-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-cookies
snap "scene-accounts-complete-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-complete
snap "scene-accounts-signin-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-signin
snap "scene-accounts-signin-code-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-signin-code
snap "scene-accounts-recovery-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene wizard-recovery

# P5 — settings. One still per section at a desktop width, the 400-wide chip nav,
# a purple accent, the light palette chosen on a dark window, compact density, an
# armed account delete and the recovered-store banner.
snap "scene-settings-appearance-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene settings
snap "scene-settings-appearance-400.png" --size 400x800 --scale 2 --at 0.5 --scene settings
snap "scene-settings-notifications-1200.png" --size 1200x800 --scale 1.5 --at 0.4 --scene settings-notifications
snap "scene-settings-accounts-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene settings-accounts
snap "scene-settings-privacy-1200.png" --size 1200x800 --scale 1.5 --at 0.4 --scene settings-privacy
snap "scene-settings-about-1200.png" --size 1200x800 --scale 1.5 --at 0.4 --scene settings-about
snap "scene-settings-accent-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene settings-accent
snap "scene-settings-light-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene settings-light
snap "scene-settings-compact-1200.png" --size 1200x800 --scale 1.5 --at 0.4 --scene settings-compact
snap "scene-settings-delete-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene settings-delete
snap "scene-settings-notice-1200.png" --size 1200x800 --scale 1.5 --at 0.5 --scene settings-notice
snap "scene-settings-narrow-400.png" --size 400x800 --scale 2 --at 0.5 --scene settings-narrow

# The crossfade: Ctrl+, → Light → Dark → a pane slide → a switch → Escape. The
# strip is the colour evidence; the trace is the budget half (in-window, ≤1.2 s,
# at rest), and `tests/settings.rs` proves the window animates after the palette
# change while no rect moves.
"$BIN" --script scripts/qa/rune-settings-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --strip "$OUT/settings-motion-strip.png" --every 4 --cols 8 --duration 7.4
"$BIN" --script scripts/qa/rune-settings-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/settings-motion.jsonl" --duration 7.4
python3 scripts/qa/rune-motion-lint.py "$OUT/settings-motion.jsonl" --width 1000 --height 800

# The wizard's directional steps: open the surface, forward through the flow
# chooser into the pairing step, back out twice, then Escape once per layer.
# The lint checks the slides stay in-window, under 1.2 s, and land at rest.
"$BIN" --script scripts/qa/rune-motion-accounts.json --size 1000x800 --scale 1 \
  --theme "$THEME" --strip "$OUT/accounts-motion-sheet.png" --every 4 --cols 8 --duration 6.0
"$BIN" --script scripts/qa/rune-motion-accounts.json --size 1000x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/accounts-motion.jsonl" --duration 6.0
python3 scripts/qa/rune-motion-lint.py "$OUT/accounts-motion.jsonl" --width 1000 --height 800

# The QR waiting state on its own: the bounded pulse plays once and the window
# rests, so the last second of this trace must have zero animating elements.
"$BIN" --scene wizard-qr --size 1200x800 --scale 1 --theme "$THEME" \
  --trace "$OUT/accounts-qr-wait.jsonl" --duration 4.5
python3 scripts/qa/rune-motion-lint.py "$OUT/accounts-qr-wait.jsonl" --width 1200 --height 800

# P2 — the timeline. One still per bubble variant: the `timeline_fixtures` timelines put each
# variant at a readable size instead of wherever it lands in the real account, and the 400 frame
# shows the wrapped/compact case. The emoji lint reads `scene-emoji.png`'s pixels, because a
# monochrome fallback still renders something a reviewer's eye can miss.
snap "scene-timeline-media.png" --size 1000x800 --scale 1.5 --at 0.4 --scene timeline-media
snap "scene-timeline-replies.png" --size 1000x800 --scale 1.5 --at 0.4 --scene timeline-replies
snap "scene-timeline-reactions.png" --size 1000x800 --scale 1.5 --at 0.4 --scene timeline-reactions
snap "scene-timeline-links.png" --size 1000x800 --scale 1.5 --at 0.4 --scene timeline-links
snap "scene-timeline-states.png" --size 1000x800 --scale 1.5 --at 0.4 --scene timeline-states
snap "scene-timeline-group.png" --size 1000x800 --scale 1.5 --at 0.4 --scene timeline-group
snap "scene-timeline-heic.png" --size 1000x800 --scale 1.5 --at 0.4 --scene timeline-heic
snap "scene-timeline-text-400.png" --size 400x800 --scale 2 --at 0.4 --scene timeline-text
python3 scripts/qa/rune-emoji-colour.py "$OUT/scene-emoji.png"

# The timeline's own motions: open a message's action bar, react, un-react. The strip is
# cropped to the chat pane so the bar's pop and the count's spring are legible; the trace
# lint is the budget half (in-window, ≤1.2 s, nothing animating at the tail).
"$BIN" --scene timeline-reactions --script scripts/qa/rune-timeline-motion.json \
  --size 1000x800 --scale 1 --theme "$THEME" --strip "$OUT/timeline-motion-strip.png" \
  --every 6 --cols 8 --crop 380,80,600,700 --duration 3.2
"$BIN" --scene timeline-reactions --script scripts/qa/rune-timeline-motion.json \
  --size 1000x800 --scale 1 --theme "$THEME" --trace "$OUT/timeline-motion.jsonl" --duration 3.2
python3 scripts/qa/rune-motion-lint.py "$OUT/timeline-motion.jsonl" --width 1000 --height 800

# D2 — the timeline's daily-driver surfaces: the message menu, the reaction
# picker, the who-reacted list, the source sheet and the received typing row.
# 400 is the compact case for every overlay. The typing stills are taken after
# the dots' one-shot shimmer so the golden is the resting row.
snap "scene-context-menu-1000.png" --size 1000x800 --scale 1.5 --at 0.4 --scene context-menu
snap "scene-context-menu-400.png" --size 400x800 --scale 1.5 --at 0.4 --scene context-menu
snap "scene-context-menu-mine-1000.png" --size 1000x800 --scale 1.5 --at 0.4 --scene context-menu-mine
snap "scene-reaction-picker-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene reaction-picker
snap "scene-reaction-picker-400.png" --size 400x800 --scale 1.5 --at 0.6 --scene reaction-picker
snap "scene-reaction-picker-mine-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene reaction-picker-mine
snap "scene-reactors-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene reactors
snap "scene-source-1000.png" --size 1000x800 --scale 1.5 --at 0.5 --scene source
snap "scene-source-400.png" --size 400x800 --scale 1.5 --at 0.5 --scene source
snap "scene-typing-indicator-1000.png" --size 1000x800 --scale 1.5 --at 1.2 --scene typing-indicator
snap "scene-typing-indicator-400.png" --size 400x800 --scale 1.5 --at 1.2 --scene typing-indicator

# The menu → picker → who-reacted walk. The trace lints the popovers' entrance
# and reverse exit (in-window, ≤1.2 s, at rest); the typing trace proves the row
# clears and the window then draws no frames.
"$BIN" --scene timeline-reactions --script scripts/qa/rune-timeline-menu-motion.json \
  --size 1000x800 --scale 1 --theme "$THEME" --strip "$OUT/timeline-menu-motion-strip.png" \
  --every 5 --cols 8 --crop 380,60,620,620 --duration 4.4
"$BIN" --scene timeline-reactions --script scripts/qa/rune-timeline-menu-motion.json \
  --size 1000x800 --scale 1 --theme "$THEME" --trace "$OUT/timeline-menu-motion.jsonl" --duration 4.4
python3 scripts/qa/rune-motion-lint.py "$OUT/timeline-menu-motion.jsonl" --width 1000 --height 800
"$BIN" --scene typing-expire --size 1000x800 --scale 1 --theme "$THEME" \
  --trace "$OUT/typing-motion.jsonl" --duration 3.0
python3 scripts/qa/rune-motion-lint.py "$OUT/typing-motion.jsonl" --width 1000 --height 800

# P7 — the keyboard shortcut sheet. It is rendered from `shortcuts::ROWS`, so these
# stills are the table at this platform's spelling (Ctrl on Linux, ⌘ on macOS), and
# the 400 frame proves the sheet reflows to one column. The motion script opens and
# closes it twice: the lint checks the entrance and the reverse exit stay in-window,
# under 1.2 s, and that the window is at rest afterwards.
snap "scene-shortcuts-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene shortcuts
snap "scene-shortcuts-400.png" --size 400x800 --scale 1.5 --at 0.6 --scene shortcuts
"$BIN" --script scripts/qa/rune-shortcuts-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --strip "$OUT/shortcuts-motion-sheet.png" --every 4 --cols 8 --duration 5.6
"$BIN" --script scripts/qa/rune-shortcuts-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/shortcuts-motion.jsonl" --duration 5.6
python3 scripts/qa/rune-motion-lint.py "$OUT/shortcuts-motion.jsonl" --width 1000 --height 800

# P11 — chat info, the find bar, global search and the notification toast. Each
# surface at a desktop width and at 400 (the sheet/reflow case); the info panel's
# breakpoint is `INFO_WIDE_AT = WIDE_AT + 300`, so 1200 docks and 400 is a sheet.
snap "scene-info-1200.png" --size 1200x800 --scale 1.5 --at 0.6 --scene info
snap "scene-info-400.png" --size 400x800 --scale 2 --at 0.6 --scene info
snap "scene-info-group-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene info-group
snap "scene-find-1000.png" --size 1000x800 --scale 1.5 --at 0.5 --scene find
snap "scene-find-400.png" --size 400x800 --scale 2 --at 0.5 --scene find
snap "scene-search-1000.png" --size 1000x800 --scale 1.5 --at 0.4 --scene search
snap "scene-search-400.png" --size 400x800 --scale 2 --at 0.4 --scene search
snap "scene-notify-1000.png" --size 1000x800 --scale 1.5 --at 0.4 --scene notify
snap "scene-notify-400.png" --size 400x800 --scale 2 --at 0.4 --scene notify

# The info panel's breakpoint: tap the way in (docked, 1200), drag the window
# narrow with a hand (the panel must travel/widen into a sheet on its layout
# spring, not swap), then Escape it away. The trace lint is the budget half:
# in-window, ≤1.2 s, nothing animating at the tail.
"$BIN" --script scripts/qa/rune-info-motion.json --size 1200x800 --scale 1 \
  --theme "$THEME" --strip "$OUT/info-motion-strip.png" --every 4 --cols 8 --duration 4.8
"$BIN" --script scripts/qa/rune-info-motion.json --size 1200x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/info-motion.jsonl" --duration 4.8
python3 scripts/qa/rune-motion-lint.py "$OUT/info-motion.jsonl" --width 1200 --height 800

# P6 — the media viewer. The lightbox at full size, a gallery step, zoom and pan,
# the voice note mid-play, all four sticker states, a HEIC still (its container
# only) and the video fallback. The 400 frame proves the overlay reflows.
snap "scene-media-photo-1200.png" --size 1200x800 --scale 1.5 --at 0.6 --scene media-photo
snap "scene-media-photo-400.png" --size 400x800 --scale 2 --at 0.6 --scene media-photo
snap "scene-media-gallery-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene media-gallery
snap "scene-media-zoom-1200.png" --size 1200x800 --scale 1.5 --at 0.6 --scene media-zoom
snap "scene-media-video-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene media-video
snap "scene-media-video-open-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene media-video-open
snap "scene-media-voice-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene media-voice
snap "scene-media-stickers-1000.png" --size 1000x800 --scale 1.5 --at 0.4 --scene media-stickers
snap "scene-media-heic-1000.png" --size 1000x800 --scale 1.5 --at 0.5 --scene media-heic
snap "scene-media-sticker-full-1000.png" --size 1000x800 --scale 1.5 --at 0.6 --scene media-sticker-full

# The lightbox's own motion: tap a gallery tile (the picture flies out of it),
# step to the next, zoom, drag, Escape (it flies back). The strip is cropped to
# the window's middle so the flight is legible; the trace lint is the budget half
# (in-window, ≤1.2 s, nothing animating at the tail).
"$BIN" --scene timeline-media --script scripts/qa/rune-media-motion.json \
  --size 1000x800 --scale 1 --theme "$THEME" --strip "$OUT/media-motion-strip.png" \
  --every 9 --cols 8 --crop 250,40,500,720 --duration 7.2
"$BIN" --scene timeline-media --script scripts/qa/rune-media-motion.json \
  --size 1000x800 --scale 1 --theme "$THEME" --trace "$OUT/media-motion.jsonl" --duration 7.2
python3 scripts/qa/rune-motion-lint.py "$OUT/media-motion.jsonl" --width 1000 --height 800

if [[ "${RUNE_SNAP_STRICT:-0}" == "1" ]]; then
  scripts/qa/rune-snap-strict.sh "$OUT"
fi

echo "rune-snap: wrote $(find "$OUT" -name '*.png' | wc -l) snapshots + motion.jsonl to $OUT"
