# STATUS — Booplet

Last updated: 2026-11-14 (Phase 1 spike; Phase 2/3 live-backend section appended below)
Agent: implementation agent (Phase 1), then integration agent (live backend + auth)

> **Live go/no-go (2026-11-14):** native Simplified Sliding Sync returns only 12
> of 245 rooms on this Beeper account. `booplet sync-report` now uses classic `/sync`;
> see the final section for evidence, measurements and the app impact.

## TL;DR

Phase 1 is built and green up to the point where the user's secrets are needed.
Login and recovery-code unlock are implemented; the user must run them in their
own terminal. `booplet sync-report` is implemented and will be run by the agent after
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
  - `booplet sync-report` is observational: it reads rooms, state, account data and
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
crates/core   booplet-core (UI-agnostic)
crates/cli    booplet-cli, binary `booplet`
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

### CLI `booplet`

- `booplet login` — interactive email + 6-digit code (retry loop with remaining
  attempts), stores session, reports encryption state.
- `booplet recover` — hidden recovery-code prompt, unlock + verify + backup download,
  prints recovery/cross-signing/device/backup state.
- `booplet sync-report [--timeout 180] [--sample 10] [--json]` — read-only full sync
  report: cache-ready / first-batch / all-rooms / metadata timings, peak RSS,
  room counts by network and DM/group/hidden, archived/pinned/muted/marked-unread
  counts, bridge accounts + states, 10 inbox rooms with decrypted-or-not latest
  body previews (40 chars).
- `booplet status [--json]`, `booplet logout`, `booplet probe`.

## Tests / checks

```
cargo test --workspace                     25 passed, 0 failed
cargo clippy --workspace --all-targets     clean
cargo fmt --all                            applied
scripts/check-readonly.sh                  OK
cargo test -p booplet-core --test secrets -- --ignored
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
booplet login             # prompts for Beeper email, then the 6-digit code
booplet recover           # prompts for the Beeper recovery code (hidden input)
```

(The binary is already built at `target/debug/booplet` and the devshell puts it on
`PATH`. If you need to rebuild, use `cargo build -p booplet-cli`; don't build
the whole workspace, which now includes the concurrently developed GTK app.)

Send back only the **non-secret** output of `booplet login` and `booplet recover` (user
ID, device ID, recovery/cross-signing/backup states, any error text). Do **not**
send the email code or recovery code.

After that the agent will run:

```console
booplet sync-report --json > /tmp/opencode/sync-report-1.json
booplet sync-report           # second (warm-start) run for cache timing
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

---

# App shell (Phase 2, mock-backed)

Last updated: 2026-11-14
Agent: UI implementation agent (`crates/app` only)

## What is built

`crates/app` is a complete GTK4/libadwaita shell, running against mock data behind
a view-model boundary so `crates/core` can be wired in without touching widgets.

```
crates/app/src/
  main.rs        AdwApplication entry point, CSS install, bench hook
  model.rs       ChatSummary / MessageObject / TimelineItem / AccountObject
                 (glib::Object wrappers for GtkListView) + Network/SendStatus enums
  backend.rs     trait Backend + MockBackend (deterministic, ~1000 chats)
  state.rs       spaces/filters/sorting, selection, inbox actions, counts
  paint.rs       Cairo icon set, avatars, network badges (no icon-theme deps)
  style.css      structure + polish;  theme_light.css / theme_dark.css  palettes
  ui/            mod (window, chrome, shortcuts, theme), spacebar, inbox,
                 chat (timeline), composer, quick (Ctrl+K)
```

### View-model boundary

`Backend` is the only thing the UI knows:

```rust
fn account_name(&self) -> &str;
fn accounts(&self) -> Vec<AccountObject>;
fn chats(&self) -> Vec<ChatSummary>;
fn messages(&self, chat_id: &str) -> Vec<MessageObject>;
fn send(&self, chat_id: &str, body: &str) -> MessageObject;
fn auto_reply(&self, chat_id: &str) -> (String, String);
fn typing_after_send(&self, chat_id: &str) -> Option<String>;
```

`MockBackend` generates 1000 chats weighted across iMessage / SMS / WhatsApp /
Signal / Telegram / Discord, with DMs and groups, unread/pin/mute/archive/
low-priority/draft/favourite states, per-network send-status semantics
(Discord = no receipts, SMS = sent only), previews that match the timeline tail,
and plausible 60-message timelines with grouping, replies, reactions, link
previews, media/voice/file cards, bridge-style notices and per-day dividers.
Timelines are generated lazily per opened chat; nothing blocks the factory.
Sending goes only to the mock; the mock delivers, marks read, shows typing and
replies.

### UI coverage (ux-spec P0)

- Spacebar rail: Inbox / Archive / Low priority + six network icons with unread
  badges, disconnected state (red ✕) and connecting state. Collapses with
  `Ctrl+S`; per-network filtering (clicking again returns to unified).
- Inbox: `GtkListView` over `GtkFilterListModel` → `GtkSortListModel` (pins first,
  then recency), 40 px avatar, 15 px network badge, bold unread names, preview
  line, relative time, unread pill/dot, pin + mute glyphs, draft prefix, our-send
  ticks, read/unread row tint, hover archive/pin actions (middle-click archives),
  favourites avatar strip with unread state, filter chips (All/Unread/DMs/Groups),
  count chip that follows the active space, empty state.
- Chat pane: grouped bubbles, per-sender colours, day dividers, unread divider,
  reply quotes, delivery ticks (theme-correct colour, network-specific for
  Discord/SMS), reaction pills, link-preview cards, image/video/voice/file/
  sticker cards, typing indicator, group sender names, join/notice lines as
  dim centred text.
- Composer: auto-growing text view, Enter sends / Shift+Enter newline, send button
  state, network badge, reply bar, mock-data note.
- `Ctrl+K` quick switcher (search over all 1000 chats, Enter to open), plus
  `Ctrl+;` Inbox⇄Archive, `Ctrl+E` archive current, `Ctrl+S` rail, `Ctrl+U` jump
  to unread, `Ctrl+1…6` filter by network, `Ctrl+,` app menu, `Ctrl+Shift+D`
  theme toggle, `Esc` closes the switcher.
- Light + dark palettes with live switching (`AdwStyleManager`); the app mark and
  layout chrome are drawn in-app, and window controls are left to the compositor.
- Network badges are original vector glyphs drawn with Cairo on a brand-coloured
  disc — no trademarked assets, no icon-theme dependency.
- Avatars: DM initials are nudged clear of the badge (never clipped), phone
  numbers/shortcodes get a handset glyph, and groups render a deterministic 2×2
  mosaic of member initials (each member keeps their own colour). Per-message
  timestamps appear once per bubble run, inside the last bubble, with a full
  date/time tooltip on hover.
- Header is compact with no in-app window controls (Hyprland owns decorations);
  appearance, mock-backend notice and quit live in the popover menu.

### Performance

`GtkListView` + factories for both the inbox and the timeline; one `DrawingArea`
per visible avatar/badge; icon drawing is cached by widget, no per-row CSS
providers, no image loading.

Measured on this host (Hyprland/Wayland, GTK 4.24 + libadwaita 1.10 from the
devshell, debug build):

| Measurement | Value |
|---|---|
| Idle RSS, 1000 chats, chat open | **123 MB** |
| RSS at startup before any scroll | 94.3 MB |
| RSS after scrolling the whole inbox | **127.2 MB** (peak 127.2 MB) |
| Full-inbox scroll (866 visible chats) | 159 half-page steps, 3.29 s |

`BOOPLET_BENCH=1` runs the scroll measurement and prints the RSS line (the app
quits after it, useful for CI). `BOOPLET_MOCK_CHATS=N` changes the dataset size;
`BOOPLET_THEME=light|dark` forces a palette.

For reference, Fractal 14.1 on the real 923-room account idles at 0.8–1.1 GB;
this shell is ~7–8× lighter with an equivalent chat count (it has no sync/media
engine yet, so the comparison is of the UI layer only).

## Screenshots

`docs/screenshots/` (captured from this build under Hyprland, 1340×860):

- `light-inbox-chat.png` — light theme, inbox + group timeline, unread divider,
  typing indicator
- `dark-inbox-chat.png` — dark theme, same view
- `light-quick-switch.png` — `Ctrl+K` quick switcher
- `dark-quick-switch.png` — quick switcher, dark
- `light-empty-chat.png` — empty chat state + toast after `Ctrl+E`

## Building / running

Always build and run through the workspace devshell — it owns the GTK stack, the
icon theme and the shared `CARGO_TARGET_DIR`. Do **not** use an ad-hoc
`nix-shell -p gtk4 ...`: it resolves a different GTK (4.22 on this host vs 4.24 in
the devshell) and makes the shared target dir flip back and forth, forcing full
rebuilds for every agent.

```console
nix develop -c cargo build -p booplet-app
nix develop -c ./target/debug/booplet-gtk

# screenshot / measurement hooks
BOOPLET_THEME=dark nix develop -c ./target/debug/booplet-gtk
BOOPLET_BENCH=1 nix develop -c ./target/debug/booplet-gtk   # scroll + RSS line
```

The crate targets GTK ≥ 4.12 APIs (gtk4-rs 0.11 with `v4_10`+`v4_12` for
`Accessible`/`CssProvider::load_from_string`/`ListView::scroll_to`, libadwaita-rs
0.9 with `v1_4` for `AdwToolbarView`). The devshell's nixpkgs is pinned to
`github:NixOS/nixpkgs/nixos-unstable` (locked in `flake.lock`).

**Correction (2026-11-14):** an earlier revision of this section claimed the
flake pinned a non-existent `nixos-26.11` branch and that `nix develop` was
broken. That was wrong: the committed flake pins `nixos-unstable`, `nix develop`
has worked since phase 1, and the devshell is the only supported way to build
this crate.

## Known gaps / next steps

1. **Core wiring**: implement `Backend` on top of `booplet-core`
   (`RoomListService`/`Timeline`) and replace `MockBackend`. The trait deliberately
   returns UI-shaped objects; converting `matrix_sdk_ui::RoomList` items is the
   only adapter needed.
2. No login/recovery flow inside the app (CLI owns it), no Accounts screen, no
   Chat Info panel, no settings window, no notifications/tray.
3. Media is represented by cards only (no thumbnails, viewer, voice playback,
   galleries); link previews are synthetic.
4. No attachment picker, sticker/GIF picker, emoji autocomplete (GTK's built-in
   emoji chooser is deliberately shadowed by `Ctrl+;`), no draft persistence, no
   search-in-chat, no multi-select or bulk actions, no drag-reorder of chats or
   networks.
5. Inbox badge counts show per-network unread without Beeper's no-double-counting
   adjustment; row previews do not yet show `@` mention markers for muted chats in
   every state.
6. Inbox → chat on narrow windows uses a back button but the pane split does not
   auto-collapse (`AdwNavigationSplitView` behaviour) yet.
7. Read-receipt styling is simplified (single tick set per network) and
   `Seen by N` hover cards are not implemented.
8. Mock auto-replies are timer-based; they stop when the chat is switched, by
   design, but this is test-only behaviour.

---

# Live backend + in-app auth (Phase 2/3 integration)

Last updated: 2026-11-14
Agent: integration agent (`crates/app` on top of `crates/core`)

## What is built

The GTK app now runs against a real `MatrixBackend`, with `MockBackend` kept
selectable for UI development.

```
crates/app/src/
  live/mod.rs        MatrixBackend, tokio runtime, session restore, sync,
                     bridge-state accounts, lazy media/avatar loader
  live/auth.rs       email -> 6-digit code -> Matrix login -> recovery code
  live/rooms.rs      RoomListService dynamic entries -> ChatData diffs, core
                     classification/inbox enrichment
  live/timeline.rs   matrix-sdk-ui Timeline for the open room only
  live/proto.rs      plain-data diffs that cross the tokio/GTK boundary
  media_cache.rs     bounded decoded-thumbnail cache
  ui/onboarding.rs   Beeper-styled email/code/recovery screens
```

### Startup and auth

- Default start: stored session -> `client.restore_session` -> `SessionReady`
  -> sliding sync starts immediately; the inbox is fed from the local store
  first and sync updates follow.
- No session: onboarding (email -> 6-digit code -> recovery code with **Skip for
  now**), using `api.beeper.com` + `org.matrix.login.jwt` from core. Recovery
  uses `unlock_with_recovery_code`; codes are never logged or persisted.
- `BOOPLET_MOCK=1` keeps the deterministic 1000-chat fixture. `BOOPLET_BENCH=1`
  also forces the mock. `BOOPLET_AUTH_PREVIEW=code|recovery` jumps to an
  onboarding step for screenshots/dev only.
- `BOOPLET_STARTUP_TRACE=1` prints process-start-relative traces:
  `session record loaded`, `matrix client built`, `session ready`,
  `first inbox batch applied`.

### Inbox

- The `GtkListView` is driven from
  `RoomListService::all_rooms().entries_with_dynamic_adapters(50)`; the adapter
  emits `VectorDiff`s that are applied with `store.splice`/`insert`/`remove`.
  The SDK's `Reset` only happens for the first page, never per row.
- Every room (including spaces/infra rooms) stays in the vector so indices map
  1:1; hidden rooms are filtered out by `Criteria` and never counted/searched.
- Fast pass (in-memory room info only) paints the first page; a bounded-
  concurrency enrich pass then applies `m.tag`, `com.beeper.inbox.done`,
  `m.marked_unread`, `com.beeper.mute`, `m.bridge`, `m.direct` and joined
  members through core's `classify()`. Updates are keyed by room id and applied
  in place, one re-filter/re-sort per batch.
- Network, DM/group, hidden infra rooms, archive/pin/low-priority/mute/unread
  all come from core. Room names/avatars prefer the bridge-provided name/avatar
  state (`m.bridge.channel`/`m.room.name`/`m.room.avatar`).
- Avatars are requested lazily at 2× display size through matrix-sdk's media
  cache, decoded on the UI thread, and kept in bounded LRUs (160 avatars + 32
timeline images, so large thumbnails cannot evict every avatar).

### Accounts rail

- Built from `com.beeper.bridge_state` (cached account data; no `/whoami`
  round-trip before first paint). Only bridges with a usable login are
  Connected; non-RUNNING bridges or non-CONNECTED logins render with the
  disconnected badge. A short background poll refreshes the rail if bridge
  state arrives only after the first sync.

### Timeline

- One matrix-sdk-ui `Timeline` per open room; switching rooms drops it (and the
  subscription) immediately. Back-pagination runs when the scroller reaches the
  top (and once on open when the cache has fewer than four events).
- Mapped: text/notice/emote, replies, reactions, edits ("· edited"),
  redactions ("Message deleted"), images/video thumbnails, files, voice cards,
  link previews from `com.beeper.linkpreviews`, send status/delivery ticks from
  `com.beeper.message_send_status` + receipts, per-message profiles
  (`com.beeper.per_message_profile`, including `has_fallback` stripping), and
  UTDs as an italic "Waiting for message keys" placeholder.
- Per-message avatars use the per-message profile or member avatar, with
  initials as the fallback.

## Read-only safety

- No messages, reactions, typing, receipts/read markers, edits, redactions or
  account-data/state writes exist in the app or core. The composer is disabled
  for live rooms and shows "Sending disabled in read-only test build".
- Sending is additionally gated behind the `live-send` Cargo feature, which is
  **off by default** and is not implemented in this phase.
- matrix-sdk-ui timelines are built with explicit receipt tracking
  (`track_read_marker_and_receipts`) so ticks can be *read*, but none of the
  receipt-sending APIs are called. `scripts/check-readonly.sh` now scans the
  whole workspace and asserts the tracking configuration, the default-off
  feature and the absence of mutating APIs.
- Core change: `disable_well_known_lookup(true)` (the Beeper homeserver URL is
  explicit; discovery was a ~4.4 s warm-start network round-trip).

### Faster warm starts for new logins

`store_passphrase` is already 32 random bytes rendered as 64 hex chars. Stores
created by a new login are now opened with `SqliteStoreConfig::key(...)`, which
skips matrix-sdk's deliberately slow Argon2 KDF. `store-key-v1` marks such a
store. Legacy passphrase stores keep working via the old path (slow once).

Measured on this host with an empty/fake store and `BOOPLET_STARTUP_TRACE=1`:

| Path | session ready | first inbox batch |
|---|---|---|
| new-key store, first run (empty) | 456 ms | 460 ms |
| new-key store, second run | 214 ms | 218 ms |
| legacy passphrase store | 4579 ms | 4583 ms |

The real 900-room warm-start number is **not measured** (no live session; see
below); the trace hooks are in place for it.

## Tests / checks

```
cargo test -p booplet-app                 13 passed
cargo test --workspace                        26 core + 13 app passed
scripts/check-readonly.sh                     OK
cargo clippy -p booplet-app --all-targets no errors (style warnings only)
```

App tests cover: incremental room-list diff application (append/insert/set/
remove/truncate/clear and bad indices), inbox preview mapping (text, image,
voice, edit, redaction, per-message fallback), send-status mapping
(SUCCESS/PENDING/FAIL with `delivered_to_users`), per-message profiles, link
previews, media-spec encryption/aspect, domain extraction, and bounded-cache
eviction/failure behaviour.

## Screenshots

Under `docs/screenshots/` (captured from this build under Hyprland, 1340×860):

- `phase3-onboarding-email.png`, `phase3-onboarding-code.png`,
  `phase3-onboarding-recovery.png` — the new onboarding flow.
- `phase3-mock-inbox.png` — mock backend after the incremental-model refactor.
- `phase3-live-shell-empty.png` — live backend shell with a synthetic
  (invalid-token) local session, showing the empty read-only inbox, the six
  bridge placeholders and the non-fatal sync error toast.

## Measurements (mock / empty shell)

| Measurement | Value |
|---|---|
| Mock idle RSS, 1000 chats, chat open | 140 MB |
| Mock RSS before scroll | 112 MB |
| Mock RSS after scrolling all 866 visible chats | 146 MB (peak 146 MB) |
| Mock full-inbox scroll | 159 half-page steps, 3.31 s |
| Live shell (matrix stack, 0 rooms) RSS | 161 MB |

## Open gaps / next steps

1. **No live session yet.** `booplet status` reports "not logged in", so the real
   900-room inbox, avatar/thumbnail fetches, UTD decryption, timeline and
   warm-start/RSS numbers have not been exercised. After `booplet login` + `booplet
   recover`, run:
   `BOOPLET_STARTUP_TRACE=1 BOOPLET_THEME=light ./target/debug/booplet-gtk`.
   The account is read-only.
2. The extra `m.bridge` sliding-sync metadata pass from phase 1 is not run by
   the app. Network detection uses cached `m.bridge` plus ghost-prefix
   fallbacks; rooms that only have remote bridge state may show `Other` until
   the old metadata pass is added.
3. Encrypted avatar files (`avatar_file`) are not decoded; those rooms use
   initials. Blurhash, galleries, video playback, image viewer and voice
   playback are still cards/thumbnails only.
4. `live-send` is off and unimplemented; sending, reactions, typing and
   receipts remain future work behind that feature.
5. Bridge management/relogin screens are not built; the rail shows state only.
6. Legacy passphrase stores remain on the slow KDF; only stores created by a
   new login use the fast raw key.
7. Inbox UTD previews are not refetched (the report's one-shot refetch is not
   wired); they update when a later event or timeline open retries keys.
8. Threads, permalinks, search-in-chat, notifications and tray are unchanged
   from the earlier shell.

---

# Accounts, provisioning, rich media and Chat Info (Phase 4, mock-verified)

Last updated: 2026-11-14
Agent: Phase 4 implementation agent (`crates/app` + `crates/core`)

Built and verified against `MockBackend` only. No live bridge login/logout, no
message/media/account-data writes were performed; the live account still has no
session. All new write paths (real provisioning, sending) stay behind the
default-off `live-send` feature.

## What is built

### Accounts screen (settings popout, `Ctrl+,` / rail gear)

```
crates/app/src/ui/accounts.rs
```

- A real settings popout window (`Settings` title, Esc closes) with the profile
  card and **Connected accounts grouped by network**. Each bridge login is its
  own row, so multi-login bridges (WhatsApp personal + old phone, Slack
  workspaces) stay distinct.
- Rows carry the remote profile name, username, avatar (matrix-sdk media or
  initials) and a state chip for the complete `com.beeper.bridge_state`
  vocabulary: `CONNECTED`/`RUNNING`, `CONNECTING`, `BACKFILLING`,
  `TRANSIENT_DISCONNECT`, `BAD_CREDENTIALS`, `LOGGED_OUT`, `UNKNOWN_ERROR`,
  `BRIDGE_UNREACHABLE` (plus `STARTING`/`UNCONFIGURED`). The tooltip keeps the
  raw state string.
- Bridge CTAs come from `user_action` (`RELOGIN` → **Reconnect**, `RESTART` →
  **Restart**, `OPEN_NATIVE` → **Open native app**), with state-derived
  fallbacks. Reconnect opens the provisioning wizard pre-bound to the existing
  `login_id` (`POST /v3/login/start/{flow}?login_id=…`).
- Inline inbox banner for the loudest account needing attention, with the same
  CTA, plus a dismiss button. Rail network icons switch to the red ✕ when the
  worst login for that network needs attention, and pending states animate the
  connecting treatment.

### Add / reconnect network wizard (generic bridgev2 step machine)

```
crates/core/src/provision.rs              steps, LoginSession, MockProvisioner,
                                          HTTP client behind live-send
crates/core/tests/provision.rs            step-machine tests
crates/core/tests/fixtures/provisioning/  one JSON fixture per step type
crates/app/src/ui/wizard.rs               renderer
```

- Flow list → `login/start` → the generic step loop:
  - `user_input` forms, typed fields (email/phone/2FA/password/text) with
    required-field validation.
  - `display_and_wait`: QR codes rendered natively by the small `qrcode` crate
    (no image dependency), pairing codes in large type with copy-to-clipboard,
    emoji verification, and 2 s polling for the next step.
  - `cookies`: explanation, per-cookie inputs and a “paste a Cookie header”
    parser; a visible **“Web login is not supported yet in this build — paste
    the cookies instead”** note because there is no embedded webview.
  - `complete` success screen (adds/refreshes the mock account) and error
    screens with Try again / Close.
  - cancel, back, and the 30-minute `FI.MAU.BRIDGE.LOGIN_TIMED_OUT` timeout with
    a live “expires in mm:ss” hint.
- Network priorities: WhatsApp (QR **and** phone-number pairing code), Signal
  (QR), Google Messages (QR), iMessage (Apple ID + password → 6-digit 2FA;
  Beeper's cloud iMessage bridge is an Apple-ID login, local bridges differ),
  Telegram (phone + code), Discord (QR), Slack (workspace form → cookies).
- The real HTTP client (`HttpProvisioner`) implements the documented routes and
  maps `FI.MAU.BRIDGE.TOO_MANY_LOGINS` / `LOGIN_CANCELLED` / `LOGIN_TIMED_OUT` /
  `LOGIN_ALREADY_FINISHED` / `M_NOT_FOUND`. It is compiled only with
  `live-send` (off by default) because starting a login writes to the account;
  `cargo check -p booplet-core --features live-send` passes.

### Rich media in the timeline

```
crates/app/src/ui/viewer.rs    viewer + gallery + video (GStreamer appsink)
crates/app/src/ui/voice.rs     single-active voice player (out-of-process)
crates/app/src/ui/blur.rs      blurhash placeholders
crates/app/src/media.rs        mock tone/video assets, audio staging, helper
```

- Image viewer overlay/window: fit/zoom (buttons, wheel, `+`/`-`, double-click),
  drag-pan, gallery filmstrip, arrow-key navigation, `Esc` closes. Full-size
  textures are requested only while it is open and removed from the shared
  cache on close.
- Galleries: consecutive image/video messages on the same day render as a
  2-up/2×2 grid in the timeline; clicking a cell opens the viewer at that item.
- Blurhash placeholders paint immediately while thumbnails/full images load
  (decoded at 36×27, negligible memory).
- Voice notes: play/pause, deterministic waveform, progress fill and scrubbing
  on the waveform, elapsed/total label, and a pause glyph while playing. Only
  one note is active. Decoding runs in a short-lived helper process
  (`booplet --voice-player <file>`) using gstreamer-rs `playbin`; when the
  note stops or the app exits the pipeline is set to `NULL` and the child exits,
  so GStreamer's registry/audio buffers never accumulate in the client.
- Video: thumbnail card plus playback in the viewer through GStreamer
  (`playbin` → `appsink` → Cairo frames), created only when a video page is
  opened and torn down with the window/page. Encrypted media still goes through
  matrix-sdk's `MediaSource::Encrypted` (thumbnails and full file staging);
  live audio/video downloads are staged under `/tmp/opencode/booplet`.
- `Backend` gained `media_file`, `request_media_file`, `participants`,
  `shared_media` and `provisioner`; live media full-file fetches reuse the
  existing matrix-sdk media cache, and the mock synthesises a 12 s WAV plus a
  VP8/WebM test clip once.

### Chat Info right panel

```
crates/app/src/ui/info.rs  (hosted in an AdwOverlaySplitView on the chat pane)
```

- `i` button in the chat header, or `Ctrl+I`, toggles a right sidebar with:
  network + account line; participants loaded lazily on idle (with
  “+ N other members”); shared media grid loaded lazily from the timeline with
  thumbnails and viewer opening; mute / pin / archive toggles.
- Toggles are **disabled with a “Read-only test build” tooltip on the live
  backend**; the mock updates its in-memory state. `Esc`/close hides the panel.

## Tests / checks

```
cargo test --workspace                    app 16 + core 33 + provisioning 8 passed
cargo test -p booplet-core --test provision  8 passed
cargo clippy --workspace --all-targets     no errors (pre-existing style warnings)
scripts/check-readonly.sh                  OK
cargo check -p booplet-core --features live-send   OK (real provisioner compiles)
```

New tests cover the provisioning machine end to end (fixture JSON for
user_input, QR, pairing code, cookies, complete, error), validation, back/cancel,
terminal behaviour and the 30-minute deadline, plus bridge-state → chip/CTA
mapping and account subtitle rules. Existing app tests still cover diffs,
previews, send status, per-message profiles, link previews and cache bounds.

## Screenshots

`docs/screenshots/phase4-*.png`, captured from this build under Hyprland
(`grim`, light + dark):

- `accounts-light/dark` — grouped accounts, full state chips, Reconnect CTA
- `wizard-qr-light/dark` — native WhatsApp QR + 30-minute expiry
- `wizard-pairing-light/dark` — WhatsApp pairing code + copy
- `wizard-cookies-light/dark` — cookies step with the no-webview notice
- `viewer-light/dark` — image viewer with gallery filmstrip and zoom fit
- `gallery-light/dark` — 2-up gallery grid in the timeline
- `chat-info-light/dark` — Chat Info panel with participants and shared media
- `voice-light/dark` — playing voice note: pause glyph, waveform progress,
  `0:02 / 0:12`

Dev hooks used for them (kept for future screenshots):
`BOOPLET_PREVIEW=accounts|wizard-whatsapp-qr|wizard-whatsapp-pair|wizard-cookies|
wizard-imessage-form|wizard-complete|viewer|gallery|info|voice|video|bench-media`.

## Measurements

`BOOPLET_MOCK=1 BOOPLET_PREVIEW=bench-media` (debug build, 1000-chat mock, chat
open, image viewer opened, voice note played, both closed):

| Stage | RSS |
|---|---|
| baseline (chat settled, no viewer/player) | **148,408 KB ≈ 145.0 MB** |
| after opening the viewer | 148,480 KB |
| while the voice note plays | 149,280 KB |
| peak (`VmHWM`) | 149,256 KB |
| 1.8 s after close + stop | **149,464 KB ≈ 146.0 MB** |

Net +1.1 MB (+0.7 %) over baseline: viewer textures are removed from the cache,
the video page was never created, and the voice pipeline exited with its helper
process. The earlier in-process implementation cost 74 MB that never returned,
which is why playback is out-of-process.

Verified separately: `--voice-player` reports positions (`pos 512 12000` for the
12 s mock tone) and exits on stdin EOF; the video page decodes and paints the
test clip without keeping GtkVideo/GStreamer in the photo path.

## Disk / build

- `target/` is now **8.6 GB** (includes gstreamer-rs + gstreamer-app and the
  `qrcode`/`blurhash` crates added this phase; shared with all crates).
- Root filesystem: **25 GB free (88 % used)** after the build.
- New devshell packages: `gst_all_1.gstreamer`, `gst-plugins-base`,
  `gst-plugins-good`, plus `GST_PLUGIN_SYSTEM_PATH_1_0` so runtime playback
  finds the plugins. Built only via `nix develop -c cargo …`.

## Open issues / next steps

1. **No live session yet**, so bridge state / provisioning / media downloads
   against the real account are unverified. The mock exercises every state and
   step type; the real HTTP client is feature-gated and untested live.
2. iMessage is assumed to be Beeper's cloud Apple-ID + 2FA flow. Local/on-device
   iMessage bridges use different provisioning (and may need a web login), which
   is not covered.
3. `webauthn` and `client_http` steps surface a clear “not supported in this
   build” error rather than being implemented.
4. Chat Info participants come from `Backend::participants`; the live backend
   returns an empty list until a room-member API is wired, so it shows the
   “member list appears after the room finishes syncing” empty state.
5. Shared media in Chat Info is built from the mock timeline; the live backend
   needs a room-media pagination pass before it can populate that grid.
6. Video playback uses GStreamer appsink (not `GtkVideo`) because the GtkVideo
   media backend in this environment aborted on teardown. It is created lazily
   and released per page, but a video session does keep GStreamer in-process
   while open (not part of the viewer+voice measurement above).
7. Account/notification per-account settings (sound, previews) and “delete
   account” remain UI-only toasts; nothing is sent to the live account.

---

# Live go/no-go — real account (2026-11-14, Phase 1 completion)

Agent: Phase 1 implementation agent. Account: `@jonmast:beeper.com`, device
`beeperlite_63748b78`. All probes/reports below are read-only.

## Headline: native Simplified Sliding Sync is incomplete on Beeper

Same access token, same homeserver (`https://matrix.beeper.com`), measured with
`booplet inspect` and raw probes:

| Probe | Result |
|---|---|
| `GET /_matrix/client/v3/joined_rooms` | **245** |
| `POST .../org.matrix.simplified_msc3575/sync` (range 0..20) | 200, `lists.probe.count = **12**` |
| `GET /_matrix/client/v3/sync` (filtered, timeout=0) | **245 joined**, `com.beeper.bridge_state` present |
| RoomListService / SSS | 12 Synapse rooms; the 233 `:beeper.local` hungryserv rooms are absent |

The 12 rooms are Synapse-backed shells ("Empty Room", "Note to self"); every
bridged chat lives on the per-user hungryserv and is invisible to native SSS on
this account. `whoami.hungryUrl` is `https://matrix.beeper.com`;
`hungryUrlDirect` is an IP URL with a self-signed certificate and is not usable
as a client base URL.

**Decision:** `booplet sync-report` now uses classic `/sync` by default. `--sss`
remains for comparison, and `--fresh` drops the stored classic token and forces
a full initial sync (local-only). **App impact:** `crates/app` still drives its
inbox from `RoomListService`/SSS, so a live app run would show only 12 rooms.
The classic-sync room-list fallback is the next required engineering task.

## Bugs fixed in this pass

1. **E2EE initialization / runtime-shutdown race.** `build_client` spawned
   device-key/backup/recovery setup tasks, then `booplet login` read state as
   `Unknown` and dropped the tokio runtime (`SqliteFailure OperationAborted`,
   failed `/versions`, "Couldn't setup and resume recovery"). Added
   `matrix::settle_e2ee()` (awaits `wait_for_e2ee_initialization_tasks`, waits
   for recovery/verification to leave `Unknown`, short backup steady wait) and
   call it from `booplet login`, `booplet status`, `booplet sync-report`, `booplet recover`, and the
   app's post-login recovery hint. States are now real: `recovery: Incomplete`,
   `device: Unverified` before the recovery code.
2. **Global account data parsing.** `Account::account_data_raw()` returns the
   event *content*, not a `{type, content}` envelope. Bridge state and `m.direct`
   were therefore always empty; `com.beeper.bridge_state` now comes from local
   account data (5 RUNNING bridges), and `m.direct` DM detection works.
3. **Room names.** Prefer `m.bridge.channel.displayname` (the bridge's remote
   chat/group name), then `m.room.name`; for DMs with no bridge name fall back to
   the human member's profile name instead of "X and 2 others". Verified names
   include "Family Group", "Cousins Group", Signal groups, "News Digest".
4. **Infrastructure hiding.** Added Beeper service-user detection
   (`@:beeper.local`), hid left-over "Empty Room" shells, and kept the management
   room rule. A bot-only bridged room that has a remote channel name (e.g. a
   WhatsApp channel) is **not** hidden.
5. **DM heuristic.** Some bridges omit `com.beeper.room_type.v2`; a bridged room
   with one human counterpart (plus bridge bot + self) is classified as a DM.
6. **Latest message.** Beeper's initial `/sync` returns exactly one event per
   room (often `com.beeper.room_features`), so `sync-report` now fetches a
   40-event backward history page for the 10 sampled rooms only
   (`GET /rooms/{id}/messages`, read-only) and picks the latest message-like
   event.
7. **Google Messages.** Normalise `gmessages-sms` / `gmessages-rcs` to
   `gmessages` (79 rooms; "Google Messages").
8. Incremental sync returning 0 new rooms no longer reports a false warning.

## Measurements (debug build, 245-room account)

| Metric | Cold (empty store) | Warm (cached) |
|---|---|---|
| Rooms cached at start | 0 | 245 |
| Cache ready | 0.10 s | 0.21 s |
| E2EE setup ready | 0.70 s | 0.59 s |
| First sync (full initial vs incremental) | **6.69 s** | **0.82 s** |
| Report total (incl. 10 history GETs) | **9.43 s** | **3.28 s** |
| Peak RSS | **123.2 MB** | **79.6 MB** |

Cold was measured with an empty `BOOPLET_DATA_DIR` and a full initial sync.
Because that temporary store used the same device ID as the main store,
matrix-sdk logged one duplicate one-time-key rejection during cold setup (the
server still held an OTK from the main store); it did not affect the sync or the
main store. Warm used the persisted classic sync token.

Classic `/sync` sends matrix-sdk's standard `set_presence=online` query
parameter. That is the only non-GET side effect of the report; no messages,
receipts, typing, edits, redactions or account-data content are written. Disk: `target/` **8.9 GB** (shared
with the GTK app), root filesystem **24 GB free (89 %)**. Memory is well inside
the 150 MB stretch target for this account size.

## Classification snapshot (final warm run)

- **245 joined** rooms (`REST /joined_rooms` also 245). Fractal's 923 rows include
  historical/left rooms from its cache, not current joins.
- Networks: Google Messages 79, LinkedIn 81, WhatsApp 31, Discord 16, Signal 13,
  unknown 19.
- Types: DM 199, group DM 11, group 29, space 6.
- Hidden 22: space 6, empty room 11, bridge-bot/service room 5. Visible 223.
- Inbox: archived **9** (raw 14; marked-unread precedence verified), low priority
  0, pinned 1, muted **0**, marked unread 0, unread rooms 6, unread messages 6.
- Bridge state source: `com.beeper.bridge_state` account data. All five bridges
  RUNNING, one CONNECTED login each: discordgo, gmessages, linkedin, signal,
  whatsapp (5 accounts).
- 19 rooms have no `m.bridge`; 16 are hidden system/empty rooms, 3 are native
  rooms (e.g. "Note to self").
- Sample: 10 real bridged inbox rooms; every latest message is **UTD**
  (`MissingMegolmSession`) before recovery, as expected. Bodies display
  `[m.room.encrypted]` until the recovery key is imported.

`mute=0` is truthful at the account-data level: across all rooms there are 0
`com.beeper.mute` events (`m.tag=4`, `inbox.done=15`, `m.marked_unread=126`).
Either this account has no mutes or Beeper stores them only in push rules; worth
a read-only cross-check against Beeper Desktop.

## Read-only confirmation

`scripts/check-readonly.sh` passes. The new diagnostics (`booplet inspect`,
`booplet inspect --rooms`), `/joined_rooms`, SSS/classic probes and the 10
`GET /rooms/{id}/messages` calls are all read-only. No messages, receipts,
typing, edits, redactions or account-data writes were made.

## Next

1. **User runs `booplet recover`** (interactive, hidden input). The session and device
   are valid; this imports cross-signing + the key-backup key and verifies the
   device. `booplet recover` now waits for the backup download to reach a steady state
   (up to 300 s) before exiting.
2. Re-run `booplet sync-report` (warm). The same 10 sample rows should change from
   `utd` to `decrypted` with real 40-char bodies; old history should decrypt.
3. Decide the app's room-list fallback: replace `RoomListService`/SSS with a
   classic-sync room list (Fractal-style), or keep SSS only for the 12 Synapse
   rooms and drive the inbox from classic sync.

---

# Classic-sync inbox — app integration (2026-11-14, integration agent)

Follow-up to the go/no-go above: the GTK app's live inbox no longer uses
`RoomListService`/Simplified Sliding Sync. It is driven by classic `/sync`
through a new reusable core module, so the 233 `:beeper.local` bridged rooms are
visible.

## What changed

### core: `crates/core/src/roomlist.rs`

- **`ClassicRoomList`** — classic `/sync` driver (`sync_stream`), 20-event room
  timelines, lazy-loaded members, `include_leave`, and
  `set_presence=offline` so a test build does not mark the real account online.
  Errors restart the stream with 1 s → 60 s exponential backoff. The sync token
  lives in the matrix-sdk store, so a warm start is incremental (measured 0.21 s
  and 0 new rooms).
- **`RoomListModel`** — pure diff engine: `Reset` once, then `Added` /
  `Updated` / `Removed` only for rows that changed. Ordering is pinned first,
  then latest event timestamp (Beeper semantics); archive/low-priority/hidden
  flags come from the existing `classify` + `inbox` logic.
- **Warm-start row cache** (`inbox-rows-v1.json`, 0600, atomic rename) — paints
  the inbox before any network or store round-trip. A store reconcile then
  merges cached previews/names into fresh rows (a partial store read never
  erases them).
- **Previews** — newest message-like event from the sync timeline (already
  decrypted by matrix-sdk), reaction/membership/bridge metadata skipped, edits
  use `m.new_content`, redactions show "Message deleted" only when they target
  the newest message. UTD rows carry a quiet state (the UI renders "Waiting for
  message keys"). Rows whose sync window has no message get a read-only
  `GET /rooms/{id}/messages` (40 events, concurrency 3) after the first batch:
  the first screen immediately, then the rest once. `preview_checked` is
  persisted, so each room is fetched at most once.
- **Accounts** — `com.beeper.bridge_state` and `m.direct` are parsed from each
  sync response's account data; the rail updates over the same channel.

### app: `crates/app/src/live`

- `MatrixBackend` starts `ClassicRoomList` after the session is ready. It paints
  the cached rows first, reconciles the store, then runs the sync loop.
- `live/rooms.rs` is now a thin adapter: it mirrors the GTK store order so
  `Remove` diffs can carry an index, and maps `RoomRow` → `ChatData` (network,
  preview text, unread/pin/mute/archive flags, member initials). No full
  rebuild per sync.
- `live/timeline.rs` no longer subscribes a sliding-sync room. matrix-sdk-ui's
  `TimelineBuilder` subscribes the event cache on demand, which is what feeds
  the open room's live timeline under classic sync.
- Downloaded media is decoded and downscaled to the requested display size
  (`image` crate, off the GTK thread). Beeper returns full-resolution images
  even for thumbnail requests; this cut live idle RSS by ~45 MB.
- `BOOPLET_APP_ID` overrides the GApplication id, so a live verification run can
  coexist with a mock instance on the same session bus. `BOOPLET_NO_AVATARS=1`
  remains as an RSS-bisection hook.

## Evidence (live account, read-only)

`booplet inbox-report` drives the same core code headlessly (no GTK). Warm run
(stored classic token, row cache present):

```
Rooms: 245 rows  214 visible inbox (223 not hidden)  22 hidden  9 archived
       0 low priority  1 pinned  6 unread
Previews (visible): 11 body  171 utd  32 missing (checked, no message-like event)
bridges: 5 bridges / 5 accounts [discord, gmessages, linkedin, signal, whatsapp
         all RUNNING] from com.beeper.bridge_state

Timings
  open session      0.21–0.35 s
  cache load        0.00 s   (245 rows) -> first paint 0.56–0.81 s
  store reconcile   0.75–1.14 s (0 changes)
  first sync        0.21–5.2 s (0–1 changes; 5 s test timeout)
  preview fill      0.8 s (0 changes; all rows already checked)
  total             3.4–7.8 s
Memory
  RSS               93–100 MB headless (no GTK)
```

Cold path, forced full initial sync (`booplet inbox-report --fresh`, local token reset):

```
first sync   8.98 s  (237 incremental row diffs on a 245-row model)
bridge_state account data present in the sync response: yes
RSS          133.4 MB peak (headless)
```

The 237 `Updated` rows were applied to the already-painted cached inbox; the
model was not rebuilt. A following warm run syncs in 0.2–5.2 s with 0 diffs.

Networks (Inbox section): Google Messages 79, LinkedIn 78, WhatsApp 27,
Discord 15, Signal 12, unknown 3. (`223 not hidden` matches the earlier
`sync-report` "visible 223": 214 inbox + 9 archived.)

Ten sample rows (top of the inbox; recovery is still pending, so most are UTD):

```
 1. <publication>        whatsapp   none       2 unread
 2. <contact A>          gmessages  utd
 3. <phone 1>            gmessages  none       1 unread
 4. <phone 2>            gmessages  utd
 5. <shortcode 1>        gmessages  plaintext  Message deleted
 6. <shortcode 2>        gmessages  plaintext  Message deleted
 7. <signal group>       signal     utd
 8. <phone 3>            gmessages  utd
 9. <phone 4>            gmessages  utd
10. <contact B>          linkedin   utd
```

(Contact names/numbers are redacted here; the live report prints them locally.)

`--preview-all` on the first run filled all 214 inbox previews in ~15 s
(11 decrypted/plaintext bodies, 171 UTD, 32 rooms with no message-like event).
Rows with no preview are WhatsApp channels/rooms whose only recent events are
bridge metadata.

**Open-room timeline without SSS**: `booplet inbox-report --timeline` builds a
matrix-sdk-ui `Timeline` for the newest sample room: **3 initial rows, 25 after
one back-page**. No receipts or typing are sent.

**GUI warm start** (`BOOPLET_STARTUP_TRACE=1`, real display, debug build):

```
session record loaded      202–208 ms
matrix client built        535–575 ms
inbox cache loaded (245)   543–589 ms
first inbox batch applied  563–608 ms   <- visible inbox, target < 1 s
```

**GUI RSS** (debug build, live account, 245 rooms): **217–220 MB after load,
219 MB after 2 min idle** (VmHWM 220 MB; RssAnon 76–77 MB, RssFile 140–144 MB). Mock
UI baseline on the same binary is 142 MB (RssAnon 44 MB / RssFile 98 MB), and
the headless core is ~95 MB. The file-backed part is dominated by the debug
binary's code pages (175 MB on disk) which the live matrix stack touches; the
data cost is the ~76 MB anonymous heap. The earlier 145 MB figure was a mock
run in the same debug build. Release-build RSS was not measured (disk).

## Diffs, not rebuilds

The only `Reset` is the warm-start cache (once). Subsequent syncs emit
`Added`/`Updated`/`Removed`: a warm incremental sync with no changes emits
**zero** diffs, and the preview fill emitted 23 `Updated` rows in one batch.
The GTK list model is spliced/set in place; indices come from the adapter's
mirror of the store order.

## Read-only confirmation

- `scripts/check-readonly.sh` passes.
- `/sync` uses `set_presence=offline`; preview fills are `GET
  /rooms/{id}/messages`; no receipts/typing/account-data writes.
- The CLI sets umask 0077; the row cache is 0600 and contains only local inbox
  metadata (names/previews) already present in the encrypted Matrix store.
- Live screenshots (if any) stay out of git via
  `docs/screenshots/live-*.png` in `.gitignore`.

## Tests

- `cargo test -p booplet-core --test roomlist` (11 fixture-driven tests):
  pinned/recency ordering, inbox filtering, incremental/idempotent upserts,
  cached-preview preservation, UTD replacement, name preservation, removals,
  preview parsing (text/media/voice/sticker/edit/redaction, skipped
  non-messages).
- `cargo test -p booplet-app --bins` covers the row→`ChatData` preview
  formatting (`You:`, DM body, group sender prefix, UTD placeholder).

## Compact side-window mode

Primary daily layout: Booplet tiled as a narrow, full-height window beside
another app. Implemented in `crates/app/src/ui/compact.rs` (layout, strip,
header, recent list, persistence) and `crates/app/src/switch.rs` (pure ordering
/ cycling logic + tests).

**Widths** (real `AdwBreakpoint`s on the window, so a tiled resize flips modes
live):

- **< 640 px** — compact: inbox and spacebar hidden, chat fills the window, the
  desktop title bar is replaced by a one-line compact header (avatar + network
  badge, name, unread-elsewhere pill, info). Desktop mode is unchanged.
- **< 420 px** — the 40 px icon strip is hidden; search, unread-jump and
  settings move into the header instead.
- **>= 640 px** — desktop layout unless compact is pinned.

**Icon strip** (40 px, only three controls): Ctrl+K search, unread-elsewhere
count (tap = jump to next unread), settings. It spans the window below the
one-line header.

**No chat open** — the chat stack shows an inline recent-chat list (not an
empty pane): live search entry, unread first then recent, name + network +
relative time, unread pills. The list header gains unread/settings buttons when
the strip is hidden. Esc toggles between the open chat and this list without
losing the chat.

**Switcher (Ctrl+K)** — full-width, full-height sheet in compact mode; rows have
no time column so names get the width, unread chats are listed first, arrow keys
move, Enter opens, Esc closes. Ranking was corrected after QA: **title matches
first, then group participants, then network** (typing "tess" now opens "Tess
Larsen" ahead of a group containing Tess); previews are not matched, because a
hit with no visible reason in the row is confusing. The overlay is driven from
the window key controller because the search entry's internal text widget
swallows Return.

**Cycling** — `Ctrl+Tab` / `Ctrl+Shift+Tab` walk a 4 s MRU cycling snapshot (so a
burst steps through chats instead of bouncing between two); `Alt+↓` / `Alt+↑`
walk unread chats newest-first, wrapping and skipping the current chat. The
strip/header badge pulses (CSS animation) when the unread-elsewhere count rises
while a chat is open.

**Timeline at narrow widths** — bubbles cap by viewport characters (derived from
the timeline scroller's logical width, not `window.width()`: at fractional
scale the latter can be physical), media scales with the pane (176–430 px),
voice/link/image cards shrink, sender names ellipsize with a tooltip, reactions
use a wrapping `GtkFlowBox`, and composer autogrow caps at 104 px (132 desktop).

**Compact header / composer** — single line (46 px), no subtitle; no window
controls anywhere in the compact shell (same as the desktop shell today, which
has none either). Composer stays pinned with the mock/read-only footer hidden.

**Remembered across restarts** — `$BOOPLET_DATA_DIR` (or
`$XDG_DATA_HOME/booplet`) `ui-state.json`: manual mode (`auto`/`compact`/
`wide`), last open chat (including an explicit "closed"), MRU, and last window
size. Chat opens are written debounced (350 ms) and on close. Manual toggle:
`Ctrl+Shift+M` or the compact menu; pinning compact from a desktop-size window
also requests a 420-wide window and restores the previous shape when unpinned.

**Verification** — 64 headless screenshots at 360x1000, 420x1000, 500x1200 and
600x1200, scale 1 and 1.5, light and dark, for each of: open chat, Ctrl+K sheet,
media/long-message chat, no chat open:
`docs/screenshots/compact-{size}-{theme}-{chat|switcher|rich|empty}-s{scale}.png`.
Mock compact idle RSS (debug, 400 chats, 500x1200): **110.5 MB** (RssAnon 44 MB),
7 threads.

**Desktop split** — the inbox pane is no longer proportional. `InboxPane` wraps
its content in a `FixedWidth` that caps minimum *and* natural width; the default
is 360 px, the shell adds a 6 px splitter, and the range is 260–480 px
(drag, wheel over the handle, double-click resets to 360). At 2560 px the pane
stays 360/480 instead of 1283. The old geometry thrash / Gtk-CRITICAL spam from
the attention banner driving the natural width is gone.

**Headless QA fixes** — the recent "Chats" pane now explicitly fills (hexpand/
vexpand + fill alignment) and mode/content swaps call `queue_resize`/`queue_draw`
so a broker resize cannot leave a stale 690x620 paint. Four compact↔desktop
resize cycles at 600x900 ↔ 1340x860 and a recent-pane toggle after resizing all
painted full-window in this build (the report's P1-1/P1-5 were not reproducible
after these changes; the remaining risk is compositor-side and needs a real
display check).

Notes / limits:

- Compact mode expects a tiling compositor (Hyprland) or fullscreen window; the
  app's title bar is hidden, so compositor keybinds handle close/move.
- Within compact, media/bubble caps re-derive on mode changes and chat opens;
  they do not re-flow on every pixel of a live resize between 420–640 px.
- Headless sway's virtual pointer fires `drag-begin` on the splitter but does not
  deliver drag-update motion, so the wheel-over-handle path is what QA can
  verify; the drag path is wired and should be checked on a real display.
- `BOOPLET_WINDOW_SIZE=WxH` and `BOOPLET_PREVIEW=compact|compact-switcher|
  compact-rich|compact-empty` are QA hooks (mock only for previews).
- Tests: `cargo test -p booplet-app --bin booplet-gtk` (8 new tests in
  `switch.rs`: fuzzy ranking, title-vs-member ranking, unread-first ordering,
  MRU wrap, unread wrap).
- Extra evidence shots: `inbox-360-1340.png`, `inbox-480-1340.png`,
  `inbox-360-2560.png`, `compact-500x1200-dark-switcher-tess.png`.



1. Preview fill is "first screen, then the rest once", not scroll-driven: the
   inbox has no viewport hook exposed to the backend. Each room is fetched at
   most once (`preview_checked` persisted), bounded concurrency 3. On a fresh
   store this is ~214 read-only GETs in ~15 s; later starts cost none.
2. Rooms whose recent events are only bridge metadata show a blank preview
   (32/214 here); Beeper Desktop may render its own placeholder.
3. The debug-build RSS is above the 150 MB stretch target (220 MB) but below the
   250 MB hard cap. A release build should cut the 144 MB of file-backed code
   pages substantially; measure when disk allows a release build.
4. Recovery is still pending, so 171/214 previews are UTD by design. After
   `booplet recover`, the same code will decrypt where keys exist; UTD rows keep the
   quiet placeholder.
5. `booplet recover` remains the next user step; the timeline/tick behaviour for
   read receipts is unchanged (tracking only, never sending).

---

# Emoji (SAS) self-verification — `booplet verify` (2026-11-14)

Agent: verification agent (`crates/core/src/verify.rs`, `crates/cli`).

The recovery-code path is blocked because the user cannot find the Beeper
recovery code. This adds the other standard way to unlock a new session: verify
it interactively against an already-verified device (Fractal 14.1 is logged in
and verified on this machine; the Beeper app may be available on the phone).
A successful self-verification makes matrix-sdk request the cross-signing
private keys and `m.megolm_backup.v1` over secret gossip automatically, then
enables the key backup and downloads room keys — no recovery code needed.

## What is built

### core: `crates/core/src/verify.rs`

- `run_verification(client, VerifyOptions, updates, decisions, cancel)` drives
  the whole flow without any UI dependency:
  - sends `UserIdentity::request_verification_with_methods([SasV1])` to all own
    devices (emoji only; no QR), and also accepts an incoming to-device
    `m.key.verification.request` (captured with a
    `ToDeviceKeyVerificationRequestEvent` handler + `get_verification_request`).
    If both sides start one, the incoming request wins; matrix-sdk cancels the
    duplicate pair.
  - runs a classic `/sync` loop (`set_presence=Offline`, 30 s long-poll) for the
    whole flow, so to-device events arrive and outgoing crypto requests are
    flushed. It is stopped and flushed once more before returning.
  - accepts the request (SAS only), starts/accepts SAS, exposes the seven emoji
    (symbol + English name) and decimals, takes Confirm/Mismatch/Cancel, then
    waits for `Done`.
  - after `Done`, subscribes to `room_keys_received_stream` before the backup
    download, waits for secret gossip (`recovery == Enabled`), the device
    signature to be accepted (`device_verification == Verified`), the backup to
    reach `Enabled`/quiet, and counts distinct `(room_id, session_id)` keys
    imported.
  - timeouts: request 180 s (then a hint + another 180 s), SAS 180 s,
    confirmation 300 s, secrets/backup 300 s. Ctrl+C is a clean cancel.
  - always finishes with `settle_e2ee()` plus a final `sync_once(timeout=0)`
    flush, so the CLI/app never exits while E2EE setup/backup tasks are in
    flight (the old sqlite/`Unknown` shutdown race). If a backup download is
    still running at cancellation time, it is given up to 60 s to finish.
- Pure, unit-tested pieces: `FlowState::action()` (request/SAS transition
  table), `render_emoji()`, `parse_match_answer()` (`[y/N]`, empty = no), and
  the instruction/hint text.

### CLI: `booplet verify [--timeout N] [--incoming]`

- Prints user/device/current states, then clear instructions; sends the request
  (default) or waits for one started elsewhere (`--incoming`).
- Shows the emoji one per line with the English name (plus decimals when the
  other device shows numbers) and asks `Do they match? [y/N]`.
- Prints the final states: device verified, cross-signing master/self/user
  signing, recovery, key backup, and the number of room keys imported.
- Ctrl+C cancels the verification and still performs the E2EE cleanup.
- On no response it prints `FRACTAL_HINT`, which was written against Fractal
  14.1's source (`/nix/store/...-source/src/account_settings/encryption_page`,
  `identity_verification_view/`): **avatar → Account Settings → Encryption →
  “Crypto Identity Incomplete” → Verify… → “Compare Emoji”**. Incoming requests
  from Fractal are accepted too, so this path works even when the outgoing
  request is not visible there.

## Read-only safety

`scripts/check-readonly.sh` now documents the verification exception and
asserts that verification uses to-device events only (no in-room
`MessageType::VerificationRequest`). The only writes are the same category as
login/recovery: `m.key.verification.*` to-device events between our own
devices, the own-device signature upload made by the cross-signing self-signing
key, and `m.secret.request`/`m.secret.send` gossip. Nothing targets a room; no
messages, receipts, typing, edits, redactions or account-data writes. Sync runs
with `set_presence=offline`.

## Tests / checks (this pass)

```
cargo test -p booplet-core --lib               62 passed (12 new verify tests)
cargo clippy -p booplet-core -p booplet-cli --all-targets   clean for new code
scripts/check-readonly.sh                          OK
booplet verify --help                                   shows the new command
booplet 0.1.0 / cargo build -p booplet-cli          OK
```

The live emoji comparison was **not** run by the agent (it needs the user to
compare emoji in Fractal); only `--help`, unit tests, compilation and the
read-only guard were exercised.

## User steps (exact)

1. Quit Booplet if it is running (it shares this encrypted store), keep
   Fractal open.
2. `cd /home/jon/beeper-lite && nix develop`
3. `booplet verify`
4. In Fractal 14.1: the request appears as **Login Request** under
   **Verifications** in the left sidebar → open it → **Verify**. The emoji then
   appear in both places.
5. Compare all seven emoji in the same order; type `y` + Enter in the terminal
   if they match (anything else / Enter means they do not match).
6. Wait for `Verification result`: device verified, cross-signing complete,
   key backup Enabled, room keys imported. Old messages should decrypt on the
   next `booplet inbox-report` / app start.

If Fractal shows nothing: run `booplet verify --incoming`, then start it from
Fractal (Account Settings → Encryption → Verify… → Compare Emoji). Keep the
terminal open; it accepts incoming requests.

## App API for the later in-app step

Do not wire it yet (the app is being edited concurrently). The intended API is:

```rust
let (tx, rx) = mpsc::unbounded_channel();       // VerifyUpdate -> UI
let (dtx, drx) = mpsc::channel(4);              // UI -> VerifyDecision
let (ctx, crx) = watch::channel(false);         // Cancel
tokio::spawn(run_verification(client, VerifyOptions::default(), tx, drx, crx));
```

`VerifyUpdate::Emoji { emojis, decimals }` is UI-ready (symbols + English names;
no matrix-sdk types leak), and `VerifyOutcome` carries the final states and the
imported-key count. An onboarding screen can render the list and send
`VerifyDecision::Confirm`/`Mismatch`/`Cancel`.

## Open issues

1. Real verification against Fractal/Beeper is unverified live (agent cannot
   compare emoji). The transition table, formatting and answer parsing are unit
   tested; the SDK calls are the documented 0.19.1 API.
2. Secret gossip is automatic in matrix-sdk 0.19 (`mark_identity_as_verified`
   → `request_missing_secrets`); there is no public “request secrets” API to
   call as a fallback. If the other device does not hold the secrets, the CLI
   reports cross-signing incomplete and `booplet recover` remains the fallback.
3. `booplet verify` must not run while Booplet is using the same store; stop the
   app first. Fractal has its own store and can stay open.
4. Starting a verification from both sides at once makes matrix-sdk cancel the
   duplicate pair; the CLI prefers the incoming request, but the easiest path
   is to let the CLI send it and only accept in Fractal.
5. Operational note: the session record in `org.freedesktop.secrets` is keyed
   only by application name, not by `BOOPLET_DATA_DIR`. A throwaway data dir
   therefore still opens the real account; do not use one for live smoke tests.
   A read-only `/keys/query` after the one accidental smoke run confirmed the
   server-side ed25519/curve25519 device keys still match the local store, and
   the verification request (if it was sent before the run was stopped) expired
   after the protocol timeout.

---

# Fix batch 1 — UI QA P0/P1 (mock backend)

Last updated: 2026-11-14
Agent: fix agent (batch 1). Scope: `crates/app` only (state, inbox, info, chat,
backend/mock model, accounts, spacebar). No live account access; `BOOPLET_MOCK=1`.

## P0

1. **Chat Info "Archive chat" abort (`RefCell already borrowed`)** — the switch
   `state_set` handler held a `current_chat.borrow()` guard while calling
   `archive()`, which takes `borrow_mut()`. Fixed at the root:
   - new `AppState::current_chat_snapshot()` clones the open chat and drops the
     guard before any callback (used by Chat Info, chat header, media cells);
   - the archive control is now an **action button** ("Archive" / "Move to
     Inbox"), so `refresh()` no longer emits an action while syncing state;
   - `archive()`/`unarchive()` are idempotent and never touch `current_chat`
     while a borrow is live. Mute/pin handlers were audited for the same
     borrow-across-callback pattern.
2. **Archived chat via `Ctrl+K` while Chat Info is open** — same root; the
   archived chat now opens normally, stays archived, and the panel refreshes to
   "Move to Inbox" without re-archiving or closing the pane.

## P1

3. **Archive is two-way.** Row hover action, middle-click, `Ctrl+E` and Chat
   Info all toggle archive/unarchive; the Archive space shows only the
   unarchive affordance (Inbox glyph), with correct tooltip/toast
   ("Moved … to Inbox"). `state.unarchive()` is no longer dead code.
4. **Empty Inbox/Archive.** The stack switches to the empty state on bind and on
   every space/filter change, not only on `items_changed` (an initially empty
   model emits no signal). Verified with `BOOPLET_MOCK_CHATS=0` in both spaces.
5. **Attention banner no longer inflates the pane.** The label uses
   `natural-wrap-mode: none` and the pane is pinned by a small fixed-width
   container (`inbox.rs`, min = natural = 360 px). Measured 360 px content at
   1340 (366 including the new 5 px splitter from compact mode), chat pane 907.
6. **Mock send persists.** `MockBackend::send` stores the message per chat
   (timeline store), updates the inbox preview ("You: …"), timestamp, unread,
   send status and moves the chat to the top of the recency sort. The stored
   `MessageObject` is shared with the UI, so delivered/read ticks survive
   reopening. `ChatSummary::modify` now emits a "changed" signal and bound rows
   refresh in place — `GtkListView` keeps a widget with its item across a
   re-sort, so model diffs alone left stale labels.
7. **Quick wins**
   - Chat Info network line no longer repeats the network (was
     "WhatsApp / WhatsApp · +1 …"); DMs no longer show "+ 1 other member";
     group counts are singular/plural correct.
   - Chat Info no longer requests a 300 px width and its shared media is a
     wrapping flow box: the "measure AdwBin … needs at least 300" /
     "Allocation width too small" Gtk warnings are gone (0 over 6 panel toggles
     plus 900↔1340 resizes; previously ~440 per session).
   - Account handles: only real handles get `@` (no `@jon@icloud.com`); phone
     accounts reuse the handset avatar logic (no `(5` initials).
   - Dark "Connected"/"Reconnect required" chips use palette-aware colours
     (`@bp_ok`/`@bp_warn`).
   - Rail badges no longer cap at `99+`; they now show the real count.
   - Muted chats show a single quiet grey dot instead of a count pill.
8. **Pin propagates (coordinator follow-up).** `toggle_pin` re-sorts
   immediately (`refresh_order`), so hover-pin and Chat Info "Pin to top" move
   the row into the pinned block and the bookmark glyph appears at once.
9. **Badge double-counting (coordinator follow-up).** Counts are partitioned
   per space (`network_inbox` / `network_archive` / `network_low`), and a
   network badge breaks down the **active** space badge, so the six network
   badges can never sum past the header count (mock 120 chats: header 41,
   10+3+15+7+5+1 = 41). Tooltips say "N unread in Inbox/Archive/Low priority".

## Tests / evidence

```
cargo test --workspace                    app 27 (4 ignored) + core 64 +
                                          provision 8 + roomlist 11 passed
cargo test -p booplet-app state::tests -- --ignored --test-threads=1
                                         4 passed (under a headless sway session)
scripts/check-readonly.sh                OK
```

New tests: `counts_partition_spaces_and_networks_without_double_counting`
(plain, badge arithmetic); `archive_toggle_round_trips_and_closes_the_open_chat`,
`opening_an_archived_chat_keeps_it_open_and_archived`,
`archive_is_idempotent_with_a_live_snapshot`, and
`pinning_moves_the_row_and_updates_the_glyph` (`#[gtk::test]`, marked ignored
because plain `cargo test` has no display; run under `scripts/qa`).
Backend tests: sent message persists, updates the inbox row and the shared tick.

Headless QA (`scripts/qa/session.sh`, mock, 1340×860 dark + light):
- P0-1: archived from Chat Info, app alive, panel closed, toast
  (`docs/screenshots/fix-batch1-chat-info-archive.png`).
- P0-2: archived chat opened from `Ctrl+K` with Chat Info open
  (`fix-batch1-archived-via-quick-switch.png`).
- Pin moves to the pinned block and shows the glyph
  (`fix-batch1-pin-propagates.png`); empty Inbox/Archive
  (`fix-batch1-empty-inbox.png`, `fix-batch1-empty-archive.png`); accounts
  polish (`fix-batch1-accounts-dark.png`).
- Gtk-CRITICAL: 1 per session, from **`compact.rs:1402`** — the same
  `EventControllerKey` is cloned and added to both the entry and the root
  (`gtk_widget_add_controller` assertion; compact-mode agent's file). Zero
  criticals/warnings from Chat Info, 0 allocation warnings in the runs above.

## Deferred / notes

- Chat Info still squeezes/clips at intermediate widths (~900 px) because
  `AdwOverlaySplitView` is inside the 360 px inbox layout; the overlay/splitter
  work is owned by the compact-mode agent (QA P2-1), not changed here.
- Sending to an archived chat does not move it back to the Inbox on activity
  (Beeper does); the mock keeps it archived. Not part of this batch.
- `style.css` has a `display: none` rule (compact composer foot) that GTK
  rejects at startup; compact-mode agent's CSS, left untouched.
- Inbox content is 360 px; the measured 366 includes the compact agent's 5 px
  splitter handle.

---

# Incident: clobbered device keys → fresh login required (2026-11-14, verification agent)

## Diagnosis (confirmed read-only)

`/keys/query` returns for device `beeperlite_63748b78`:

- server ed25519 `vFnYN+OmV76jjGxs9NEIW/hPmqkaop7LxtR06vO7DwY`
- local store ed25519 `y3iCMvXlDWEjlYXQgzAMNK3991Brfg/+d8vwmiNp2Ao`

The earlier throwaway-`BOOPLET_DATA_DIR` run opened the real session
(Secret Service was keyed only by app name), created a second Olm account for
the same device id and uploaded `vFnY…`. The local store later rejected the
incoming server update with `SigningKeyChanged` and kept `y3iC…`, which is why
an earlier `get_own_device()` comparison misleadingly matched: it read the
cached (old) key. Fractal sees `vFnY…`, while this client signs with `y3iC…`;
encrypted SAS events are addressed to `vFnY…` and cannot be decrypted here, so
verification reports "SAS started" and then appears stuck (the other side's
cancel/key event never arrives).

## Fixes

1. **Secret Service is scoped to the data dir** (`4c63b6d`): item attributes are
   `application`, `key`, `dir` (canonical data dir). Only the default data dir
   may adopt/delete a legacy unscoped record, so throwaway stores can never see
   the real session again. `57084ff` fixes the migration's legacy cleanup: it
   checks each item's attributes and skips anything carrying `dir`.
2. **`booplet verify` preflight** (`0b1b270`): compares the local ed25519 key with
   `/keys/query`; on mismatch it prints both keys and refuses to start, telling
   the user to log out/in instead of hanging.
3. **SAS UX** (`0b1b270`): "SAS started; waiting for Fractal…", a "still
   waiting (Ns; state)" line every 15 s, and cancellation reasons are surfaced.
4. **Store wipe** (`9c6daf7`): matrix-sdk 0.19 stores are directories, so the
   old `remove_file` never removed them; `remove_stores` now handles dirs and
   files (unit-tested). `booplet login` also removes a leftover store when there is
   no session record (`57084ff`), because the old passphrase is gone.
5. `booplet logout` now fails with an actionable message if the session cannot be
   opened (e.g. a running `booplet verify` holds the store) instead of silently
   deleting only the local record.

## State / recovery

The migration bug briefly deleted the legacy Secret Service item, so the old
store passphrase and access token are gone. That device was already unusable
(its server keys were replaced). `booplet logout` can no longer remove it
server-side; remove `beeperlite_63748b78` from Fractal → **Account Settings →
Sessions → Other Active Sessions** instead.

```console
# stop Booplet and any `booplet verify` first
cd /home/jon/beeper-lite
nix develop
booplet login          # wipes the leftover (now unreadable) store, new device id
booplet verify         # verify the new device with Fractal (emoji)
```

The device-key preflight in `booplet verify` verifies consistency before any
verification event is sent. A stale `Login Request` from the broken device can
be declined/ignored; the broken device should be signed out from Fractal.

---

# Follow-up: SAS start glare — Fractal spinner, no emoji (2026-11-14, verification agent)

`verify.log` (debug logging for `matrix_sdk_crypto::verification`) shows
Fractal (`MUGLMTYCLY`) did send `m.key.verification.start` for flow
`ff07d6dd…` with `m.sas.v1` (`short_authentication_string: ["decimal","emoji"]`).
To-device decryption was fine; the only warnings were unrelated room-event
UTDs and "no backup key".

The problem was **start glare**: after the request became `Ready`, both sides
started SAS. matrix-sdk logged "Started a new SAS verification, replacing an
already started one" and swapped the SAS object inside the request. `booplet verify`
had already captured the handle returned by its own `start_sas()`, and only
looked for a SAS while its handle was `None`, so it kept polling a stale
`Created` object and never accepted Fractal's `Started` flow. Fractal waited
for that accept (spinner); no keys were exchanged.

Fix (`71dc580`): re-read the SAS handle from the request's current
`Transitioned` state on every iteration, and accept whenever the SAS is
`Started` (a no-op once accepted; a SAS we started ourselves is `Created` and
needs no accept). The pure transition table and its test were updated.

Retry after Ctrl+C'ing the stuck `booplet verify` and dismissing/declining the stale
spinner in Fractal: `booplet verify`, then Verifications → Login Request → **Verify**
in Fractal. The terminal should move to the emoji within a second or two; type
`y`, and click **Match** in Fractal.

---

# Live sending — text messages + replies (`live-send`, 2026-11-15)

Agent: live-send implementation agent. Scope: `crates/core`, `crates/app/src/live`,
the `Backend` trait and the read-only guard. **No live-send build was run against
the real account and nothing was sent live**; every send path was exercised
against `matrix-sdk`'s `MatrixMockServer` (wiremock).

## What is built

Plain `m.room.message`/`m.text` and replies, behind the existing default-off
feature:

```console
nix develop -c cargo run -p booplet-app --features live-send
```

- `crates/app/src/live/send.rs` (compiled only under `live-send`) is the single
  place that calls matrix-sdk-ui's outgoing timeline API. Plain text goes through
  `Timeline::send`; replies go through `Timeline::send_reply`, which builds the
  canonical `m.relates_to.m.in_reply_to` relation. Both produce the timeline's
  own local echo (no hand-rolled optimistic bubble).
  - Note: ruma 0.35 (matrix-sdk 0.19) no longer prepends the legacy `> <@user>`
    body fallback; replies carry the spec relation only. Beeper's bridges read
    the relation.
- Ticks: the mapper now reads `EventSendState` for local echoes — `NotSentYet`
  → **sending**, `Sent` → the existing status path
  (`com.beeper.message_send_status` SUCCESS/PENDING/FAIL + receipts → sent /
  delivered / read), `SendingFailed` → **failed**.
- Retry: `Outgoing` (in `send.rs`) remembers the `SendHandle` behind each local
  echo (handle↔transaction-id pairing by body, either arrival order). A retry
  re-enables the room send queue (matrix-sdk disables it after any error) and
  calls `SendHandle::unwedge()`, which retries the same event in place — the
  failed bubble and its reply relation are preserved. `abort` + resubmit is the
  fallback when unwedge fails.
- `com.beeper.room_features`: new `crates/core/src/features.rs` parses `reply`
  and the (currently unused by bridges, accepted defensively) text level.
  `RoomRow` carries `can_send_text`/`can_reply`, the inbox adapter fills a
  per-room capability map, and `Backend::chat_caps(chat_id)` exposes it to the
  composer. Absent event = native room (text+replies); present event without a
  `reply` key = no replies; the live backend also rejects a send that the
  capabilities disallow.
- Sending never touches receipts or typing. matrix-sdk-ui only sends receipts
  through the explicit `send_single_receipt`/`mark_as_read` APIs (verified in
  matrix-sdk-ui 0.19.1: no automatic call from `send`); the timeline still uses
  `track_read_marker_and_receipts(AllEvents)` for observation only. The guard
  now asserts those APIs are absent everywhere and that send code is confined to
  the feature-gated module.
- Build indicator: a `live-send` build sets the GApplication name to
  `Booplet · live send` (the shell has no in-app title bar, so the window/
  compositor title is the indicator) and `Backend::live_badge()` returns
  `Some("live")` for a future header chip. The composer's read-only hint already
  disappears when `can_send()` is true.

## UI contract for the concurrent batch (not edited here)

`crates/app/src/ui` is owned by fix batch 2. To make live sending user-reachable
it needs these calls (all have defaults, so this is additive):

1. When the reply bar is shown, remember the target event id from
   `MessageObject.data().event_id`, then send with
   `backend.send_with_reply(&chat_id, &text, reply_event_id.as_deref())`.
2. If `backend.echoes_via_timeline()` is true (the live backend with
   `live-send`), do **not** append the returned `MessageObject` and skip the
   mock 550 ms delivered / auto-reply timers — the timeline diff carries the
   local echo and the status updates. The mock keeps the old behaviour.
3. In `retry_message`, call `backend.retry_send(&chat_id, msg)` first; when it
   returns true, skip the mock delivery timer.
4. On chat open (and after a row update), call
   `backend.chat_caps(&chat_id)`; disable the text composer when `.text` is
   false and the reply affordance when `.reply` is false.
5. Render `backend.live_badge()` next to the chat title/account name for the
   "live" chip, and the composer footer should say "Live account — sending
   enabled" instead of "Mock backend — nothing leaves this window" when
   `backend.is_live() && backend.can_send()`.

## Tests / checks

All send tests use `MatrixMockServer`; no real homeserver is contacted.

```console
nix develop -c cargo test -p booplet-app --features live-send live::send
# 4 passed: plain send (body/msgtype, no receipts/typing requests),
#           reply (m.relates_to.m.in_reply_to.event_id), failure + retry
#           (413 → failed echo → unwedge → second PUT), FIFO handle/echo pairing
nix develop -c cargo test -p booplet-app              # 29 passed, 5 ignored
nix develop -c cargo test -p booplet-core --lib       # 68 passed (4 new feature tests)
scripts/check-readonly.sh                                 # OK
nix develop -c cargo check -p booplet-app --features live-send   # OK
```

The mock tests assert that the recorded request list contains no
`/receipt/`, `/read_markers` or `/typing` requests around sends.

## Launching (user)

1. Make sure no other booplet/`booplet` process is using the store (SQLite +
   the encrypted state store are single-writer): quit the app, and check
   `pgrep -af 'booplet|booplet verify|booplet sync-report|booplet inbox-report'`.
2. `cd /home/jon/beeper-lite`
3. `nix develop -c cargo run -p booplet-app --features live-send`

The window title becomes `Booplet · live send`. Never run this build
headlessly or as a smoke test: it is the only build where typing + Enter sends
to the real account. Read receipts/typing stay off, and inbox writes (archive/
pin/etc.) remain disabled.

## Open issues

- Everything is mock-verified; the live network behaviour (per-network replies,
  bridge send-status timing) is unverified by design.
- Batch-2 UI wiring above is required before the feature is user-visible; until
  then `Backend::send_with_reply` is live but the composer still calls `send`.
- Disk: `target/` 9.0 GB, root filesystem 18 GB free (92 % used) after the
  `matrix-sdk-test`/wiremock dev-dependency build.

---

# Fix batch 2 — composer, message actions, live crash, media/inbox/compact (2026-11-14)

Agent: fix agent (batch 2). Scope: `crates/app` (composer, chat/timeline, viewer,
inbox, compact, model/state, mock backend) + `docs`. Mock backend only for
verification; the live account was not touched. Builds via
`nix develop -c cargo build -p booplet-app`.

## P0 — live crash: `RefCell already borrowed` (`model.rs:392`)

The user's live session aborted **when typing in the composer**. Cause: the new
per-chat draft preview did

```rust
if chat.data().preview != preview { chat.modify(|c| …) }   // guard held across modify
```

and `ChatSummary::modify` emits `changed`, whose row rebind re-enters
`ChatSummary::data()` → abort. Fixed at the root and in every copy of the shape:

- `ChatSummary::modify` drops the write guard in an explicit scope before
  emitting `changed`.
- `set_draft` / the debounced preview / `drop_draft` never hold a `ChatData`
  guard across `modify`; the inbox preview update is coalesced (one `changed`
  per 140 ms instead of one per keystroke). The composer's `on_draft` snapshots
  the chat id first (`&chat.data().id` was another guard-across-call).
- `apply_chat_updates` copies `chat_index` instead of borrowing it across the
  loop, and re-filters/re-sorts once on an idle callback (live sync sends 200+
  `Updated` rows in a burst).
- Chat Info mute/pin handlers and `toggle_archive` snapshot the flag before
  toggling.

Commit **d55cf10**. Regression tests: `changed_handlers_can_re_enter_modify`
(plain) and `drafts_and_batched_room_updates_do_not_reenter_chatdata`
(`#[gtk::test]`, run under the QA session).

## Composer (QA composer probe, coordinator list)

- **Input text invisible on some builds** (P1): the manual
  `set_height_request()` from inside `buffer::changed` is gone. The text view now
  lives in a `GtkScrolledWindow` with `propagate-natural-height` + a max content
  height (260 desktop / 104 compact ≈ spec §12 “~40 %”), and the overlay fills.
  Text, caret and placeholder verified at 1× and 2× with 1–12 lines.
- Clicking anywhere in the input row focuses the text view (GTK did not always
  focus the nested `GtkTextView` through overlay+scroller).
- **Reply bar wired** (`show_reply` had no callers): reply/edit bar with the
  sender + excerpt, × to cancel, **Esc** cancels. It is driven by the message
  actions below.
- **Emoji chooser** on the smiley (GtkEmojiChooser popover, inserts at the
  caret). **Attach** opens a file dialog and stages a removable attachment chip;
  disabled in the read-only build (nothing is ever uploaded).
- **Per-chat drafts** in `AppState::drafts`, mirrored to the inbox as
  `Draft: …` (debounced) and restored when switching back. Sending/editing
  drops the draft and restores/writes the preview.
- The dead “Enter to send” hint label was removed; the footer now says
  “Mock backend…”, “Read-only build…”, or (live-send builds) “Live account —
  sending enabled”.

## Message actions (QA P1-7 / timeline-rich P2-1/P2-3)

- **Hover toolbar** (React · Reply · ⋯) floats over the hovered row without
  changing row height. Reveal is driven by per-row motion + leave (GTK does not
  emit `enter` for rows inside a `GtkListView` on this GTK; motion/leave do).
- **Context menu** (right-click and long-press): quick emoji row, Reply, Copy
  text, Copy link/Open link (when the message has one), Edit/Delete for own
  messages, View source (event id, sender, time, delivery, reactions, reply,
  preview URL) in a small window.
- **Reaction pills toggle** your reaction; up to 4 pills + a `+N` chip that
  opens a popover listing every reaction (each row toggles).
- **Keyboard**: `Ctrl+Shift+R` replies to the last message, `Ctrl+Shift+↑/↓`
  moves a keyboard message selection (accent ring, scrolls into view), `↑` in
  an empty composer edits your last message (Enter saves, Esc restores the
  draft), and typing while a message label has focus is routed to the composer
  (clicking a message no longer leaves typing with nowhere to go).
- **Reply quote click** scrolls to and flashes the original (bounded mock
  pagination if it is older than the loaded page, toast otherwise).
- **Live safety**: all composing actions are gated on `backend.can_send()`
  (off unless the `live-send` feature is compiled in); disabled items carry the
  “Read-only build — …” tooltip. Copy/view-source stay available.

## Timeline rendering

- **Linkified URLs** in message text (Pango markup, escaped, accent/white
  underline per bubble side, pointer cursor, `gtk::UriLauncher`); link-preview
  cards are clickable, the card's URL line is underlined, and a preview without
  an OG image uses a text-only layout.
- **Grouping window**: runs break after a 5-minute gap (and every run tail shows
  a time).
- **Delivery ticks** are drawn, not glyph text: one check = sent, two = delivered
  (muted), two bright/blue = read (WhatsApp blue via the `whatsapp` CSS hook),
  three dots = sending, red “Retry” button = failed (click retries). The
  `.bp-bubble.own .bp-tick.failed` specificity bug is fixed; the ticks area
  carries `.bp-ticks.<network>.<state>` hooks for per-bridge styling.
- **Edits** show `… · edited` (recomputed on rebind), redactions render a quiet
  “Message deleted” row.
- **Sender-name colours** are tuned for AA contrast on the bubble surface in
  both themes (unit-tested against the palette).
- **Scroll to true bottom** after sending: the adjustment is pinned to
  `upper - page_size` for 10 frames so the new row is fully visible.
- **Mock back-pagination**: only the last 30 messages load; scrolling to the
  top pages back 30 at a time (anchor-preserving), toast at the beginning.

## Media viewer

- **Esc works without clicking first**: the window is modal, grabs focus and
  re-presents on the next frame; `+`/`-`/arrows work immediately after opening
  (verified: `195%` after three `+` presses with no click, Esc closes).
- **Zoom actually zooms**: `zoom`/`pan` are `Rc<Cell<…>>` shared with the draw
  closure (cloning a `Cell<f64>` had snapshotted the value). Wheel, `Ctrl+±`
  (plain `+`/`-`), buttons, drag-pan, double-click Fit ↔ 100 % (2× for
  synthetic mock tiles).

## Inbox / compact / cleanups

- Inbox uses `SingleSelection` (synced with the open chat); `Ctrl+0` focuses the
  list, Up/Down/PageUp/PageDown/Home/End move the cursor, Enter opens, and
  typing forwards to the composer. `.selected` is derived from the open chat and
  stale classes are cleared on the live rows.
- Visible `:focus-visible` rings (accent, not system blue) on inbox rows,
  switcher rows and buttons; the app defines `accent_color`/`accent_bg_color`
  from the app palette, so the light-theme Ctrl+K selection and focus rings are
  purple.
- Empty state updates for every space/filter/search change (not only on
  `items-changed`).
- The compact header shows the network name beside the title (and a tooltip with
  name · network · participants).
- Sending into an archived/low-priority chat moves it back to the Inbox
  (`note_activity`).
- **Gtk-CRITICAL count: 0** (fixed: compact switcher attached one
  `EventControllerKey` to two widgets; the `display: none` CSS rule is gone —
  the composer hides its footer in code).
- Mock data now includes edited messages, redactions, failed sends, 6-reaction
  messages, multi-reaction messages and image-less link previews.

## Live-send UI wiring (feature-gated; never built with the feature here)

- `start_reply` records the target event id and `send` calls
  `send_with_reply`. When `echoes_via_timeline()` is true the UI does not append
  the returned object and skips the mock delivered/auto-reply timers.
- `retry_message` calls `retry_send` first and skips the mock timer when it is
  handled.
- On open: `chat_caps()` disables the composer (`!caps.text`) and reply
  affordances (`!caps.reply`, tooltip) per `com.beeper.room_features`.
- `live_badge()` renders a small “live” pill next to the chat title.
- `cargo check -p booplet-app --features live-send` passes.

## Evidence / checks

```
cargo test --workspace                                 30 app (5 ignored) + 71 core
                                                       + 8 provision + 11 roomlist: all pass
cargo test -p booplet-app state::tests -- --ignored --test-threads=1   (QA session)
                                                       5 passed (incl. the new draft/batch test)
scripts/check-readonly.sh                              OK
cargo check -p booplet-app --features live-send    OK (not run live)
Gtk-CRITICAL                                          0 in every session above
```

Screenshots: `docs/screenshots/fix-batch2-*.png` (message actions, context menu,
edit composer, drafts, sent-at-bottom + Retry, reactions/links/edited, viewer
zoom, compact header, compact switcher accent, back-pagination, pin).

## Deferred / notes

- Hover/pill clicks are reliable on rows created/rebound for the visible window,
  but a few recycled rows in a long scrolled timeline can miss pointer events in
  the headless harness (GTK row recycling); the context menu and keyboard paths
  still work there. Needs one check on a real display.
- The viewer is still a separate window (P2-7 asks for an in-app overlay); focus
  works through modal+present, but a real compositor check is worthwhile.
- `Ctrl+0` is the new “focus the inbox list” shortcut (the spec did not name
  one).
- Wheel scroll step is untouched GTK (`GtkScrolledWindow`); the harness reports
  ~1 px per notch, which looks like a harness artefact.

---

# In-app sign-in, live-only builds, Booplet rename (2026-11-18)

Agent: docs update for `e41615e` and `0aed1b9`. No live build was run; the real
sign-in has not been exercised against a live account by any agent. The owner
tests it.

## In-app sign-in (`e41615e`)

- `ui-model::live_auth` ports the GTK flow onto `LiveBackend`: email → 6-digit
  code emailed by Beeper → Matrix login → recovery code to unlock encrypted
  messages, or **Skip for now**. A missing or broken stored session now reports
  `NeedsLogin` instead of failing `start()`.
- The Rune sign-in sheet drives `Backend::sign_in` with busy states, rejected
  codes, recovery after login and Skip; Enter in a field submits. Signing in
  replaces any stored session and its local stores.
- The session lives in the Keychain (macOS) / Secret Service (Linux). Emailed
  and recovery codes are never stored or logged. Recovery unlock can take a few
  minutes.
- The `booplet` CLI login is no longer needed for the app.
- Tests: `AuthRequest` Debug redaction, wiremock email/code steps, local checks;
  live wizard tests use a fake backend. Not run against the account.

## Live builds carry no mock data (`e41615e`)

- With `--features live` the backend is always live. There is no env var to
  switch it to mock. Mock fixtures, photos, the stream, add-account/network
  flows, QR and scenes are compiled out.
- Headless tooling flags (`--snap`, `--strip`, `--trace`, `--script`, `--scene`)
  refuse to run in a live build: "headless tooling runs need a non-live build",
  exit 2.
- The default non-live build is unchanged: mock data, all tooling, all tests. CI
  and the goldens use it.
- The release (`booplet-rune` / `Booplet.app`) is a `live,live-send` build.
  Linking chat networks (WhatsApp etc.) is not available in it yet.

## Rename (`0aed1b9`)

- beeper-lite is now Booplet: crates `booplet-*`, binaries `booplet`,
  `booplet-gtk`, `booplet-rune`, bundle `Booplet.app` (`com.booplet.rune`),
  `BOOPLET_*` env vars. `booplet` is the CLI (was `bl`).
- `core::migrate` moves the legacy data/cache dirs and copies the Keychain /
  Secret Service entry on first start. `APP_TYPE "beeper-lite"` is kept on
  purpose (sent to Beeper at login). ADR
  `docs/decisions/app-name.md` accepted.
- Docs updated: `docs/port/macos.md` §5–6 and gaps,
  `crates/ui-rune/README.md`, `docs/port/rune-port.md` §2/P4/P10,
  `docs/port/parity-audit.md` auth rows/probe 7.


---

# GTK app removed; Rune is the only UI (2026-11-21, booplet-e6y)

Agent: cleanup for booplet-e6y. No live build was run.

- Deleted `crates/app` (package `booplet-app`, binary `booplet-gtk`, GTK4 +
  libadwaita) and its workspace membership. `booplet-rune` is now the only
  desktop binary; `booplet` remains the CLI.
- `Cargo.lock` no longer resolves gtk4/glib/adwaita/gstreamer/qrcode/blurhash
  or the GTK app's other dependencies.
- `flake.nix`: dropped gtk4(+dev), libadwaita(+dev), adwaita-icon-theme,
  gobject-introspection and the GStreamer packages plus
  `GST_PLUGIN_SYSTEM_PATH`. Kept Rune's stack (wgpu/winit/fontconfig/vulkan/
  xkbcommon/wayland/ALSA), openSSL/sqlite, libheif (heic feature), beads/dolt.
- CI (`ui-rune.yml`): removed the `gtk` job, `booplet-app` from
  `cargo fmt --check`, and the GTK/GStreamer lines from the environment notes.
  Release CI was already Rune-only.
- Scripts: deleted the GTK-only headless-Wayland harness (`snapshot-bin.sh`,
  `session.sh`, `headless-session.sh`, `layout-responsive.sh`,
  `kill-leaked-portals.sh`, `pointerd.c`). `check-readonly.sh` keeps every Rune
  gate (and now checks receipt tracking on the live adapter); `lib.sh` keeps
  only the tools/sandbox helpers `rune-snap.sh` and `rune-idle.sh` need.
- `ui-model`: removed the comments that described the GTK app as a current
  consumer; the shared shapes and policies stay (Rune uses them).
- `ui-state.json` remains the same path so an upgrade keeps `last_chat` and the
  read floors; only the GTK-interop wording changed.
- Images and reports under `docs/qa/` from the GTK era are left as history, as
  are `docs/research/*` and `docs/decisions/*`.

---

# Reactions work in live-send builds (2026-11-21, booplet-lq9)

Agent: implementation for booplet-lq9. No live build was run; all transports
were tested against matrix-sdk's in-process mock homeserver.

- Policy change (repo owner): the `live-send` exception now covers the user's
  own reaction as well as text, replies and one attachment. `PLAN.md` and
  `scripts/check-readonly.sh` say so explicitly.
- Transport: `ui-model::live_send::react` calls `Timeline::toggle_reaction`, so
  a missing reaction sends one `m.reaction` with the `m.annotation` relation
  (target + emoji) and an existing own reaction redacts exactly that own
  reaction event. Raw `.redact(` stays forbidden everywhere, including the
  live-send module; the UI reaches it only through `Backend::react` and
  `ui-rune::send_live::submit_reaction`.
- UI: live-send builds restore quick reactions, React…, the emoji picker and
  clickable pills (own → remove, another's key → add the same key). The pill is
  optimistic; `BackendEvent::ReactionRejected` rolls it back and shows
  "Could not add/remove your reaction — try again". Live builds without
  `live-send` keep reaction controls hidden and pills read-only; mock builds
  are unchanged.
- Guard: `check-readonly.sh` allows `Timeline::toggle_reaction` only in
  `crates/ui-model/src/live_send.rs`, still fails for any raw redaction,
  reaction write, receipt, typing, edit or state write elsewhere, and gained a
  `--self-test` for those patterns.
- Tests: mock-server tests assert the PUT `/send/m.reaction/{txn}` annotation
  body and that toggling off issues one redaction of the own reaction event id;
  UI tests cover the live-send controls, the live-only hidden state and the
  optimistic rollback/toast.
