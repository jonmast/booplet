#!/usr/bin/env bash
# Enforces the build split in PLAN.md ("Builds and account writes"):
#
#   * The default build (no features) is provably read-only: it compiles no
#     mutating Matrix API and opens no session.
#   * `live` is the read-only live account: login/logout, device verification
#     and crypto key handling only.
#   * `live-write` is the full read-write client. Every account write lives in
#     one feature-gated transport module (`ui-model/src/live_write.rs`); the UI
#     reaches it only through `ui-rune/src/write_live.rs`, whose hand-offs are
#     compiled out without the feature.
#
# The guard therefore does not whitelist individual writes. It checks the
# *shape*: a mutating SDK call may appear only inside the write module, and the
# `live-write` feature must stay off by default in every crate.
#
# `scripts/check-readonly.sh --self-test` checks the pattern against sample
# lines, so a regex regression fails even when today's tree is clean.
set -euo pipefail
cd "$(dirname "$0")/.."

WRITE_MODULE='crates/ui-model/src/live_write.rs'
WRITE_UI='crates/ui-rune/src/write_live.rs'
WRITE_TEST='crates/ui-model/tests/live_write.rs'

# A mutating Matrix call, as written against an SDK receiver. Multi-line calls
# (`timeline\n    .send(...)`) count, which is why every scan is `-U`.
MUTATION='(room|timeline)\s*\.\s*(send|send_raw|send_reply|send_attachment|send_gallery|send_state_event|send_single_receipt|send_multiple_receipts|typing_notice|mark_as_read|set_account_data|set_account_data_raw|set_tag|remove_tag|set_unread_flag|redact|edit|leave|toggle_reaction|upload_room_keys)\b|send_queue\(\)\s*\.\s*(send|redact|edit)\b|client\s*\.\s*(create_room|join_room_by_id|upload_room_keys|set_account_data|send_account_data)\b'

# A bridge-provisioning **create**: the new-chat dialog's `create_dm` (and the
# legacy iMessage `/v1/start_chat`) create a Matrix room and can send a message
# request on the remote network. They are account writes like any other, so the
# wire spellings may appear only in the write transport. Reading a contact's
# `dm_room_mxid` or calling the read client is not matched.
PROVISION_CREATE='v3/create_(dm|group)/|/v1/start_chat'

# ---------------------------------------------------------------------------
# Self-test: the rule must keep matching real mutating calls (including the
# split-line form) and must not match ordinary read-only code.
# ---------------------------------------------------------------------------
if [[ "${1:-}" == "--self-test" ]]; then
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT

  matches() { # pattern sample
    printf '%s\n' "$2" >"$tmp/sample"
    rg -q -U "$1" "$tmp/sample"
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

  passes "$MUTATION" 'room.send_multiple_receipts(receipts).await'
  passes "$MUTATION" 'room.typing_notice(true).await'
  passes "$MUTATION" 'room.set_account_data_raw(kind, content).await'
  passes "$MUTATION" 'room.set_tag(TagName::Favorite, info).await'
  passes "$MUTATION" 'room.leave().await'
  passes "$MUTATION" 'timeline.send(content).await'
  passes "$MUTATION" 'room.send_raw("m.room.message", &content).await'
  passes "$MUTATION" 'timeline
        .send_reply(content, id)
        .await'
  passes "$MUTATION" 'timeline.toggle_reaction(&target, "👍").await'
  passes "$MUTATION" 'timeline.redact(&item_id, None).await'
  passes "$MUTATION" 'send_queue().redact(event_id, None).await'
  passes "$MUTATION" 'client.create_room(request).await'
  passes "$PROVISION_CREATE" 'let path = format!("v3/create_dm/{}", id);'
  passes "$PROVISION_CREATE" 'r.HandleFunc("/v1/start_chat", prov.StartChat)'
  fails "$PROVISION_CREATE" 'let room = contact.dm_room_mxid.clone();'
  fails "$PROVISION_CREATE" 'let rows = s.new_chat.rows();'
  fails "$MUTATION" 'room.messages(options).await'
  fails "$MUTATION" 'timeline.items().await'
  fails "$MUTATION" 'fn redaction_note() {}'
  fails "$MUTATION" 'client.send(request).await' # plain HTTP, not a room write

  echo "check-readonly guard self-test: OK"
  exit 0
fi

for f in "$WRITE_MODULE" "$WRITE_UI" "$WRITE_TEST" crates/ui-rune/Cargo.toml crates/ui-model/Cargo.toml crates/core/Cargo.toml; do
  if [[ ! -f "$f" ]]; then
    echo "ERROR: the write build is missing $f" >&2
    exit 1
  fi
done

# ---------------------------------------------------------------------------
# 1. Every account write sits in the feature-gated transport module.
# ---------------------------------------------------------------------------
if rg -n -U --glob '*.rs' \
  --glob "!${WRITE_MODULE}" \
  --glob "!${WRITE_TEST}" \
  --glob '!crates/ui-model/tests/**' \
  --glob "!${WRITE_UI}" \
  "$MUTATION" crates/; then
  echo
  echo "ERROR: a mutating Matrix API found outside ${WRITE_MODULE}." >&2
  echo "       Account writes belong in the live-write transport; the default and live builds must not contain one." >&2
  exit 1
fi

# The provisioning create lives in the same write transport. A read client may
# name `/v3/contacts` and `/v3/resolve_identifier`; the create spelling may not.
if rg -n --glob '*.rs' \
  --glob "!${WRITE_MODULE}" \
  --glob "!${WRITE_TEST}" \
  --glob '!crates/ui-model/tests/**' \
  "$PROVISION_CREATE" crates/; then
  echo
  echo "ERROR: a bridge-provisioning create call found outside ${WRITE_MODULE}." >&2
  echo "       Starting a DM writes to the account; only the live-write transport may do it." >&2
  exit 1
fi
if ! rg -q 'pub async fn create_dm\b' "$WRITE_MODULE"; then
  echo "ERROR: ${WRITE_MODULE} is missing the typed create_dm write." >&2
  exit 1
fi

# The UI half never names matrix-sdk: it only calls the Backend trait.
if rg -n --glob '*.rs' --glob "!${WRITE_MODULE}" \
  --glob "!${WRITE_TEST}" 'matrix_sdk(::|_ui::)' "${WRITE_UI}" crates/ui-rune/src 2>/dev/null; then
  echo "ERROR: ${WRITE_UI} must reach the backend trait, never matrix-sdk directly." >&2
  exit 1
fi

# ---------------------------------------------------------------------------
# 2. The feature is off by default and the write module is gated.
# ---------------------------------------------------------------------------
for toml in crates/core/Cargo.toml crates/ui-model/Cargo.toml crates/ui-rune/Cargo.toml; do
  if rg -q '^default\s*=\s*\[[^]]*live' "$toml"; then
    echo "ERROR: $toml must not enable live/live-write by default." >&2
    exit 1
  fi
  if rg -q '^live-send\s*=' "$toml"; then
    echo "ERROR: $toml still defines the retired live-send feature." >&2
    exit 1
  fi
done

if ! rg -q '^live-write\s*=\s*\[\s*"live"\s*\]' crates/ui-model/Cargo.toml; then
  echo "ERROR: crates/ui-model must keep live-write (implying live)." >&2
  exit 1
fi
if ! rg -q '^live-write\s*=\s*\[[^]]*booplet-ui-model/live-write' crates/ui-rune/Cargo.toml; then
  echo "ERROR: crates/ui-rune must forward live-write to booplet-ui-model." >&2
  exit 1
fi
if ! rg -q '^live-write\s*=\s*\[\s*\]' crates/core/Cargo.toml; then
  echo "ERROR: crates/core must keep the live-write feature." >&2
  exit 1
fi
if ! rg -q -U '#\[cfg\(feature = "live-write"\)\]\npub mod live_write;' crates/ui-model/src/lib.rs; then
  echo "ERROR: ${WRITE_MODULE} must be gated by #[cfg(feature = \"live-write\")]." >&2
  exit 1
fi

# The live adapter delegates every write; its own outgoing impl block is gated.
if ! rg -q -U '#\[cfg\(feature = "live-write"\)\]\nimpl LiveBackend' crates/ui-model/src/live.rs; then
  echo "ERROR: crates/ui-model/src/live.rs must compile its write impl only with live-write." >&2
  exit 1
fi
if ! rg -q 'cfg!\(feature = "live-write"\)' crates/ui-rune/src/app.rs; then
  echo "ERROR: AppState::can_write must check cfg!(feature = \"live-write\")." >&2
  exit 1
fi
if ! rg -q 'pub const ENABLED: bool = cfg!\(feature = "live-write"\);' "$WRITE_UI"; then
  echo "ERROR: ${WRITE_UI} must expose the compile-time write gate." >&2
  exit 1
fi

# The typed surface exists in the transport module: text, replies, attachments,
# reactions, edits, redactions, receipts, typing, inbox writes and leave.
for fn in send_text send_reply send_attachment react edit_message redact_message \
  mark_read set_typing set_archived set_pinned set_low_priority set_muted \
  set_marked_unread leave_room forward set_favourite_order; do
  if ! rg -q "pub async fn ${fn}\b" "$WRITE_MODULE"; then
    echo "ERROR: ${WRITE_MODULE} is missing the typed ${fn} write." >&2
    exit 1
  fi
done

# The upload checks the server's size budget before reading/sending bytes.
if ! rg -q 'load_or_fetch_max_upload_size' "$WRITE_MODULE"; then
  echo "ERROR: the attachment upload must check the server's media config before uploading." >&2
  exit 1
fi
# Edits and redactions are restricted to the account's own messages.
if ! rg -q 'only your own messages can be changed' "$WRITE_MODULE"; then
  echo "ERROR: edits/redactions must refuse another sender's message." >&2
  exit 1
fi
# The reaction toggle stays the SDK aggregation toggle (own reaction only).
if ! rg -q 'toggle_reaction\(' "$WRITE_MODULE"; then
  echo "ERROR: the reaction toggle must use Timeline::toggle_reaction." >&2
  exit 1
fi

# ---------------------------------------------------------------------------
# 3. Allowed non-room writes, by design: login/logout, device verification and
#    crypto key handling. They are to-device/crypto only and never target a
#    room, so the mutation scan above still applies to them.
# ---------------------------------------------------------------------------
if ! rg -q 'automatic-room-key-forwarding' Cargo.toml; then
  echo "ERROR: matrix-sdk's automatic room-key forwarding feature must stay enabled (own-device key requests)." >&2
  exit 1
fi
if ! rg -q 'import_room_keys' crates/cli/src/main.rs; then
  echo "ERROR: booplet import-keys must import a room-key export." >&2
  exit 1
fi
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

# The live adapter configures receipt tracking to observe read positions; the
# forbidden-API scan proves it never sends one itself.
if ! rg -q 'track_read_marker_and_receipts' crates/ui-model/src/live.rs; then
  echo "ERROR: the live adapter must configure matrix-sdk-ui receipt tracking explicitly." >&2
  exit 1
fi

echo "read-only guard: OK (default build compiles no writes; live-write off by default; every account write is confined to ${WRITE_MODULE}; device verification is to-device/crypto only)"
