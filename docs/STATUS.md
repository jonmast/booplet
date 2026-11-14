# STATUS — beeper-lite

Last updated: 2026-11-14 (Phase 1 spike / go-no-go)
Agent: implementation agent (Phase 1)

## TL;DR

Phase 1 is built and green up to the point where the user's secrets are needed.
Login and recovery-code unlock are implemented; the user must run them in their
own terminal. `bl sync-report` is implemented and will be run by the agent after
the user confirms login/recovery.

Live unauthenticated probes pass:

```
/_matrix/client/versions   200, 25 spec versions, simplified_msc3575=true
/_matrix/client/v3/login   org.matrix.login.jwt present
api.beeper.com/whoami      401 without a token (reachable)
```

## Hard constraints honoured

- **Strictly read-only** against the live account. No messages, reactions,
  typing, receipts/read markers, edits, redactions, room changes or account-data
  writes anywhere in the codebase. `scripts/check-readonly.sh` greps for the
  forbidden APIs and passes.
  - The only writes are the user-initiated login/logout calls and the device-key
    upload/self-signature inherent in recovery-code verification.
  - `bl sync-report` is observational: it reads rooms, state, account data and
    latest events, and refetches at most `--sample` (default 10) latest events
    that are still undecryptable (read-only GETs).
- **Disk**: one shared `CARGO_TARGET_DIR=/home/jon/beeper-lite/target`
  (`debug = "line-tables-only"`, `incremental = false`, dependency debuginfo
  off). After build: `target/` **4.5 GB** (shared with the concurrently developed
  GTK `crates/app` crate; phase-1 core+CLI alone was 1.8 GB),
  `~/.cargo/registry` **624 MB**, root filesystem **30 GB free (86 % used)**.
- **Secrets**: session record (access token + encrypted-store passphrase) is
  stored in `org.freedesktop.secrets` (verified working on this host: ksecretd,
  round-trip test passed). File fallback is 0600. Recovery codes and email codes
  are never persisted or printed. Data dir is 0700; CLI sets `umask 0077`.
- **No tokens/recovery codes** in docs, commits or logs.

## What is implemented

### Workspace

```
crates/core   beeper-lite-core (UI-agnostic)
crates/cli    beeper-lite-cli, binary `bl`
```

`flake.nix` devshell: rustc/cargo 1.99.1, clippy, rustfmt, pkg-config, cmake,
openssl, sqlite, dbus, gtk4 (+dev), libadwaita (+dev), gobject-introspection.
AGPL-3.0 LICENSE, .gitignore, git repo, `README.md`.

### core

- `api` — api.beeper.com email-code flow (`/user/login`, `/user/login/email`,
  `/user/login/response`, 403 `retries` surfaced) -> JWT -> matrix
  `org.matrix.login.jwt` login. `/whoami` fallback. Unauthenticated `probe`.
- `session`/`secrets` — persisted `SessionRecord` (no refresh token: Beeper has
  none), Secret Service first, 0600 file fallback.
- `matrix` — encrypted sqlite state+cache stores (`sqlite_store_with_cache_path`),
  e2e-encryption + automatic room key forwarding, `BackupDownloadStrategy::OneShot`,
  session restore, recovery-code unlock (`Recovery::recover`, cross-signing
  import/self-sign, backup steady-state wait), logout.
- `report` — `SyncService` + `RoomListService` over Simplified Sliding Sync,
  restart-with-backoff on sync errors, waits for the room list to be fully loaded,
  extra one-shot bridge-metadata SSS pass on cold stores, timings, peak RSS.
- `classify` — pure, fixture-tested: network from `m.bridge` protocol ID /
  ghost user-ID prefixes / bridge bot ID; DM/group_dm/group from
  `com.beeper.room_type.v2` then `m.direct`; hides spaces, personal-filtering
  spaces, bridge-bot management rooms and `com.beeper.exclude_from_timeline`.
- `inbox` — pure, fixture-tested Beeper precedence:
  `com.beeper.inbox.done`, `m.marked_unread` (EffectiveArchived exact port),
  `m.lowpriority`, `m.favourite` (+ order), `com.beeper.mute`
  (`-1` = forever, timestamp, `0` = unmuted), unread/highlight counts.
- `bridges` — `com.beeper.bridge_state` parsing: only RUNNING bridges, skip
  DELETED/LOGGED_OUT logins, slack-style multi-workspace IDs, display names.

### CLI `bl`

- `bl login` — interactive email + 6-digit code (retry loop with remaining
  attempts), stores session, reports encryption state.
- `bl recover` — hidden recovery-code prompt, unlock + verify + backup download,
  prints recovery/cross-signing/device/backup state.
- `bl sync-report [--timeout 180] [--sample 10] [--json]` — read-only full sync
  report: cache-ready / first-batch / all-rooms / metadata timings, peak RSS,
  room counts by network and DM/group/hidden, archived/pinned/muted/marked-unread
  counts, bridge accounts + states, 10 inbox rooms with decrypted-or-not latest
  body previews (40 chars).
- `bl status [--json]`, `bl logout`, `bl probe`.

## Tests / checks

```
cargo test --workspace                     25 passed, 0 failed
cargo clippy --workspace --all-targets     clean
cargo fmt --all                            applied
scripts/check-readonly.sh                  OK
cargo test -p beeper-lite-core --test secrets -- --ignored
                                           Secret Service round-trip passed
```

Tests cover: network detection (protocol + ghost + imessage normalisation),
DM/group_dm, space/management/excluded hiding, m.direct DMs, archive vs marked
unread precedence (including the "cleared unread keeps timestamp" case), low
priority, pins/order, mute forever/expiry/zero, unread counts, bridge_state
filtering, recovery-code normalisation, preview truncation.

## Pending: the user must run these

The agent cannot type the email/recovery codes.

```console
cd /home/jon/beeper-lite
nix develop
bl login             # prompts for Beeper email, then the 6-digit code
bl recover           # prompts for the Beeper recovery code (hidden input)
```

(The binary is already built at `target/debug/bl` and the devshell puts it on
`PATH`. If you need to rebuild, use `cargo build -p beeper-lite-cli`; don't build
the whole workspace, which now includes the concurrently developed GTK app.)

Send back only the **non-secret** output of `bl login` and `bl recover` (user
ID, device ID, recovery/cross-signing/backup states, any error text). Do **not**
send the email code or recovery code.

After that the agent will run:

```console
bl sync-report --json > /tmp/opencode/sync-report-1.json
bl sync-report           # second (warm-start) run for cache timing
```

## Open risks / things to verify live

1. **Simplified Sliding Sync completeness on Beeper** (the go/no-go question):
   room count must match Beeper Desktop (~923 rooms), all rooms fully load, and
   encrypted bridged rooms must decrypt. Restart-on-error and partial-report
   paths exist if it stalls.
2. **`m.bridge` is not in RoomListService's required state.** A separate
   read-only SSS pass with a `beeper_meta` list fetches bridge state for all
   rooms on cold stores (skipped when already cached). If Beeper rejects the
   large selective range, the report warns and classification falls back to
   ghost user-ID prefixes (still covers network for most bridged rooms).
3. **Room account data via SSS** (`m.tag`, `com.beeper.inbox.done`,
   `m.marked_unread`, `com.beeper.mute`) — expected through the account-data
   extension. If inbox counts are all zero on the live run, this is the first
   thing to inspect.
4. **`com.beeper.exclude_from_timeline`** is handled as either room state or
   room account data with a truthy flag; confirm its real shape on the account.
5. **UTD latest events after recovery**: sampled UTD events are refetched once.
   If decryption still fails, the report will show the UTD reason (key backup
   gap vs missing megolm session).
6. **Warm-start timing**: first run measures cold sync; the second run measures
   cache-ready time and should skip the metadata pass.

## Reference

- `PLAN.md`, `docs/research/02-beeper-protocol.md`,
  `docs/research/03-tech-stack.md`
- matrix-sdk / matrix-sdk-ui 0.19.1, matrix-sdk-base 0.19.1, secret-service 5.2.

## Notes on concurrent work

Another agent added `crates/app` (GTK shell) and `docs/design/ux-spec.md` while
this phase was in progress. They are intentionally **not** part of the phase-1
commit; the workspace now lists `crates/app` as a member (added by that agent).
The shared target dir and disk numbers above include that crate.
