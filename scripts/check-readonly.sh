#!/usr/bin/env bash
# Enforces the PLAN.md read-only policy: the live Beeper account must never be
# mutated by beeper-lite. Login/logout and crypto device verification are the
# only allowed writes.
set -euo pipefail
cd "$(dirname "$0")/.."

# Forbidden client APIs (messages, reactions, typing, receipts, edits,
# redactions, account-data / state writes, room mutations).
pattern='room\.send|\.send_read_receipt|send_multiple_receipts|send_single_receipt|typing_notice|mark_as_read|set_account_data|send_state_event|\.redact\(|\.edit\(|create_room|leave_room|invite_user|join_room_by_id|set_room_tag|upload_room_keys'

if rg -n --glob '*.rs' "$pattern" crates/; then
  echo
  echo "ERROR: forbidden mutating API found; beeper-lite is read-only against the live account." >&2
  exit 1
fi
echo "read-only guard: OK (no message/receipt/typing/account-data writes)"
