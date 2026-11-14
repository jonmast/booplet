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

`BEEPER_BENCH=1` runs the scroll measurement and prints the RSS line (the app
quits after it, useful for CI). `BEEPER_MOCK_CHATS=N` changes the dataset size;
`BEEPER_THEME=light|dark` forces a palette.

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
nix develop -c cargo build -p beeper-lite-app
nix develop -c ./target/debug/beeper-lite

# screenshot / measurement hooks
BEEPER_THEME=dark nix develop -c ./target/debug/beeper-lite
BEEPER_BENCH=1 nix develop -c ./target/debug/beeper-lite   # scroll + RSS line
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

1. **Core wiring**: implement `Backend` on top of `beeper-lite-core`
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
