#!/usr/bin/env bash
# Enforces the PLAN.md read-only policy: the live Beeper account must never be
# mutated by booplet. Login/logout and crypto device verification are the
# only allowed writes; user-typed text messages/replies/attachments and the
# user's own reaction toggle exist only in an explicitly requested
# `live-write` build.
#
# This covers the whole workspace: the live backend must not send messages,
# reactions, typing, receipts/read markers, edits, redactions or
# account-data/state writes unless the code lives in the single feature-gated
# send module. There the only reaction write allowed is the timeline's
# aggregation toggle (add the account's annotation, or redact exactly its own
# reaction event); raw `.redact(` remains forbidden everywhere.
#
# `scripts/check-readonly.sh --self-test` checks these patterns against sample
# lines, so a regex regression fails even when today's tree is clean.
set -euo pipefail
cd "$(dirname "$0")/.."

# ---------------------------------------------------------------------------
# Self-test: the reaction rule must keep distinguishing the allowed SDK toggle
# from a raw redaction and from a send call anywhere else.
# ---------------------------------------------------------------------------
if [[ "${1:-}" == "--self-test" ]]; then
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT

  matches() { # pattern sample
    printf '%s\n' "$2" >"$tmp/sample"
    rg -q "$1" "$tmp/sample"
  }
  fails() {
    if matches "$@"; then
      echo "check-readonly self-test: pattern '$1' unexpectedly matched '$2'" >&2
      exit 1
    fi
  }
  passes() {
    if ! matches "$@"; then
      echo "check-readonly self-test: pattern '$1' did not match '$2'" >&2
      exit 1
    fi
  }

  passes 'timeline\s*\.\s*toggle_reaction' 'timeline.toggle_reaction(&item_id, "👍")'
  passes '\.redact\(' 'room.send_queue().redact(event_id, None)'
  passes 'timeline\s*\.\s*send' 'timeline.send(content.into())'
  passes 'send_reply' 'timeline.send_reply(content, event_id)'
  fails 'timeline\s*\.\s*toggle_reaction' 'fn react(&mut self) {}'
  fails '\.redact\(' 'pub fn redaction_note() {}'

  echo "check-readonly guard self-test: OK"
  exit 0
fi

# The UI's one outgoing module (P12), and its UI-side gate. Only these files may
# name an outgoing Matrix API; the UI file only calls the backend trait, never
# matrix-sdk.
RUNE_SEND_MODULE='crates/ui-model/src/live_write.rs'
RUNE_SEND_UI='crates/ui-rune/src/write_live.rs'
RUNE_SEND_TEST='crates/ui-model/tests/live_write.rs'

# Forbidden client APIs (messages, reactions, typing, receipts, edits,
# redactions, account-data / state writes, room mutations). The one exception is
# `crates/ui-model/src/live_write.rs`, which is only compiled under `live-write`.
pattern='room\.send|send_read_receipt|send_single_receipt|send_multiple_receipts|typing_notice|mark_as_read|set_account_data|send_state_event|\.redact\(|create_room|leave_room|invite_user|join_room_by_id|set_room_tag|upload_room_keys|send_gallery'

# The upload path is allowed in exactly one file
# (`crates/ui-model/src/live_write.rs`), never in the UI half and never in the
# read-only live adapter (`live.rs` only calls that module's typed function).
if rg -n --glob '*.rs' --glob "!${RUNE_SEND_MODULE}" "$pattern" crates/; then
  echo
  echo "ERROR: forbidden mutating API found outside the live-write module; booplet is read-only by default." >&2
  exit 1
fi
# The Matrix upload call itself (`Timeline::send_attachment`,
# `Room::send_attachment`, `send_queue().send_attachment`) exists only in the
# typed module; everywhere else may only name the module's function or the
# backend trait method.
if rg -n --glob '*.rs' --glob "!${RUNE_SEND_MODULE}" --glob "!${RUNE_SEND_TEST}" \
  'timeline\s*\.send_attachment|room\(\)\.send_attachment|send_queue\(\)\s*\.send_attachment' crates/; then
  echo "ERROR: the Matrix upload API belongs only to $RUNE_SEND_MODULE." >&2
  exit 1
fi
if rg -n 'send_gallery' "$RUNE_SEND_UI" "$RUNE_SEND_MODULE"; then
  echo "ERROR: galleries are not part of the live-write exception (one attachment per send)." >&2
  exit 1
fi

# Outgoing message APIs are likewise confined to the send module.
if rg -n --glob '*.rs' --glob "!${RUNE_SEND_MODULE}" \
  --glob "!${RUNE_SEND_TEST}" \
  'timeline\.send|send_reply|timeline\.toggle_reaction' crates/; then
  echo "ERROR: outgoing timeline APIs are only allowed in $RUNE_SEND_MODULE." >&2
  exit 1
fi

# Edits/redactions live only in the UI's local (mock) action layer and in the
# backend trait; no live module may call the matrix-sdk equivalents.
if rg -n '\.edit\(|\.redact\(' crates/core/src crates/ui-model/src; then
  echo "ERROR: live/core code must not edit or redact messages." >&2
  exit 1
fi

# The live adapter must configure receipt tracking explicitly. Tracking only
# reads receipts; the forbidden-API scan above proves nothing sends them.
if ! rg -q 'track_read_marker_and_receipts' crates/ui-model/src/live.rs; then
  echo "ERROR: the live adapter must configure matrix-sdk-ui receipt tracking explicitly." >&2
  exit 1
fi

# Room-key handling (allowed, by design; crypto to-device / key backup only):
#   * automatic room-key forwarding (matrix-sdk feature, enabled in Cargo.toml)
#     makes the client answer and send m.room_key_request / m.forwarded_room_key
#     to-device events between the user's OWN verified devices. Requests target
#     no room and carry no message content; this is the same trust category as
#     verification. It is what lets an already-verified Fractal session fill the
#     gaps that Beeper's key backup does not cover.
#   * `booplet import-keys <file>` imports an Element/Fractal room-key export into
#     the local crypto store (matrix-sdk then uploads any newly imported keys to
#     the user's own server-side backup). No room or message write happens.
# The forbidden-API scan above still applies: no send/receipt/typing/state APIs
# are used by either path.
if ! rg -q 'automatic-room-key-forwarding' Cargo.toml; then
  echo "ERROR: matrix-sdk's automatic room-key forwarding feature must stay enabled (own-device key requests)." >&2
  exit 1
fi
if ! rg -q 'import_room_keys' crates/cli/src/main.rs; then
  echo "ERROR: booplet import-keys must import a room-key export." >&2
  exit 1
fi

# Verification writes (allowed, by design). One interactive device
# verification inherently needs:#   * m.key.verification.{request,ready,start,accept,key,mac,done,cancel}
#     to-device events between our own devices,
#   * an upload of this device's ed25519 signature made by the cross-signing
#     self-signing key (the thing that makes the session "verified"), and
#   * m.secret.request / m.secret.send gossip, so the cross-signing private keys
#     and the m.megolm_backup.v1 key can move from an already-verified device.
# These live in crates/core/src/verify.rs (driven by `booplet verify`) and are
# to-device/crypto only: they never target a room and never touch account data,
# receipts, typing or message content. The forbidden-API scan above still
# applies to that file.
if ! rg -q 'request_verification_with_methods' crates/core/src/verify.rs; then
  echo "ERROR: crates/core/src/verify.rs is missing the self-verification request." >&2
  exit 1
fi
# Self-verification must be to-device only, never an in-room verification
# message (which would post an event into a room).
if rg -n --glob '*.rs' \
  'MessageType::VerificationRequest|KeyVerificationRequestEventContent::new' \
  crates/core/src/verify.rs crates/cli/src/main.rs; then
  echo "ERROR: verification must use to-device requests only (no in-room verification messages)." >&2
  exit 1
fi

# ---------------------------------------------------------------------------
# The UI (crates/ui-rune + crates/ui-model) keeps the same gate: the default
# build cannot send, the live adapter has no outgoing call, and the `live-write`
# feature is opt-in.
# ---------------------------------------------------------------------------
for f in crates/ui-rune/Cargo.toml crates/ui-model/Cargo.toml crates/ui-rune/src/app.rs; do
  if [[ ! -f "$f" ]]; then
    echo "ERROR: the Rune port is missing $f" >&2
    exit 1
  fi
done
if ! rg -q 'cfg!\(feature = "live-write"\)' crates/ui-rune/src; then
  echo "ERROR: crates/ui-rune must gate composing a live message on cfg!(feature = \"live-write\")." >&2
  exit 1
fi
if rg -q '^default\s*=\s*\[.*live' crates/ui-rune/Cargo.toml; then
  echo "ERROR: the Rune port's live/live-write features must not be enabled by default." >&2
  exit 1
fi
# The live adapter is read-only: no outgoing timeline or room API may appear in
# it, and no room/media/state write anywhere in the shared model crate.
if rg -n 'timeline\s*\.\s*send|send_reply|timeline\s*\.\s*toggle_reaction|send_read_receipt|typing_notice' \
  crates/ui-model/src crates/ui-rune/src --glob '!**/tests/**' \
  --glob '!**/live_write.rs' 2>/dev/null; then
  echo "ERROR: the Rune port must not call outgoing Matrix APIs." >&2
  exit 1
fi

# The send module must exist, must be the only source of the outgoing timeline
# call, and must be gated by `live-write`.
for f in "$RUNE_SEND_MODULE" "$RUNE_SEND_UI"; do
  if [[ ! -f "$f" ]]; then
    echo "ERROR: the Rune port is missing $f" >&2
    exit 1
  fi
done
if ! rg -q 'timeline\.send|send_reply' "$RUNE_SEND_MODULE"; then
  echo "ERROR: $RUNE_SEND_MODULE does not contain the text/reply send path." >&2
  exit 1
fi
if ! rg -q -U '#\[cfg\(feature = "live-write"\)\]\n(pub )?mod live_write;' crates/ui-model/src/lib.rs; then
  echo "ERROR: $RUNE_SEND_MODULE must be gated by #[cfg(feature = \"live-write\")]." >&2
  exit 1
fi
if rg -q '^default\s*=\s*\[.*live' crates/ui-model/Cargo.toml; then
  echo "ERROR: the Rune port's live/live-write features must not be enabled by default." >&2
  exit 1
fi
if ! rg -q '^live-write\s*=\s*\[.*live' crates/ui-model/Cargo.toml; then
  echo "ERROR: crates/ui-model must keep the live-write feature (implying live)." >&2
  exit 1
fi
# Even inside the Rune send modules, receipts, typing, edits, raw redactions,
# galleries and account-data/state writes are forbidden: the user's exception
# covers text, replies, one attachment per send, and the toggle of the user's
# own reaction through `Timeline::toggle_reaction` (which adds the annotation
# or redacts exactly that own reaction event).
rune_send_forbidden='send_read_receipt|send_single_receipt|send_multiple_receipts|mark_as_read|typing_notice|set_account_data|send_state_event|create_room|leave_room|invite_user|join_room_by_id|set_room_tag|upload_room_keys|send_gallery|\.redact\(|\.edit\('
if rg -n "$rune_send_forbidden" "$RUNE_SEND_MODULE" "$RUNE_SEND_UI"; then
  echo "ERROR: $RUNE_SEND_MODULE must only send text, replies, one attachment and the own-reaction toggle; receipts, typing, edits, raw redactions, galleries and state writes are forbidden." >&2
  exit 1
fi
# The reaction half is present, typed, and is the SDK's aggregation toggle: it
# is the only reaction write in the module and the only way an own reaction is
# removed. A raw redaction stays forbidden above, so no other event can be
# redacted from this codebase.
if ! rg -q 'pub async fn react' "$RUNE_SEND_MODULE"; then
  echo "ERROR: $RUNE_SEND_MODULE is missing the typed reaction toggle." >&2
  exit 1
fi
if ! rg -q 'toggle_reaction\(' "$RUNE_SEND_MODULE"; then
  echo "ERROR: the reaction toggle must use Timeline::toggle_reaction (own reaction only)." >&2
  exit 1
fi
if rg -n 'toggle_reaction' "$RUNE_SEND_UI"; then
  echo "ERROR: $RUNE_SEND_UI must reach the reaction toggle through the backend, not matrix-sdk directly." >&2
  exit 1
fi
# The attachment half is present, typed, and gated on the same live-write module:
# its size gate asks the homeserver before any byte is uploaded.
if ! rg -q 'pub async fn send_attachment' "$RUNE_SEND_MODULE"; then
  echo "ERROR: $RUNE_SEND_MODULE is missing the typed attachment upload." >&2
  exit 1
fi
if ! rg -q 'load_or_fetch_max_upload_size' "$RUNE_SEND_MODULE"; then
  echo "ERROR: the attachment upload must check the server's media config before uploading." >&2
  exit 1
fi
# The UI half consults the feature itself, so the default build compiles the
# call out instead of relying on a backend flag.
if ! rg -q 'cfg!\(feature = "live-write"\)' "$RUNE_SEND_UI"; then
  echo "ERROR: $RUNE_SEND_UI must gate its call site on cfg!(feature = \"live-write\")." >&2
  exit 1
fi

echo "read-only guard: OK (text/reply/one-attachment/own-reaction sending is confined to the live-write module and off by default; no raw redactions, receipts/typing/account-data writes; receipt tracking is observation-only; device verification is to-device/crypto only)"
