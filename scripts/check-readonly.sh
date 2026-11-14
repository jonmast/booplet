#!/usr/bin/env bash
# Enforces the PLAN.md read-only policy: the live Beeper account must never be
# mutated by beeper-lite. Login/logout and crypto device verification are the
# only allowed writes.
#
# This covers the whole workspace, including the GTK app crate: the app's live
# backend must not send messages, reactions, typing, receipts/read markers,
# edits, redactions or account-data/state writes.
set -euo pipefail
cd "$(dirname "$0")/.."

# Forbidden client APIs (messages, reactions, typing, receipts, edits,
# redactions, account-data / state writes, room mutations).
pattern='room\.send|send_read_receipt|send_single_receipt|send_multiple_receipts|typing_notice|mark_as_read|set_account_data|send_state_event|\.redact\(|\.edit\(|create_room|leave_room|invite_user|join_room_by_id|set_room_tag|upload_room_keys|send_attachment|send_reply|toggle_reaction|send_gallery|timeline\.send'

if rg -n --glob '*.rs' "$pattern" crates/; then
  echo
  echo "ERROR: forbidden mutating API found; beeper-lite is read-only against the live account." >&2
  exit 1
fi

# The app crate must configure receipt tracking explicitly. Tracking only reads
# receipts; the forbidden-API scan above proves nothing sends them.
if ! rg -q 'track_read_marker_and_receipts' crates/app/src; then
  echo "ERROR: crates/app must configure matrix-sdk-ui receipt tracking explicitly." >&2
  exit 1
fi

# Sending is opt-in and must stay OFF by default.
if rg -q '^default\s*=\s*\[.*live-send' crates/app/Cargo.toml; then
  echo "ERROR: the live-send feature must not be enabled by default." >&2
  exit 1
fi

# The app's composer must consult the feature-gated capability, not just a flag
# that could drift. (`can_send` is false unless `live-send` is on.)
if ! rg -q 'cfg!\(feature = "live-send"\)' crates/app/src; then
  echo "ERROR: MatrixBackend::can_send must be gated on the live-send feature." >&2
  exit 1
fi

echo "read-only guard: OK (core + app: no message/receipt/typing/account-data writes; receipt tracking is observation-only; live-send off)"
