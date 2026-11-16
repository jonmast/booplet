#!/usr/bin/env bash
# Fail when the rendered snapshot set differs from the committed goldens.
#
#   scripts/qa/rune-snap-strict.sh [OUT]      # exact: byte-for-byte
#   RUNE_SNAP_TOLERANCE=0.002 scripts/qa/rune-snap-strict.sh
#       tolerate up to 0.2% of a PNG's pixels differing (RUNE_SNAP_FUZZ, default
#       2%, is the per-channel slack for "differs")
#
# The goldens are rendered by a GPU, so a different driver (CI uses Mesa's
# lavapipe CPU rasteriser) changes antialiasing: every frame differs, but only
# in a few hundredths of a percent of its pixels. The tolerance absorbs that
# noise and still trips on a layout or palette change, which moves whole
# regions. Non-PNG outputs (the motion traces) are always compared exactly, and
# a new or missing golden is always a failure.
set -euo pipefail
cd "$(dirname "$0")/../.."

OUT=${1:-docs/qa/rune}
TOL=${RUNE_SNAP_TOLERANCE:-0}
FUZZ=${RUNE_SNAP_FUZZ:-2}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/rune-snap-strict.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

exact() {
  if ! git diff --exit-code --stat -- "$OUT" >/dev/null; then
    echo "rune-snap: snapshots changed; review them and commit $OUT" >&2
    git diff --stat -- "$OUT" >&2
    exit 1
  fi
}

if [[ "$TOL" == "0" ]]; then
  exact
  exit 0
fi

command -v compare >/dev/null || {
  echo "rune-snap: RUNE_SNAP_TOLERANCE needs ImageMagick's compare on PATH" >&2
  exit 1
}

changed=0
drifted=0
# Modified and untracked files both count: a golden that disappeared is as
# wrong as one that changed.
while IFS= read -r f; do
  [[ -n "$f" ]] || continue
  case "$f" in
    *.png) ;;
    *)
      echo "rune-snap: non-PNG output changed: $f" >&2
      changed=1
      continue
      ;;
  esac
  if ! git cat-file -e "HEAD:$f" 2>/dev/null; then
    echo "rune-snap: new snapshot not in HEAD: $f" >&2
    changed=1
    continue
  fi
  base="$tmp/base.png"
  git show "HEAD:$f" > "$base"
  metric=$( { compare -metric AE -fuzz "${FUZZ}%" "$base" "$f" null: ; } 2>&1 || true )
  # AE prints "<count> (<fraction>)" when the frames differ and "0" when equal.
  frac=$(printf '%s\n' "$metric" | sed -nE 's/^[0-9.eE+]+\s*\(([0-9.eE+-]+)\)$/\1/p')
  if [[ -z "$frac" ]]; then
    case "$metric" in
      0) frac=0 ;;
      *)
        echo "rune-snap: cannot compare $f: ${metric//$'\n'/ }" >&2
        changed=1
        continue
        ;;
    esac
  fi
  if awk -v d="$frac" -v m="$TOL" 'BEGIN { exit !(d > m) }'; then
    echo "rune-snap: $f differs in $frac of its pixels (tolerance $TOL)" >&2
    changed=1
  elif awk -v d="$frac" 'BEGIN { exit !(d > 0) }'; then
    drifted=$((drifted + 1))
  fi
done < <(git status --porcelain -- "$OUT" | awk '{ print $2 }')

if [[ "$changed" != 0 ]]; then
  git diff --stat -- "$OUT" >&2
  exit 1
fi
if [[ "$drifted" != 0 ]]; then
  echo "rune-snap: $drifted snapshot(s) differ only within the $TOL pixel tolerance (driver noise)" >&2
fi
