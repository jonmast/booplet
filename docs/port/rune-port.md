# Booplet on Rune — port architecture and work packages

- **Status:** foundation merged on `ui/rune`; GTK remains the daily driver until parity.
- **Decision:** `docs/decisions/ui-toolkit.md` (Rune wins; rev pinned).
- **Bake-off evidence:** `docs/experiments/rune/REPORT.md`, reviews A and B.
- **Crate:** `crates/ui-rune` (bin `booplet-rune`) + `crates/ui-model` (shared, UI-agnostic).

This document is the map for parallel agents: what exists, the rules that keep the port from
repeating GTK's crash classes, how to verify a change without a compositor, and a package split
with explicit file ownership so two agents never edit the same file.

---

## 1. Architecture

```
crates/core                     auth, session, sync, roomlist, inbox state, emoji data, media ids
      │
crates/app (GTK4)               daily driver; unchanged
      │
crates/ui-model                 plain view models + fixtures + backend adapters
   model.rs      Chat, Msg, Network, Tick, Media, InboxFilter, Account (no UI types)
   backend.rs    Backend trait + BackendEvent/ChatDiff (the one cross-thread channel)
   mock.rs       deterministic 1,000-chat fixtures, timelines, older pages, stream
   fuzzy.rs      subsequence scoring for Ctrl+K
   live.rs       READ-ONLY live adapter (core roomlist + matrix-sdk-ui timeline), feature `live`
      │
crates/ui-rune                  one owner, one view function, Rune
   app.rs        AppState + AppMsg + update(): the single owner
   input.rs      on_key (delegates to `shortcuts`) + frame poll
   shortcuts.rs  the one shortcut table: rows, Escape's layer stack, dispatch, help rows
   keys.rs       typed key newtypes (RowKey/ScrollKey/MatchedKey/…)
   anim.rs       spring/fade/slide/presence/matched math, pure and unit-tested
   motion.rs     named transitions for call sites (1–2 lines each)
   theme.rs      palette/type scale
   photos.rs     procedural mock photos (real Pixels through the GPU path)
   util.rs       clock/day/preview formatting
   info_panel.rs chat info's breakpoint, people and shared-media model (P11)
   search_state.rs / search_hits.rs  the find bar and global search state + ranges (P11)
   notify.rs     the notification policy and the desktop seam (P11)
   media_viewer.rs  the lightbox's state (gallery, zoom/pan, save, video player)
   media_audio.rs   pure-Rust voice-note decode + the output-sink seam (Batch C)
   media_cache.rs   the viewer's texture LRU (bounded by entries *and* bytes)
   media_voice.rs   the voice-note transport + waveform (frame-clock clock)
   media_sticker.rs sticker rendering (texture / emoji / labelled card)
   media_video.rs   poster frame, transport and the saved-file fallback
   media_heic.rs    the HEIF consumer (`timeline_heic` decode → Rune RGBA)
   media_save.rs    Save to Downloads + the port's own PNG encoder
   view/         mod.rs (responsive shell + toasts), inbox.rs, timeline.rs,
                 composer.rs, switcher.rs, lightbox.rs, widgets.rs
   main.rs       AppSpec, scenes; no logic beyond wiring
   tests/        composer.rs, layout.rs, keys.rs, timeline.rs, media.rs (in-process Runtime)
```

### State model (the "if it compiles, it works" part)

- **One owner:** `AppState`. Handlers and `poll` receive `&mut AppState`; the view is a pure
  `&AppState -> El` function. There is no widget tree, no callback into a widget, and no
  `RefCell`, `Rc<RefCell<_>>` or interior mutability in UI code. Re-entrant signal handlers cannot
  be expressed, which removes GTK crash class 1.
- **Messages:** every mutation is an `AppMsg` variant applied by `AppState::update`. A new
  behaviour is a new variant plus one arm; it is greppable and unit-testable with `Tx::default()`.
- **No panicking calls on UI paths:** `crates/ui-rune/src/lib.rs` denies clippy
  `unwrap_used`/`expect_used`/`panic` outside tests. Indexing is avoided: lookups by id return
  `Option`, and a missing id is a no-op, never a wrong-chat action.
- **Typed keys:** Rune resolves `key()`/`Cx::layout()`/`scroll_*`/`matched()` by string, and a typo
  is a silent no-op. Every key is a newtype in `keys.rs`; `tests/keys.rs` asserts the slice's keys
  resolve at runtime. A new view feature must add a newtype, not a literal.
- **Backend boundary:** `Backend` is a *source*. Sending is owned by `AppState` (local echo); the
  live adapter has no outgoing call. `take_events()` is the only channel from the Matrix thread.
- **Live-send gate:** `crates/ui-rune/Cargo.toml` has `default = []`, `live = [...]`,
  `live-send = ["live", "booplet-core/live-send", "booplet-ui-model/live-send"]`.
  `AppState::can_compose` returns false for
  a live backend unless `cfg!(feature = "live-send")` **and** the backend reports it can send.
  The live adapter reports false unless the `live-send` feature is compiled in (P12); even then
  only text and replies are reachable, through the one typed module
  `ui-model/src/live_send.rs`. `scripts/check-readonly.sh` and
  `scripts/qa/check-rune-pin.sh` enforce both halves of the gate.

### Responsive shell

`WIDE_AT = SIDEBAR_MIN (320) + CHAT_MIN (380) = 700`. There is **no icon rail** in this port: the
inbox column is the sidebar alone, and the filters live in the chip cluster above the list. That is
a deliberate divergence from GTK, whose 48 pt rail held Inbox/Archive, the six network buttons,
search, settings and the account avatar; here Archive is an `Archived` chip, the networks are
network chips with their counts (and a red dot for a disconnected account), and search, new-chat
and settings are the header's three icon buttons (the gear opens Settings, exactly like Ctrl/⌘+,).
The rail's Inbox/Archive badge totals are the header's unread badge, which always counts the
view you are in: on the default All view that is exactly the rail's Inbox total, and in the Archive
it is the archive total. The layout is computed from the current width on every frame — there is **no persisted mode and no
compact pin**. At or above `WIDE_AT` the sidebar mounts with a presence transition
(`motion::presence_sidebar`); below it the shell is a two-page stack: the inbox list is the root
page, and the open chat covers it with `motion::compact_page_forward`. The chat header's back
button, Escape and Alt+Left return (`Layer::CompactChat`, bottom of the Escape stack), Ctrl+0
returns and focuses the list, and a resize across the breakpoint keeps the page the reader was on.
The header shows an unread-elsewhere count. `tests/layout.rs` covers opening a chat and going back
at 400, resizing in both directions, re-entering wide from a compact start (the GTK 8fcbd17 trap),
and asserts the compact motion trace (`compact-motion.jsonl`) stays in-window and at rest.
Chat-info's round `i` is mounted **inside the conversation column**, so it belongs to the chat
page and is not mounted (or hit-testable) while the compact inbox page is showing
(QA round 3, P2-4).

### Motion

- `anim.rs` owns the math: `Spring` (`POP` underdamped, `SMOOTH`/`SETTLE` not), `Fade`, `slide`,
  `Presence` (enter/exit state machine), `lerp_rect` for `matched`, `origin_scale`,
  `scaled_offset`, `bounce`. All functions take explicit `t`/`dt`; tests assert values at chosen
  times instead of sleeping.
- `motion.rs` names transitions: `enter_pop`, `enter_smooth`, `presence_sidebar`, `switcher_card`,
  `latest_pill`, `pop_in(from)`, `picker_growth`, `overlay_fade`, `history`.
- A call site is one or two lines: `.transition(motion::enter_pop())` and/or
  `.motion(tok::motion::POP)`. New animations use these tokens; no easing curves in view code.
- `--trace` + `scripts/qa/rune-motion-lint.py` enforce the invariants: nothing animates outside
  the window, no run exceeds 1.2 s, and the tail of the trace has zero animating elements.

### Live backend (foundation, read-only)

`crates/ui-model/src/live.rs` (feature `live`):

1. loads the stored session from `booplet-core` and builds the Matrix client;
2. paints the inbox from the warm row cache, reconciles the local store, then runs
   `ClassicRoomList::run` and maps `RoomDiff` → `ChatDiff` (pinned-first order preserved);
3. opens **one** room timeline at a time with read-receipt tracking **disabled**;
4. calls `booplet_core::eventcache::seed_from_history` before building the timeline, so a chat
   opens in one round-trip instead of matrix-sdk's 3 s `prev_batch` wait;
5. answers `request_older` with `paginate_backwards` and re-sends the mapped page.

Rich mapping (media textures, edits, redactions, reactions on redactions, per-message profiles,
delivery reports) still lives in `crates/app/src/live/timeline.rs`; package P8 converges it into
`ui-model` behind plain structs. The GTK app must keep building throughout.

---

## 2. Running it

All commands run in the worktree (`/home/jon/beeper-lite-wt/ui-rune`) and use the **shared**
target dir (`/home/jon/beeper-lite/target`; a `target` symlink points at it). Never `cargo clean`;
keep ≥ 6 GB free (`df -h /`).

```sh
# tests (mock; no display, no session, no network)
CARGO_TARGET_DIR=/home/jon/beeper-lite/target nix develop -c cargo test -p booplet-ui-model -p booplet-rune

# read-only and pin gates
scripts/check-readonly.sh
scripts/qa/check-rune-pin.sh

# build + all golden snapshots + motion sheet + trace lint
scripts/qa/rune-snap.sh                  # re-execs into the devshell itself
RUNE_SNAP_STRICT=1 scripts/qa/rune-snap.sh   # also fail if git sees changed PNGs

# one frame at a virtual time, no window
target/debug/booplet-rune --snap out.png --size 400x900 --scale 2 --theme dark --at 0.4
target/debug/booplet-rune --snap shot.png --size 1000x800 --scene switcher --at 0.2
target/debug/booplet-rune --strip sheet.png --script scripts/qa/rune-motion.json --every 4
target/debug/booplet-rune --trace out.jsonl --script scripts/qa/rune-motion.json --duration 4.5
python3 scripts/qa/rune-motion-lint.py out.jsonl --width 1000 --height 800

# live, read-only (never run a live-send build; one live process at a time)
pgrep -af 'booplet|booplet-gtk'    # must be empty first
nix develop -c cargo run -p booplet-rune --features live     # always live; signs in in-app
```

Snapshots are **offscreen** (`--snap` uses the app's own renderer, not a compositor) and the mock
clock is frozen with `BOOPLET_NOW` (inbox relative times and day dividers are derived from it), so
a no-op run produces byte-identical goldens. The matrix is
`docs/qa/rune/wide-{400,700,1000,1400}-{1,1.5,2}x.png`; 700 is just below `WIDE_AT` (748) and
1000 is the wide case. Scenes:
`scene-switcher`, `scene-history`, `scene-typing`, `scene-lightbox`, `scene-emoji` (the emoji gate),
plus `motion-sheet.png` and `motion.jsonl` (both gitignored and regenerated).

`docs/qa/live/` is the only place for live screenshots and is gitignored.

### Trace schema (for lint authors)

First line: `{"type":"header","width","height","hz","scale","units":"pt","clock":"virtual"}`.
Each frame: `{"t": ms, "n":1, "e":[[id,x,y,w,h,opacity,radius,flags],…], "m":[{"id","nm",…}],
"g":[gone ids], "quality":{"animating":bool,"why":[…]}, "tk":[…], "ev":[…]}`. `flags` bit 0 is
`ANIMATED`, bit 1 `SCROLLING`, bit 2 `CLIPPED`. `e` rows are written only when an element's state
changes; a lint must carry the last state forward. Elements are keyed or trace-named.

### Perf budgets (pass/fail for later packages)

RSS ≤ 150 MB mock / ≤ 250 MB live; start to interactive < 1 s; 0 idle CPU (`--trace` ends with
idle frames and the runtime's "at-rest frames … the window draws none" line); 60 fps inbox and
timeline scroll. `scripts/qa-measure.sh` measures map time, RSS and idle CPU on a private sway.

---

## 3. Conventions

1. **State only through `AppMsg`.** Do not mutate `AppState` from the view; use `.on_press_tx` /
   `.on_submit` / `on_input_change` to call `s.update(...)`.
2. **Keys are newtypes.** Add to `keys.rs`, use in the view and in the test. Never pass a literal to
   `key`, `scroll_*`, `Cx::layout*` or `matched`.
3. **Rows carry ids, never indices.** A virtual row handler must find its item by id; the row key
   function returns the typed key for that id.
4. **Motion through `motion::*`.** Presence for mount/unmount, springs for in-place changes,
   `history()` for back-pagination. No new easing curves.
5. **Selectable text needs `selection_group(true)`** on the conversation container; a new bubble
   variant keeps the body's `MessageBodyKey`.
6. **No live writes.** No matrix-sdk outgoing API in `ui-model`/`ui-rune`. `live-send` stays off by
   default and is never run by an agent.
7. **No `unwrap`/`expect`/`panic!` outside tests. No `RefCell`.** `Option` + early return.
8. **Every visible feature gets a test** in `tests/` (in-process) *and* a snapshot scene. A
   screenshot alone is not evidence (the bake-off shipped three identical composer PNGs).
9. **Keep files under ~800 lines.** Split a view module by capability; update this map.
10. **Commit small.** The provider has outages; leave the tree compiling and tests green.

---

## 4. Work packages (parallel-safe)

Each package owns files *exclusively*; shared files are append-only and reviewed by the integrator
named for that file. A package may add new files freely (prefix them with the package area).
Dependencies are listed so packages can start without waiting where possible.

Shared-file rule: `app.rs`, `keys.rs`, `theme.rs`, `motion.rs`, `anim.rs`, `ui-model/model.rs` are
**add-only** with the integrator merging. If a package needs a breaking change to a shared type, it
writes a short note in `docs/port/rune-port.md` (this file) and does it in its own PR-sized commit.

### P1 — Inbox and filters
**Owns:** `crates/ui-rune/src/view/inbox.rs`, `crates/ui-rune/src/inbox_*.rs` (new),
`crates/ui-rune/tests/inbox.rs` (new), `docs/qa/rune/scene-inbox-*.png`.
**GTK reference:** `crates/app/src/ui/inbox.rs`, `crates/app/src/ui/compact.rs` (rail), state
actions in `crates/app/src/state.rs`.
**Deliver:** network filters (counts, unread dots; the transport was GTK's rail at first, later removed —
see the status note), filter chips for all Beeper states (All/Unread/DMs/Groups/Pinned/Archived +
per-network), pinned-first sort (already in `ui-model::model::inbox_order`), row actions (archive,
pin, mute, mark unread) applied through `AppMsg` (mock only; live disabled), draft/unread/mention/
muted presentation parity, empty states, keyboard row navigation (↑↓ + Enter), list insert/remove
motion, and snapshot scenes at 400/700/1000/1400.
**Acceptance:** `tests/inbox.rs` drives 1,000 rows, filters, and archive/unarchive by id; snapshot
matrix updated; motion lint still clean. **Depends:** none.

**Status (P1): delivered.** Filter chips for All/Unread/DMs/Groups/Pinned/Archived plus the
per-network chips in one wrapped compact cluster (hidden in Archive); the network chips carry
their counts, and the header's unread badge keeps the rail's space total for the current view.
Pinned-first ordering shared by the view and the keyboard cursor; hover actions (archive/unarchive,
pin/mute, mark unread, middle-click archive) through `AppMsg` with a live read-only guard; `You:`/
DM/group/`Someone:` previews from core's `preview_line` (mock fixed to use it); draft preview from
the live composer text; dot/count/`@`/muted badges, pin and mute glyphs, read-status checks, no
timestamp for a message-less chat; three empty states; ↑/↓/Home/End/Enter list navigation with
printable keys routed to the composer; reorder and removal slides (Rune's keyed-row measurement,
asserted frame-by-frame in `tests/inbox.rs`); snapshots `scene-inbox-{unread,network,pinned,archive,
zero,hover,disconnected}-*.png`; `scripts/qa/rune-inbox-motion.json` + trace lint for the reorder.

**Status (P1, rail removed 2026-11-16 — deliberate divergence).** The design decision is to drop
GTK's 48 pt icon rail at every width: it duplicated the filter chips and cost the list ~150 pt of
vertical space. What it uniquely held moved into the list header and the chips: search, new-chat
and the settings gear are the header's three icon buttons (`InboxSearchKey`, `InboxNewChatKey`,
`InboxSettingsKey`; the gear opens Settings like Ctrl/⌘+,), the account avatar and title/count
were already there, Archive is the `Archived` chip, and the six network buttons are the network
chips — with their counts and a red dot for a disconnected account. The chip cluster is one
wrapping row (`filter_chips`), filters first then networks, compact 22–24 pt chips: three lines at
the 320 pt pane instead of the old four rows plus spacers, and nothing scrolls out of pointer or
screen-reader reach. The state chips deliberately carry no numbers — the header's unread badge is
the space total, and a per-chip count appearing on the first archive would re-wrap the row and
shift the list under the pointer (`an_archive_removal_does_not_snap_the_rows_below` in
`tests/inbox.rs` caught exactly that). Network counts sit in a fixed-width slot so a 9→10 change
cannot re-wrap their two rows. `WIDE_AT` falls to 700 (sidebar 320 + chat 380); the rail-only
`RAIL_W`/`RailKey`/`RailSpaceKey`/`RailNetKey`, the rail helpers and `view::widgets::rail_button`
are gone, and `tests/{keys,layout,macos,inbox}.rs` assert the new header entry points and that no
`rail` node exists.

**Status (P1, D1 addendum 2026-11-16): the favourites grid and the edge arrival.** A pin is a
favourite (GTK's own rule: `favorite || pinned`; this model has no separate flag), and
`inbox_chrome::favourites` draws up to nine of them in a wrap grid under the chips — five cells at
the sidebar's 320 pt, with the column count following the pane (`favourite_columns`, six at 400), so
a wider or narrower inbox reflows instead of clipping. A cell carries the avatar, the name's first
word, the open chat's accent ring (on the cell, not a circle around a group's square composite), an
unread dot and a muted chat's quiet name; click/Enter opens, ←/→ walk the strip, ↑/↓ walk the list,
printable keys reach the composer. The grid is a growth stack whose lines are `animate_layout` rows,
so a newer pin's cell enters through `motion::enter_pop` and the cells after it spring to their new
x — `tests/inbox.rs` reads that frame by frame. `ChatDiff::Added` now enters at the list's edge with
presence and a real animated commit (`AppState::fresh_rows`, since a backend event is not
input-caused): the arriving row slides and fades while the list anchors the reader's rows.
Goldens `scene-inbox-favourites-{400,1000,1400}` (400 is the compact shell, which has no inbox at
all — GTK's compact mode hides it too); `scripts/qa/rune-favourites-motion.json` + trace lint
(longest run 967 ms, at rest).
**Gaps:** favourites are pins (a separate favourite flag would need `Chat` and the live mapper);
per-network filtering is Inbox-only because `InboxFilter` is one enum, so the network chips hide in
Archive; row actions are refused on a live backend (toast) rather than attempting a write; the
strip's intra-line reorder springs, but a cell that moves to a different line is re-parented and
re-enters rather than travelling between lines; Ctrl+E (archive current) and Ctrl+; (toggle
Archive) arrived with Batch E below; the Ctrl+1…6 network chords are **not** coming — ⌘/Ctrl+1…9
stay "the Nth chat", per the brief, and the help sheet says so.

**Status (P1, E addendum 2026-11-16): badges and the archive chords.** Every network now has its
own badge glyph (`i`, `SMS`, `WA`, `SIG`, `TG`, `DC`, `·`) and its own accent slot; the UI shrinks
two/three-letter forms to fit (`view::widgets::badge_pt`), `tests/inbox.rs` checks all six network
chips, and the `ui-model` model test checks uniqueness including the live mapper's `Other`
fallback. The mention badge is its own amber squircle (`theme::mention_fill`), not the unread
pill's accent circle: white text clears WCAG AA in both palettes (6.27:1 light, 5.12:1 dark,
asserted), and the shape differs too. Ctrl/⌘+E archives the open chat and leaves it open so a
second press moves it back; a live account gets the same "Read-only account" toast as a row
action. Goldens `scene-inbox-*`, `scene-switcher`, `scene-accounts-networks-1200` regenerated.

### P2 — Timeline rendering parity
**Owns:** `crates/ui-rune/src/view/timeline.rs`, `crates/ui-rune/src/timeline_*.rs` (new),
`crates/ui-rune/tests/timeline_render.rs` (new), `docs/qa/rune/scene-timeline-*.png`.
**GTK reference:** `crates/app/src/ui/chat.rs`, `crates/app/src/paint.rs`,
`crates/app/src/media.rs`, `crates/app/src/live/timeline.rs` (mapping semantics only).
**Deliver:** replies (quote + jump), reactions (toggle, counts, pop), edits (`edited` label +
updated body), redactions, media bubbles (image/video/voice/file/sticker), HEIC/HEIF decoding (the
GTK app needs libheif — do it behind a feature in core or `ui-model`), link previews fetched from
`com.beeper.linkpreviews` + og:image, galleries (multi-image), day dividers, delivery ticks/failed
state, sender grouping and per-message profiles, message selection across bubbles, and a real
scrollbar (Rune has none; build one with `on_scroll_offset` + a draggable thumb).
**Acceptance:** in-process tests for selection (exact text + copy), reaction toggle, edit/redact,
and a variable-height row measurement test; `scroll_anchor` test stays green; snapshots for every
bubble variant; motion lint. **Depends:** P8 for live data shapes; mock first.

**Status (P2):** done against the mock and P8's `Msg`/`MediaSpec`/`LinkPreview` shapes.
`timeline_rows.rs` plans rows (sender runs, five-minute gaps, day boundaries, ≤4-tile galleries,
reply targets) as pure functions; `timeline_bubble.rs` draws the variants (reply quote, text with
inline links, image/gallery/video/voice/file/sticker, link card, meta/edited/ticks, reactions,
action bar); `timeline_media.rs`, `timeline_reactions.rs`, `timeline_scroll.rs` and
`timeline_heic.rs` hold the media, reaction, scrollbar and HEIC pieces. `tests/timeline_render.rs`
(18 tests) drives selection across bubbles, reaction toggle + overflow, edit, local delete, reply
jump + its orphan toast, the scrollbar drag, link-card/inline-link URL requests, the failed-send
retry walk, gallery collapsing and variable-height measurement. Scenes: `timeline-{media,replies,
reactions,links,states,group,heic,text}`. **Known gaps:** an action bar is opened by a click, not a
hover (a row-level `on_hover_change` swallows presses and text-selection drags inside the row — see
§5); no reaction picker (P3) or "who reacted" list (P11); voice/video playback and gallery
`matched` flights are P6's; HEIC pixel decode needs `--features heic` + system libheif and is not
exercised by the default gates.

**Salvage (2026-11-15, uncommitted work resumed):** `tests/timeline_render.rs` is now 24 tests.
Additions: `timeline_blurhash.rs` decodes a Matrix `blurhash` (no new crate) so a photo's
placeholder arrives in its own average colour instead of a flat tint; `timeline_heic::aperture`
reads the `clap` box and crops HEVC's padded frame to the clean aperture (feature-gated decode);
a live sticker with a `MediaSpec` and no bytes draws its reserved box and a `STICKER` badge
rather than an empty bubble (a grouped sticker draws too); a notice row never draws a day divider
(the next message does, once); and the conversation reports `on_visible_rows` to
`AppState::media_window` so P8's media planner sees the viewport. Goldens regenerated
(`scene-timeline-*`). **Gaps:** the blurhash is reduced to its average colour (no DCT field is
painted), the HEIC aperture path needs `--features heic` + libheif and is untested in the default
gate, and the `on_visible_rows` hook only does anything on a live backend.

**D2 (2026-11-16):** the timeline's daily-driver gestures are in.
`timeline_menu.rs` holds the message-scoped popover state, the exact-body/link
copy, the source JSON and the mock reactor names; `view/timeline_menu.rs` draws
the context menu (quick reactions, Reply, React…, Copy text/link, Open link,
View source, Edit/Delete), the reaction picker (six quick emoji plus core
`emoji::popular`, anchored to the message bubble, `motion::picker_growth` from
its corner) and the who-reacted list. `timeline_typing.rs` is receive-only:
`m.typing` maps through `BackendEvent::Typing` with names from the room's member
store, the row sits under the timeline, expires after 45 s, and asks for no
frames once it hides. Rune's secondary gesture supplies right-click, long-press,
Menu and ⇧F10; an app-level `contextmenu, shift+f10` row covers a timeline with
no bubble focus. `tests/timeline_menu.rs` adds 15 tests (menu open/item
presence/Escape layering, exact clipboard text and URL, JSON sheet, picker anchor
and pose, hover/pinned reactors, typing show/hide/expiry, read-only refusals);
`tests/timeline_render.rs` stays at 24. Scenes: `scene-context-menu-*`,
`scene-reaction-picker-*`, `scene-reactors-1000`, `scene-source-*`,
`scene-typing-indicator-*`; `timeline-menu-motion.jsonl` and `typing-motion.jsonl`
lint clean. **Gaps:** the source sheet is the client's
`Msg` model, not the raw Matrix event; typing is receive-only by design; the hover action bar is
still click-opened (`§5`). **E addendum:** `Reaction` now carries `senders`, so the who-reacted
list shows the real display names on a live chip (the mapper resolves the room's joined members
and writes "You" for this account; an unknown id falls back to its localpart). The mock cast is
deterministic, and a reaction with no senders (older fixture) still falls back to the roster.
`tests/timeline_menu.rs` proves the sender list and the live-shaped popover,
`ui-model/tests/live_mapping.rs` proves the mapper, `scene-reactors-1000` shows You/Maya/Tom.

### P3 — Composer: emoji picker and `:shortcode`
**Owns:** `crates/ui-rune/src/view/composer.rs`, `crates/ui-rune/src/emoji.rs` (new),
`crates/ui-rune/tests/composer_emoji.rs` (new).
**GTK reference:** `crates/app/src/ui/composer.rs`, `crates/app/src/ui/emoji.rs`,
`booplet_core::emoji` (data/ranking is already in core, 16 tests).
**Deliver:** the picker must be attached to its origin — `El::above("composer-emoji", 8)` /
`El::anchored(..., Side::Top, Align::Start, gap)`, opening upward from the composer edge, same
width/aligned to the composer, growing out of the button with `motion::picker_growth()` +
`El::origin(0.0, 1.0)`, composer stays focused, typing filters. `:shortcode` completion hugs the
caret/composer top edge. Categories, recents, skin tones, ZWJ/flags (core data), keyboard
navigation. Also: attachments menu (no portal dialogs in QA; in-process driver only), reply
compose, edit mode, character counter.
**Acceptance:** `tests/composer_emoji.rs` proves typing filters, Enter inserts, Escape closes only
the picker (composer keeps focus and text), and `:shortcode` completion inserts the right glyph;
the existing composer tests stay green. **Depends:** P2 for reply/edit hooks.

**Status (P3, 2026-11-15):** the picker and completion are in and attached; character counter and
attachments are still open.
- **Attachment:** the panel is `El::anchored(ComposerBoxKey, Side::Top, Align::Start, 8)` and
  exactly the composer's width, mounted at the root after the shell (an overlay inside the composer
  would be clipped and could not cover the message list). It grows out of the emoji button
  (`El::origin` at the button centre, bottom edge; `motion::picker_growth()` is 0.58 → 1) and
  reverses on close. `El::anchored` keeps 8 pt inside the window and the chat column is flush with
  the window's right edge, so the panel carries `.offset(8, 0)` to stay on the composer's edge; the
  test and the trace assert the drawn edges, so a shell change that breaks it fails the gate.
- **Focus:** `on_input_key` on the composer field reads keys while the picker is open (Text filters,
  Backspace edits the query, arrows move the ring, Home/End jump, Enter/Tab insert, Escape closes),
  so the draft, caret and focus survive. Opening by click moves focus to the button; `Tx::focus`
  puts it back, and `tests/composer_emoji.rs` taps the button with the runtime's pointer driver and
  then types to prove it.
- **Surfaces:** category tabs (recents + nine groups), recents shared by the picker and the
  completion popup, skin tones (`emoji::TONES`), 8/10-column grid by panel width, hover/press, and a
  keyed ring that pops between cells. `:shortcode` is a caret popup (`Cx::caret`) clamped above the
  composer's top edge, at most 8 rows, Up/Down/Enter/Tab/Escape taken before the editor, and a
  complete `:name:` converts when its closing colon is typed.
- **Reply/edit (composer half):** `compose_mode::Mode` + `AppMsg::{ReplyTo, EditMessage,
  CancelMode, Submit}`; the bar sits above the input row (the picker's anchor is above it too),
  Escape restores an edit's draft, Submit saves an edit in place (`edited` is set, nothing is sent)
  or sends a reply with its quote. P2 still owns the timeline gestures that call these.
- **Attachments (Batch B):** a paperclip in the input card opens the three-kind menu above the
  composer (Photo/File/Voice note) anchored like the picker, and each item opens the **picker
  seam** (`attachment::picker`): fixtures in tests/tooling, zenity/kdialog only in the real
  binary, with a panic guard that fires if the real picker is ever constructed or run under the
  harness. The composer is also a drop target and its field stages a pasted PNG or file without
  typing bytes into the draft. The staged row has a real thumbnail (Rune's image cache when a
  window waker exists; the mock photo otherwise), the file's name and a human size, a caption in
  the composer, and two ways out (✕, or Escape at the attachment layer). Staging is checked
  against `Backend::max_upload_size()` (default 50 MiB) and is allowed on the read-only account;
  Submit refuses there with the existing toast. On a `live-send` build Submit uploads one
  attachment + caption through `live_send::send_attachment`; the mock sends a local media row.
  The local echo starts `Tick::Sending` and draws a progress ring beside its clock.
- **Attachment tests/evidence:** `tests/composer_attach.rs` (11), the picker seam's own unit
  tests (including the guard), `scene-attach-photo-{400,1000}` and
  `scene-attach-file-{400,1000}`, and `scripts/qa/rune-attach-motion.json` (insert spring, lint
  clean). See `parity-audit.md` Batch B for the live path and its gaps.
- **Character counter:** from 700 characters the card shows the count (characters, not bytes);
  Submit refuses past Matrix's 65 536-character body budget with a toast explaining it.
- **Tests:** `tests/composer_emoji.rs` (16) plus `emoji.rs`/`compose_mode.rs` unit tests, and the
  existing `tests/composer.rs` stays green.
- **Evidence:** `docs/qa/rune/scene-emoji-{picker,picker-400,search,tone,shortcode,reply,edit,
  attach,staged,counter}.png`;
  `scripts/qa/rune-emoji-motion.json` tapped at 0.3 s and closed at 1.4 s drives
  `emoji-motion-strip.png` (gitignored) and `emoji-motion.jsonl`, checked by
  `scripts/qa/rune-emoji-lint.py` (8 pt anchor, composer width, bottom edge fixed, right edge 25 pt
  of the left's 221, no off-window frame, settled) and `rune-motion-lint.py` (40 animations, longest
  700 ms, 39 idle frames).
- **Gaps:** recents are in memory only (no persistence — P5's store can own it); the People grid
  shows Unicode 18 emoji the container font draws as boxes (the font-fallback gap P2 owns); edit is
  refused for a message with no text (a caption edit needs P2's media work); outside-click dismiss
  is a transparent press scrim, so it closes the picker without moving the caret; the attachments
  menu is click-only (no arrow-key roving yet), and an attachment plus a reply is mocked as one
  media row (the real reply relation is P2's).


### P4 — Accounts and login wizard
**Owns:** `crates/ui-rune/src/view/accounts.rs` (new), `crates/ui-rune/src/view/wizard.rs` (new),
`crates/ui-rune/src/wizard_*.rs`, `crates/ui-rune/tests/wizard.rs`,
`docs/qa/rune/scene-accounts-*.png`.
**GTK reference:** `crates/app/src/ui/onboarding.rs`, `crates/app/src/ui/accounts.rs`,
`crates/app/src/ui/wizard.rs`, `booplet_core::provision`.
**Deliver:** login (email + 6-digit code), recovery unlock (recovery code), account list from
`com.beeper.bridge_state` with disconnected/relogin banners, bridgev2 provisioning flows (QR, code,
cookies, display_and_wait), Back in multi-flow chooser, friendly validation, close button +
Escape closing only the topmost layer, toasts above everything. **Never print or commit codes.**
Interactive secrets are entered by the user in their terminal; the wizard only consumes the
result.
**Acceptance:** mock flows for every step; wizard tests drive Back/Escape layering; snapshots at
400 and 1200. **Depends:** none (mock); live login is integration-tested by the user only.

**Status (P4, 2026-11-15):** done for mock flows.
**Update (2026-11-18):** a live build (`--features live`) now signs in in-app: email → 6-digit code
→ recovery code or **Skip for now**. The account wizard, add-account/network flows, QR and the mock
sign-in scenes are compiled out of live builds, so network provisioning is still not available
there. The real sign-in has not been run against a live account by an agent; the owner tests it.
- **Layers as data:** `wizard::Wizard` owns exactly two layers — the accounts surface
  (`Layer::Accounts`) and one sheet above it (`SheetKind::Add` or `SignIn`). `WizardMsg::Escape`
  pops one per press; every layer draws its own ✕ (`accounts-close`, `wizard-close`). The GTK probe's
  P1-1/P2-2 (Escape closing the window *behind* the wizard, then nothing closing at all) is
  unrepresentable: there is no second window and no widget key controller.
- **Flows:** `wizard_flows.rs` holds the network/flow/step scripts as data (7 networks; WhatsApp has
  QR *and* phone-number flows). `Add.history` is a stack of whole screen snapshots, so Back from the
  flow chooser returns to the network list (P2-4), Back from the first step returns to the chooser,
  and typed values survive a round trip (2FA → Back → Apple ID).
- **Validation:** `wizard_flows::validate` is field-attached and friendly ("Enter your email
  address.", "The code is 6 digits — numbers only."), never the bridge's protocol text (P2-3). The
  issue renders in place of the field's hint with a danger ring, and any edit clears it, so it cannot
  go stale.
- **Motion:** forward and back are different slides (`motion::step_forward` / `step_back`, a push
  across the trailing or leading edge); the body is keyed by `WizardStepKey(seq)`, so a screen change
  is a real mount/unmount. The card's height lands at once (`.instant_changes()`) and the body keeps
  its slide (`.animated_changes()`) — letting the card spring every resize chained into one 1.27 s run,
  over the lint's 1.2 s budget.
- **The waiting state:** a QR panel drawn as `Pixels` from a deterministic module grid (never a real
  payload), the demo pairing code (`DEMO–7H3K`), and a "waiting for your phone" dot with a *finite*
  1.15 s two-breath sequence (`motion::wait_pulse`) that then holds still. The mock scan asks for one
  frame a second only while a wait step is showing and only with `auto_scan` on; the binary has it on
  (8 s to "confirm"), `AppState::fixture()` and every scene have it off, so goldens are reproducible
  and a still QR asks for no frames at all.
- **Accounts:** rows come from `s.accounts`; `ui-model::model::AccountState` grew the ten
  `com.beeper.bridge_state` states with `label`/`detail`/`needs_attention`/`is_pending`/`action`, and
  the row's chip and CTA are derived from `AccountState::action()` so the two cannot drift. Rows group
  by On-this-device vs Cloud, broken accounts come first, and a banner offers Reconnect for the first
  of them. Reconnect opens the wizard bound to that network.
- **Toasts:** the surface is mounted before the toast stack in `view::view`, and the test asserts the
  toast's element is mounted after the layer (P2-1).
- **Codes:** code/password/cookie fields are secure `TextEdit`s (masked, no copy, redacted `Debug`);
  the sign-in code screen shows only a masked address; no fixture, test, log or golden contains a
  code. `tests/wizard.rs` types a synthetic one and asserts it appears nowhere in the element tree.
- **Tests:** `tests/wizard.rs` (18) drives Ctrl+, Escape layering (including with a field focused),
  both close buttons, Back through the chooser, friendly validation, reconnect handoff, sign-in and
  recovery, a completed mock flow landing in the list, all ten states, the toast order, and the
  bounded QR wait; plus unit tests in `wizard.rs`, `wizard_flows.rs` and `wizard_qr.rs`.
- **Evidence:** `docs/qa/rune/scene-accounts-{1200,400,attention-1200,attention-400,empty-1200,
  networks-1200,flows-1200,qr-1200,qr-400,code-1200,form-1200,invalid-1200,cookies-1200,
  complete-1200,signin-1200,signin-code-1200,recovery-1200}.png`. `scripts/qa/rune-motion-accounts.json`
  drives the forward/back strips and the trace (lint: 26 animations, longest 917 ms, 0 off-window,
  0 left animating); the QR scene's own trace has exactly 1 animation of 1150 ms and 201/270 idle
  frames.
- **Gaps:** no live network provisioning (live builds compile the add-account flows out, by design;
  agents never run a live build); ⌘/Ctrl+,
  now opens P5's settings, whose Accounts section opens this surface (there is no separate chord and
  the inbox header's gear is the pointer form); delete-account and per-account notification toggles are
  P5's; the expiry line is static
  ("about 30 minutes") rather than a per-second countdown, to keep the waiting screen at zero frames;
  the timings (8 s scan, 30 min expiry) are mock constants.


### P5 — Settings
**Owns:** `crates/ui-rune/src/view/settings.rs` (new), `crates/ui-rune/src/settings_*.rs`,
`crates/ui-rune/tests/settings.rs`, `docs/qa/rune/scene-settings-*.png`.
**GTK reference:** `crates/app/src/ui/quick.rs` (preferences), `crates/app/src/state.rs`
(ui-state persistence), `docs/qa/probes/accounts-wizard.md` acceptance list.
**Deliver:** appearance (theme, accent, density), notifications, privacy/read-only badge, account
management links, about, and persistence through a small versioned store — no width/mode pin
(derive layout from width; see the 8fcbd17 lesson). Escape closes the topmost layer; toasts on top.
**Acceptance:** round-trip persistence test with `Config::for_test`, corrupt/old-version
migration, Escape layering; snapshots. **Depends:** P4 for account rows.

**Status (P5, 2026-11-15):** the surface, the store and the palette switch are in; nothing here
writes to a live account.
- **Entry and layering.** ⌘/Ctrl+, opens Settings (`shortcuts::Action::Settings` →
  `AppMsg::Settings(Open)`); P4's accounts surface is now its Accounts section ("Manage
  accounts…"), mounted above Settings, so Escape closes the surface first and Settings second.
  `s.settings.open` joins `shortcuts::layer_open`, and the layer dismisses through Rune's modal
  path with the click-outside scrim.
- **Sections.** Appearance (System/Light/Dark, six accent slots from `tok::ACCENT_NAMES`, Comfortable
  /Compact density), Notifications (sound, banner/summary defaults plus a per-account override
  row), Privacy (read-only badge, link previews, typing indicators), Accounts (rows from
  `AppState::accounts`, Reconnect and a two-step delete that is refused on a live backend),
  About (build, store version, Reset).
- **Palette.** `theme::Skin::themed(dark, accent)` derives the accent and its pressed gradient from
  the chosen slot; slot 0 keeps the hand-tuned blue. A theme/accent change answers with
  `Tx::color_motion(settings::THEME_SPRING = CALM)`, so every colour crossfades and no rect moves
  (`tests/settings.rs` asserts both).
- **Store.** `ui-settings.json` in the core data dir, schema 3: a corrupt file resets to defaults,
  is kept as `ui-settings.json.corrupt` and raises a dismissible banner; a v1 file migrates (and
  drops the old window geometry), a v2 file gains P7's `recent` list in place; a newer store is
  never overwritten. The written key set is asserted exactly — there is **no** width, sidebar width
  or layout mode in it (the 8fcbd17 rule). Headless runs (`--snap`/`--strip`/`--trace`/`--script`)
  never read it.
- **Tests.** `tests/settings.rs` (18): Ctrl+, Escape with a draft in the composer, the Accounts
  section opening the surface above, every pane, the 400 pt chip nav, the palette crossfade, the
  accent reaching the shell, density, the persistence round trip, the v1 migration, corrupt and
  newer stores, the headless skip, per-account switches, the delete confirm, the live refusal and
  reset. No test is ignored.
- **Evidence.** `scene-settings-{appearance,appearance-400,notifications,accounts,privacy,about,
  accent,light,compact,delete,notice,narrow-400}-*.png`;
  `scripts/qa/rune-settings-motion.json` (open, Light, Dark, two panes, a switch, Escape) drives
  `settings-motion-{strip.png,jsonl}`, lint: 53 animations, longest 917 ms, 91 idle frames, 0
  off-window, 0 left animating. The script's taps are spaced so each palette change settles before
  the next (two 0.4 s crossfades back to back read as one 1.23 s run and failed the budget).
- **Gaps:** delete-account and the notification switches are mock-only (a live row shows the
  refusal toast); there is no per-network notification matrix; the About pane is static text
  (no update check); the store lives beside GTK's `ui-state.json` rather than inside it; and P11's
  search/info surfaces are not in the Escape table (they handle Escape in their own fields/modals).

### P6 — Lightbox, galleries, voice and video
**Owns:** `crates/ui-rune/src/view/lightbox.rs`, `crates/ui-rune/src/media_*.rs` (new),
`crates/ui-rune/tests/media.rs`, `docs/qa/rune/scene-media-*.png`.
**GTK reference:** `crates/app/src/ui/viewer.rs`, `crates/app/src/ui/voice.rs`,
`crates/app/src/media_cache.rs`, `crates/app/src/media.rs`.
**Deliver:** `matched` flight for images/galleries, zoom/pan, keyboard arrows/Escape, video player
(`Player`; no GStreamer — decode via the core/media path or a Rust decoder), voice note waveform +
playback, sticker rendering, HEIC stills, download/save (no portal QA), gallery thumbnails. Bounded
texture cache in entries and bytes.
**Acceptance:** in-process tests for open/close/next/prev and Escape layering; matched geometry
asserted via `presented_pose`; snapshots; idle frames zero after close. **Depends:** P2 media
bubbles; P8 for live media fetch.

**Status (P6, 2026-11-16): delivered against the mock; Batch C added Linux voice playback and the
video handoff.**
- **State.** `media_viewer::Viewer` owns the gallery (`Item`s: id, kind, aspect, mock photo, spec),
  the index, zoom/pan, the full-size textures, the current blob and the saved path;
  `AppState.lightbox` stays *the current item's id*, so P2's bubble slot and P7's Escape table read
  one value. Every gesture is one `AppMsg::Media(MediaMsg)`, handled by one `apply`. Opening
  resolves the conversation's pictures/clips/stickers in timeline order and starts at the clicked
  one; the arrows/`‹`/`›`/filmstrip/Home/End walk it, wrapping like Beeper's viewer.
- **Geometry.** The picture keeps `MatchedPhotoKey(message id)` in the bubble and in the overlay, so
  `El::matched` flies it out and back; a gallery cell now claims the matched id too (`Flight::Cell`)
  while keeping its `MediaKey`, so opening a grid picture flies from *that* cell. Zoom is
  `El::scale` about the picture's centre and pan is `El::offset`, clamped to the zoomed overflow in
  the view: the stage, arrows and caption never move, and the stage clips (`clip_rounded(0)`) so a
  2× portrait cannot paint over the header. `tests/media.rs` reads the drawn rect and
  `presented_pose` (scale, moving) rather than the goals.
- **Textures.** `media_cache::TextureCache` is a small LRU bounded by entries (6) *and* bytes (48 MB,
  sized from the attachment's own dimensions), not by a count alone; the viewer requests its own
  `view:`-prefixed blob at 1280 px (so a bubble's soft texture is never stretched), clears the cache
  on close and cancels the request. `photos::detail` generates the mock's full-size copy into the
  same cache, so a photo session is accounted for end to end.
- **Keys.** The overlay is a focusable modal and takes Escape (close), ←/→/↑/↓/Home/End and
  `+`/`-`/`0` itself. Escape closes exactly the topmost layer: with the shortcut sheet above the
  lightbox, the first press closes the sheet and the second the lightbox (asserted).
- **Voice.** `media_voice::VoicePlay` is a frame-clock transport (play/pause/seek, position) with a
  seekable 25-bar waveform; `poll` asks for a 16 ms frame only while a note plays and stops asking
  at the end, on pause or on a chat switch. **Batch C made it audible on Linux.** `media_audio`
  decodes in pure Rust (`symphonia` for Ogg/Vorbis, MP3, AAC-in-MP4, WAV, FLAC and Matroska;
  `opuscule` for Opus, which symphonia lacks) and writes through a sink seam: `cpal`'s ALSA host
  (PipeWire's ALSA plugin on this desktop) in the binary, `FakeSink` in tests and every headless
  run. The workspace turns symphonia's defaults off, so the `flac` bundle and the `pcm` decoder
  are enabled explicitly beside the `wav`/RIFF container (`Cargo.toml`); a fixture per codec
  (Ogg/Opus, MP3, AAC, FLAC, WAV) proves each one decodes. The real sink is built lazily on the
  first play and its constructor panics under the test
  harness, so no test or golden opens an output device. Mock rows play the embedded
  `tests/fixtures/voice-opus.ogg`; a live note requests its **original file** on demand (the same
  key the viewer uses for `view:` blobs is prefixed `audio:`) and starts when it arrives. Pause
  pauses the stream, a seek moves both the waveform and the PCM cursor, and a chat switch closes
  the one stream. Decode is synchronous: a first note costs one update (about 20 ms release, ~130
  ms in a debug build) before it starts. A note longer than 30 minutes is refused from the
  container's own frame count/duration before a sample is decoded (a 31-minute Opus note is
  answered in ~7 ms, not 5.4 s/173 MiB); a container that declares no length still hits the
  sample-count backstop while decoding.
- **Stickers.** One rendering path for four states: a decoded texture, the mock photo, a Unicode
  emoji at poster size, and a labelled card (`STICKER` + caption) for anything undrawable; all four
  are pressable and open the lightbox. A sticker still waiting for its bytes keeps its box and chip
  (P2's "never an empty bubble" rule).
- **HEIC.** `media_heic::still` is the consumer `timeline_heic` did not have: a HEIF blob is decoded
  through libheif when `--features heic` is on and handed to Rune as RGBA; without it the lightbox
  shows the reserved, blurhash-tinted box with the `HEIC` chip and one line saying which build can
  read it. The default gate covers the container probe and the honest "no decoder" answer; the
  decode itself still needs the feature + system libheif.
- **Save.** ⤓ (or the clip card's `Save…`) writes into the user's Downloads folder through
  `media_save`: a live blob verbatim in its own format, a mock photo encoded as PNG by the port's
  own uncompressed-deflate encoder (no new crate). Names are `beeper-<kind>-<id>.<ext>` and never
  overwrite (`-1`, `-2`); no portal, no dialog, and `AppState::media_save_dir` is `None` in fixtures
  and tests, so a golden cannot write to the developer's folder. The binary resolves the folder in
  `AppState::app()`.
- **Video.** A clip has no decoder in this tree and the brief rules out GStreamer, so the lightbox
  shows the poster frame (the bridge's texture, the mock photo, or the clip's blurhash), its length
  and a card with **Save…** and, once the bytes are here, **Open in player**. That handoff is
  `media_video::ExternalPlayer`: `SystemExternal` stages the clip in the app's private temp folder
  and runs `xdg-open`; `FakeExternal` records the path and is what tests and headless scenes
  install. `SystemExternal::new`/`open` panic under the test harness, like the picker. The staged
  copy is named per media key and written over on a second press, so repeated **Open in player**
  presses leave one file (a staged clip for another item replaces it), and `handoff_dir()` sweeps
  files older than ten minutes from a previous run. After a save
  the file is also handed to Rune's `rune::Player`; on macOS/Windows, where Rune has a media
  backend, the lightbox draws the clip with a transport bound to the player's own clock; on Linux
  the player reports `Failed` and the poster and the handoff stay. There is **no frame extraction**
  from the clip: that needs a video decoder, and the bridge's thumbnail is the cheap poster already
  on screen.
- **Tests.** `tests/media.rs` (18): press a gallery tile → the picture flies (matched pose moving,
  lands bigger and centred) and Escape flies it back to its cell; arrows/buttons/Home/End/filmstrip
  walk and wrap; Escape layering with the sheet above; zoom/pan move the picture but not the stage
  and `0` restores fit; close empties the cache (bytes 0) and leaves no frame pending; a voice note
  plays, pauses, seeks to its end and rests; **the fake audio sink opens once, reports the decoded
  fixture's duration (~12.4 s), follows the frame clock, freezes on pause and receives the seek**;
  **a second note replaces the first and a chat switch closes the stream**; **a scripted live
  backend asks once for the original file (`audio:` key, `px: 0`) and starts only when it arrives**;
  **Open in player writes the injected MP4 to the handoff folder, calls `FakeExternal` and toasts**;
  **three presses reuse one staged file**; opening with no handoff folder is refused; Save writes
  a real PNG into a temp folder and a second Save does not overwrite it; saving is refused without
  a folder; a HEIC blob produces the note; a sticker is never blank and opens; a clip shows the
  fallback; and on a scripted live backend the viewer asks once at 1280 px, caches at the
  attachment's real size and releases on close. Unit tests
  in `media_audio` (10: Ogg/Opus + MP3 + AAC + FLAC + WAV decode durations and RMS, the fake sink's
  call log, one-stream replacement, end/replay + stop release, the embedded fixture, nonsense
  bytes, the header-only long-note refusal, the container frame-count decision, the sample-count
  backstop, the real-sink guard), `media_cache`
  (5), `media_save` (8: PNG chunks/CRC, bad pixels, stored-block split, flat unique names, save
  needs a folder, extension map, staging replaces one copy, stale sweep), `media_voice` (4),
  `media_viewer` (3), `media_scenes` (3), `media_video`
  (3: subtitle, fake handoff, real-handoff guard), `media_sticker` (2), `media_heic` (2), `photos`
  (1) and the lightbox's fit box — 42 unit tests in all. **No P6 test is ignored**: the only
  ignored test in the crate belongs to P11, and the media package's features are all in the default
  gate except the libheif decode itself (`--features heic`, no decoder on this host).
- **Evidence.** `docs/qa/rune/scene-media-{photo-1200,photo-400,gallery-1000,zoom-1200,
  video-1000,video-open-1000,voice-1000,stickers-1000,heic-1000,sticker-full-1000}.png` and the
  regenerated foundation `scene-lightbox.png`;
  `scripts/qa/rune-media-motion.json` (tap a tile, →, zoom, drag, Escape) drives
  `media-motion-strip.png` (gitignored) and `media-motion.jsonl`: lint 432 frames, 31 animations,
  longest 917 ms, 17 idle frames, 0 off-window, 0 left animating.
- **Update (2026-11-21): the live entry points and filmstrip (booplet-t6m, booplet-top).** Chat
  info's shared-media tile no longer gates the press on a mock photo: every tile opens the lightbox,
  which requests the blob at `VIEW_PX` through the existing live media path (encrypted media and the
  HEIC fallback included) and shows the resident bubble texture, then a small strip texture, as its
  placeholder. A row the gallery skipped (UTD/redacted) toasts instead of opening the wrong picture.
  The filmstrip reuses the timeline's `media:<mxc>:720` texture when it is resident and otherwise
  requests `view:thumb:<mxc>:112` per visible thumb, held in a separate 8 MiB cache that clears with
  the viewer; a delivery mounts the real picture and only an unfinished cell keeps its blurhash.
  Strip fetches are thumbnail-only (`Fetch::ThumbnailOnly`): a refused thumbnail endpoint leaves that
  cell on its blurhash rather than downloading full originals for 112 px pictures. `tests/media.rs`
  drives both paths with a scripted live backend.
- **Gaps.** (1) **macOS voice notes are still silent**: cpal is target-gated to Linux and Rune's
  `Player` keeps video on macOS, so the decode+transport work but no sink is linked there. On Linux
  playback is unverified on real hardware (agents never open an output device): the sink is
  exercised only through `FakeSink`, and a missing/blocked device surfaces as a toast. (2) Decode is
  synchronous on the UI thread: a 12 s note costs one update (~20 ms release, ~130 ms debug) before
  it starts; there is no loading spinner while a live blob downloads, and a note longer than 30
  minutes is refused (from the container header when it declares a length) rather than streamed. (3) A live blob is only painted when Rune can decode it
  (JPEG/PNG/WebP/GIF) or it is HEIC with `--features heic`; there is no animated-sticker playback
  and no video poster extraction from the clip itself (the bridge's thumbnail is the poster). (4)
  The `matched` flight runs for a single image and for gallery cells; a sticker and an emoji sticker
  fly too, but a *video*'s poster has no bubble-side counterpart when the bubble drew a play badge
  over it (the flight starts from the bubble's rect, not from the badge). (5) `presented_pose`
  cannot sample a return flight (the destination has no inherited scratch while it is drawn by the
  flight), so `tests/media.rs` reads the drawn element list for the way back. (6) Zoom is
  buttons/keys only: a plain element has no wheel handler in Rune, so trackpad pinch and wheel zoom
  are not wired. (7) The filmstrip shows a window of thumbnails with a `+N` chip on a narrow window
  instead of scrolling. (8) The gallery is the loaded page, not the whole room (older pages arrive
  via P2's pagination). (9) Save has no progress UI for a large blob (it is one synchronous write)
  and no "reveal in folder"; the handoff file stays in the temp folder until the next staged clip
  replaces it or a later run sweeps it.

### P7 — Keyboard shortcuts and macOS Cmd mapping
**Owns:** `crates/ui-rune/src/input.rs`, `crates/ui-rune/src/shortcuts.rs` (new),
`crates/ui-rune/tests/keys_shortcuts.rs` (new).
**GTK reference:** `crates/app/src/switch.rs`, `crates/app/src/main.rs` (actions/accelerators),
`docs/research/macos-port.md`.
**Deliver:** a single shortcut table (Ctrl on Linux, Cmd on macOS via Rune's `Mods::cmd`):
Ctrl+K switcher, Ctrl+Up/Down cycle, Ctrl+Tab/Alt+Up/Down recent/unread, Page/Home/End timeline
(already bound), Escape layering, Ctrl+F search, Ctrl+, settings, Cmd+W/Q, Cmd+1..9 chats, and a
"keyboard shortcuts" help sheet. Ensure the composer keeps Ctrl+Z/A/C/V and Shift+Enter.
**Acceptance:** a table-driven test that presses every chord and asserts the resulting `AppMsg` or
scroll request, plus that composer chords are not stolen. **Depends:** P1/P3 for the actions.

**Status (P7, 2026-11-16): delivered; the gaps listed on 15 Nov are closed.**
- **One table.** `crates/ui-rune/src/shortcuts.rs` (`ROWS`) is the only place a chord is written.
  `input.rs` is now `shortcuts::dispatch` plus the boot poll, and the help sheet renders the same
  rows, so a rebinding cannot leave the sheet advertising a dead key. Chords are Rune
  `Keybind`/`Chord` literals (`mod+k`), which resolve per platform: `Ctrl+K` on Linux, `⌘K` on
  macOS, `⌃⇥` for `ctrl+tab`, `⌥↓` for `alt+down`. Each row also carries a `When` scope
  (anywhere / switcher / layer / timeline / field) and a sheet group.
- **Bindings.** ⌘/Ctrl+K is the switcher **only**; ⌘/Ctrl+F opens P11's in-chat find bar and
  ⌘⇧/Ctrl+Shift+F the global search layer (all three are separate rows, so the sheet advertises
  each). Plus ⌘/ (this sheet), ⌘↑/↓ cycle the current filter, ⌃⇥/⌃⇧⇥ walk the 24-entry MRU list
  (`AppMsg::CycleRecent`), ⌥↑/↓ step through unread chats (`AppMsg::CycleUnread`; it toasts
  "No unread chats" instead of doing nothing), ⌘1…⌘9 open the Nth chat of the filter, Page/Home/End
  the timeline, ⌘, the settings/accounts surface, ⌘W close and ⌘Q quit through
  `Tx::close_window`/`quit`.
- **Escape is one stack, one layer per press.** `shortcuts::layers(&state)` returns every open layer
  in paint order, bottom to top: composer reply/edit, `:shortcode:` completion, attachments menu,
  emoji picker, find bar, chat info, global search, switcher, lightbox (P6), settings, accounts/wizard,
  shortcut sheet. `top_layer` is the only answer to "what does Escape close": `close_layer` matches
  that value, so the key cannot close something painted underneath and every panel added later
  (Settings, P11's find bar and info surface, P6's lightbox) is in the table instead of a special
  case in its own field. The stack is public, so a package with an overlay asserts its place there
  rather than growing a second list; Escape works from the inbox list and from an unfocused composer
  (the P3 probe's gap), and one press pops exactly one entry — tested with sheet-over-info, sheet-over
  wizard, sheet-over-switcher, find-over-shell and info-over-shell.
- **The composer keeps its chords.** Its chords are table rows with `When::Field`, which resolve to
  "not mine", and `composer::input_key` calls `shortcuts::on_input_key` first: ⌘↑/↓ and ⌥↑/↓ reach
  the app from the field, while ⌘Z/A/C/V, Shift+Enter, Tab and typing stay in the draft (asserted
  on the real `Runtime`, by text and timeline length).
- **MRU is a preference now.** The 24-entry switcher history persists in the port's own versioned
  settings store (`ui-settings.json`, `STORE_VERSION = 3`, new `recent` array), **not** GTK's
  `ui-state.json`: `Settings::remember_recent` writes it atomically on every switch, a v2 file
  migrates in place (notice `Migrated { from: 2 }`), and `AppState::restore_recent` drops ids the
  account no longer has and puts the launch chat first. `last_chat` still uses `ui-state.json`,
  because both UIs share that file by design. `tests/keys_shortcuts.rs` restarts a state from the
  same path and asserts the walk resumes; `tests/settings.rs` asserts the schema's key set and the
  v2→v3 migration.
- **The sheet.** `help.rs`: two columns at ≥824 pt, one below; as tall as the table it renders;
  `motion::help_sheet()` (26 pt rise, 0.97 scale, fade) in and the same transition reversed out.
  Evidence: `scene-shortcuts-{1000,400}.png`; `scripts/qa/rune-shortcuts-motion.json` (open, close,
  open, close) drives `shortcuts-motion-{sheet.png,jsonl}` — lint: 54 animations, longest 917 ms,
  61 idle frames, 0 off-window, 0 left animating.
- **Tests.** `tests/keys_shortcuts.rs` (21): every chord of every row dispatched on
  `KeyPlatform::Linux` **and** `KeyPlatform::Mac` with the platform's spelling; every chord then
  pressed through a real `Runtime` (state, scroll offset or shell request); ⌘F ≠ switcher and
  ⌘⇧F ≠ find; the wrong platform's command modifier does not match (⌃K ≠ ⌘K, ⌘⇥ belongs to the
  system); the composer's chords are untouched; the layer stack is bottom-to-top and Escape pops
  one per press from wherever focus is; the MRU survives a restart. In-module tests parse the table.
- **Divergence:** GTK used Ctrl+1…6 for networks; this follows the brief (⌘1…⌘9 = Nth chat).
  **Gaps:** a real macOS key event cannot be produced on this Linux host (Rune resolves `Mods` from
  the build's keyboard), so the macOS half is proved by chord resolution, labels and
  `action_for_on(…, Mac)` — the physical ⌘ press is P10's Mac smoke run. ⌘W/⌘Q are asserted at the
  `Tx`/`shell_request` level, not against a real window. The persisted MRU is a flat id list keyed
  to one account's inbox; a stored id that survives a switch between accounts is dropped by
  `restore_recent` on the next launch, not during the session.

**Status (P7, E addendum 2026-11-16): the archive/focus/back chords.** ⌘/Ctrl+E
(`Action::ArchiveCurrent`) archives or unarchives the open chat; the chat stays open, so the
second press is its inverse, and a live backend gets the read-only toast. ⌘/Ctrl+; toggles the
Archive space and ⌘/Ctrl+0 focuses the inbox list from anywhere (in the compact layout it also
brings the inbox page back). Alt+Left returns from the compact chat page; the page is
`Layer::CompactChat`, the bottom of the Escape stack, so a sheet or the reply bar still closes
first, while the compact page no longer blocks the app's global chords (`blocking_layer`).
⌘/Ctrl+1…9 remain "the Nth chat of the filter"; there are deliberately no network-filter chords.
All rows are in `help_rows`, asserted in each platform's spelling; `mac::MENU` mirrors Archive,
Archive space and Focus Inbox under the Chat menu. `tests/inbox.rs`, `tests/keys_shortcuts.rs`,
`tests/macos.rs`, `tests/layout.rs`.

### P8 — Live media and rich timeline mapping
**Owns:** `crates/ui-model/src/live.rs`, `crates/ui-model/src/live_media.rs` (new),
`crates/ui-rune/src/media_live.rs` (new), `crates/ui-rune/tests/live_mapping.rs` (new).
**GTK reference:** `crates/app/src/live/timeline.rs`, `crates/app/src/live/mod.rs`,
`crates/app/src/media_cache.rs`.
**Deliver:** converge the GTK mapper into `ui-model` (plain structs): per-message profiles,
`com.beeper.message_send_status` ticks, reactions on redactions, edits/redactions, stickers,
`com.beeper.linkpreviews`, media specs (encrypted files, thumbnails, aspect/blurhash), avatar
cache, and incremental diff application (the foundation re-sends a full page on each batch).
`seed_from_history` stays in the open path. Do not edit `crates/app/src/live/timeline.rs` while the
sync agent owns it; add the shared mapping alongside and switch the GTK app in a separate commit.
**Acceptance:** unit tests over recorded JSON fixtures (no live account); a live smoke run by the
coordinator only, read-only, with `pgrep` empty first. **Depends:** none for mock fixtures; live
verification is coordinator-gated.

**Status (P8, 2026-11-15):** mapping and diff plumbing merged.
- `crates/ui-model/src/live_map.rs` is the one mapper (messages, stickers, redactions, UTDs,
  membership notices, read markers, per-message profiles with `has_fallback` stripping,
  `com.beeper.message_send_status`, reactions, replies, edits via `m.new_content`, link previews
  with encrypted `og:image`, media specs with encrypted files and stored thumbnails).
- `crates/ui-model/src/live_diff.rs` (`TimelineWindow`) mirrors the source vector and emits
  visible-row `Insert`/`Remove`/`Update`/`Tick`/`Replace` changes. The live adapter sends
  `BackendEvent::TimelineChanges`; only the first page and the stale-tail repair send a full list.
  `crates/ui-rune/src/app.rs` applies the changes by splice/update/drain.
- `model::MediaSpec`/`LinkPreview` and the new `Msg` fields are the shapes P2 renders;
  `cache::BoundedCache` is the shared LRU, `media_live` plans display sizes, cache keys and
  request de-duplication, and `live_media` fetches through matrix-sdk (thumbnail with full-file
  fallback; bytes stay encoded for Rune's `ImageCache`).
- `seed_from_history`, the initial fill, the read-only `/messages` tail probe and the
  `clear_all_rooms` + reseed repair are all in the open path (`live.rs`).
- Tests: `crates/ui-model/tests/live_mapping.rs` (recorded JSON: profile/preview/edit/status/
  sticker/redaction/membership, and diff-vs-full-remap equality) plus
  `crates/ui-rune/tests/live_mapping.rs` (AppState applies a batch in place).
- Gaps: the GTK app is **not** switched onto the shared mapper yet (that needs a
  `crates/app` dependency on `ui-model` and a `Cargo.lock` edit owned by P9, plus the GTK
  mock-server tests re-run; not low-risk in this pass). `Tick` has no "sending" stage yet, so
  `PENDING` draws no glyph (GTK draws a clock); the read-marker/start rows are mapped but P2 owns
  their presentation; live smoke pending (coordinator). `scripts/check-readonly.sh` currently
  fails on P2's local `AppMsg::Redact` → `self.redact(...)` call in `app.rs` (a mock-only UI
  action, not a live write); P8 adds no mutating API.

**Salvage (2026-11-15, live integration resumed):** the wiring between the live adapter and the
window is in and tested in-process (no account is opened).
- **Media path.** `AppState::media_window` is called from the timeline's `on_visible_rows`; it plans
  the visible rows through `media_live::MediaState` (newest first, ≤6 in flight, ≤24 decoded
  textures), cancels keys that scrolled out and cancels everything on a chat switch. Blobs arrive as
  `BackendEvent::Media`/`MediaFailed` → `AppMsg::MediaLoaded`/`MediaFailed`, decode on Rune's
  `ImageCache` worker and paint through `AppState::{bubble_image,preview_image,avatar_image}` (the
  view has one path; mock photos still use `photos.rs`). A failed key is not retried every frame.
- **Wake-ups.** `AppSpec::setup` hands the window's `Waker` to `AppState::attach_waker`, which gives
  it to the backend and the decoder, so the 500 ms `tx.wake_after` drain in `poll` is gone: a live
  window wakes on the sync thread's event and a resting one asks for no frames.
- **Last chat.** `ui-state.json` (the GTK app's file, other keys preserved) stores `last_chat`;
  the next launch opens it when it is still in the inbox, else the first row. `BOOPLET_UI_STATE`
  overrides the path; `AppState::fixture`/`with_mock` and every headless run use **no** store, so a
  golden or a test cannot open the developer's chat history (this was a real test failure until
  the fixture was pinned to `None`). Opening a chat persists it.
- **Tests.** `tests/live_integration.rs` (8): request-once-and-cap, cancel on scroll-out, cancel on
  chat switch, delivered blob → drawable texture, failed fetch not retried, a resting live window
  asks for no frames, launch opens the remembered chat, and a stale/missing last chat falls back.
- **Gaps:** `media_pixels` (lightbox/video frames) has no consumer yet — P6 owns it; the waker path
  needs the real adapter, so the mock's `set_waker` is a no-op; `scripts/qa/rune-idle.sh` (private
  headless sway, reads `/proc` CPU over N idle seconds) was added but has not been run here (it
  needs a compositor). The live account was exercised in Batch A (2026-11-16): bubbles, sender
  avatars and link-card `og:image` paint decoded textures on the real account, requests are once
  per key, cancelled on switch and pumped in batches; a live Discord sticker turned out to be
  Lottie JSON (no decoder → labelled card); the `--features heic` path now decodes a fixture
  through the nix shell's libheif; release RSS after 10 media-heavy chats is at the 250 MB budget
  (248.8–250.0 MiB over two runs, no headroom) — `docs/qa/rune-live-media.md`.

### P9 — Rune bump, vendoring and CI hardening
**Owns:** `Cargo.toml`, `Cargo.lock`, `scripts/qa/check-rune-pin.sh`, `vendor/rune/` (new),
`.github/workflows/` (new), `docs/decisions/ui-toolkit.md` (bump log).
**Deliver:** vendor Rune's 27 MB crates + 6.8 MB patched deps into `vendor/rune` and switch the six
entries to paths (or a mirror clone), an offline clean-cache build job, a CI job running
`rune-snap.sh` + motion lint + `check-readonly.sh`, and the written bump checklist: bump the rev,
build, render the reference matrix, diff PNGs and trace geometry, review the changelog, commit.
**Acceptance:** `cargo build --locked` from a clean cache; strict snapshot job green; GTK still
builds. **Depends:** none; do before the first upstream bump.

**Status (P9, 2026-11-15): delivered — vendored, offline, gated; CI written but not yet run.**
- **Vendored tree.** `vendor/rune` is a byte-for-byte copy of `anomalyco/rune@2c4cf4d9` (29 MB,
  1,614 files): the four workspace crates this port needs (`rune`, `rune-motion`, `rune-staging`,
  `rune-taffy`) plus `procwatch` (an optional `frame-profile` path dependency whose manifest Cargo
  must read), the six crates Rune patches (`winit` 0.30.13, `parley_engine` 0.12.0, `wgpu-hal`
  30.0.1, `accesskit_windows` 0.35.2, `accesskit_macos` 0.27.2, `tiny-skia-path` 0.11.4) and their
  upstream `.patch` files as provenance. No source line is edited; `diff -r` against the cargo git
  checkout at that rev shows no changed file.
- **Wiring.** Root `rune = { path = "vendor/rune/crates/rune", features = ["tooling"] }` and five
  `[patch.crates-io]` paths (the sixth, `tiny-skia-path`, is a path dependency of Rune's own
  manifest, so a global patch would also hit resvg's copy — it deliberately is not patched).
  `[workspace] exclude = ["vendor"]` keeps the vendored crates out of `--workspace` builds;
  `vendor/rune/Cargo.toml` is the minimal inner workspace they need for `edition`/`license`/
  `[lints]` inheritance. `Cargo.lock`'s diff at the switch was **source lines only** — no version
  moved, which is the mechanical form of "behaviour-neutral", and the rev stays recorded in
  `vendor/rune/REV`, `Cargo.toml` and the ADR.
- **Integrity + pin gate.** `scripts/qa/check-rune-pin.sh` now verifies the vendoring instead of a
  git rev: `REV` is 40 hex and appears in the ADR and `Cargo.toml`; no manifest names the Rune
  remote; each vendored crate exists at exactly the version `Cargo.lock` resolved from its path
  (no registry/git source, no duplicate); every file matches `vendor/rune/SHA256SUMS` and no
  unlisted file was dropped in (both tamper modes tested by hand); the six provenance patches are
  present; the inner workspace lists every copied crate; the `live-send` half is unchanged.
  Runtime: 0.2 s.
- **Offline build.** `cargo build --locked --offline -p booplet-rune` succeeds from the
  vendored sources. Proven independently with a temporary `CARGO_HOME` containing only a symlink
  to the crates.io cache and **no** `git/` at all, after touching `vendor/rune/crates/rune/src/
  lib.rs`: it recompiled `rune` from the vendor path and finished (2m44s). The temp home was
  deleted.
- **CI.** `.github/workflows/ui-rune.yml` (actionlint clean): `gates` (pin + read-only),
  `build` (`cargo fetch`, then `--locked --offline`, then asserts no `~/.cargo/git/checkouts/rune-*`
  was created and the lock names no Rune remote), `tests` (ui-model + ui-rune), `snapshots`
  (`RUNE_SNAP_STRICT=1 scripts/qa/rune-snap.sh`: matrix, strips, traces, motion lint, emoji
  colour/lint, strict golden compare; Mesa lavapipe ICD for a runner with no GPU stack), `gtk`
  (`cargo check -p booplet-app`). Everything runs through `nix develop`; the file's header
  lists the system deps each job relies on. Runs headless: no compositor, no display.
- **Bump checklist.** The ADR now has "Bumping Rune" (recorded rev → changelog review → re-copy +
  `REV` + sums → lock re-resolve and its diff read → build/tests → reference matrix strict with
  every changed PNG reviewed → trace-geometry/run-count diff → read-only + GTK + pin gates →
  sliced commits → rollback), plus a bump log.
- **Acceptance evidence (run here).** At the vendoring commit, `RUNE_SNAP_STRICT=1
  scripts/qa/rune-snap.sh` rendered all 80 goldens with **zero** git changes and every lint green
  (motion: 1–61 animations per run, longest 1150 ms (bounded QR pulse), 0 off-window, 0 left
  animating; emoji: anchor 8 pt, width 630 pt); `cargo check -p booplet-app` green;
  `cargo build --locked --offline` green.
- **Gaps.** The workflow has not been run on GitHub: `nix develop` on a stock runner and the
  `nixpkgs#mesa` lavapipe ICD path are unexercised (they are the two things to watch on its first
  run). "Offline" means no network *for Rune* and no git checkout: the crates.io cache is still
  needed (CI warms it with one `cargo fetch`), because vendoring all of Matrix/GTK is the
  ≫1 GB option the ADR rejects. `cargo metadata --offline` fails on `console_error_panic_hook`
  (a wasm-only dep with no cached manifest) — pre-existing, and `cargo build --offline` is
  unaffected. The goldens in the shared working tree at the time of writing are a render of P6's
  in-progress lightbox/media code, not of this package.

### P10 — macOS packaging
**Owns:** `crates/ui-rune/src/mac.rs` (new), `scripts/mac-app` (new), `flake.nix` (macos-check
shell additions), `docs/port/macos.md`.
**GTK reference:** `docs/research/macos-port.md`, core `secrets`/`directories` work (done).
**Deliver:** Cmd mapping (P7), native menus (`rune-mac`), title-bar inset, `.app` bundle recipe,
signing/notarization notes, `cargo check --target aarch64-apple-darwin` in the macos-check shell,
and a smoke checklist for the user's Mac. **Acceptance:** cross-check compiles; the user runs the
bundle. **Depends:** P7, P9.

**Status (P10, 2026-11-16): delivered and cross-compiled for macOS; not linked or run.**
- **Cmd mapping is Rune's, and the port never spells it.** P7's table is the only binding source;
  `mod+…` resolves to ⌘ on macOS and Ctrl elsewhere. `tests/macos.rs` (6) asserts every menu chord
  parses to `super+…` on `KeyPlatform::Mac`, that ⌘K/⌘F/⌘,/⌘/ read as the help sheet's labels (⌘F
  follows P11's find row), and that a menu click applies the same action as its chord. The physical
  ⌘ press is smoke step 3.
- **Native menu bar.** Rune has no `rune-mac` crate; menus, `Titlebar::traffic_lights` and
  `Cx::chrome_insets` live in `rune` itself (`vendor/.../native_menu/`), so no platform layer was
  added. `mac.rs::run` replaces `rune::run` in `main.rs`: it installs Rune's standard Edit/Window
  menus plus App › Keyboard Shortcuts (⌘/), App › Settings… (⌘,) and Chat › Quick Switch… (⌘K), all
  `keys_first` so the view's table and a focused composer keep their chords. Gaps: no File/Open,
  no Preferences *window*, no Dock menu, always-enabled items, untranslated titles.
- **Titlebar.** `Titlebar::new(28.0).traffic_lights(16, 8)` (full-size content); the shell reads
  `Cx::chrome_insets`, mounts a 28 pt `.window_drag()` band and lays the body at `h - height`.
  Full screen gives 0 insets, so the band goes; Linux gives 0, so goldens are byte-identical and
  the band has no Linux snapshot (`tests/macos.rs` sets a 28 pt inset on a real runtime and
  asserts the inbox starts below it; the arithmetic is unit-tested).
- **Bundle.** `scripts/mac-app` builds `--release --locked` on the Mac, assembles
  `dist/Booplet.app` (Info.plist: `com.booplet.rune`, 11.0 minimum, high-res, category; a
  committed 512 px placeholder icon turned into `.icns` with `sips`+`iconutil`) and ad-hoc signs,
  or signs with a Developer ID + hardened runtime for notarization. `docs/port/macos.md` has the
  notarization recipe and a 12-step smoke checklist (launch, in-app sign-in, ⌘ shortcuts, menus,
  emoji, breakpoint, last-chat/relaunch, settings, Keychain after sign-in).
- **Cross-check (this host).** `cargo check -p booplet-rune --target aarch64-apple-darwin`
  passes (1m54s), `--features live` passes (14 matrix-sdk crates for Darwin), `--features heic`
  passes (check does not link). No shell packages were added; ~464 MB of cross artefacts. `heic`
  stays off for the bundle: linking needs a Homebrew libheif dylib macOS does not ship.
- **Gaps.** Nothing has been linked or run: Metal/wgpu, winit AppKit, menu installation, Keychain
  calls, Info.plist launch and the signature are unexercised until the user's smoke run, and
  `scripts/mac-app` has never run on a Mac. The in-app sign-in exists but has not been exercised
  against a live account (the owner tests it); no notifications, auto-update, login item or
  universal binary; Intel and macOS 26 untested. The
  cross-check is a local gate, not a CI job (P9 owns the workflow; the toolchain closure is 1.4 GB).

### P11 — Chat info, search, notifications
**Owns:** `crates/ui-rune/src/view/info.rs` (new), `crates/ui-rune/src/view/search.rs` (new),
`crates/ui-rune/src/notify.rs` (new), tests for each.
**GTK reference:** `crates/app/src/ui/info.rs`, `crates/app/src/ui/quick.rs` (search),
`crates/app/src/ui/spacebar.rs`.
**Deliver:** chat info panel (participants, shared media grid, mute/leave affordances disabled on
live), in-chat search with hit navigation, global search results, notification/toast policy and a
tray/layer-shell overlay (optional), read-only badges. **Depends:** P1/P2.

**Status (P11, 2026-11-16): delivered; the listed gaps are closed and the layout test runs.**
- **Chat info.** `info_panel.rs` owns the breakpoint (`INFO_WIDE_AT = WIDE_AT + 300`), the
  participant list (`PEOPLE_SHOWN = 14`, then `+ N other members`) and the shared-media grid
  (`MEDIA_SHOWN = 18`, images/clips/stickers only). `view/info.rs` mounts **one** element: a
  300 pt dock at the trailing edge when wide (the shell reserves the column, so the chat and the
  composer narrow instead of sliding under it), a full-window sheet below the breakpoint. The way
  in is a small `i` under the chat header (it yields that corner to the find bar); the header's ✕
  or a back button closes it. Mute/Pin/Archive go through the same `AppMsg`s as the inbox row, so
  a live backend refuses with the inbox's own toast and a read-only badge is drawn. A sheet wider
  than 560 pt centres its content in that column instead of stretching action rows across the
  window, and the shared-media grid grows from 3 to up to 6 columns to fill it.
- **Find in conversation.** `search_hits.rs` builds byte-exact, case-insensitive ranges
  (char-boundary safe) and keys hits by message id, so a page prepend updates the count without
  moving the reader. `search_state.rs` holds the query, the hit list, the current hit and the
  count; `view/search.rs` draws the bar under the chat header with a keyed `TextHighlight` on the
  current hit (its rect is read from the element list, not `presented` — a highlight is not a
  layout box). Enter/⇧Enter walk the hits, “All chats” switches to the global layer, Escape closes
  it from its own field *and* from P7's layer table. Jumping centres the row and rings it
  (`AppMsg::Search(Jump)`). ⌘/Ctrl+F is its chord (P7), and the bar's width/left come from the
  frame's own width, so 400 pt does not place it with a sidebar that is not mounted.
- **Global search.** A modal over the window (Rune's modal dismissal closes it), scope chips
  All/Chats/Messages, chats from `search_hits::chats` and messages from the mock index plus the
  open chat's loaded timeline. Never built on a live backend: a live build's message results come
  only from the real open timeline, so the layer cannot fabricate text. ⌘⇧/Ctrl+Shift+F opens it
  (P7); the card is centred by a column, not a row (`el()` is horizontal, where `items_center`
  only centres vertically — the 1000 pt still showed it pinned to the leading edge).
- **Notifications.** `notify.rs` is the policy: one place decides toast vs nothing (muted chat,
  the open chat, a mention, the sound/banner defaults from P5's settings) and records the
  `Decision`; `Desktop` is a no-op seam (a test installs a recorder), nothing posts by default.
  The same call site feeds the toast and the row's unread badge, and a launch/whole page does not
  toast. The shell's toast stack is now a bottom-pinned *column* sized to its contents: the old
  full-height box pinned by its bottom sat above the window, so no toast could be seen (the P11
  stills are the first frames that show one).
- **Breakpoint motion.** The panel is one element in both shapes and its rect is the panel's
  layout spring (`tok::motion::REFLOW`), but `poll` samples the root's laid-out width one frame
  after a resize (`AppState::drawn_width` via `El::on_layout_tx`) and moves the panel's target on
  that next, animated commit. A resize frame is a relayout, which Rune lands instantly; deferring
  by one frame is what lets the dock↔sheet change travel and widen instead of swapping. The
  entrance is `motion::info_panel()` (18 pt from the trailing edge + fade) so it never starts
  outside the window and the motion lint stays clean. `tests/info.rs`'s
  `crossing_the_breakpoint_animates_the_panel_instead_of_swapping_it` is **un-ignored and passes**:
  it reads the drawn rect on 60 frames each way, asserts intermediate x *and* width, no
  single-frame teleport, and the final dock/sheet geometry.
- **Evidence.** Goldens `docs/qa/rune/scene-{info-1200,info-400,info-group-1000,find-1000,
  find-400,search-1000,search-400,notify-1000,notify-400}.png`, rendered by
  `scripts/qa/rune-snap.sh` at narrow and wide widths (1200 docks, 1000/400 are sheets). The
  snapshots were inspected and fixed two real defects (the find bar/info toggle using the previous
  frame's `s.wide()` at 400, and the off-window toast stack). QA round 3 (P2-4) moved the toggle
  from the root into the conversation column: it now belongs to the chat page, so at 400 it is not
  mounted (nor hit-testable) while the compact inbox page is showing, and `tests/info.rs` taps the
  old corner to prove the press lands on the inbox search card instead. `scripts/qa/rune-info-motion.json`
  (tap the toggle, jump the window 700 pt narrower, Escape) drives the gitignored
  `info-motion-strip.png`/`info-motion.jsonl`: lint 288 frames, 274 animations, longest 933 ms,
  29 idle frames, 0 off-window, 0 left animating.
- **Tests.** `tests/info.rs` (12, **0 ignored**), `tests/search.rs` (14), `tests/notify.rs` (8,
  including one that drives the `notify` scene and asserts the toast is on the frame), plus unit
  tests in `info_panel.rs`, `search_hits.rs`, `search_state.rs` and `notify.rs`. P7's
  `tests/keys_shortcuts.rs` covers both search chords and Escape from an unfocused composer.
- **Gaps:** mute/pin/archive are mock-only (the live gate refuses with a toast); the participants
  list is the chat's cached `member_names` (no live member paging) and the info media grid is the
  loaded page, not the whole room; global message search on live only sees the open timeline; the
  toast is in-app only (`Desktop` is still a no-op seam by design), and a toast over a scrolling
  timeline paints above the rows, not inside the conversation's clip.

### P12 — Live sending (explicitly gated, never run by agents)
**Owns:** `crates/ui-model/src/live_send.rs` (new, behind `live-send`),
`crates/ui-rune/src/send_live.rs` (new).
**Deliver:** the equivalent of `crates/app/src/live/send.rs` for text + replies only, behind
`live-send`; receipts/typing/edits/redactions/account-data remain forbidden; the composer path is
already gated. **Acceptance:** mock-server tests only; the user performs any live send personally.
**Depends:** P8.

**Status (P12, 2026-11-16): delivered and compiled, never run against the account.**
- **The one outgoing module.** `crates/ui-model/src/live_send.rs` is the only file in the port
  that may name `Timeline::send`/`send_reply`. Its typed surface is text and replies:
  `send_text`, `send_reply`, `Request::{Text,Reply}` and `retry`; there is no edit, redaction,
  receipt, typing, reaction or account-data function to call. `Outbox` keeps each local echo's
  `SendHandle` by transaction id, bounded at 64.
- **The gate, twice.** `AppState::can_compose` requires `cfg!(feature = "live-send")` **and**
  `Backend::can_send`; the live adapter's `can_send`/`echoes_via_timeline` answer true only in a
  `live-send` build; and `ui-rune::send_live::submit`/`retry` compile to `false` without the
  feature, so a default build has no live send call site at all. `scripts/check-readonly.sh` now
  asserts the module's existence, its single `cfg` gate, the off-by-default feature and the
  absence of every forbidden API inside both new files.
- **Echo and retry.** A live-send build does not make a second local echo: matrix-sdk-ui's
  timeline owns the bubble, and the adapter registers the echo's own `SendHandle`
  (`EventTimelineItem::local_echo_send_handle`) from the diff stream. `AppMsg::Retry` passes the
  failed row's transaction id and content back; the adapter re-enables the queue and unwedges the
  *same* queued event (same transaction id, content and reply relation), falling back to a fresh
  queued send only if unwedge fails. The inbox row shows the pending clock meanwhile. A send
  refused before any echo exists (`SendRejected`) puts the text back into an empty composer rather
  than losing it.
- **Tick.** `Tick::Sending` is new: the mock's own echo starts there and walks
  `◷ → ✓ → ✓✓ → ✓✓` over ~1.4 s; the live mapper maps `EventSendState::NotSentYet` and Beeper's
  `PENDING` status to it, and `merge_tick` never walks a sent/delivered row backwards. The timeline
  bubble and inbox row draw the clock; the retry control still starts at `! retry`.
- **Attachments (Batch B).** `live_send::send_attachment` is the second typed send: one file
  (picked path or pasted PNG bytes) + caption + optional reply, with the UI's transaction id.
  It calls `load_or_fetch_max_upload_size()` **before** reading/uploading is committed and
  refuses an over-budget file with no request, then queues the media event
  (`use_send_queue`) so the timeline owns one echo and the same retry handle as text.
  `retry_attachment` unwedges that echo with the same transaction id (no second upload).
  `AttachmentRejected` restores the staged row if the queue refuses before an echo. Staging
  works on a read-only build; Send still refuses. The progress ring is time-based while the
  echo is Sending (the queued SDK path exposes no per-byte progress to this UI): documented gap.
  `scripts/check-readonly.sh` now confines the upload API to this module and requires the media
  config check; galleries and every other write stay forbidden. The first live send is still
  the user's (recipe: `docs/qa/rune-live-attach.md`); no agent ran it.
- **Refusals.** Live edits, local delete and reactions remain refused with a toast; the composer
  also honours `Chat::can_send_text`/`can_reply` and says so when a chat does not accept the
  action. Text, replies and one attachment, by construction.
- **Tests.** `crates/ui-model/tests/live_send.rs` (4, `MatrixMockServer` on loopback only): one
  `m.text` with no relation and the echo's transaction id equal to the HTTP path id; the reply
  `m.relates_to.m.in_reply_to` shape; a permanent 413 retried with the **same transaction id**;
  empty/invalid bodies never reach the queue; plus in-module `Outbox`/body-gate unit tests.
  `ui-rune::send_live`'s unit tests prove the double gate, the reply target hand-off, the live
  retry and that a default build keeps a refused draft.
- **Gates.** `cargo test -p booplet-ui-model -p booplet-rune` (my slices),
  `cargo check -p booplet-rune --features live` and `--features live,live-send`, and
  `cargo check -p booplet-app` pass; `scripts/check-readonly.sh` is green. Goldens and motion
  lint are unchanged (no new scene: the clock appears inside the existing timeline/inbox rows).
- **Gaps / for the user.** No agent may run a live-send build, so the real path is unexercised
  against the account: the coordinator/user must do the first live send (see the report for the
  exact steps). A failed send that is retried after the app restarted has no handle (the registry
  is memory-only); the row can still be retried with the fallback re-queue only while the room
  stays open. `crates/ui-model/Cargo.toml` gained two dev-dependencies
  (`matrix-sdk/testing`, `matrix-sdk-test`) for the mock tests; the `Cargo.lock` edge is P9's to
  keep. No new snapshot, so the pending clock is proved by tests and the existing states scene,
  not by a fresh golden.

### Cross-cutting gates (every package)
- `cargo test -p booplet-ui-model -p booplet-rune` green.
- `scripts/check-readonly.sh` and `scripts/qa/check-rune-pin.sh` green.
- New/changed screens have a snapshot in `docs/qa/rune/`; motion scenes pass the lint.
- No new `unwrap`/`expect`/`panic!`/`RefCell` outside tests; new keys are newtypes.
- GTK `crates/app` still builds (`cargo check -p booplet-app`).

---

## 5. Known issues in the foundation

- **ZWJ family emoji** (👨‍👩‍👧‍👦) draws as a monochrome pictogram, and that is the *font's own
  artwork*, not a fallback bug (P2, verified): HarfRust composes the sequence into one glyph of
  `NotoColorEmoji.ttf`, and that glyph's CBDT bitmap is a grey/black family pictogram (dumped from
  the file: gid 2023, a 136×128 grayscale PNG). Neighbouring sequences (the kiss, the technologist,
  the astronaut) compose into colour bitmaps from the same font, and `fc-match`/`hb-shape` show no
  other installed face composes the family at all, so no fontconfig rule can change it. VS16, flags,
  skin tones, keycaps, CJK, Arabic and Cyrillic are colour. `scripts/qa/rune-emoji-colour.py` now
  reads `scene-emoji.png` and fails on a real regression (a monochrome *fallback* everywhere), and it
  documents the family glyph as expected.
- **A row-level hover handler swallows its children's presses.** Putting `on_hover_change` on a
  timeline row (the obvious way to show per-message actions) made a press on the link card do
  nothing and a drag across selectable text select nothing, in the same commit that made the same
  press work without it. P2 therefore opens a message's action bar with a click on the bubble
  (`on_press`) instead of a hover, which keeps text selection and inner buttons working. Worth a
  Rune issue: "a hover handler must not take presses or selection drags from its subtree".
- **Live sending exists only behind `live-send`** (P12) and has never been run against the
  account: a `live-send` build compiles one outgoing module (text and replies, with in-place
  retry); every other build has no live send call site. The coordinator/user performs the first
  live send personally; agents must not.
- **Live timeline mapping is minimal** (text/media kind, reactions, reply stub, membership notices);
  P8 converges the GTK mapper. Live pagination re-sends a full page instead of applying diffs.
- **No scrollbar widget**; wheel/fling + Page/Home/End exist. P2 builds the thumb.
- **No macOS build yet** (P10); Rune's documented `rune-mac`/Metal path is unexercised.
- **Fractional scaling** is only proven through Rune's own offscreen renderer (the bake-off
  caveat); a compositor run is part of the QA loop, not the unit gates.

## 6. History

- `docs/decisions/ui-toolkit.md` — the decision, scores, risks, why not Iced/Slint/Freya.
- `docs/experiments/rune/REPORT.md` — the bake-off slice and numbers.
- `docs/OVERNIGHT.md` — standing rules (read-only account, one live process, disk, agent reuse).
- GTK bugs that became port criteria: 8fcbd17 (stale compact pin), d55cf10 (RefCell re-entrancy),
  1cbf00a (string property lookup), the 701 px layout overflow, and the accounts-wizard probe.
