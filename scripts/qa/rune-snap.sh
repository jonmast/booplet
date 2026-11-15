#!/usr/bin/env bash
# Render the Rune port's golden snapshots, a motion sheet and a traced motion
# run, then lint the trace.
#
#   scripts/qa/rune-snap.sh                 # all widths/scales + scenes + lint
#   RUNE_SNAP_STRICT=1 scripts/qa/rune-snap.sh
#       also fail when docs/qa/rune/ changed (commit the goldens to accept them)
#
# Everything is offscreen (`--snap`, `--strip`, `--trace`): no compositor, no
# display, no live account. Output goes to docs/qa/rune/ (committed so a layout
# or motion change shows up as an image diff).
set -euo pipefail
cd "$(dirname "$0")/../.."

# The devshell supplies LD_LIBRARY_PATH (fontconfig, vulkan, xkbcommon) and the
# Vulkan ICDs; without it the headless renderer finds no GPU adapter. Re-exec
# there once, so callers do not have to remember `nix develop -c`.
if [[ "${RUNE_SNAP_IN_SHELL:-0}" != "1" ]]; then
  exec nix develop -c env RUNE_SNAP_IN_SHELL=1 RUNE_BIN="$PWD/target/debug/beeper-lite-rune" "$0" "$@"
fi

# Freeze the mock clock: inbox relative times and day dividers otherwise change
# between runs, so not even a no-op run would produce identical goldens.
export BEEPER_NOW=${BEEPER_NOW:-1763251200}

OUT=${RUNE_SNAP_OUT:-docs/qa/rune}
THEME=${RUNE_SNAP_THEME:-dark}
BIN=${RUNE_BIN:-target/debug/beeper-lite-rune}
mkdir -p "$OUT"

if [[ "${RUNE_SNAP_NO_BUILD:-0}" != "1" ]]; then
  cargo build -p beeper-lite-rune
fi
if [[ ! -x "$BIN" ]]; then
  echo "rune-snap: $BIN is not executable (build it or set RUNE_BIN)" >&2
  exit 1
fi

snap() {
  local name=$1; shift
  "$BIN" --snap "$OUT/$name" --theme "$THEME" "$@"
}

# The responsive matrix: narrow (400), just below the breakpoint (700),
# desktop (1000) and wide (1400), at 1x, 1.5x and 2x. WIDE_AT is 748
# (rail 48 + sidebar 320 + chat 380), so 700 exercises the compact layout and
# 1000 the presence-mounted sidebar.
for w in 400 700 1000 1400; do
  for s in 1 1.5 2; do
    snap "wide-${w}-${s}x.png" --size "${w}x800" --scale "$s" --at 0.4
  done
done

# Scenes that exercise the layers and the text paths. Emoji is rendered at 2x
# so a fontconfig packaging regression is a diff, not tofu nobody notices.
snap "scene-switcher.png" --size 1000x800 --scale 2 --at 0.4 --scene switcher
snap "scene-history.png" --size 1000x800 --scale 1.5 --at 0.2 --scene history
snap "scene-typing.png" --size 400x800 --scale 1.5 --at 0.2 --scene typing
snap "scene-lightbox.png" --size 1200x800 --scale 1.5 --at 0.6 --scene lightbox
snap "scene-emoji.png" --size 900x760 --scale 2 --at 0.1 --scene lab

# A contact sheet of the motion script (Ctrl+K → switch → type → send) and the
# trace the lint reads. `--strip` writes one PNG of every `--every`-th frame.
"$BIN" --script scripts/qa/rune-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --strip "$OUT/motion-sheet.png" --every 4 --cols 8 --duration 4.5
"$BIN" --script scripts/qa/rune-motion.json --size 1000x800 --scale 1 \
  --theme "$THEME" --trace "$OUT/motion.jsonl" --duration 4.5

python3 scripts/qa/rune-motion-lint.py "$OUT/motion.jsonl" --width 1000 --height 800

if [[ "${RUNE_SNAP_STRICT:-0}" == "1" ]]; then
  if ! git diff --exit-code --stat -- "$OUT" >/dev/null; then
    echo "rune-snap: snapshots changed; review them and commit $OUT" >&2
    git diff --stat -- "$OUT" >&2
    exit 1
  fi
fi

echo "rune-snap: wrote $(find "$OUT" -name '*.png' | wc -l) snapshots + motion.jsonl to $OUT"
