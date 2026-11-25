# Booplet architecture (Rune app)

Booplet is a Beeper desktop client in Rust. Rune is the only UI (decision:
[`decisions/ui-toolkit.md`](decisions/ui-toolkit.md)). The GTK app (`crates/app`) was removed on
2026-11-21 (booplet-e6y). Product constraints are in [`PLAN.md`](../PLAN.md), standing agent
rules in [`AGENT-RULES.md`](AGENT-RULES.md), progress in [`STATUS.md`](STATUS.md), and work is
tracked in Beads (`bd`). This document describes how the code is put together and the rules for
changing it. Where code differs from this document, the code is correct; fix the document.

## 1. Crates and modules

```
crates/core       auth, session, sync, roomlist, room capabilities, inbox state, event cache, search index/text, emoji data, media ids, bridge contacts/resolve
crates/cli        the `booplet` CLI (inbox-report, sync checks)
crates/ui-model   plain, UI-agnostic view models, fixtures and backend adapters
crates/ui-rune    the Rune app (bin `booplet-rune`): one owner, one view function
vendor/rune       Rune, vendored at the rev in vendor/rune/REV plus the recorded local
                  patches in vendor/rune/local/ (see the ADR's "Bumping Rune")
```

### `crates/core/src`

| Module | Role |
|---|---|
| `roomlist.rs` | classic `/sync` inbox: `RoomRow`, ordering/diffs, preview extraction and the sync driver |
| `roomlist/` | the room list split (booplet-8zm): `preview.rs` (preview extraction and warm-preview fill), `cache.rs` (warm row cache), `classic.rs` (the `/sync` driver), `sync.rs` (the long-running sync loop and backoff), `avatars.rs` (avatar/name resolution), `tests.rs` |
| `search_index.rs` | the persistent local message index behind global search |
| `search_index/` | the index split (booplet-8zm): `schema.rs` (SQL, schema creation and migrations), `crypto.rs` (row key and sealing), `tests.rs` |

### `crates/ui-model/src`

| Module | Role |
|---|---|
| `model.rs` | `Chat`, `Msg`, `Network`, `Tick`, `Media`/`MediaSpec`, `LinkPreview`, `InboxFilter`, `AccountState`, `inbox_order` |
| `backend.rs` | the `Backend` trait and `BackendEvent`/`ChatDiff`: the one channel from the Matrix thread |
| `mock.rs` | the deterministic 1,000-chat account, timelines, older pages and the event stream |
| `mock_media.rs` | the mock's one media path (booplet-80y): a deterministic generated PNG for a square avatar request, served as a `BackendEvent::Media` so the new-chat dialog paints contact pictures |
| `seed.rs` | stable string hashing shared by fixtures and the live adapter (avatar colours) |
| `fuzzy.rs` | subsequence scoring for the Ctrl+K switcher |
| `cache.rs` | `BoundedCache` (entry LRU) and `WeightedCache` (byte-weighted LRU) for decoded media |
| `search_hits.rs` | hit shapes, the mock global index and hit merging by id; the matcher itself is re-exported from `booplet_core::search_text` |
| `new_chat.rs` | the new-chat dialog's data: `Contact`/`ContactBook`/caps, the bridge's contact avatar, matching, the backend's contact/resolve/start seam |
| `forward.rs` | forwarding (booplet-njt): the sanitized content copy, reply-fallback stripping and the target room's capability gate |
| `favourite_order.rs` | `m.favourite` tag order arithmetic (booplet-8af): the sort key, the midpoint plan and renormalisation |
| `search_history.rs` | the cancellable, incremental full-history `Walk` shared by the find bar's backfill and the open chat |
| `media_history.rs` | the bounded, resumable shared-media `Walk` behind Chat Info's grid: grid-media policy, `/messages` page size, one row per event id (booplet-rb8) |
| `global_search.rs` | the global message-search request/batch across the backend boundary (generation, needle, continuation cursor) |
| `live_index.rs` | the live global-search indexer: event-cache mapping to index rows, startup pass, incremental updates and the throttled `/messages` backfill |
| `live.rs` | the live adapter (feature `live`): session, roomlist, the `Backend` impl, the timeline configuration check and the gated write hand-offs; the bulk of the one-room loop, item decoding, inbox publication and diagnostics live in `live/` (booplet-wz9) |
| `live/timeline.rs` | one open room (booplet-wz9): the build ticket, `run_timeline`'s event-cache/`/messages` seeding and tail repair, item-diff application |
| `live/decode.rs` | timeline-item → `EventInput` decoding (booplet-wz9): replies, media summaries, membership text, the reply-details retry |
| `live/rows.rs` | inbox publication (booplet-wz9): a `ClassicRoomList` batch → chats/accounts, avatar mxc bookkeeping |
| `live/diag.rs` | the opt-in `BOOPLET_TIMELINE_TRACE` line, room/clock labels (booplet-wz9) |
| `live/tests.rs` | the live adapter's unit tests (booplet-wz9) |
| `live_contacts.rs` | the new-chat read path (feature `live`): the provisioning target from the env, contact books, resolve |
| `live_auth.rs` | in-app sign-in: email → emailed code → session → recovery code or skip |
| `live_map.rs` | the one Matrix/Beeper event → `Msg` mapper |
| `live_diff.rs` | `TimelineWindow`: matrix-sdk-ui `VectorDiff`s → visible-row `TimelineChange`s |
| `live_media.rs` | fetching thumbnails, originals and avatars through matrix-sdk's media cache |
| `live_write.rs` | the only account-write module: sends, the startup send-queue resume, edits, reactions, receipts, typing, inbox writes, leave, `create_dm` (feature `live-write`) |

### `crates/ui-rune/src`

| Module | Role |
|---|---|
| `lib.rs` | crate rules and the clippy denies |
| `main.rs` | `AppSpec`, CLI flags (`--snap`/`--strip`/`--trace`/`--script`/`--scene`), wiring only |
| `app.rs` | `AppState`, `AppMsg`, `update()`: the single owner; layout constants (`WIDE_AT`); constructors and derived getters |
| `app/` | the `AppState` impl split by capability (booplet-wz9): `read.rs` (read policy and typing), `inbox.rs` (navigation, archive/pin/mute/leave), `timeline.rs` (open/paging/divider), `messages.rs` (reactions, selection chords, delete/retry), `media.rs` (visible-row plans, textures), `compose.rs` (draft, mode, picker, attachments), `shell.rs` (close/tray/autostart/frame/waker), `backend.rs` (`BackendEvent` application), `poll.rs` (frame poll, switcher, toasts), `accounts.rs` (settings effects, wizard, sign-in), plus `tests.rs`/`live_tests.rs` |
| `input.rs` | app-level key handler (delegates to `shortcuts`) and the per-frame poll |
| `shortcuts.rs` | the one shortcut table (`ROWS`, the defaults), the user's `Keymap` overlay and chord capture/conflict (booplet-x0u.6), the Escape layer stack, dispatch, help rows |
| `shortcuts/` | the shortcut split by capability (booplet-8zm): `table.rs` (`ROWS`, parsed bindings), `keymap.rs` (remap overlay, capture), `layers.rs` (Escape stack), `dispatch.rs` (resolve/apply), `help.rs` (sheet rows and platform spelling), `tests.rs` |
| `help.rs` | the keyboard-shortcut sheet, rendered from `ROWS` with the user's remaps |
| `keys.rs` | typed element-key newtypes |
| `anim.rs` | spring/fade/slide/presence/matched math; pure and unit-tested |
| `motion.rs` | named transitions used by call sites |
| `theme.rs` | palette, accents and type scale |
| `tooltip.rs` | the one tooltip for icon-only actions: Rune's `El::help` delayed by 0.5 s, themed, with the accessible name and tooltip text from one string (booplet-rog) |
| `util.rs` | clock/day/preview formatting, pure in `(ts, now)` |
| `photos.rs` | procedural mock photos (real `Pixels` through the GPU path) |
| `network_marks.rs` | network brand marks for badges and chips |
| `inbox_chrome.rs` | inbox header, filter/network chips, favourites grid, empty states |
| `new_chat.rs` | the New chat dialog's state and its `AppMsg` handling (network chips, contact rows, resolve, accept) |
| `forward.rs` | the forward picker's state, recent-first target list, name filter and capability reasons |
| `favourites.rs` | the favourites strip's drag state, keyboard reorder and the gated `m.favourite` order writes (booplet-8af) |
| `inbox_row.rs` | one inbox row: avatar, name, preview, time, badges, hover actions |
| `timeline_rows.rs` | row planning: sender runs, gaps, day dividers, galleries, reply targets |
| `timeline_bubble.rs` | one bubble: quote, body/links, media variant, link card, meta, reactions, action bar |
| `timeline_bubble/` | the bubble split by part (booplet-8zm): `body.rs` (text, quote, link card), `meta.rs` (clock/edited/tick line, upload ring), `action.rs` (action bar), `rows.rs` (redacted/notice/day-divider/sticker rows), `tests.rs` |
| `timeline_media.rs` | image/gallery/video/voice/sticker/file bubbles |
| `file_save.rs` | saving an attachment's original on demand (booplet-x0u.2/x0u.3), streamed to a part file so a huge original never sits in memory (booplet-nhu): a file card or a voice note's audio; the card, the menu and the chords share one handler; the original is fetched only when Save is pressed |
| `timeline_reactions.rs` | reaction pills, the mine ring, the overflow chip |
| `timeline_scroll.rs` | the scrollbar (Rune has none) |
| `timeline_typing.rs` | the received typing indicator |
| `timeline_menu.rs` | context menu, reaction picker, who-reacted and source-sheet state |
| `timeline_blurhash.rs` | blurhash decode for placeholders |
| `timeline_heic.rs` | HEIF container probe; libheif decode behind `heic` |
| `unread_divider.rs` | the "New messages" divider (membership at load) |
| `compose_mode.rs` | reply/edit mode, the staged attachment and the length budget |
| `emoji.rs` | picker results and `:shortcode:` completion over `booplet_core::emoji` |
| `mention.rs` | the composer's `@` member picker: token trigger, name/localpart ranking, active row |
| `attachment/` | the file-picker seam (`FilePicker`, `FakePicker`, the zenity/kdialog `SystemPicker`) |
| `write_live.rs` | the composer's gated hand-off to the live send path |
| `media_viewer.rs` | lightbox state: gallery, zoom/pan, textures, save, video |
| `media_cache.rs` | the viewer's texture LRU (entries *and* bytes) |
| `media_live.rs` | live-media planning: display sizes, cache keys, request de-duplication |
| `media_live/` | the media split by capability (booplet-8zm): `plan.rs` (visible window, request de-duplication), `state.rs` (`MediaState`, texture cache), `tests.rs` |
| `media_audio.rs` | pure-Rust voice-note decode and the output-sink seam |
| `media_voice.rs` | the voice-note transport and waveform |
| `media_video.rs` | poster, transport and the external-player handoff |
| `media_sticker.rs` | sticker rendering (texture / emoji / labelled card) |
| `media_heic.rs` | the viewer's HEIF consumer |
| `media_save.rs` | Save to Downloads, the startup sweep of dead `.part` files, and the PNG encoder |
| `info_panel.rs` | chat-info breakpoint, the full roster (virtualised when long) and the whole-chat shared-media grid |
| `search_hits.rs`, `search_state.rs` | find-bar and global-search ranges and state (the matcher itself is re-exported from `booplet_core::search_text`) |
| `search_state/` | the search surfaces split (booplet-8zm): `filters.rs` (network/kind/time chips), `history.rs` (walk state), `state.rs` (request/row/index/remote shapes), `app.rs` (`AppState` handlers) |
| `notify.rs` | notification policy, the `Desktop` seam and withdrawal |
| `read_policy.rs` | when a chat counts as read: focus/visibility/scroll conditions, the debounce, the monotonic per-chat marker |
| `notify_desktop.rs` | the real notifier: XDG portal / `org.freedesktop.Notifications` over D-Bus (Linux; booplet-184) |
| `tray.rs` | close to tray: Rune's StatusNotifierItem, the tray-host probe and the one close policy (booplet-e16) |
| `autostart.rs` | the XDG autostart entry for "Start on login" (booplet-dj1): path rules, the managed entry, install/remove |
| `settings.rs` | the settings model and the versioned store (incl. "Send read receipts", the window frame and the key remaps) |
| `settings/` | the settings split (booplet-8zm): `types.rs` (preference enums/structs and store ids), `store.rs` (versioned load/save/migrate and wire shapes), `tests.rs` |
| `window_frame.rs` | the remembered window frame: bounding a restored size/position to the display it opens on (booplet-4da) |
| `wizard.rs`, `wizard_flows.rs`, `wizard_fields.rs`, `wizard_login.rs`, `wizard_qr.rs` | accounts surface, sign-in, add-account flows (mock-only), field validation, the QR picture |
| `wizard/` | the accounts surface split (booplet-8zm): `add.rs` (fields and the mock add-account script), `validate.rs` (pure field validation, email mask), `tests.rs` |
| `mac.rs` | macOS seams: menu bar, titlebar inset |
| `*_scenes.rs`, `timeline_fixtures.rs` | headless `--scene` entry points and their fixtures |

`view/` holds the pure view functions: `mod.rs` (root, responsive shell, toasts), `inbox.rs`,
`timeline.rs`, `timeline_menu.rs`, `composer.rs`, `switcher.rs`, `lightbox.rs`, `info.rs`,
`search.rs`, `settings.rs`, `accounts.rs`, `wizard.rs`, `wizard_login.rs`,
`new_chat.rs` and `widgets.rs` (avatars, drawn icons, pills, chips).

### `crates/ui-rune/tests`

These are in-process tests on Rune's real `Runtime`. There is one file per area: `inbox`,
`inbox_avatar`, `layout`, `keys`, `keys_shortcuts`, `timeline`, `timeline_render`,
`timeline_open`, `timeline_meta`, `timeline_menu`, `unread_divider`, `composer`,
`composer_emoji`, `composer_attach`, `media`, `info`, `search`, `notify`, `settings`,
`theme_inputs`, `wizard`, `macos`, `capabilities`, `live_integration`, `live_mapping`,
`new_chat`, `new_chat_write` (the last is `live-write` only), `forward` and
`keyboard` (the pointer-free keyboard pass, booplet-x0u). Fixtures are in
`tests/fixtures/`.

## 2. State model

- **One owner:** `AppState`. Handlers and `poll` receive `&mut AppState`, and the view is a pure
  `&AppState -> El` function. There is no widget tree, no callback into a widget, and no
  `RefCell`/`Rc<RefCell<_>>` or other interior mutability in UI code. A re-entrant signal handler
  cannot be written, which removes the crash class that drove the port (GTK d55cf10).
- **Messages:** every mutation is an `AppMsg` variant applied by `AppState::update`. A new
  behaviour is a new variant plus one match arm. It is easy to grep for and can be unit-tested
  with `Tx::default()`.
- **No panicking calls on UI paths:** `lib.rs` denies clippy `unwrap_used`/`expect_used`/`panic`
  outside tests. Lookups go by id and return `Option`. A missing id is a no-op and never acts on
  the wrong chat.
- **Typed keys:** Rune resolves `key()`, `Cx::layout()`, `scroll_*` and `matched()` by string, and
  a typo fails silently. Every key is a newtype in `keys.rs`, `tests/keys.rs` asserts that the
  keys resolve at runtime, and `scripts/qa/check-element-keys.sh` rejects literals.
- **Backend boundary:** `Backend` is a *source*. `take_events()` is the only channel from the
  Matrix thread. `AppSpec::setup` gives the window's `Waker` to `AppState::attach_waker`, which
  passes it to the backend and the image decoder. A live window wakes when a sync event arrives,
  and a window at rest asks for no frames.
- **Window lifetime:** Rune always keeps the process (`keep_running`) and releases the GPU when
  the window closes. `AppState::closing` decides hide vs quit from the `close_to_tray` setting,
  a registered tray icon and the StatusNotifier host probe (`tray.rs`); anything short of all
  three quits so the app cannot become unreachable. A hidden window still polls (backend events,
  notification clicks and tray clicks) but renders no frames. One process per app: `main` calls
  `rune::single_instance` before the store, and a later launch (or the launcher's `--reopen`)
  re-shows the running window.
- **Start on login** (booplet-dj1): Settings' "Start on login" writes an XDG autostart entry
  (`autostart.rs`, `~/.config/autostart/booplet.desktop`, `Exec=<launcher> --hidden`) marked
  `X-Booplet-Managed=true`; only a file carrying that marker is ever overwritten or removed.
  `--hidden` (or `--start-minimized`) makes `AppState::start_hidden` hide the window from
  `on_ready`, and only under the close policy's three conditions — without a tray host a login
  starts visible. The window is created normally and hidden a frame later, so `on_ready` (the
  tray probe, the settings load) has already run; see
  [`research/dj1-autostart.md`](research/dj1-autostart.md).
- **Builds and writes** (PLAN.md "Builds and account writes"):
  - default: mock data. All tests, goldens and headless tooling use it.
  - `live`: the real account, **read-only**. Its only writes are login/logout, device
    verification and crypto key handling.
  - `live-write` (`= ["live", "booplet-core/live-write", "booplet-ui-model/live-write"]`): the full
    read-write client. It enables every write the UI offers: messages and replies, multi-file
    sends, reactions, edits/redactions of your own messages, receipts/read markers, typing,
    Beeper inbox writes (archive, pin, low priority, mute, mark unread) and leaving a room.
  - Every write sits in feature-gated code, so the default and `live` builds cannot write.
    `scripts/check-readonly.sh` enforces the *shape*: a mutating SDK call may appear only in
    `ui-model/src/live_write.rs`, and the feature is off by default. **Agents never run
    `live-write` against the account.**
  - The UI half of the gate: `AppState::can_write` is
    `cfg!(feature = "live-write") && backend.can_send()` on a live backend, and every hand-off in
    `ui-rune/src/write_live.rs` compiles to `false` without the feature.
  - **Read markers** (`read_policy.rs`, booplet-9yd) are sent only while the reader is focused on
    the newest event of the chat on screen: a 0.75 s debounce after focus, visibility and the
    scroll position agree, a per-chat monotonic marker, and `m.read.private` when the Privacy
    page's "Send read receipts" is off. Mute writes the Beeper account data *and* the room push
    rule, so it also silences other clients.

## 3. Responsive shell

`WIDE_AT = SIDEBAR_MIN (320) + CHAT_MIN (380) = 700` (`app.rs`). `AppState::wide()` is
`width >= WIDE_AT`. The layout is computed from the current width on every frame. There is **no
persisted mode and no compact pin**. The store's only geometry is the *window frame* (content
size, maximized, and position where the platform reports one — booplet-4da); a frame is not a
layout mode, and the wide/compact decision is still re-derived every frame. The 8fcbd17 lesson
(a stale compact pin) still stands.

- **Wide (≥ 700):** the sidebar mounts with `motion::presence_sidebar` beside the chat.
- **Compact (< 700):** a two-page stack. The inbox list is the root page, and the open chat
  covers it with `motion::compact_page_forward`. The back button, Escape and Alt+Left return
  (`Layer::CompactChat`, the bottom of the Escape stack). Ctrl/⌘+0 returns and focuses the list.
  A resize across the breakpoint keeps the reader on the same page.
- **No icon rail (deliberate divergence from GTK).** The rail duplicated the filter chips and
  took about 150 pt of list space. Archive is the `Archived` chip. The six network buttons are
  network chips with counts and a red dot for a disconnected account. Search, new chat and the
  settings gear are the inbox header's three icon buttons (`InboxSearchKey`, `InboxNewChatKey`,
  `InboxSettingsKey`). The header's unread badge counts the view you are in: the inbox total on
  All and the archive total in Archive. The chips are one wrapping cluster (`filter_chips`). The
  state chips have no numbers, because a count that appears would re-wrap the row and shift the
  list under the pointer (`an_archive_removal_does_not_snap_the_rows_below`). Network counts sit
  in a fixed-width slot. `tests/layout.rs` asserts that no `rail` node exists at any width.
- **Favourites** are pins (the model has no separate flag). `inbox_chrome::favourites` draws up
  to nine pins in a wrap grid, and its column count follows the pane width. Their order is the
  `m.favourite` tag's `order` (an unordered pin last, recency as the tie-break); dragging a chip
  writes the midpoint of its new neighbours, or renormalises every pin when a gap is too small,
  and Alt+arrow on a focused chip is the keyboard path (booplet-8af,
  [`research/8af-favourites-order.md`](research/8af-favourites-order.md)).
- **Chat info** (`info_panel.rs`): `INFO_WIDE_AT = WIDE_AT + INFO_W`. Above that width the panel
  is a 300 pt dock that the shell reserves, so the chat narrows. Below it the panel is a sheet.
  Both are one element, and `poll` moves its target one frame after a resize (`drawn_width`), so
  a dock↔sheet change animates instead of swapping. The `i` toggle sits inside the conversation
  column, so it is not mounted or hit-testable while the compact inbox page is showing.
- **Chat info's lists** are the whole chat, not the loaded page (booplet-rb8). Participants come
  from the backend's member store (the `@` picker's, booplet-ifp); when the row's joined count
  exceeds what lazy loading put there, opening the panel asks for the complete `/members` read
  (`Backend::request_full_members`). A long roster is a `virtual_rows` list inside the panel's
  own scroll. Shared media is a bounded, resumable walk (`media_history.rs`) over the decrypted
  history: the live adapter pages `/messages` on its own task and sends one `MediaBatch` per
  request, the mock is pumped one page a frame, and the grid's "Load more" row resumes from the
  batch's continuation. The lightbox's gallery is the walk's rows plus the timeline, so an old
  tile opens even when the timeline has not loaded it.
- **macOS titlebar:** the shell reads `Cx::chrome_insets` and mounts a 28 pt `.window_drag()`
  band. The inset is 0 on Linux, so goldens do not change.

## 4. Motion

- `anim.rs` owns the math: `Spring`, `Fade`, `slide`, `Presence` (enter/exit state machine),
  `lerp_rect` for `matched`, `origin_scale`, `scaled_offset` and `bounce`. Every function takes
  explicit `t`/`dt`, and tests assert values at chosen times instead of sleeping.
- `motion.rs` names the transitions: `enter_pop`, `enter_smooth`, `presence_sidebar`,
  `compact_page_forward`/`_back`, `switcher_card`, `latest_pill`, `pop_in`, `picker_growth`,
  `overlay_fade`, `step_forward`/`step_back`, `sheet_rise`, `help_sheet`, `wait_pulse`,
  `typing_dot`, `history`, `info_panel` and `find_bar`.
- A call site is one or two lines, for example `.transition(motion::enter_pop())` and/or
  `.motion(tok::motion::POP)`. View code contains no easing curves.
- Lint invariants (`scripts/qa/rune-motion-lint.py` over a `--trace`): nothing animates outside
  the window, no single run exceeds 1.2 s, and the end of the trace has zero animating elements.
  Finite pulses such as the QR wait are bounded so the screen returns to zero frames.

## 5. Live backend

`crates/ui-model/src/live.rs` (feature `live`):

1. loads the stored session from `booplet-core` and builds the Matrix client (or opens in-app
   sign-in through `live_auth`);
2. paints the inbox from the warm row cache, reconciles the local store, then runs
   `ClassicRoomList` and maps `RoomDiff` to `ChatDiff` (pinned-first order preserved);
3. opens **one** room timeline at a time and publishes what the event cache already holds at
   once: the first `TimelineReset` is sent before any history request, so a room with synced
   events paints immediately. An empty cache is then seeded from one read-only `/messages` page
   (`eventcache::seed_from_history`, which also supplies the `prev_batch` token that otherwise
   costs matrix-sdk's 3 s wait), and a still-short pane back-paginates in the background as
   `TimelineChanges` prepends. A read-only `/messages` tail probe rebuilds the cache when a sync
   dropped the room's newest events (the "stale tail" repair). Chat info's **Reload history**
   clears the local event cache and reseeds just this room; it is local-only, never an account
   write (matrix-sdk 0.19.1's `EventCache::forget_room` leaves a state entry that breaks the
   next `EventCache::room()`, so the adapter uses the documented `clear_all_rooms` path and
   reseeds the requested room — other rooms refill on their next open);
4. configures `track_read_marker_and_receipts(AllEvents)` so read state is *observed*. Nothing
   sends a receipt or read marker; `check-readonly.sh` requires the explicit tracking call and
   forbids the send APIs;
5. applies matrix-sdk-ui diffs to `live_diff::TimelineWindow` and emits `TimelineChanges`. Only
   the first page and the stale-tail repair send a full list. `app.rs` applies changes by
   splice/update/drain;
6. answers `request_older` with `paginate_backwards`.

**Store key and the legacy migration (booplet-kz1):** Booplet's generated store secret is 32
random bytes rendered as 64 hex characters. A store created with it as matrix-sdk's *raw key*
(`SqliteStoreConfig::key`) opens without a KDF; a store from before that change has no
`store-key-v1` marker and was opened with the same string as a *passphrase*, so matrix-sdk runs
200 000 PBKDF2 rounds for every database on every open (~4.6 s to session-ready, measured on
this host). `booplet_core::store_migration` re-encrypts each SQLite database's `cipher` row —
the store cipher that holds the actual value keys — from the passphrase to the raw key, in one
transaction per database. No table or value is re-encrypted and the secret does not change. The
marker is written only after a client built with the raw key has opened the whole store, so a
crash leaves either a legacy store, a mixed store that the next start finishes converting, or a
migrated store; a failed raw-key open restores the passphrase ciphers before falling back.
[`docs/research/kz1-store-key-migration.md`](research/kz1-store-key-migration.md) cites the
matrix-sdk 0.19.1 API and walks the crash cases.

**In-chat search over the whole history (Ctrl+F):** rooms are encrypted, so there is no
server-side search to call. The find bar walks the room's decrypted history backwards with a
read-only `/messages` request (`ui-model::search_history::Walk`, the same rules the loaded page
uses) on a cancellable task, streaming `HistoryBatch`es until 200 hits or the room's first page.
Progress and a Stop control live in the bar; hits are merged **by message id** with the loaded
page's matches, so a prepend, a late batch or a chat switch can add rows but never renumber the
current one. The mock drives the same `Walk` one page per frame through `Backend::older` (its
fixture history is finite and page-size independent), which is what the tests exercise. A hit
older than the loaded page is reached with [`Backend::request_context`]: the live adapter opens
an SDK event-focused (`TimelineFocus::Event`, `/context`) timeline, the UI shows a **Back to
latest** banner and keeps the composer read-only; the mock pages back to the hit instead. Escape
is a layer (`Layer::Context`), so it returns to the newest messages and a writable composer, and
**Ctrl+Shift+N** (or the banner's **Newer** button) pages the window toward the tail with
`Backend::request_newer`; `BackendEvent::TimelineEnd` retires that affordance once the room's
newest event is loaded (booplet-38b). The floating scroll pill in a context window is labelled
**Newest here** (not the live tail's **Latest**) and, pressed at the window's bottom, asks for
the next forward page instead of only scrolling (booplet-us9). The walk and its batch shape are
the seam the global index (booplet-2th) backfills with.

**Global search (Ctrl+Shift+F; booplet-2th):** chats are matched by name and preview in memory.
Messages in chats that are not open come from a persistent local index in `booplet-core`
(`search_index.rs`): its own SQLite file `<data_dir>/search-index.sqlite3`, with bodies and
sender names encrypted at rest (HKDF-SHA256 from the store key → ChaCha20-Poly1305,
`room_id \0 event_id` as AAD) and plaintext room/event ids plus millisecond timestamps for
ranking and paging. Room names stay plaintext, like the Matrix metadata they come from. A row is
`(room_id, event_id)` so re-indexing is idempotent; an `m.replace` edit is written under the
target event id and a redaction deletes it. Queries are newest first over a bounded scan
(`DEFAULT_SCAN_CAP = 20 000` rows), with a keyset `(ts, event_id)` cursor behind the **Search
older messages** row. The layer's filter row (booplet-cup) narrows both lists: a network chip
(`rooms.network`), DM/group chips (`rooms.is_dm`, written from the inbox row's own kind) and a
time window (`messages.ts >= since`, inclusive). All three are plain `WHERE` terms over columns
that already exist, so a filter adds no decryption, and the continuation repeats the request's
filter snapshot rather than reading the chips again. The time window is anchored when the layer
opens or a time chip is picked, so it cannot creep while the reader types. The three chip choices
are preferences: they round-trip through `ui-settings.json` (`search`, booplet-qql) as stable ids,
so the next launch opens on the same network/kind/window; only the relative time chip is stored,
and the absolute `since` is re-anchored at open. Chat rows use the same
network/kind/time predicate on their own newest activity (`Chat::ts`); message rows are bounded
by their own timestamp. Schema v3 (booplet-cup's v2 plus booplet-8id's index change) is migrated
in place from v1/v2 (the rows are kept, and the indexer's startup `touch_room` pass records each
room's kind) — only a key or owner mismatch rebuilds the file. v3 replaced `messages_ts(ts)` with
`messages_ts_event(ts, event_id)` so the keyset order is an index scan, not a temp B-tree sort of
every candidate row; with the time bound written as a real `WHERE` term (only present clauses are
in the SQL), a window is an index range. The scan also reuses one plaintext buffer, reads
text/blob columns through `ValueRef`, and asks the allocation-free `search_text::contains` before
building a snippet. Measured at the 150 000-row cap: a full-cap miss (a needle that matches
nothing) is ~85 ms (83–109 ms across runs); a term that matches stops at the page limit in
under a millisecond (`docs/research/2th-global-search-index.md` §9, reproducible with an
`#[ignore]` bench). While the
global layer is open the UI tells the backend (`Backend::set_search_active`), and the indexer
skips its backfill ticks (`BackfillGate`), so a background `/messages` page never competes with a
reader's query on the same client. Bounds are 365 days, 150 000 rows and 200 MB, enforced by
`prune` at startup and every 5 000 backfilled messages. The live indexer
(`ui-model/src/live_index.rs`)
indexes every joined room's decrypted event cache at startup, re-reads a room on
`subscribe_to_room_generic_updates` (with a one-hour overlap for late decryption), and backfills
older history with one read-only `/messages` page per 250 ms in inbox order, resuming from the
stored token (20 000 messages per session). It starts after the inbox paints and never delays
`SessionReady`. The UI asks the backend for a page and merges it under the open chat's loaded
timeline by message id; a click reuses the qcv context-window jump. `Config::remove_stores`
deletes the index with the store on sign-out. A missing or mismatched key/owner fingerprint
rebuilds the file (it is a cache, never a source of truth), and delivery reports, membership
notices, UTDs and empty bodies are not indexed, so a global hit and a find-bar hit obey the same
searchable predicate.

**Mapping:** `live_map.rs` handles per-message profiles (with `has_fallback` stripping),
`com.beeper.message_send_status` ticks, reactions with sender names, replies, edits via
`m.new_content`, redactions, UTDs, stickers, membership notices, read markers, link previews
(including encrypted `og:image`) and media specs (encrypted files, thumbnails, aspect,
blurhash). User mentions are recovered from `formatted_body`'s
`matrix.to` anchors (`booplet_core::mentions::user_pills`), placed on `body` as
byte ranges and drawn as chips; a range naming this account is highlighted. It is
tested over recorded JSON in `ui-model/tests/live_mapping.rs`.

**Media requests and caches:**

- The timeline reports `on_visible_rows` to `AppState::media_window`. `media_live::MediaState`
  plans the visible rows newest first, plus about one viewport of look-ahead on each side, with
  at most `MAX_INFLIGHT = 10` fetches. A visible row can cancel a prefetch to take its slot. Keys
  that leave the window are cancelled, and a chat switch cancels everything. A failed key is not
  retried every frame.
- Every bubble picture is fetched at one size, `BUBBLE_PX = 720`. A per-caller size once meant
  the request and the paint used different keys, so a live sticker arrived and never drew.
- Decoded textures sit in a `WeightedCache` with an 8 MiB budget (`MEDIA_BYTES`) for
  *off-screen* pictures. Visible pictures are pinned. Entries are re-weighed when Rune reports
  the real decoded size, because a server can answer a thumbnail request with a large original.
- Blobs arrive as `BackendEvent::Media`/`MediaFailed` and decode on Rune's `ImageCache` worker.
  The view paints through `AppState::{bubble_image, preview_image, avatar_image}`. Live inbox
  room avatars use the same pipeline (`tests/inbox_avatar.rs`).
- `live_media` fetches a thumbnail with a fallback to the full file. `Fetch::ThumbnailOnly`
  (used by the lightbox filmstrip) never falls back to originals. A voice note and a file
  attachment ask for the original (`Fetch::File`) only when they need it: playback for a note,
  Save for a file. A file's Save (its card, the menu's **Save file** item or **Ctrl+Shift+O**)
  and a voice note's original (the menu's **Save voice message** item or **Ctrl+Shift+S**)
  go through `file_save.rs`, which asks the backend to **stream** the original
  (`Backend::request_save_media`) into a hidden part file in Downloads and renames it into
  place with `media_save` when the last byte is there; a mock row has no blob and says so.

**Streamed originals (booplet-nhu):** matrix-sdk 0.19.1 has no streaming media download —
`Media::get_media_content` and the `MediaFetcher` behind it return `Vec<u8>`, and
`Media::get_media_file` calls `get_media_content` first — so a file attachment of a few
hundred megabytes would be held in RAM, against the 250 MB live budget. `live_media::
stream_original` therefore reads one HTTP GET through the SDK's own `reqwest::Client`
(`Response::chunk()`, written and flushed chunk by chunk), and an encrypted attachment's
ciphertext goes to a second part file that `matrix_sdk_base::crypto::AttachmentDecryptor` (a
`std::io::Read` wrapper that verifies the event's SHA-256 at EOF) decrypts file-to-file in
64 KiB pieces on a blocking task. The peak cost is one `SAVE_CHUNK` buffer whatever the file
size. `BackendEvent::SaveProgress` carries the bytes received (throttled to 256 KiB);
`file_save` shows them on the file card and in one replaced toast line, and pressing Save
again (the card, **Ctrl+Shift+S**, or the menu's **Cancel save** while it runs) calls
`Backend::cancel_save`, which aborts the task; a `Drop` guard removes the part file on
abort, error or a hash mismatch, so no partial download is ever left behind by a path that
runs. A process that is killed cannot run it, so `AppState::app` sweeps Downloads once at
startup, before the window exists: only a hidden `.part`/`.part.enc` file (the exact name
`media_save::partial_path` makes) older than an hour, and not owned by a save in flight, is
removed, and an interrupted download is restarted rather than resumed (Range is optional on
Matrix media, and a resumed prefix would need its byte count persisted and the SHA-256
checked before it could be trusted; booplet-i9a). The UI still owns the name:
`media_save::adopt` renames to the next free `unique_path`, so a file that appeared during
the download is never overwritten.

**Room capabilities (`com.beeper.room_features`):** `booplet_core::features` parses
the bridgev2 `event.RoomFeatures` content (`reply`, `edit`/`edit_max_age`,
`delete`/`delete_max_age`, `reaction`, `typing_notifications`, the `file` map per
msgtype with its `caption` level, and the `formatting` map) on the upstream
five-value scale: `-2` rejected, `-1` dropped, `0` unsupported, `1` partial, `2`
full. Only a level above zero is offered (partial counts); an absent top-level
entry is `0`, an absent `file` entry is `-2` (bridgev2 rejects the msgtype), and
no event at all is a native room where everything is supported. `RoomRow` and
`Chat` carry the result, so the inbox cache, the menus, the composer and the
attach picker read one value. The UI greys out (never hides) an unsupported
action and puts the reason in the element's label; `AppState::caps` and the
`*_block` helpers are the one gate, and the handlers refuse with the same
sentence. `live_write` re-reads the event before every write and refuses
independently, so a stale row cannot make an unsupported write.

**Bridge contacts and starting a DM (booplet-k6o):** the inbox's `+` opens the
New chat dialog (`ui-rune/src/new_chat.rs`, `view/new_chat.rs`). Contacts come
from the bridge's provisioning API, not from Matrix: `booplet-core::contacts`
reads `/v3/capabilities`, `/v3/contacts` and `/v3/resolve_identifier`, and
`ui-model/src/live_contacts.rs` builds the target from the account's bridge id
plus `BEEPER_PROVISION_BASE[_<BRIDGE>]`, the session token and `?user_id=`
(docs/research/k6o-new-chat.md §4). The host is configuration because
matrix.beeper.com does not proxy `/_matrix/provision` to clients. The dialog
opens a contact's `dm_room_mxid` when the bridge has one; `POST /v3/create_dm`
is the one write, in `live_write::create_dm`, and `check-readonly.sh` refuses
the provisioning create spellings anywhere else. The mock has per-network
contact fixtures (half linked to existing DMs) and a read-only variant.
`/v3/contacts` carries each ghost's `avatar_url` (`provisionutil/listcontacts.go`
fills it from `AvatarMXC`); `booplet_core::contacts::ProvisionedContact::avatar_mxc`
keeps it only when it is an `mxc://` URI, and `Contact.avatar` carries it into the
same media pipeline as every other avatar (booplet-ta9). The dialog plans one
square fetch per visible row at `view::new_chat::ROW_AVATAR_PT` through
`MediaState::plan_contact_avatars`, so a filter change or a reopen paints from the
shared texture cache and asks for nothing twice; a contact with no picture (or a
non-mxc URL, which this client does not fetch through a second downloader) keeps
the seeded initials. A mock build serves those avatar requests too: `mock_media`
generates a deterministic PNG per URI and the mock backend delivers it as a
normal `Media` event, so the mock dialog shows pictures and the initials are
visibly the fallback (booplet-80y). The last contact book per account is kept in
`AppState` across opens and painted while a fresh bridge answer arrives.

**Writes (`live-write`):** `live_write.rs` is the only file that may name the SDK's mutating APIs.
Its typed surface is `send_text`, `send_reply`, `send_outgoing` (text with `@`
mention pills), `send_attachment` (`Upload`: one file or pasted
PNG, caption, optional reply, the UI's transaction id), `react` (own-reaction toggle via
`Timeline::toggle_reaction`), `edit_message`, `redact_message` (own messages only), `mark_read`
(receipt + `m.fully_read`), `set_typing`, the inbox writers (`set_archived`, `set_pinned`,
`set_favourite_order`, `set_low_priority`, `set_muted`, `set_marked_unread`), `leave_room`, and
`retry`. `Outbox` maps transaction ids to `SendHandle`s and is
bounded at 64. matrix-sdk-ui's timeline owns the local echo, so there is no second UI echo.
`retry` unwedges the *same* queued event (same transaction id, no second upload).
A mention send carries `formatted_body` (`<a href="https://matrix.to/#/@…">Name</a>`)
plus `m.mentions.user_ids` when the room advertises `formatting.user_link`; a
bridge without it gets the plain body, which is the only shape GMessages reads
(research: [`ifp-mentions.md`](research/ifp-mentions.md)). The same pair rides an
attachment caption (the media event's `caption`/`mentions`, or the split
`m.text`), an edit's `m.new_content` and the re-queue fallback of a failed-send
retry: all of them take an `Outgoing` (body plus pill ranges) and build their
text through one `outgoing_text` helper, so the gate cannot drift between paths
(booplet-n6t). `SendRejected`
and `AttachmentRejected` return the draft or the staged row when the queue refuses before an echo
exists. `send_attachment` checks `load_or_fetch_max_upload_size()` before any bytes leave,
refuses a media type the room does not list, and on a type whose `caption` level is
not supported sends the file without an MSC2530 caption and the caption as a
following `m.text` in the same send queue (booplet-doi: gmessages RCS advertises
`file."m.image".caption = -2`, and bridgev2 rejects that shape).
`Tick::Sending` maps `NotSentYet` and Beeper `PENDING`, and `merge_tick` never moves a tick
backwards. Tests use `MatrixMockServer` on loopback only (`ui-model/tests/live_write.rs`). The
user's live recipe is `docs/qa/rune-live-attach.md`.

**Forwarding (booplet-njt).** The message menu's **Forward** opens a picker of
joined chats (recent first, filtered by name) and sends a *copy* of the message:
`booplet_ui_model::forward` strips `m.relates_to`, `m.new_content` and the
legacy reply fallback (body `> ` lines and an `<mx-reply>` element, the Matrix
spec's "Rich replies" rule), then keeps the rest of the content verbatim. The
copy's `url`/`file` is the source event's, so a picture or file is **not**
downloaded or re-uploaded; the target bridge fetches the same mxc from the local
homeserver. Each target row carries the room's `com.beeper.room_features` reason
when it cannot accept the msgtype, or a caption the bridge rejects at `-2`; a
greyed row stays visible and its press toasts the same sentence. **Space** on a
row (or its check box) checks it and **Ctrl+Enter** (or the **Send to N** button)
sends the checked set, one copy per target; a checked chat stays in the set when
a later filter hides it, and a partial failure names the targets that failed
(booplet-njt.1). The transport (`live_write::forward`) re-reads the target's
event and posts one `send_raw` `m.room.message`/`m.sticker`, so unknown newer
media fields travel untouched and an encrypted room still encrypts the event. A
read-only build greys Forward with "This build cannot send"; the mock keeps a
local copy. Research: [`research/njt-forward.md`](research/njt-forward.md).

**Arrivals and notifications (booplet-184).** A live backend publishes inbox *diffs*, not
timeline appends, so "a message arrived" is detected where the row is rebuilt:
`ClassicRoomList::handle_response` compares each rebuilt `RoomRow.ts_ms` (the newest *real*
message) with the row it replaces before `upsert`, and emits `RoomListEvent::Arrived` after the
batch's diffs. `live.rs` forwards it as `BackendEvent::Arrived`, so the UI row is already up to
date. Quiet by construction: `arrival_from` ignores our own echo from another device, a redacted
newest message, hidden rooms and spaces; the sync loop drops the first response of every
sync-stream generation (cold start, warm start, reconnect) and anything timestamped before it went
live, and the cache/store/preview passes never produce arrivals. `AppState::notify_arrival`
builds `notify::Incoming` from the arrival alone and the policy (`notify::policy_from`) reads the
Notifications settings page — enable, previews, sound, mentions-only and the per-account rows. The
open chat only counts as on screen while the window has focus (`AppSpec::on_focus`). Delivery goes
through `notify_desktop::SystemDesktop` in a live Linux build: the XDG portal on Wayland (whose
`ActionInvoked` carries the activation token `AppHandle::activate` needs) with
`org.freedesktop.Notifications` as the fallback, one thread and session-bus connection, per-chat
replacement, and a click queue that `poll` drains — it selects the chat and opens the window. A
click writes nothing to the account; read markers still require `can_write`.

**Persistence:** `ui-state.json` holds `last_chat` (`BOOPLET_UI_STATE` overrides the path).
`ui-settings.json` (`settings::STORE_VERSION = 4`) holds appearance, notification and privacy
preferences, the 24-entry MRU (`recent`), the global search chips and the key remaps
(`shortcuts`, `#[serde(default)]` like `start_on_login`, so no bump is needed). The Notifications page is not decoration: the policy
is derived from it on every decision (`AppState::policy_for`), and its "Start on login" switch
owns the XDG autostart file (booplet-dj1; `start_on_login` is a `#[serde(default)]` field, so a
file written before it keeps the default and no schema bump is needed). A corrupt store resets and is kept as `.corrupt`
with a banner. Older versions migrate, and a newer version is never overwritten. Fixtures and
headless runs open **no** store.

## 6. Media (why the viewer is the way it is)

- **Lightbox state:** `media_viewer::Viewer` owns the gallery, index, zoom/pan, textures and
  saved path. `AppState.lightbox` mirrors the current item's id, so the bubble's `matched` slot
  and the Escape table read one value. The picture keeps `MatchedPhotoKey(message id)` in the
  bubble and in the overlay, so it flies in and out, including from a gallery cell. Zoom is
  `El::scale` and pan is `El::offset`, clamped in the view. The stage clips, so a zoomed portrait
  cannot paint over the header.
- **Textures:** the viewer requests `view:`-prefixed blobs at `VIEW_PX = 1280` into its own
  `media_cache::TextureCache` (6 entries **and** 48 MB), which clears on close. The filmstrip
  reuses a resident bubble texture or requests `view:thumb:<mxc>:112` into an 8 MiB cache.
- **Voice:** `media_audio` decodes in pure Rust (`symphonia` for Ogg/Vorbis, MP3, AAC, WAV and
  FLAC; `opuscule` for Opus). Decode is synchronous: a first note costs about 20 ms in a release
  build before it starts. A note over 30 minutes (`MAX_SECONDS`) is refused from the container
  header before decoding. The sink is `cpal` on **Linux only** and is built lazily on first play.
  `FakeSink` is used in tests and headless runs, and the real sink's constructor panics under the
  test harness. A live note requests its original as an `audio:` key. **macOS voice notes are
  silent** (no sink is linked there).
- **Video:** this crate has no decoder and GStreamer is ruled out. The lightbox shows the poster
  (the bridge thumbnail or blurhash), the length, **Save…**, and **Open in player** once the bytes
  are here (`media_video::ExternalPlayer`: `xdg-open` on a staged copy in the app's temp folder,
  one file per media key, stale files swept after ten minutes). A saved clip is also handed to
  `rune::Player`, which plays in place on macOS/Windows and reports `Failed` on Linux. There is no
  frame extraction from the clip.
- **Save:** writes into Downloads as `beeper-<kind>-<id>.<ext>` and never overwrites. There is
  no portal and no dialog. `media_save_dir` is `None` in fixtures, so tests cannot write to the
  developer's folder.
- **HEIC:** decoded through libheif only with `--features heic`. Otherwise the box shows a
  labelled, blurhash-tinted placeholder. Release builds enable `heic`.
- **Desktop seams:** the file picker, audio sink and external player are traits with fakes. The
  real implementations panic if constructed under the test harness, so no test can open a
  portal, a device or a process.
- **Known limits:** zoom is buttons/keys only, because Rune has no wheel handler on a plain
  element. On a narrow window the filmstrip shows a window of thumbs with an "N more" chip. The
  gallery is the loaded page, not the whole room. Animated (Lottie) stickers fall back to the
  labelled card.

## 7. Keyboard and layers

- `shortcuts::ROWS` is the only place a *default* chord is written. Chords are Rune `Keybind`
  literals (`mod+k`), which resolve to ⌘ on macOS and Ctrl elsewhere. The help sheet, the search
  row's keycap and `mac::MENU` read the same rows. ⌘/Ctrl+1…9 open the Nth chat of the filter;
  there are deliberately no network-filter chords. `tests/keys_shortcuts.rs` presses every chord
  on both mappings, and `no_chord_is_bound_twice_where_both_rows_apply` fails if an always-on
  row can be shadowed.
- **Shortcuts are remappable** (Settings → Shortcuts, booplet-x0u.6). Every row has a typed
  `ShortcutId`; the store keeps `[{id, keys}]` with `#[serde(default)]`, so no schema bump and a
  file written before the page existed reads as all defaults. A stored id this build does not
  know, an unparsable chord or a chord with no modifier is dropped with a log line — one bad
  entry never resets the file. The page's **Change** captures the next bindable chord (one
  chord: Ctrl/⌘/Alt or a function key; a bare letter would be typing), `shortcuts::conflict`
  refuses a chord another row that can be active at the same time already owns and names it,
  and **Reset** / **Reset all** restore the defaults. Dispatch, the help sheet and the search
  row's keycap read the `Keymap` overlay, so the chord that fires and the chord that is shown
  are one value. The field's own chords are listed without a Change box: the editor owns them.
  Escape is Rune's modal dismissal, so it closes the sheet (and any capture with it); the row's
  **Cancel** stops a capture without leaving the page.
- **Focus is visible and Tab follows the layout** (booplet-x0u). `view::view` sets
  `Cx::focus_ring` from the palette and turns on `Cx::web_focus`; `mac::run` sets
  `App::tab_visits_controls(true)`, so every pressable control with a real role is a Tab stop in
  document order, and the window's Tab is not limited to fields and lists. `Tip::button()` names
  an icon-only control once (role, label, tooltip). Hover-only controls rest at zero group
  opacity, which Rune's focus machine treats as unreachable, and inbox rows are
  `tab_index(-1)` (one stop for the list; arrows walk the rows). A control that shows focus its
  own way keeps `no_focus_ring` (rows, menus, fields). Modals already trap and restore focus;
  `tests/keyboard.rs` asserts Settings and the switcher do, and that every Tab stop has a name.
- **Chat and message chords** (booplet-x0u). The inbox list owns **Menu**/**Shift+F10** in its own
  `on_key` (Rune routes a focused control's keys before the window's), opening `view/row_menu.rs`:
  Open, Archive, Pin, Mute, Mark unread. **Ctrl+U** opens the newest unread, **Ctrl+Shift+U**
  marks the open chat unread, **Ctrl+Shift+E** archives every read chat (pinned stay; the one
  inbox gate). In the timeline **Ctrl+Shift+↑/↓** move the message selection (the pinned action
  bar is the cursor) without taking focus from the composer; **Ctrl+Shift+M** opens the selected
  message's menu focused on its first item, **Ctrl+Shift+R** replies to it (else the newest),
  **Ctrl+Shift+C** copies its text, **Ctrl+Shift+O** opens its media or plays its voice note,
  **Ctrl+Shift+S** saves its original file (a file attachment or a voice note's audio, through
  `file_save.rs`), and **Ctrl+Shift+H** opens its first link. **Ctrl+Shift+T** flips light/dark.
  The hover action bars, pictures, reaction pills and file/voice controls are not individual Tab
  stops: their keyboard path is the selection plus these chords. A voice note's waveform is the
  one exception: it is a slider (`El::on_step`/`on_step_limit`), so Tab reaches it and the arrows
  seek one bar, Page keys ten, Home/End the ends (booplet-x0u.3).
- **Escape is one stack:** `shortcuts::layers(&state)` lists the open layers bottom to top
  (`CompactChat`, `Context`, `ComposerMode`, `Completion`, `AttachMenu`, `Picker`, `MessageMenu`,
  `ReactionPicker`, `Reactors`, `Find`, `Info`, `GlobalSearch`, `Switcher`, `NewChat`,
  `Forward`, `Lightbox`, `Settings`, `Wizard`, `Source`, `Help`). `top_layer` alone decides what Escape closes, and one
  press pops exactly one layer. A new overlay is added to this enum instead of handling Escape
  itself. `Layer::Context` is the live `/context` search window (booplet-38b): Escape returns to
  the newest messages (`BackToLatest`) and restores the writable composer. Like `CompactChat` it
  is the conversation rather than a modal, so it does not swallow the app's global chords, and
  it sits under the find bar and the menus — Escape closes those first. **Ctrl+Shift+N** (or the
  banner's **Newer** button) pages the window toward the tail (`Backend::request_newer`,
  `Timeline::paginate_forwards`); `BackendEvent::TimelineEnd` retires the affordance when the
  room's newest event is loaded.
- Composer chords (⌘Z/A/C/V, Shift+Enter, Tab) stay in the field. `composer::input_key` calls
  `shortcuts::on_input_key` first, so only app chords escape the field.

## 8. Running and verifying

Run inside `nix develop` from the repo root, using the shared `./target`. Never `cargo clean`,
and keep at least 6 GB free.

```sh
cargo test --workspace                      # mock; no display, session or network
cargo clippy --workspace --all-targets
scripts/check-readonly.sh                   # must exit 0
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

# live, read-only: one live process at a time (docs/AGENT-RULES.md)
mkdir -p /tmp/blqa && flock -n /tmp/blqa/live.lock cargo run -p booplet-rune --features live
```

- Snapshots are **offscreen**: `--snap` uses the app's own renderer, with a throwaway HOME/XDG
  tree (`scripts/qa/lib.sh`). The mock clock is frozen with `BOOPLET_NOW`, so a run that changes
  nothing produces byte-identical goldens.
- The matrix is `docs/qa/rune/wide-{400,700,1000,1400}-{1,1.5,2}x.png`. 400 is compact, 700 is
  exactly `WIDE_AT` (the sidebar mounts), and 1000/1400 are wide. Scenes (`scene-*.png`) are
  registered in `rune-snap.sh`, and each motion script in `scripts/qa/*.json` produces a strip
  and a linted trace.
- `live` builds compile out the mock, scenes and add-account flows, and the tooling flags exit 2.
- Live screenshots go only in `docs/qa/live/` (gitignored).
- CI: `.github/workflows/ui-rune.yml` (gates, `--locked --offline` build, tests, strict
  snapshots on Mesa lavapipe) and `release.yml`.
- macOS: `scripts/mac-app` builds and signs `dist/Booplet.app`. See
  [`port/macos.md`](port/macos.md) for notarization and the smoke checklist.

### Trace schema (for lint authors)

The first line is `{"type":"header","width","height","hz","scale","units":"pt","clock":"virtual"}`.
Each frame is `{"t": ms, "n":1, "e":[[id,x,y,w,h,opacity,radius,flags],…], "m":[{"id","nm",…}],
"g":[gone ids], "quality":{"animating":bool,"why":[…]}, "tk":[…], "ev":[…]}`. In `flags`, bit 0
is `ANIMATED`, bit 1 `SCROLLING` and bit 2 `CLIPPED`. `e` rows are written only when an
element's state changes, so a lint must carry the last state forward. Elements are keyed or
trace-named.

### Performance budgets

| Measure | Budget |
|---|---|
| RSS, mock | ≤ 150 MB |
| RSS, live | ≤ 250 MB (`docs/qa/rune-live-rss.md`) |
| Start to interactive | < 1 s |
| Idle CPU | 0: the trace ends in idle frames; `rune-idle.sh` measures a real window |
| Inbox and timeline scroll | 60 fps |

### Manual QA scenarios

Mock scenarios are driven headlessly with `--script`/`--trace` or in-process tests. Live
scenarios are read-only and run one process at a time.

1. **Inbox (mock):** step through every filter chip, use ↑/↓/Home/End/Enter, and archive then
   unarchive the cursor row. *Pass:* pinned-first then newest at each step, the archived row
   moves between All and Archive, the cursor is not lost, and the trace lints clean.
2. **Breakpoint sweep (mock):** go 400 → 699 → 700 → 1000 and back with a chat open. *Pass:* the
   sidebar mounts at 700, the page survives each crossing, and nothing is clipped or at negative
   x (`tests/layout.rs`).
3. **Escape layering (mock):** open Settings → Manage accounts → Add account → shortcut sheet,
   then press Escape repeatedly with a wizard field focused. *Pass:* one layer closes per press,
   the composer keeps its draft, and toasts stay on top.
4. **Live inbox (read-only):** compare the first paint with `booplet inbox-report`. *Pass:* same
   order and timestamps, no raw `@user:server` labels, DMs have no sender prefix.
5. **Live media (read-only):** open a chat with an image, a sticker and a link preview, then
   switch chats. *Pass:* each key is requested once, paints a decoded texture and is cancelled on
   switch (`docs/qa/rune-live-media.md`).
6. **Live full-history search (read-only):** Ctrl+F in a long chat and type a word from a message
   older than the loaded page. *Pass:* the count grows while "Searching older messages" shows
   progress, Stop freezes it, the hit row jumps with a **Viewing an older message / Back to
   latest** banner, the target is rung, and Back to latest (or Escape) returns to the newest
   messages with the composer writable again. Ctrl+Shift+N (or the banner's Newer) pages toward
   the newest messages inside the window; the Newer control goes away once the room's newest
   message is loaded.
7. **Live send (user only):** `docs/qa/rune-live-attach.md`. Agents must not run it.

## 9. Conventions

1. **Change state only through `AppMsg`.** The view never mutates `AppState`. Use
   `.on_press_tx`/`.on_submit`/`on_input_change` to call `s.update(...)`.
2. **Keys are newtypes.** Add them to `keys.rs` and use them in the view and the test. Never pass
   a literal to `key`, `scroll_*`, `Cx::layout*` or `matched`.
3. **Rows carry ids, never indices.** A virtual row's handler finds its item by id.
4. **Motion goes through `motion::*`.** Use presence for mount/unmount, springs for in-place
   changes and `history()` for back-pagination. No new easing curves.
5. **Selectable text** needs `selection_group(true)` on the conversation container. A new bubble
   variant keeps the body's `MessageBodyKey`. A hover-only control is a `hover_group()` row plus
   `group_opacity(0.0, 1.0)` on an out-of-flow child, never an `on_hover_change` that mounts
   content in flow: a hover must not move layout (§10).
6. **Writes live only in gated code.** No matrix-sdk outgoing API outside `live_write.rs` (and its
   gated callers in `live.rs`/`write_live.rs`). Never add an ungated write to make a test pass.
7. **No `unwrap`/`expect`/`panic!` outside tests, and no `RefCell`.** Use `Option` and return
   early.
8. **Desktop side effects go behind a seam** with a fake (picker, audio sink, external player,
   notifications), and the real implementation must refuse to run under the test harness.
9. **Every visible feature gets an in-process test *and* a snapshot scene.** A screenshot alone
   is not evidence: the bake-off shipped three identical composer PNGs.
10. **Keep files under about 800 lines** where practical, splitting by capability and updating
    §1. `app.rs` and `live.rs` were split into `app/` and `live/` submodules (booplet-wz9);
    `roomlist`, `search_index`, `shortcuts`, `settings`, `media_live`, `timeline_bubble`,
    `wizard` and `search_state` follow the same pattern (booplet-8zm). `write_live.rs` stays
    one file on purpose: `check-readonly.sh` requires every account write to live in it.

**Gates for every change:** `cargo test --workspace` and clippy pass, `check-readonly.sh` and
`check-rune-pin.sh` pass, new or changed screens have a golden in `docs/qa/rune/`, motion scenes
pass the lint, and there is no new `unwrap`/`expect`/`panic!`/`RefCell` outside tests.

## 10. Known issues and Rune limits

- **ZWJ family emoji** (👨‍👩‍👧‍👦) draws monochrome. That is the font's own artwork, not a
  fallback bug: HarfRust composes it into one `NotoColorEmoji.ttf` glyph whose CBDT bitmap is
  greyscale, and no other installed face composes the family. `scripts/qa/rune-emoji-colour.py`
  fails on a real monochrome-fallback regression and treats this glyph as expected.
- **A hover must not move layout.** A message's action bar and an inbox row's action pill are
  mounted always, out of flow, at `group_opacity(0.0, 1.0)` inside a `hover_group()` row:
  hovering paints them in with no `AppMsg`, no view commit and no re-flow (booplet-6ba). The
  earlier attempt put `on_hover_change` on the timeline row and mounted the bar **in flow**, and
  the bar appearing under the pointer pushed every row below it down: the press or selection drag
  that followed resolved against geometry that had already moved, so a press on a link card did
  nothing and a drag across bubbles selected only the first one. Rune's hit test reads the frame's
  drawn rects, so *a hover handler that re-flows the list* was the hazard, not hover tracking
  itself. A press on a bubble still pins its bar (`AppMsg::ShowActions`, which the keyboard and
  menu paths read). The vendor patch `vendor/rune/local/0001-…` closes the rest of it: a control a
  hover group hides takes no press while its group is not hovered, so a touch tap or a press after
  a scroll cannot land on an invisible button (worth filing upstream).
- **Fractional scaling** is only proven through Rune's offscreen renderer. A compositor run is
  part of manual QA, not the unit gates.
- **Desktop notifications are Linux-only and one-way.** `notify_desktop` speaks the freedesktop
  interfaces; macOS and Windows keep `notify::Noop` (the `UNUserNotificationCenter` half needs the
  signed bundle). Nothing withdraws a notification when the chat is read or the app comes forward,
  a Wayland session whose portal has no notification backend falls back to the daemon, and a
  daemon click has no activation token (the compositor may only mark the window urgent). Closing
  to a tray is booplet-e16.
- **Global search on live** covers every chat the client has decrypted, from a local encrypted
  index (booplet-2th): the rooms it has opened plus a throttled, resumable `/messages` backfill in
  inbox order, bounded to 365 days / 150k rows / 200 MB. It is not an archive: a chat the user
  never opened and the backfill has not reached yet has no message results for that search (chat
  names still match), and clicking a hit opens a read-only `/context` window until **Back to
  latest**. (The in-chat find bar is different: it walks the open room's whole decrypted history,
  booplet-qcv.)
- **A failed send retried after a restart** has no `SendHandle` (the `Outbox` is memory-only).
  It falls back to a fresh queued send only while the room stays open.
- **Attachment progress** is time-based. The SDK's queued upload exposes no per-byte progress.
