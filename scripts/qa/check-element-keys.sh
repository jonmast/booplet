#!/usr/bin/env bash
# Every element key is a typed newtype from `keys.rs`.
#
# Rune resolves `key()` by string and a typo is a silent no-op (the wrong
# element, never a panic), so `keys.rs` owns every key and a literal in view
# code is a defect. QA round 2 (P3-1) found six new literals added by later
# batches; this gate keeps the next batch from adding a seventh.
#
# It checks string literals only: `.key("…")` and `.key("…".into())` style
# calls. Keys with interpolated parts (`format!`) are built from a newtype's
# `::new(…)` and are not caught here; that is deliberate, because a newtype is
# the only thing that can carry a prefix and an id without a second literal.
set -euo pipefail
cd "$(dirname "$0")/../.."

SRC=crates/ui-rune/src
KEYS=${SRC}/keys.rs

# The live-timeline batch owns `timeline_*.rs` and `view/timeline.rs` and is
# landing the same typed-key change there (`upload-ring`). This gate covers the
# composer/inbox half now; drop the exclusion once that batch is merged (the
# `UploadRingKey`/`UploadRingDotKey` newtypes are already in keys.rs).
EXCLUDE='^crates/ui-rune/src/(timeline_[^:]*|view/timeline)\.rs:'

hits=$(
  grep -rn --include='*.rs' -E '\.key\("' "$SRC" \
    | grep -v -E "$EXCLUDE" \
    | grep -v "^${KEYS}:" \
    | grep -v '^[^:]*:[0-9]*: *//' \
    || true
)

if [[ -n "$hits" ]]; then
  echo "check-element-keys: a view element uses a string-literal key" >&2
  echo "  add a newtype to crates/ui-rune/src/keys.rs and call it instead" >&2
  echo "$hits" >&2
  exit 1
fi

echo "check-element-keys: OK (every element key is a keys.rs newtype)"
