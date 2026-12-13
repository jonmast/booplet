# Booplet architecture (Rune app)

This document describes how the code is put together and the rules for changing it. Where code
and document differ, the code is correct; fix the document. Product constraints are in
[`PLAN.md`](../PLAN.md), build commands in [`AGENTS.md`](../AGENTS.md), standing agent rules in
[`AGENT-RULES.md`](AGENT-RULES.md), progress and open limits in [`STATUS.md`](STATUS.md). Rune
is the only UI ([`decisions/ui-toolkit.md`](decisions/ui-toolkit.md)).

## 1. Crates and modules

```
crates/core       auth, session/secrets, sync, roomlist, room capabilities, inbox state, event cache, search index/text, emoji data, bridge contacts/resolve
crates/cli        the `booplet` CLI (login, diagnostics, inbox-report; see README)
crates/ui-model   plain, UI-agnostic view models, fixtures and backend adapters
crates/ui-rune    the Rune app (bin `booplet-rune`): one owner, one view function
vendor/rune       Rune, vendored at the rev in vendor/rune/REV plus the recorded local
                  patches in vendor/rune/local/ (see the ADR's "Bumping Rune")
```

### `crates/core/src`

| Module | Role |
|---|---|
| `api.rs` | api.beeper.com: the email-code login flow and `/whoami` |
| `session.rs`, `secrets.rs`, `secrets/` | the persisted session; secrets in the platform store (Secret Service / Keychain) or a 0600 file |
| `matrix.rs` | client construction, session restore, recovery-code unlock, logout |
| `store_migration.rs` | the one-time store-key migration (§5) |
| `migrate.rs` | one-time move from the pre-rename `beeper-lite` locations |
| `config.rs` | paths and defaults |
| `classify.rs`, `inbox.rs`, `bridges.rs` | room classification, Beeper inbox semantics, bridge inventory |
| `features.rs` | `com.beeper.room_features` parsing (§5) |
| `eventcache.rs` | durable `/sync` and event-cache seeding, shared by app and CLI |
| `roomlist/` | the classic `/sync` inbox: `mod.rs` (`RoomRow`, ordering/diffs), `preview.rs` (preview extraction, warm-preview fill), `cache.rs` (warm row cache), `classic.rs` (the `/sync` driver), `sync.rs` (sync loop and backoff), `avatars.rs` (avatar/name resolution), `tests.rs` |
| `search_index/` | the persistent local message index behind global search: `schema.rs` (SQL, schema, migrations), `crypto.rs` (row key and sealing), `tests.rs` |
| `search_text.rs` | the shared text matcher |
| `mentions.rs`, `emoji.rs` | `matrix.to` pill extraction; emoji data |
| `contacts.rs`, `provision.rs` | bridge provisioning reads (contacts, resolve); bridgev2 login step machine (mock wizard only) |
| `verify.rs`, `diagnose.rs`, `report.rs` | SAS self-verification; read-only E2EE and sync diagnostics for the CLI |

### `crates/ui-model/src`

| Module | Role |
|---|---|
| `model.rs` | `Chat`, `Msg`, `Network`, `Tick`, `Media`/`MediaSpec`, `LinkPreview`, `InboxFilter`, `AccountState`, `inbox_order` |
| `backend.rs` | the `Backend` trait and `BackendEvent`/`ChatDiff`: the one channel from the Matrix thread |
| `mock.rs` | the deterministic 1,000-chat account, timelines, older pages and the event stream |
| `mock_media.rs` | the mock's media path: a deterministic generated PNG per square avatar request, served as `BackendEvent::Media` |
| `seed.rs` | stable string hashing shared by fixtures and the live adapter (avatar colours) |
| `fuzzy.rs` | subsequence scoring for the Ctrl+K switcher |
| `cache.rs` | `BoundedCache` (entry LRU) and `WeightedCache` (byte-weighted LRU) for decoded media |
| `search_hits.rs` | hit shapes, the mock global index and hit merging by id |
| `new_chat.rs` | new-chat data: `Contact`/`ContactBook`/caps, contact avatars, matching, the contact/resolve/start seam |
| `forward.rs` | forwarding: the sanitized content copy, reply-fallback stripping, the target's capability gate |
| `favourite_order.rs` | `m.favourite` order arithmetic: sort key, midpoint plan, renormalisation |
| `search_history.rs` | the cancellable, incremental full-history `Walk` used by the find bar |
| `media_history.rs` | the bounded, resumable shared-media `Walk` behind Chat Info's grid |
| `global_search.rs` | the global search request/batch across the backend boundary (generation, needle, cursor) |
| `live_index.rs` | the live global-search indexer: startup pass, incremental updates, throttled `/messages` backfill |
| `live.rs` | the live adapter (feature `live`): session, roomlist, the `Backend` impl, the timeline configuration check, the gated write hand-offs |
| `live/` | `timeline.rs` (one open room: seeding, tail repair, item diffs), `decode.rs` (timeline item → `EventInput`), `rows.rs` (inbox publication), `diag.rs` (the opt-in `BOOPLET_TIMELINE_TRACE` line), `tests.rs` |
| `live_contacts.rs` | the new-chat read path (feature `live`) |
| `live_auth.rs` | in-app sign-in: email → code → session → recovery code or skip |
| `live_map.rs` | the one Matrix/Beeper event → `Msg` mapper |
| `live_diff.rs` | `TimelineWindow`: matrix-sdk-ui `VectorDiff`s → visible-row `TimelineChange`s |
| `live_media.rs` | thumbnails, originals and avatars through matrix-sdk's media cache; streamed originals |
| `live_write.rs` | the only account-write module (feature `live-write`) |

### `crates/ui-rune/src`

| Module | Role |
|---|---|
| `lib.rs` | crate rules and the clippy denies |
| `main.rs` | `AppSpec`, CLI flags (`--snap`/`--strip`/`--trace`/`--script`/`--scene`), wiring only |
| `app.rs` | `AppState`, `AppMsg`, `update()`: the single owner; layout constants (`WIDE_AT`); constructors and getters |
| `app/` | the `AppState` impl by capability: `read.rs`, `inbox.rs`, `timeline.rs`, `messages.rs`, `media.rs`, `compose.rs`, `shell.rs`, `backend.rs` (`BackendEvent` application), `poll.rs`, `accounts.rs`, `update.rs` (self-updater hooks), `tests.rs`, `live_tests.rs` |
| `input.rs` | app-level key handler and the per-frame poll |
| `shortcuts/` | `table.rs` (`ROWS`, the default chords), `keymap.rs` (remap overlay, capture, conflicts), `layers.rs` (Escape stack), `dispatch.rs`, `help.rs` (sheet rows, platform spelling), `tests.rs` |
| `help.rs` | the shortcut sheet, rendered from `ROWS` plus remaps |
| `keys.rs` | typed element-key newtypes |
| `anim.rs`, `motion.rs` | animation math; named transitions (§4) |
| `theme.rs` | palette, accents, type scale |
| `tooltip.rs` | the one tooltip for icon-only actions: delayed `El::help`, accessible name and tooltip from one string |
| `util.rs` | clock/day/preview formatting, pure in `(ts, now)` |
| `photos.rs`, `network_marks.rs` | procedural mock photos; network brand marks |
| `inbox_chrome.rs`, `inbox_row.rs` | inbox header, chips, favourites grid, empty states; one inbox row |
| `favourites.rs` | favourites drag state, keyboard reorder, gated order writes |
| `new_chat.rs`, `forward.rs` | New chat dialog state; forward picker state |
| `timeline_rows.rs` | row planning: sender runs, gaps, day dividers, galleries, reply targets |
| `timeline_bubble/` | one bubble: `mod.rs`, `body.rs` (text, quote, link card), `meta.rs` (time/edited/tick, upload ring), `action.rs`, `rows.rs` (redacted/notice/divider/sticker rows), `tests.rs` |
| `timeline_media.rs` | image/gallery/video/voice/sticker/file bubbles |
| `timeline_reactions.rs`, `timeline_scroll.rs`, `timeline_typing.rs` | reaction pills; the scrollbar (Rune has none); typing indicator |
| `timeline_menu.rs` | context menu, reaction picker, who-reacted, source sheet |
| `timeline_blurhash.rs`, `timeline_heic.rs` | blurhash placeholders; HEIF probe (libheif behind `heic`) |
| `unread_divider.rs` | the "New messages" divider (membership at load) |
| `file_save.rs` | Save of an attachment's original, streamed; card, menu and chords share one handler |
| `compose_mode.rs`, `emoji.rs`, `mention.rs` | reply/edit mode, staged attachment, length budget; emoji picker and `:shortcode:`; the `@` member picker |
| `attachment/` | the file-picker seam (`FilePicker`, `FakePicker`, the zenity/kdialog `SystemPicker`) |
| `write_live.rs` | the gated hand-offs to the live write path |
| `media_viewer.rs`, `media_cache.rs` | lightbox state; its texture LRU (entries *and* bytes) |
| `media_live/` | live-media planning: `plan.rs` (visible window, de-duplication), `state.rs` (`MediaState`, texture cache), `tests.rs` |
| `media_audio.rs`, `media_voice.rs`, `media_video.rs`, `media_sticker.rs`, `media_heic.rs`, `media_save.rs` | voice decode and sink seam; voice transport and waveform; video poster and external player; stickers; viewer HEIF; Save to Downloads, the `.part` sweep, PNG encoder |
| `info_panel.rs` | chat-info breakpoint, full roster, shared-media grid |
| `search_hits.rs`, `search_state/` | find-bar and global-search ranges; search state: `filters.rs`, `history.rs`, `state.rs`, `app.rs` |
| `notify.rs`, `notify_desktop.rs` | notification policy, the `Desktop` seam and withdrawal; the Linux D-Bus notifier |
| `read_policy.rs` | when a chat counts as read |
| `tray.rs`, `autostart.rs`, `window_frame.rs` | close to tray; the XDG autostart entry; the remembered window frame |
| `settings/` | `types.rs` (preferences, store ids), `store.rs` (versioned load/save/migrate), `tests.rs` |
| `update/` | macOS self-updater: `manifest.rs`/`install.rs` (pure, tested on Linux), `worker.rs` (feature `self-update`); see [`research/auto-update.md`](research/auto-update.md) |
| `wizard/`, `wizard_flows.rs`, `wizard_fields.rs`, `wizard_login.rs`, `wizard_qr.rs` | accounts surface, sign-in, add-account flows (mock only), field validation, the QR picture |
| `mac.rs` | macOS seams: menu bar, titlebar inset |
| `*_scenes.rs`, `timeline_fixtures.rs` | headless `--scene` entry points and fixtures |

`view/` holds the pure view functions: `mod.rs` (root, responsive shell, toasts), `inbox.rs`,
`row_menu.rs`, `timeline.rs`, `timeline_menu.rs`, `composer.rs`, `switcher.rs`, `lightbox.rs`,
`info.rs`, `search.rs`, `settings.rs`, `accounts.rs`, `wizard.rs`, `wizard_login.rs`,
`new_chat.rs`, `forward.rs` and `widgets.rs` (avatars, drawn icons, pills, chips).

### Tests

`crates/ui-rune/tests/` holds in-process tests on Rune's real `Runtime`, one file per area
(inbox, layout, keys, timeline, composer, media, search, notify, settings, tray, update,
keyboard, …), with fixtures in `tests/fixtures/`. `crates/ui-model/tests/` holds the live
mapping tests over recorded JSON and the `live-write` tests against `MatrixMockServer` on
loopback (`live_write.rs`, `new_chat_write.rs`).

## 2. State model

- **One owner:** `AppState`. Handlers and `poll` get `&mut AppState`; the view is a pure
  `&AppState -> El` function. No widget tree, no callbacks into widgets, no `RefCell` or other
  interior mutability in UI code. A re-entrant signal handler cannot be written.
- **Messages:** every mutation is an `AppMsg` variant applied by `AppState::update`. A new
  behaviour is a new variant plus one match arm, testable with `Tx::default()`.
- **No panics on UI paths:** `lib.rs` denies clippy `unwrap_used`/`expect_used`/`panic` outside
  tests. Lookups go by id and return `Option`; a missing id is a no-op and never acts on the
  wrong chat.
- **Typed keys:** Rune resolves `key()`, `Cx::layout()`, `scroll_*` and `matched()` by string, so
  a typo fails silently. Every key is a newtype in `keys.rs`, `tests/keys.rs` checks they resolve,
  and `scripts/qa/check-element-keys.sh` rejects literals.
- **Backend boundary:** `Backend` is a *source*; `take_events()` is the only channel from the
  Matrix thread. `AppSpec::setup` passes the window's `Waker` to `AppState::attach_waker`, which
  hands it to the backend and the image decoder. A sync event wakes the window; a window at rest
  asks for no frames.
- **Window lifetime:** Rune keeps the process (`keep_running`) and releases the GPU when the
  window closes. `AppState::closing` hides instead of quitting only when `close_to_tray` is on,
  a tray icon is registered and the StatusNotifier host probe succeeds (`tray.rs`); otherwise it
  quits, so the app cannot become unreachable. A hidden window still polls but renders nothing.
  `main` calls `rune::single_instance` before opening the store; a second launch (or
  `--reopen`) re-shows the running window.
- **Start on login:** the setting writes `~/.config/autostart/booplet.desktop`
  (`Exec=<launcher> --hidden`) marked `X-Booplet-Managed=true`; only a file with that marker is
  overwritten or removed. `--hidden`/`--start-minimized` makes `AppState::start_hidden` hide the
  window a frame after `on_ready`, and only under the three close-to-tray conditions, so without
  a tray host the app starts visible ([`research/dj1-autostart.md`](research/dj1-autostart.md)).
- **Builds and writes:** see PLAN.md "Builds and account writes" for what each build may do.
  Mechanics:
  - Every account write is in `ui-model/src/live_write.rs`, compiled only with `live-write`
    (`= ["live", "booplet-core/live-write", "booplet-ui-model/live-write"]`).
    `scripts/check-readonly.sh` enforces this shape.
  - The UI half: `AppState::can_write` is `cfg!(feature = "live-write") && backend.can_send()`,
    and every hand-off in `write_live.rs` compiles to `false` without the feature.
  - **Read markers** (`read_policy.rs`) are sent only while the reader is on the newest event of
    the chat on screen: a 0.75 s debounce once focus, visibility and scroll position agree, a
    monotonic per-chat marker, and `m.read.private` when "Send read receipts" is off.
  - Mute writes the Beeper account data *and* the room push rule, so other clients go quiet too.

## 3. Responsive shell

`WIDE_AT = SIDEBAR_MIN (320) + CHAT_MIN (380) = 700` (`app.rs`); `AppState::wide()` is
`width >= WIDE_AT`. The layout is re-derived from the width every frame. There is **no persisted
layout mode and no compact pin** (a stale pin once stranded the reader in compact mode). The
store keeps only the *window frame* (size, maximized, and position where the platform reports
one), which is not a layout mode.

- **Wide (≥ 700):** the sidebar mounts with `motion::presence_sidebar` beside the chat.
- **Compact (< 700):** a two-page stack. The inbox is the root page and the open chat covers it
  (`motion::compact_page_forward`). Back, Escape and Alt+Left return (`Layer::CompactChat`, the
  bottom of the Escape stack); Ctrl/⌘+0 returns and focuses the list. A resize across the
  breakpoint keeps the reader on the same page.
- **No icon rail.** Archive is the `Archived` chip; networks are chips with counts and a red dot
  for a disconnected account; search, new chat and settings are the header's three icon buttons
  (`InboxSearchKey`, `InboxNewChatKey`, `InboxSettingsKey`). The header's unread badge counts the
  current view (inbox on All, archive on Archive). The chips are one wrapping cluster
  (`filter_chips`). State chips carry no counts, because a count appearing would re-wrap the row
  and shift the list under the pointer (`an_archive_removal_does_not_snap_the_rows_below`).
  Network counts sit in a fixed-width slot. `tests/layout.rs` asserts no `rail` node exists.
- **Favourites** are pins. `inbox_chrome::favourites` draws up to nine in a wrap grid whose
  columns follow the pane width. Order is the `m.favourite` tag's `order` (unordered pins last,
  recency breaks ties). Dragging writes the midpoint of the new neighbours, or renormalises every
  pin when the gap is too small; Alt+arrow on a focused chip is the keyboard path
  ([`research/8af-favourites-order.md`](research/8af-favourites-order.md)).
- **Chat info** (`info_panel.rs`): above `INFO_WIDE_AT = WIDE_AT + INFO_W` it is a 300 pt dock the
  shell reserves; below, a sheet. Both are one element and `poll` moves its target one frame after
  a resize (`drawn_width`), so dock↔sheet animates. The `i` toggle sits in the conversation
  column, so it is not mounted on the compact inbox page.
- **Chat info's lists cover the whole chat.** Participants come from the backend's member store;
  when the joined count exceeds what lazy loading stored, opening the panel requests the full
  `/members` (`Backend::request_full_members`). A long roster is a `virtual_rows` list. Shared
  media is a bounded, resumable walk (`media_history.rs`): live pages `/messages` on its own task
  and sends one `MediaBatch` per request, the mock pumps one page per frame, and "Load more"
  resumes from the batch's continuation. The lightbox gallery is the walk's rows plus the
  timeline, so an old tile opens even when the timeline has not loaded it.
- **macOS titlebar:** the shell reads `Cx::chrome_insets` and mounts a 28 pt `.window_drag()`
  band. The inset is 0 on Linux, so goldens do not change.

## 4. Motion

- `anim.rs` owns the math: `Spring`, `Fade`, `slide`, `Presence`, `lerp_rect` (for `matched`),
  `origin_scale`, `scaled_offset`, `bounce`. Every function takes explicit `t`/`dt`; tests assert
  values at chosen times instead of sleeping.
- `motion.rs` names the transitions: `enter_pop`, `enter_smooth`, `presence_sidebar`,
  `compact_page_forward`/`_back`, `switcher_card`, `latest_pill`, `pop_in`, `picker_growth`,
  `overlay_fade`, `step_forward`/`step_back`, `sheet_rise`, `help_sheet`, `wait_pulse`,
  `typing_dot`, `history`, `info_panel`, `find_bar`.
- A call site is one or two lines (`.transition(motion::enter_pop())`, `.motion(tok::motion::POP)`).
  View code contains no easing curves.
- Lint invariants (`scripts/qa/rune-motion-lint.py` over a `--trace`): nothing animates outside
  the window, no run exceeds 1.2 s, and the trace ends with zero animating elements. Finite pulses
  (the QR wait) are bounded so the screen returns to zero frames.

## 5. Live backend

`ui-model/src/live.rs` (feature `live`):

1. loads the stored session and builds the Matrix client, or opens in-app sign-in (`live_auth`);
2. paints the inbox from the warm row cache, reconciles the local store, then runs
   `ClassicRoomList` and maps `RoomDiff` to `ChatDiff` (pinned-first order preserved);
3. opens **one** room timeline at a time. The first `TimelineReset` carries what the event cache
   holds before any history request, so a synced room paints at once. An empty cache is seeded
   from one read-only `/messages` page (`eventcache::seed_from_history`, which also provides the
   `prev_batch` token and avoids matrix-sdk's 3 s wait); a still-short pane back-paginates in the
   background. A read-only `/messages` tail probe rebuilds the cache when sync dropped the room's
   newest events (stale-tail repair);
4. calls `track_read_marker_and_receipts(AllEvents)` so read state is *observed*;
   `check-readonly.sh` requires the call;
5. applies matrix-sdk-ui diffs to `live_diff::TimelineWindow` and emits `TimelineChanges`. Only
   the first page and the stale-tail repair send a full list; `app` applies changes by
   splice/update/drain;
6. answers `request_older` with `paginate_backwards`.

Chat info's **Reload history** clears the local event cache and reseeds only this room. It is
local-only. It uses `clear_all_rooms` because matrix-sdk 0.19.1's `EventCache::forget_room` leaves
a state entry that breaks the next `EventCache::room()`; other rooms refill on their next open.

**Store key.** The generated store secret (32 random bytes as 64 hex chars) is passed to
matrix-sdk as a *raw key* (`SqliteStoreConfig::key`), so opening runs no KDF. A store without the
`store-key-v1` marker was opened with the same string as a *passphrase* (200 000 PBKDF2 rounds per
database per open, ~4.6 s to session-ready). `booplet_core::store_migration` re-encrypts each
database's `cipher` row from passphrase to raw key, one transaction per database; no value is
re-encrypted and the secret does not change. The marker is written only after a raw-key client
has opened the whole store, and a failed raw-key open restores the passphrase ciphers, so every
crash point leaves a store the next start can open
([`research/kz1-store-key-migration.md`](research/kz1-store-key-migration.md)).

**In-chat search (Ctrl+F)** covers the whole history. Rooms are encrypted, so there is no
server-side search. The find bar walks the decrypted history backwards with read-only
`/messages` (`ui-model::search_history::Walk`) on a cancellable task, streaming `HistoryBatch`es
until 200 hits or the room's first page, with progress and Stop in the bar. Hits merge **by
message id** with the loaded page's matches, so late batches never renumber the current hit. The
mock drives the same `Walk` one page per frame through `Backend::older`. A hit older than the
loaded page is reached with `Backend::request_context`: live opens an event-focused
(`TimelineFocus::Event`, `/context`) timeline, the UI shows a **Back to latest** banner and keeps
the composer read-only; the mock pages back instead. Escape (`Layer::Context`) returns to the
newest messages. **Ctrl+Shift+N** or the banner's **Newer** pages forward
(`Backend::request_newer`); `BackendEvent::TimelineEnd` retires it at the room's newest event.
In a context window the scroll pill reads **Newest here** and, pressed at the bottom, asks for
the next forward page.

**Global search (Ctrl+Shift+F).** Chats match by name and preview in memory. Messages come from
a local index (`core::search_index`) in its own SQLite file `<data_dir>/search-index.sqlite3`:
bodies and sender names are encrypted at rest (HKDF-SHA256 from the store key →
ChaCha20-Poly1305, AAD `room_id \0 event_id`); room/event ids, room names and millisecond
timestamps are plaintext for ranking and paging.
- A row is keyed `(room_id, event_id)`, so re-indexing is idempotent. An `m.replace` edit is
  written under the target id; a redaction deletes it. Delivery reports, membership notices, UTDs
  and empty bodies are not indexed, so global and find-bar hits obey the same predicate.
- Queries are newest first over a bounded scan (`DEFAULT_SCAN_CAP = 20 000`) with a keyset
  `(ts, event_id)` cursor behind **Search older messages**, served by the
  `messages_ts_event(ts, event_id)` index (schema v3; v1/v2 migrate in place). Only a key or
  owner mismatch rebuilds the file; it is a cache, never a source of truth.
- The filter row narrows both lists by network (`rooms.network`), DM/group (`rooms.is_dm`) and a
  time window (`messages.ts >= since`). These are plain `WHERE` terms, so filtering adds no
  decryption; only present clauses are in the SQL, so a window is an index range. The
  continuation repeats the request's filter snapshot. The window is anchored when the layer opens
  or a time chip is picked. Chip choices persist in `ui-settings.json` (`search`) as stable ids;
  only the relative time chip is stored. Chat rows use the same predicate on `Chat::ts`.
- The scan reuses one plaintext buffer, reads columns through `ValueRef`, and checks the
  allocation-free `search_text::contains` before building a snippet. At the 150 000-row cap a
  full miss costs ~85 ms; a matching term stops at the page limit in under 1 ms
  ([`research/2th-global-search-index.md`](research/2th-global-search-index.md) §9, with an
  `#[ignore]` bench).
- The live indexer (`live_index.rs`) indexes every joined room's event cache at startup,
  re-reads a room on `subscribe_to_room_generic_updates` (one-hour overlap for late decryption),
  and backfills one read-only `/messages` page per 250 ms in inbox order from the stored token,
  up to 20 000 messages per session. It starts after the inbox paints and never delays
  `SessionReady`. While the layer is open (`Backend::set_search_active`) backfill ticks pause
  (`BackfillGate`). `prune` enforces 365 days, 150 000 rows and 200 MB at startup and every 5 000
  backfilled messages. `Config::remove_stores` deletes the index on sign-out.
- A hit in the open chat merges under its loaded timeline by id; a click reuses the `/context`
  jump.

**Mapping:** `live_map.rs` handles per-message profiles (with `has_fallback` stripping),
`com.beeper.message_send_status` ticks, reactions with sender names, replies, `m.new_content`
edits, redactions, UTDs, stickers, membership notices, read markers, link previews (including
encrypted `og:image`) and media specs (encrypted files, thumbnails, aspect, blurhash). Mentions
come from `formatted_body`'s `matrix.to` anchors (`booplet_core::mentions::user_pills`) as byte
ranges on `body`, drawn as chips; one naming this account is highlighted. Tested over recorded
JSON in `ui-model/tests/live_mapping.rs`.

**Media requests and caches:**

- The timeline reports `on_visible_rows` to `AppState::media_window`. `MediaState` plans visible
  rows newest first plus about one viewport of look-ahead each side, with at most
  `MAX_INFLIGHT = 10` fetches; a visible row can take a prefetch's slot. Keys leaving the window
  are cancelled, a chat switch cancels all, and a failed key is not retried every frame.
- Every bubble picture is fetched at one size, `BUBBLE_PX = 720`, so request and paint always
  use the same key (per-caller sizes caused pictures that never drew).
- Decoded textures sit in a `WeightedCache` with an 8 MiB budget (`MEDIA_BYTES`) for off-screen
  pictures; visible ones are pinned. Entries are re-weighed when Rune reports the real decoded
  size, because a server may answer a thumbnail request with the original.
- Blobs arrive as `BackendEvent::Media`/`MediaFailed` and decode on Rune's `ImageCache` worker.
  The view paints through `AppState::{bubble_image, preview_image, avatar_image}`. Inbox avatars
  use the same pipeline.
- `live_media` fetches a thumbnail with fallback to the full file; `Fetch::ThumbnailOnly`
  (lightbox filmstrip) never falls back. Voice notes and files fetch the original (`Fetch::File`)
  only on play or Save.

**Streamed originals.** matrix-sdk 0.19.1 has no streaming download (`get_media_content` and
`get_media_file` return or build a `Vec<u8>`), which would hold a large attachment in RAM against
the 250 MB budget. So `live_media::stream_original` reads one HTTP GET through the SDK's
`reqwest::Client` chunk by chunk into a hidden part file in Downloads. An encrypted attachment's
ciphertext goes to a second part file that `AttachmentDecryptor` (SHA-256 checked at EOF)
decrypts file-to-file in 64 KiB pieces on a blocking task. Peak memory is one `SAVE_CHUNK`.
- `file_save.rs` drives it (`Backend::request_save_media`). `BackendEvent::SaveProgress`
  (throttled to 256 KiB) shows on the file card and in one replaced toast. Pressing Save again or
  **Cancel save** calls `Backend::cancel_save`; a `Drop` guard removes part files on abort, error
  or hash mismatch.
- A killed process cannot run the guard, so `AppState::app` sweeps Downloads once before the
  window exists: only a hidden `.part`/`.part.enc` file with the exact `media_save::partial_path`
  name, older than an hour and not owned by a save in flight, is removed.
- Interrupted downloads restart rather than resume: Range is optional on Matrix media, and a
  resumed prefix would need its length persisted and its hash rechecked.
- `media_save::adopt` renames into the next free `unique_path`, so nothing is overwritten. A mock
  row has no blob and says so.

**Room capabilities (`com.beeper.room_features`).** `booplet_core::features` parses the bridgev2
`RoomFeatures` content (`reply`, `edit`/`edit_max_age`, `delete`/`delete_max_age`, `reaction`,
`typing_notifications`, the per-msgtype `file` map with its `caption` level, `formatting`) on the
five-value scale: `-2` rejected, `-1` dropped, `0` unsupported, `1` partial, `2` full. Only a
level above zero is offered. An absent top-level entry is `0`, an absent `file` entry is `-2`,
and no event at all means a native room where everything is supported. `RoomRow` and `Chat`
carry the result, so every surface reads one value. The UI greys out (never hides) an
unsupported action with the reason in its label; `AppState::caps` and the `*_block` helpers are
the one gate, and handlers refuse with the same sentence. `live_write` re-reads the event before
every write and refuses independently.

**Bridge contacts and starting a DM.** The inbox's `+` opens the New chat dialog. Contacts come
from the bridge's provisioning API, not Matrix: `core::contacts` reads `/v3/capabilities`,
`/v3/contacts` and `/v3/resolve_identifier`. `live_contacts.rs` builds the target from the
account's bridge id plus `BEEPER_PROVISION_BASE[_<BRIDGE>]`, the session token and `?user_id=`
([`research/k6o-new-chat.md`](research/k6o-new-chat.md) §4). The host is configuration because
matrix.beeper.com does not proxy `/_matrix/provision`.
- A contact with a `dm_room_mxid` opens that room. `POST /v3/create_dm` is the one write
  (`live_write::create_dm`); `check-readonly.sh` refuses provisioning create calls elsewhere.
- `/v3/contacts` carries each ghost's `avatar_url`; `ProvisionedContact::avatar_mxc` keeps it
  only when it is an `mxc://` URI. `MediaState::plan_contact_avatars` plans one square fetch per
  visible row at `view::new_chat::ROW_AVATAR_PT` through the shared cache; others keep seeded
  initials.
- The mock has per-network contacts (half linked to existing DMs), a read-only variant, and
  `mock_media` avatars. The last contact book per account stays in `AppState` and paints while a
  fresh answer arrives.

**Writes (`live-write`).** `live_write.rs` is the only file that may name the SDK's mutating
APIs. Its surface: `send_text`, `send_reply`, `send_outgoing` (text with mention pills),
`send_attachment` (`Upload`: file or pasted PNG, caption, optional reply, the UI's transaction
id), `forward`, `react` (`Timeline::toggle_reaction`), `edit_message`, `redact_message` (own
messages only), `mark_read` (receipt + `m.fully_read`), `set_typing`, the inbox writers
(`set_archived`, `set_pinned`, `set_favourite_order`, `set_low_priority`, `set_muted`,
`set_marked_unread`), `leave_room`, `create_dm`, `resume_pending_sends` and `retry`.
- matrix-sdk-ui's timeline owns the local echo; there is no second UI echo. `Outbox` maps
  transaction ids to `SendHandle`s, bounded at 64, and is rebuilt from the timeline's echoes.
  `retry` unwedges the *same* queued event (same transaction id, no second upload).
- The SDK's send queue is durable in the state store. `resume_pending_sends` at session start
  delivers what a previous run queued; a failed send reopens as a failed echo in its chat.
- Mentions: when the room advertises `formatting.user_link`, a send carries `formatted_body`
  (`matrix.to` anchors) plus `m.mentions.user_ids`; otherwise only the plain body, which is all
  GMessages reads ([`research/ifp-mentions.md`](research/ifp-mentions.md)). Text, captions,
  edits and the retry fallback all take an `Outgoing` and build text through one
  `outgoing_text` helper, so the paths cannot drift.
- `SendRejected`/`AttachmentRejected` return the draft or staged row when the queue refuses
  before an echo exists. `send_attachment` checks `load_or_fetch_max_upload_size()` before any
  bytes leave and refuses a media type the room does not list. When the type's `caption` level is
  unsupported it sends the file without an MSC2530 caption and the caption as a following
  `m.text` in the same queue (gmessages RCS sets `file."m.image".caption = -2`, and bridgev2
  rejects that shape).
- `Tick::Sending` maps `NotSentYet` and Beeper `PENDING`; `merge_tick` never moves a tick
  backwards.
- Tests use `MatrixMockServer` on loopback (`ui-model/tests/live_write.rs`). The user's live
  recipe is `docs/qa/rune-live-attach.md`.

**Forwarding.** **Forward** opens a picker of joined chats (recent first, filtered by name) and
sends a *copy*: `ui_model::forward` strips `m.relates_to`, `m.new_content` and the legacy reply
fallback (`> ` lines and `<mx-reply>`), keeping the rest verbatim. The copy reuses the source's
`url`/`file`, so media is not downloaded or re-uploaded. A target that cannot accept the msgtype,
or rejects its caption at `-2`, stays visible but greyed with the reason; pressing it toasts the
same sentence. **Space** checks a row, **Ctrl+Enter** or **Send to N** sends one copy per
target; a checked chat stays checked when a filter hides it, and a partial failure names the
failed targets. `live_write::forward` re-reads the target's features and posts one `send_raw`
`m.room.message`/`m.sticker`, so unknown fields travel untouched and encrypted rooms still
encrypt. A read-only build greys Forward ("This build cannot send"); the mock keeps a local copy
([`research/njt-forward.md`](research/njt-forward.md)).

**Arrivals and notifications.** The live backend publishes inbox *diffs*, so arrival is detected
where a row is rebuilt: `ClassicRoomList::handle_response` compares each new `RoomRow.ts_ms` (the
newest *real* message) with the old row and emits `RoomListEvent::Arrived` after the batch's
diffs; `live.rs` forwards it as `BackendEvent::Arrived`, so the UI row is already current.
- Quiet by construction: `arrival_from` ignores our own echo from another device, a redacted
  newest message, hidden rooms and spaces. The sync loop drops the first response of every
  sync-stream generation (cold start, warm start, reconnect) and anything older than going live.
  Cache/store/preview passes never produce arrivals.
- `AppState::notify_arrival` builds `notify::Incoming`; `notify::policy_from` reads the
  Notifications settings (enable, previews, sound, mentions-only, per-account) on every decision
  (`AppState::policy_for`). The open chat counts as on screen only while the window has focus.
- Delivery on live Linux is `notify_desktop::SystemDesktop`: the XDG portal (whose
  `ActionInvoked` carries the activation token `AppHandle::activate` needs) with
  `org.freedesktop.Notifications` as fallback, one thread and bus connection, per-chat
  replacement, and a click queue `poll` drains to select the chat and show the window. A click
  writes nothing to the account.
- A chat's notification is withdrawn when it is opened, read here, read on another client, or
  when the window regains focus on it.

**Persistence:** `ui-state.json` holds `last_chat` (`BOOPLET_UI_STATE` overrides the path).
`ui-settings.json` (`settings::STORE_VERSION = 4`) holds appearance, notification and privacy
preferences, the 24-entry MRU (`recent`), the search chips, the key remaps (`shortcuts`), the
window frame, `start_on_login` and the update auto-check. A field added with `#[serde(default)]` (like `shortcuts`
and `start_on_login`) needs no version bump. A corrupt store resets, is kept as `.corrupt`, and shows a banner. Older versions
migrate; a newer version is never overwritten. Fixtures and headless runs open **no** store.

## 6. Media (why the viewer is the way it is)

- **Lightbox state:** `media_viewer::Viewer` owns the gallery, index, zoom/pan, textures and saved
  path. `AppState.lightbox` mirrors the current item's id, so the bubble's `matched` slot and the
  Escape table read one value. The picture keeps `MatchedPhotoKey(message id)` in bubble and
  overlay, so it flies in and out, including from a gallery cell. Zoom is `El::scale`, pan is
  `El::offset`, clamped in the view; the stage clips so a zoomed picture cannot cover the header.
- **Textures:** the viewer requests `view:`-prefixed blobs at `VIEW_PX = 1280` into its own
  `media_cache::TextureCache` (6 entries **and** 48 MB), cleared on close. The filmstrip reuses a
  resident bubble texture or requests `view:thumb:<mxc>:112` into an 8 MiB cache.
- **Voice:** `media_audio` decodes in pure Rust (`symphonia` for Ogg/Vorbis, MP3, AAC, WAV, FLAC;
  `opuscule` for Opus), synchronously (~20 ms for a first note in release). Notes over 30 minutes
  (`MAX_SECONDS`) are refused from the header. The sink is `cpal` on **Linux only**, built on
  first play; **macOS voice notes are silent**. `FakeSink` is used in tests and headless runs. A
  live note requests its original as an `audio:` key.
- **Video:** no in-process decoder (GStreamer is ruled out). The lightbox shows the poster
  (thumbnail or blurhash), length, **Save…**, and **Open in player** once bytes are here
  (`media_video::ExternalPlayer`: `xdg-open` on a staged copy in the app's temp folder, one file
  per key, swept after ten minutes). A saved clip also goes to `rune::Player`, which plays in
  place on macOS/Windows and reports `Failed` on Linux.
- **Save:** writes `beeper-<kind>-<id>.<ext>` into Downloads, never overwriting. No portal, no
  dialog. `media_save_dir` is `None` in fixtures, so tests cannot write to the developer's folder.
- **HEIC:** decoded through libheif only with `--features heic` (on in release builds); otherwise
  a labelled, blurhash-tinted placeholder.
- **Desktop seams:** the file picker, audio sink and external player are traits with fakes. Real
  implementations panic if constructed under the test harness.
- **Known limits:** zoom is buttons/keys only (Rune has no wheel handler on a plain element). A
  narrow window shows a window of filmstrip thumbs with an "N more" chip. Animated (Lottie)
  stickers fall back to the labelled card.

## 7. Keyboard and layers

- `shortcuts::ROWS` is the only place a *default* chord is written, as Rune `Keybind` literals
  (`mod+k` is ⌘ on macOS, Ctrl elsewhere). The help sheet, the search row's keycap and
  `mac::MENU` read the same rows. ⌘/Ctrl+1…9 open the Nth chat of the filter; there are
  deliberately no network-filter chords. `tests/keys_shortcuts.rs` presses every chord on both
  mappings, and `no_chord_is_bound_twice_where_both_rows_apply` catches shadowing.
- **Remapping** (Settings → Shortcuts): each row has a typed `ShortcutId`; the store keeps
  `[{id, keys}]`. An unknown id, an unparsable chord or a chord without a modifier is dropped
  with a log line; one bad entry never resets the file. **Change** captures one bindable chord
  (Ctrl/⌘/Alt or a function key; a bare letter is typing). `shortcuts::conflict` refuses a chord
  that another simultaneously active row owns and names it. **Reset**/**Reset all** restore
  defaults. Dispatch, help and keycaps read the `Keymap` overlay, so the shown chord is the one
  that fires. Field-owned chords have no Change box. Escape closes the sheet (and any capture);
  **Cancel** stops a capture only.
- **Focus is visible and Tab follows layout.** `view::view` sets `Cx::focus_ring` and
  `Cx::web_focus`; `mac::run` sets `App::tab_visits_controls(true)`, so every pressable control
  with a real role is a Tab stop in document order. `Tip::button()` names an icon-only control
  once. Hover-only controls rest at zero group opacity, which Rune treats as unreachable. Inbox
  rows are `tab_index(-1)` (one stop for the list; arrows walk rows). Controls that show focus
  their own way keep `no_focus_ring`. `tests/keyboard.rs` checks modal focus trapping and that
  every Tab stop has a name.
- **Chat and message chords.** The inbox list owns **Menu**/**Shift+F10** in its `on_key` (Rune
  routes a focused control's keys first), opening `view/row_menu.rs`: Open, Archive, Pin, Mute,
  Mark unread. **Ctrl+U** opens the newest unread, **Ctrl+Shift+U** marks the open chat unread,
  **Ctrl+Shift+E** archives every read chat (pinned stay). In the timeline **Ctrl+Shift+↑/↓** move
  the message selection (the pinned action bar is the cursor) without taking focus from the
  composer; on the selected message **Ctrl+Shift+M** opens its menu, **Ctrl+Shift+R** replies (else
  to the newest), **Ctrl+Shift+C** copies, **Ctrl+Shift+O** opens media or plays a voice note,
  **Ctrl+Shift+S** saves the original (via `file_save.rs`), **Ctrl+Shift+H** opens the first link.
  **Ctrl+Shift+T** flips light/dark. Hover action bars, pictures, reaction pills and file/voice
  controls are not Tab stops; their keyboard path is the selection plus these chords. A voice
  note's waveform is the exception: a slider (`El::on_step`/`on_step_limit`) where arrows seek one
  bar, Page keys ten, Home/End the ends.
- **Escape is one stack:** `shortcuts::layers(&state)` lists open layers bottom to top
  (`CompactChat`, `Context`, `ComposerMode`, `Completion`, `AttachMenu`, `Picker`, `MessageMenu`,
  `ReactionPicker`, `Reactors`, `Find`, `Info`, `GlobalSearch`, `Switcher`, `NewChat`, `Forward`,
  `Lightbox`, `Settings`, `Wizard`, `Source`, `Help`). `top_layer` alone decides what Escape
  closes, one layer per press. A new overlay is added to this enum instead of handling Escape
  itself. `Context` and `CompactChat` are the conversation, not modals, so they do not swallow
  global chords.
- Composer chords (⌘Z/A/C/V, Shift+Enter, Tab) stay in the field. `composer::input_key` calls
  `shortcuts::on_input_key` first, so only app chords escape the field.

## 8. Running and verifying

Run inside `nix develop` from the repo root. The test, clippy and read-only gates are in
[`AGENTS.md`](../AGENTS.md); disk and live-process rules in [`AGENT-RULES.md`](AGENT-RULES.md).
Snapshot and motion tooling:

```sh
scripts/qa/check-rune-pin.sh                # vendored Rune integrity + pin
scripts/qa/rune-snap.sh                     # build + golden matrix + scenes + motion lint
scripts/qa/rune-snap-strict.sh              # fail if docs/qa/rune differs from the goldens
scripts/qa/rune-idle.sh 60                  # idle CPU of a real window in a private headless sway

# one frame at a virtual time, no window
target/debug/booplet-rune --snap out.png --size 400x900 --scale 2 --theme dark --at 0.4
target/debug/booplet-rune --snap shot.png --size 1000x800 --scene switcher --at 0.2
target/debug/booplet-rune --strip sheet.png --script scripts/qa/rune-motion.json --every 4
target/debug/booplet-rune --trace out.jsonl --script scripts/qa/rune-motion.json --duration 4.5
python3 scripts/qa/rune-motion-lint.py out.jsonl --width 1000 --height 800

# live, read-only: one live process at a time
mkdir -p /tmp/blqa && flock -n /tmp/blqa/live.lock cargo run -p booplet-rune --features live
```

- Snapshots are **offscreen** (`--snap` uses the app's renderer) with a throwaway HOME/XDG tree
  (`scripts/qa/lib.sh`). `BOOPLET_NOW` freezes the mock clock, so an unchanged run gives
  byte-identical goldens.
- The matrix is `docs/qa/rune/wide-{400,700,1000,1400}-{1,1.5,2}x.png`: 400 is compact, 700 is
  exactly `WIDE_AT`, 1000/1400 are wide. Scenes (`scene-*.png`) are registered in `rune-snap.sh`;
  each motion script in `scripts/qa/*.json` produces a strip and a linted trace.
- `live` builds compile out the mock, scenes and add-account flows; the tooling flags exit 2.
- Live screenshots go only in `docs/qa/live/` (gitignored).
- CI: `.github/workflows/ui-rune.yml` (gates, `--locked --offline` build, tests, strict snapshots
  on Mesa lavapipe), `release.yml`, and `edge.yml` (the macOS self-update channel).
- macOS: `scripts/mac-app` builds and signs `dist/Booplet.app`; see [`port/macos.md`](port/macos.md).

### Trace schema (for lint authors)

The first line is `{"type":"header","width","height","hz","scale","units":"pt","clock":"virtual"}`.
Each frame is `{"t": ms, "n":1, "e":[[id,x,y,w,h,opacity,radius,flags],…], "m":[{"id","nm",…}],
"g":[gone ids], "quality":{"animating":bool,"why":[…]}, "tk":[…], "ev":[…]}`. `flags` bit 0 is
`ANIMATED`, bit 1 `SCROLLING`, bit 2 `CLIPPED`. `e` rows are written only on change, so a lint
must carry the last state forward. Elements are keyed or trace-named.

### Performance budgets

| Measure | Budget |
|---|---|
| RSS, mock | ≤ 150 MB |
| RSS, live | ≤ 250 MB (`docs/qa/rune-live-rss.md`) |
| Start to interactive | < 1 s |
| Idle CPU | 0: the trace ends in idle frames; `rune-idle.sh` measures a real window |
| Inbox and timeline scroll | 60 fps |

### Manual QA scenarios

Mock scenarios run headlessly with `--script`/`--trace` or as in-process tests. Live scenarios
are read-only, one process at a time.

1. **Inbox (mock):** step through every filter chip, use ↑/↓/Home/End/Enter, archive then
   unarchive the cursor row. *Pass:* pinned-first then newest at each step, the row moves between
   All and Archive, the cursor is kept, the trace lints clean.
2. **Breakpoint sweep (mock):** 400 → 699 → 700 → 1000 and back with a chat open. *Pass:* the
   sidebar mounts at 700, the page survives each crossing, nothing is clipped or at negative x
   (`tests/layout.rs`).
3. **Escape layering (mock):** open Settings → Manage accounts → Add account → shortcut sheet,
   then press Escape repeatedly with a wizard field focused. *Pass:* one layer per press, the
   composer keeps its draft, toasts stay on top.
4. **Live inbox:** compare the first paint with `booplet inbox-report`. *Pass:* same order and
   timestamps, no raw `@user:server` labels, DMs have no sender prefix.
5. **Live media:** open a chat with an image, a sticker and a link preview, then switch chats.
   *Pass:* each key is requested once, paints, and is cancelled on switch
   (`docs/qa/rune-live-media.md`).
6. **Live full-history search:** Ctrl+F in a long chat for a word older than the loaded page.
   *Pass:* the count grows with progress shown, Stop freezes it, the hit opens with a **Back to
   latest** banner and the target ringed, Back to latest or Escape returns with a writable
   composer, and Ctrl+Shift+N pages forward until the newest message is loaded.
7. **Live send (user only):** `docs/qa/rune-live-attach.md`. Agents must not run it.

## 9. Conventions

1. **Change state only through `AppMsg`.** The view never mutates `AppState`; use
   `.on_press_tx`/`.on_submit`/`on_input_change` to call `s.update(...)`.
2. **Keys are newtypes** in `keys.rs`, used by view and test. Never pass a literal to `key`,
   `scroll_*`, `Cx::layout*` or `matched`.
3. **Rows carry ids, never indices.** A virtual row's handler finds its item by id.
4. **Motion goes through `motion::*`.** Presence for mount/unmount, springs for in-place changes,
   `history()` for back-pagination. No new easing curves.
5. **Selectable text** needs `selection_group(true)` on the conversation container; a new bubble
   variant keeps `MessageBodyKey`. A hover-only control is a `hover_group()` row plus
   `group_opacity(0.0, 1.0)` on an out-of-flow child (§10).
6. **Writes live only in gated code:** no matrix-sdk outgoing API outside `live_write.rs` and its
   gated callers in `live.rs`/`write_live.rs`. Never add an ungated write to make a test pass.
7. **No `unwrap`/`expect`/`panic!` outside tests, and no `RefCell`.** Use `Option` and return early.
8. **Desktop side effects go behind a seam** with a fake (picker, audio sink, external player,
   notifications, tray, updater); the real implementation refuses to run under the test harness.
9. **Every visible feature gets an in-process test *and* a snapshot scene.** A screenshot alone is
   not evidence.
10. **Keep files under about 800 lines** where practical, splitting by capability into a
    submodule directory and updating §1. `write_live.rs` stays one file on purpose:
    `check-readonly.sh` requires every UI write hand-off to live in it.

**Gates for every change:** the AGENTS.md checks pass (including `check-orphan-modules.sh`), plus
`check-rune-pin.sh`; new or changed screens have a golden in `docs/qa/rune/`; motion scenes pass
the lint.

## 10. Known issues and Rune limits

Open product limits are tracked in [`STATUS.md`](STATUS.md) "Known limits". Code-level ones:

- **ZWJ family emoji** (👨‍👩‍👧‍👦) draws monochrome. That is the font's artwork: HarfRust composes
  it into one `NotoColorEmoji.ttf` glyph whose CBDT bitmap is greyscale, and no other installed
  face composes it. `scripts/qa/rune-emoji-colour.py` treats this glyph as expected and fails on
  a real fallback regression.
- **A hover must not move layout.** Action bars and inbox action pills are always mounted, out of
  flow, at `group_opacity(0.0, 1.0)` in a `hover_group()` row, so hovering paints them with no
  `AppMsg`, commit or re-flow. Do not mount them in flow from `on_hover_change`: Rune's hit test
  reads the frame's drawn rects, so a bar appearing under the pointer shifts rows and the next
  press or selection drag lands on stale geometry. A press on a bubble still pins its bar
  (`AppMsg::ShowActions`). The vendor patch `vendor/rune/local/0001-…` makes a control hidden by
  its hover group take no press while the group is not hovered (worth upstreaming).
- **Fractional scaling** is proven only through Rune's offscreen renderer; a compositor run is
  manual QA.
- **Desktop notifications are Linux-only.** macOS and Windows use `notify::Noop` (macOS needs the
  signed bundle for `UNUserNotificationCenter`). A Wayland portal without a notification backend
  falls back to the daemon, and a daemon click has no activation token (the compositor may only
  mark the window urgent).
- **Global search is not an archive.** It covers what the client has decrypted (opened rooms plus
  the backfill so far, within 365 days / 150k rows / 200 MB). A chat the backfill has not reached
  has chat-name results only, and a hit opens a read-only `/context` window. The find bar, by
  contrast, walks the open room's whole history.
- **A failed send after a restart** is retryable by handle only once its chat is opened (the
  `Outbox` is rebuilt from that timeline's echoes).
- **Attachment progress** is time-based; the SDK's queued upload exposes no per-byte progress.
