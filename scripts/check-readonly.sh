#!/usr/bin/env bash
# Enforces the PLAN.md read-only policy: the live Beeper account must never be
# mutated by booplet. Login/logout and crypto device verification are the
# only allowed writes; user-typed text messages/replies exist only in an
# explicitly requested `live-send` build.
#
# This covers the whole workspace, including the GTK app crate: the app's live
# backend must not send messages, reactions, typing, receipts/read markers,
# edits, redactions or account-data/state writes unless the code lives in the
# single feature-gated send module.
set -euo pipefail
cd "$(dirname "$0")/.."

SEND_MODULE='crates/app/src/live/send.rs'
# The Rune port's one outgoing module (P12), and its UI-side gate. Only these
# two files may name an outgoing Matrix API; the UI file only calls the backend
# trait, never matrix-sdk.
RUNE_SEND_MODULE='crates/ui-model/src/live_send.rs'
RUNE_SEND_UI='crates/ui-rune/src/send_live.rs'
RUNE_SEND_TEST='crates/ui-model/tests/live_send.rs'

# Forbidden client APIs (messages, reactions, typing, receipts, edits,
# redactions, account-data / state writes, room mutations). The one exception is
# `crates/app/src/live/send.rs`, which is only compiled under `live-send`.
pattern='room\.send|send_read_receipt|send_single_receipt|send_multiple_receipts|typing_notice|mark_as_read|set_account_data|send_state_event|\.redact\(|create_room|leave_room|invite_user|join_room_by_id|set_room_tag|upload_room_keys|send_gallery'

# The Rune upload path is allowed in exactly one file
# (`crates/ui-model/src/live_send.rs`), never in the UI half and never in the
# read-only live adapter (`live.rs` only calls that module's typed function).
if rg -n --glob '*.rs' --glob "!${SEND_MODULE}" --glob "!${RUNE_SEND_MODULE}" "$pattern" crates/; then
  echo
  echo "ERROR: forbidden mutating API found outside the live-send module; booplet is read-only by default." >&2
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
  echo "ERROR: galleries are not part of the live-send exception (one attachment per send)." >&2
  exit 1
fi

# Outgoing message APIs are likewise confined to the send modules (the GTK one
# and the Rune port's).
if rg -n --glob '*.rs' --glob "!${SEND_MODULE}" --glob "!${RUNE_SEND_MODULE}" \
  --glob "!${RUNE_SEND_TEST}" \
  'timeline\.send|send_reply|timeline\.toggle_reaction' crates/; then
  echo "ERROR: outgoing timeline APIs are only allowed in $SEND_MODULE and $RUNE_SEND_MODULE." >&2
  exit 1
fi

# Edits/redactions live only in the UI's local (mock) action layer and in the
# backend trait; no live module may call the matrix-sdk equivalents.
if rg -n '\.edit\(|\.redact\(' crates/core/src crates/app/src/live; then
  echo "ERROR: live/core code must not edit or redact messages." >&2
  exit 1
fi

# The send module must exist and must be the only place that calls the outgoing
# APIs.
if [[ ! -f "$SEND_MODULE" ]]; then
  echo "ERROR: $SEND_MODULE is missing (the live-send text/reply path)." >&2
  exit 1
fi
if ! rg -q 'timeline\.send|send_reply' "$SEND_MODULE"; then
  echo "ERROR: $SEND_MODULE does not contain the timeline send path." >&2
  exit 1
fi

# ... and it must be compiled only with `live-send`, whose module gate is a
# single cfg attribute (default builds never see the send code).
if ! rg -q -U '#\[cfg\(feature = "live-send"\)\]\n(pub )?mod send;' crates/app/src/live/mod.rs; then
  echo "ERROR: crates/app/src/live/send.rs must be gated by #[cfg(feature = \"live-send\")]." >&2
  exit 1
fi

# Even inside the send module, receipts, typing, edits, redactions and account
# data are forbidden: the user's explicit exception covers text + replies only.
send_forbidden='send_read_receipt|send_single_receipt|send_multiple_receipts|mark_as_read|typing_notice|set_account_data|send_state_event|create_room|leave_room|invite_user|join_room_by_id|set_room_tag|upload_room_keys|send_attachment|toggle_reaction|send_gallery|\.redact\(|\.edit\('
if rg -n "$send_forbidden" "$SEND_MODULE"; then
  echo "ERROR: $SEND_MODULE must only send text/replies; receipts, typing, edits and state writes are forbidden." >&2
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
# The Rune port (crates/ui-rune + crates/ui-model) keeps the same gate: the
# default build cannot send, the live adapter has no outgoing call, and the
# `live-send` feature is opt-in exactly like the GTK crate's.
# ---------------------------------------------------------------------------
for f in crates/ui-rune/Cargo.toml crates/ui-model/Cargo.toml crates/ui-rune/src/app.rs; do
  if [[ ! -f "$f" ]]; then
    echo "ERROR: the Rune port is missing $f" >&2
    exit 1
  fi
done
if ! rg -q 'cfg!\(feature = "live-send"\)' crates/ui-rune/src; then
  echo "ERROR: crates/ui-rune must gate composing a live message on cfg!(feature = \"live-send\")." >&2
  exit 1
fi
if rg -q '^default\s*=\s*\[.*live' crates/ui-rune/Cargo.toml; then
  echo "ERROR: the Rune port's live/live-send features must not be enabled by default." >&2
  exit 1
fi
# The live adapter is read-only: no outgoing timeline or room API may appear in
# it, and no room/media/state write anywhere in the shared model crate.
if rg -n 'timeline\.send|send_reply|toggle_reaction|send_read_receipt|typing_notice' \
  crates/ui-model/src crates/ui-rune/src --glob '!**/tests/**' \
  --glob '!**/live_send.rs' 2>/dev/null; then
  echo "ERROR: the Rune port must not call outgoing Matrix APIs." >&2
  exit 1
fi

# The Rune send module must exist, must be the only source of the outgoing
# timeline call, and must be gated by `live-send` exactly like the GTK module.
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
if ! rg -q -U '#\[cfg\(feature = "live-send"\)\]\n(pub )?mod live_send;' crates/ui-model/src/lib.rs; then
  echo "ERROR: $RUNE_SEND_MODULE must be gated by #[cfg(feature = \"live-send\")]." >&2
  exit 1
fi
if rg -q '^default\s*=\s*\[.*live' crates/ui-model/Cargo.toml; then
  echo "ERROR: the Rune port's live/live-send features must not be enabled by default." >&2
  exit 1
fi
if ! rg -q '^live-send\s*=\s*\[.*live' crates/ui-model/Cargo.toml; then
  echo "ERROR: crates/ui-model must keep the live-send feature (implying live)." >&2
  exit 1
fi
# Even inside the Rune send modules, receipts, typing, edits, redactions,
# reactions, galleries and account-data/state writes are forbidden: the user's
# exception covers text, replies and one attachment per send.
rune_send_forbidden='send_read_receipt|send_single_receipt|send_multiple_receipts|mark_as_read|typing_notice|set_account_data|send_state_event|create_room|leave_room|invite_user|join_room_by_id|set_room_tag|upload_room_keys|toggle_reaction|send_gallery|\.redact\(|\.edit\('
if rg -n "$rune_send_forbidden" "$RUNE_SEND_MODULE" "$RUNE_SEND_UI"; then
  echo "ERROR: $RUNE_SEND_MODULE must only send text, replies and one attachment; receipts, typing, edits, galleries and state writes are forbidden." >&2
  exit 1
fi
# The attachment half is present, typed, and gated on the same live-send module:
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
if ! rg -q 'cfg!\(feature = "live-send"\)' "$RUNE_SEND_UI"; then
  echo "ERROR: $RUNE_SEND_UI must gate its call site on cfg!(feature = \"live-send\")." >&2
  exit 1
fi

echo "read-only guard: OK (text/reply/one-attachment sending is confined to the live-send module and off by default; no receipts/typing/account-data writes; receipt tracking is observation-only; device verification is to-device/crypto only)"
