# GTK vs Rune feature-parity audit

> **Historical.** The GTK app (`crates/app`) was removed on 2026-11-21 (booplet-e6y); Rune is the
> only UI. This audit records the state at the time of the port, and its `crates/app` paths are
> historical references.

- **Date:** 2026-11-16
- **Scope:** GTK daily driver (`crates/app`, branch `main`) vs the Rune port (`crates/ui-rune` +
  `crates/ui-model`, branch `ui/rune` @ `b491fa4`).
- **Method:** read-only code/doc analysis. Nothing was built, run or edited outside this file.
  Sources: `docs/port/rune-port.md` (P1–P12), `docs/OVERNIGHT.md` (port acceptance list),
  `docs/qa/probes/*.md`, `docs/qa/rune-live-smoke.md`, the GTK UI modules, the Rune view/tests and
  `docs/qa/rune/` goldens.
- **Status vocabulary**
  - `done` — implemented and covered by an in-process test and/or a committed golden.
  - `partial` — shipped with a named, user-visible gap.
  - `missing` — not implemented.
  - `mock-only` — works against the mock/fixtures; refused or unreachable on a live account.
  - `unverified-live` — code exists and is mock/fixture-tested, but has not been exercised against
    the real account (or real hardware, for macOS).
  - `removed` — a GTK feature this port deliberately drops (the divergence is documented).
- **Priority vocabulary** — `P0` blocks switching the daily driver, `P1` should be there on day
  one, `P2` nice-to-have/polish. A `P0` row that is already `done` is a gate that must stay green,
  not an outstanding task.

## Source drift (read this before trusting package status notes)

`docs/port/rune-port.md` is stale in three places: the P7 note says Settings/find/info are absent
from the Escape table, the P11 note says `info/find/search/notify` have no scenes and no global
search chord, and the P11 ignored-test note says the dock↔sheet switch snaps. Current code has all
three fixed: `shortcuts::close_layer` handles `Find | GlobalSearch | Info | Settings`
(`crates/ui-rune/src/shortcuts.rs:745`), the scenes are registered in `scripts/qa/rune-snap.sh:214`
and the goldens exist, `mod+shift+f` is in `ROWS`, and
`tests/info.rs::crossing_the_breakpoint_animates_the_panel_instead_of_swapping_it` is green and not
ignored. The audit below follows code, not those stale notes.

## Counts

| Status | Count |
|---|---|
| done | 52 |
| partial | 8 |
| missing | 15 |
| mock-only | 2 |
| unverified-live | 4 |
| removed | 1 |
| **total** | **82** |

## Shell, layout and platform

| Feature | GTK location | Rune status | Evidence | Priority |
|---|---|---|---|---|
| Responsive shell; breakpoint > sidebar min + chat min (the 701 px lesson) | `ui/compact.rs`, `ui/mod.rs` (GtkStack) | done | `WIDE_AT = 320 + 380 = 700` (the rail is gone, so the sidebar min is the 320 pt pane alone); `tests/layout.rs` crosses both ways and re-enters wide; below it the shell is a two-page stack (inbox root, chat covers it with a 24 pt push); back button + Escape/Alt+Left return, Ctrl+0 returns and focuses the list, and the page survives resizing; `scene-compact-{inbox,chat}-400.png`; `compact-motion.jsonl` lints clean | P0 |
| Icon rail (logo, Inbox/Archive, six networks, search, gear, account avatar) | `ui/spacebar.rs` | removed (deliberate divergence) | The rail duplicated the filter chips and cost the list ~150 pt. Spaces → `Archived` chip, networks → network chips (counts + disconnected dot), search/new-chat/settings → the inbox header (`InboxSearchKey`/`InboxNewChatKey`/`InboxSettingsKey`), avatar + title/count were already in the header; no `rail` node in any view, asserted by `tests/{keys,layout}.rs`; `rune-port.md` "Responsive shell" | P1 |
| Inbox/Archive spaces with unread counts | `ui/spacebar.rs` | done | The header's unread badge (`InboxUnreadKey`) counts the current view: the inbox total on All (the rail's Inbox badge), the archive total in the Archive; `tests/inbox.rs::the_header_badge_carries_the_inbox_unread_total`; `scene-inbox-archive-1000.png` | P1 |
| Compact pin / separate side-window mode (Ctrl+Shift+M) | `ui/compact.rs` (whole module) | missing (deliberate) | Rune derives layout from width only; `view/mod.rs:4` documents "no compact pin"; no persisted mode | P2 |
| Window size/position restore | `ui/compact.rs` `SavedUi`, `saved_window_size` | missing | `settings.rs` asserts the store has **no** geometry keys | P2 |
| Theme light/dark, accent slots, density, palette crossfade | `ui/mod.rs` CSS + `ui/compact.rs` switches | done | `tests/settings.rs`; `scene-settings-{appearance,accent,light,compact}-*` | P1 |
| Toast stack above every layer | `ui/mod.rs` toast | done | `tests/wizard.rs` asserts toast mounts after the layer; `scene-settings-notice` | P1 |
| macOS: Cmd chords, native menu, titlebar band, `.app` recipe | GTK has no macOS build | unverified-live | `mac.rs`, `tests/macos.rs` (6), `scripts/mac-app`, `docs/port/macos.md`; cross-check only, never linked/run | P2 |

## Inbox

| Feature | GTK location | Rune status | Evidence | Priority |
|---|---|---|---|---|
| Per-network filters, unread counts, disconnected marking | `ui/spacebar.rs`, `ui/inbox.rs` | done | `inbox_chrome.rs`; the network chips carry the counts and a red dot for a disconnected/logged-out account (the rail's `×`); `scene-inbox-{network,disconnected}` | P1 |
| Filter chips All/Unread/DMs/Groups (GTK) — Rune adds Pinned/Archived, in one wrapped cluster | `ui/inbox.rs:622` | done | `inbox_chrome::filter_chips`: six state chips + the network chips in one wrap row, compact 22–24 pt chips (3 lines at the 320 pt pane instead of the rail's four rows + spacers; state chips carry no counts so the row cannot re-wrap); `scene-inbox-{unread,pinned,archive}` | P1 |
| Pinned-first, newest-real-message ordering | `state.rs` (`refresh_order`) | done | shared `ui_model::model::inbox_order`; `tests/inbox.rs`; live smoke 32/32 rows matched `booplet` | P0 |
| Favourites avatar strip (favourite or pinned, max 9) | `ui/inbox.rs` `rebuild_favorites` | done | `inbox_chrome::favourites`: nine unarchived pins, wrap grid (5 cells at the 320 pt pane, columns follow the pane), open chat's ring, unread dot, muted quiet name, click/Enter opens, ←/→ walk, enter_pop on add; `tests/inbox.rs` (3); `scene-inbox-favourites-{400,1000,1400}` | P2 |
| Previews: `You:`, DM/group/`Someone:`, drafts, mention/muted/unread badges, pin/mute glyphs, no timestamp for empty chats | `ui/inbox.rs` `bind`, `util.rs` | done | `inbox_row.rs`; `preview_line` from core; the mention badge is its own amber squircle (`theme::mention_fill`, 6.27:1 light / 5.12:1 dark, asserted) rather than the unread pill's accent circle; `scene-inbox-hover` | P1 |
| Row actions archive/unarchive, pin, mute, mark unread, middle-click archive | `ui/inbox.rs`, `state.rs` | mock-only | `tests/inbox.rs`; Ctrl/⌘+E archives the open chat (a second press unarchives it); live guard refuses with a toast (`rune-port.md` P1) | P1 |
| Empty states (space/filter/network, "caught up") | GTK was broken (probe P1) | done | three empty states in `inbox_chrome.rs`; `scene-inbox-zero-1000.png` | P1 |
| Keyboard list navigation ↑/↓/Home/End/Enter; printable keys go to composer | GTK probe P1 (broken) | done | `tests/inbox.rs`; typed cursor keys; `inbox_row.rs` focus note | P1 |
| Insert/remove motion in a virtual list | `ui/inbox.rs` (ListView) | done | a `ChatDiff::Added` chat enters at the edge (`AppState::fresh_rows` + an animated commit): its row slides/fades on `enter_pop` while the virtual list anchors the reader's rows; `tests/inbox.rs::an_arriving_chat_slides_in_at_the_list_edge` reads every frame, no row jumps >16 pt; reorder/removal were already asserted | P2 |
| Account attention banner + Reconnect | `ui/inbox.rs` alert box, `ui/accounts.rs` | done (mock) | banner + `scene-accounts-attention-*`; reconnect opens the wizard | P1 |
| New chat / compose picker | GTK is a toast stub | missing (parity) | Rune has no new-chat affordance; GTK's is also a stub | P2 |
| Distinguishable rail badges (SMS vs Signal both "S") | GTK `paint::draw_network_badge` | done | `Network::badge()` is distinct for every network (`i`, `SMS`, `WA`, `SIG`, `TG`, `DC`, `·`) and each has its own accent slot; the UI shrinks two/three-letter forms to fit (`view::widgets::badge_pt`); `model` and `tests/inbox.rs` assert all seven; `scene-inbox-*`, `scene-switcher` | P3 |

## Timeline

| Feature | GTK location | Rune status | Evidence | Priority |
|---|---|---|---|---|
| Grouping window, sender runs, day dividers | `ui/chat.rs` `grouping`, `within_group_window` | done | `timeline_rows.rs` pure planner; unit tests incl. notice-never-divides; `scene-timeline-group/text` | P1 |
| New-messages / unread divider | `ui/chat.rs` `read_floor`, `unread_layout` | partial | P8 maps the read marker as a "New messages" notice; Rune draws no divider line/floor like GTK | P2 |
| Text bubbles, inline URLs, open link | `ui/chat.rs` `linkify`, `open_uri` | done | `timeline_bubble.rs`; `tests/timeline_render.rs` URL request test | P1 |
| Reply quote + jump to original (+ orphan toast) | `ui/chat.rs` `open_context_menu`/quote | done | `ReplyQuoteKey`; `tests/timeline_render.rs` `JumpTo`; `scene-timeline-replies` | P1 |
| Reaction pills: counts, own highlight, toggle, +N overflow | `ui/chat.rs:1201` | done | `timeline_reactions.rs`; `tests/timeline_render.rs`; `scene-timeline-reactions` | P1 |
| Reaction picker (GTK: 6 quick emoji + full emoji picker) | `ui/chat.rs` `quick_react_popover`, `ui/emoji.rs` | done | `view/timeline_menu.rs` (6 quick + core `emoji::popular`, anchored above the bubble, grows from its corner); `tests/timeline_menu.rs`; `scene-reaction-picker-{1000,400,mine-1000}`; `timeline-menu-motion.jsonl` | P2 |
| "Who reacted" list | `ui/chat.rs` `reaction_list_popover` | done | hover opens the chip's people, secondary press pins it, Escape closes; `Reaction.senders` carries display names (the live mapper resolves room members, "You" for this account; the mock cast is deterministic), so a live chip lists the real people instead of "You + N"; `tests/timeline_menu.rs` (sender list + live fixture in `tests/live_mapping.rs`); `scene-reactors-1000` | P3 |
| Edits (label + updated body) | `live/timeline.rs` `m.new_content` | done | `tests/timeline_render.rs`; `ui-model/live_map.rs`; `scene-timeline-states` | P1 |
| Redactions / local delete | `ui/chat.rs`, `live/timeline.rs` | done | mock `DeleteLocally` + live redaction mapping; `tests/timeline_render.rs` | P1 |
| Media bubbles: image/gallery/video/voice/file/sticker | `ui/chat.rs`, `media.rs` | partial | image bubbles, video posters, link cards and `og:image` verified live (`docs/qa/rune-live-media.md`); a live sticker fetched but its bytes were Discord Lottie, so it kept the labelled card; voice/video playback is the two rows below | P0 |
| Live image fetch into bubbles, avatars, previews | `ui/inbox.rs` avatars, `media_cache.rs` | partial | verified live: bubbles, link-card `og:image` and message sender avatars paint decoded textures; inbox room avatars are still gradient initials (no live avatar request from the sidebar) | P0 |
| Stickers (texture / emoji / labelled card, never an empty bubble) | `ui/chat.rs`, `media.rs` | partial | request/dedupe/cancel and the labelled card verified live (one Discord sticker, 173 KB Lottie JSON, no decoder); the texture path is fixture-tested, no decodable live sticker on this account | P0 |
| HEIC/HEIF stills | GTK unsupported (acceptance item) | partial | `--features heic` build links the nix shell's libheif 1.23.1 and decodes `tests/fixtures/tiny.heic` to 24×16 RGBA into a bubble (`tests/live_integration.rs`); no live HEIC sample was served (bridged photos arrived as JPEG) | P1 |
| Link previews incl. encrypted `og:image` | GTK placeholder only (probe P3) | done | live WhatsApp room: 12 previews, 12 with an `og:image`; the card fetched and painted one through the homeserver (224 px, 139 KB JPEG) | P1 |
| Galleries + `matched` flight | `ui/viewer.rs` | done | `tests/media.rs` reads `presented_pose`; `scene-media-gallery` | P1 |
| Delivery ticks per network, sending/failed/retry | `ui/chat.rs` `draw_delivery_ticks` | done | `Tick::Sending` walk `◷→✓→✓✓`; `tests/timeline_render.rs`; P12 mock-server tests | P1 |
| Sender grouping + per-message profiles + Signal UUID names | `live/timeline.rs` (core fix) | partial | shared mapper uses `com.beeper.per_message_profile` and core member names; it still has GTK's `localpart` fallback (`live_map.rs:269`) | P1 |
| Message selection across bubbles + copy | GTK partial (probe) | done | `selection_group(true)`; `tests/timeline_render.rs` exact text + copy | P1 |
| Hover action bar | `ui/chat.rs` `build_hover_bar` | partial | Rune opens the bar on a bubble **click**, not hover (row-level hover swallows presses/selection); documented in `rune-port.md` §5 | P2 |
| Context menu: Copy text/link, View source, edit/delete | `ui/chat.rs` `open_context_menu_for`, `show_source` | done | right-click/long-press/Menu/⇧F10 → `timeline_menu.rs`; exact-body/link clipboard tests, JSON source sheet, read-only refusals; `tests/timeline_menu.rs`; `scene-context-menu-{1000,400,mine-1000}`, `scene-source-{1000,400}` | P3 |
| Real scrollbar, scroll anchor, latest pill, back-pagination | `ui/chat.rs` scroller, `paint.rs` | done | `timeline_scroll.rs`; `tests/timeline_render.rs`; `timeline-motion.jsonl` | P1 |
| Typing indicator (receive) | `ui/chat.rs` typing row + live pump | done | `timeline_typing.rs` (receive only, 45 s expiry, no idle wake) + `m.typing` → `BackendEvent::Typing`; `tests/timeline_menu.rs`; `scene-typing-indicator-{1000,400}`; `typing-motion.jsonl` | P1 |
| Chat header does not fabricate presence | GTK header | done | `view/timeline.rs:64` "header never claims online" (live-smoke P2-9 fixed) | P3 |

## Composer

| Feature | GTK location | Rune status | Evidence | Priority |
|---|---|---|---|---|
| Multi-line composer, Enter sends / Shift+Enter newline, auto-grow | `ui/composer.rs` | done | `tests/composer.rs`; `tests/composer_emoji.rs`; `scene-typing` | P1 |
| Emoji picker attached to composer (same width, grows from button, focus retained, typing filters) | `ui/emoji.rs` + `ui/composer.rs` | done | `tests/composer_emoji.rs` (16); `rune-emoji-lint.py`; `scene-emoji-{picker,picker-400,search,tone}` | P1 |
| `:shortcode` completion hugging the caret | `ui/emoji.rs` `Completion` | done | `tests/composer_emoji.rs`; `scene-emoji-shortcode` | P1 |
| Reply compose / edit mode / cancel restores draft | `ui/composer.rs` `show_reply`, `show_edit` | done | `compose_mode.rs`; `tests/composer_emoji.rs`; `scene-emoji-{reply,edit}` | P1 |
| Attachments menu (photo/file/voice) | `ui/composer.rs` portal picker | mock-only | three-item menu, mock staging only, never opens a portal (`view/composer.rs:261`); refused while replying and on live | P1 |
| Real file picker + upload on a live account | `ui/composer.rs` `FileDialog` | missing | no dialog/upload path exists in `ui-rune`/`ui-model`; live staging is refused with a toast | P0 |
| Character counter + 65 536 body budget | GTK hint only | done | counter from 700 chars, submit refusal toast; `scene-emoji-counter` | P1 |
| Per-chat drafts kept across switches, `Draft:` preview | `state.rs` `draft`/`set_draft` | done | `app.rs` `drafts` map + preview sync; memory-only (GTK also memory-only) | P2 |
| Read-only composer visually disabled | GTK `set_read_only` | done | placeholder "Read-only account" + `can_compose` gate (`view/composer.rs:57`); live smoke's P2-8 addressed | P2 |
| Live send text + replies, pending tick, in-place retry, draft return on refusal | `live/send.rs` | unverified-live | typed `live_send.rs` behind `live-send`, 4 mock-server tests + `send_live` unit tests; never run against the account (P12) | P0 |

## Media viewer

| Feature | GTK location | Rune status | Evidence | Priority |
|---|---|---|---|---|
| Lightbox: open/close/next/prev/zoom/pan/Escape layering, gallery filmstrip | `ui/viewer.rs` | done | `tests/media.rs` (13); `media-motion.jsonl`; `scene-media-*` | P1 |
| Video playback | `ui/viewer.rs` GStreamer appsink | missing on Linux | `media_video.rs` shows poster + `Save…`; Rune's `Player` has no Linux backend, saves then fails | P1 |
| Voice-note playback with waveform + seek | `ui/voice.rs` (GStreamer) | missing on Linux | `media_voice.rs` transport/waveform is real but silent; sound is a documented gap | P1 |
| Save/download to Downloads (unique names) | GTK has none | done | `media_save.rs` (PNG encoder, no portal); `tests/media.rs` | P2 |
| Sticker full-size view | `ui/viewer.rs` | done | `tests/media.rs`; `scene-media-sticker-full` | P1 |
| Wheel/pinch zoom | GTK label-only (probe P1) | missing | buttons/keys only; no wheel handler in Rune | P3 |

## Search, info, notifications

| Feature | GTK location | Rune status | Evidence | Priority |
|---|---|---|---|---|
| Quick switcher Ctrl+K | `ui/quick.rs` | done | `view/switcher.rs`; `tests/keys_shortcuts.rs`; `scene-switcher` | P1 |
| In-chat find Ctrl+F with hit navigation | `ui/chat.rs:2179` search button | done | `search_hits.rs`/`search_state.rs`; `tests/search.rs` (14); `scene-find-{1000,400}` | P1 |
| Global search (Rune extra; GTK has none) | — | done | scope chips + mock index; `tests/search.rs`; `scene-search-{1000,400}` | P2 |
| Chat info: participants, shared-media grid, mute/pin/archive | `ui/info.rs` | done | `tests/info.rs` (12) incl. dock↔sheet travel; `scene-info-{1200,400,group}` | P1 |
| Notification policy/toasts (Rune extra) | GTK none | done | `notify.rs` + `tests/notify.rs`; desktop delivery is a no-op seam; `scene-notify-*` | P2 |
| Desktop notifications / tray / layer-shell | GTK none | missing (optional) | only the toast policy exists; no OS notification or tray integration | P3 |

## Settings, accounts, auth

| Feature | GTK location | Rune status | Evidence | Priority |
|---|---|---|---|---|
| Settings surface + versioned store, migration/corrupt handling | `ui/accounts.rs`, `ui/compact.rs` | done | `tests/settings.rs` (18); exact key-set assertion excludes geometry | P1 |
| Account list: 10 bridge states, grouping, reconnect, attention banner | `ui/accounts.rs` | done (mock) | `wizard.rs`/`AccountState::action`; `scene-accounts-*` | P1 |
| Add-network wizard: flows, Back, Escape one layer, friendly validation, QR/wait, cookies | `ui/wizard.rs` | done (mock) | `tests/wizard.rs` (18); `rune-motion-accounts`; `scene-accounts-*` | P1 |
| Live onboarding/login/recovery (email + code) | `ui/onboarding.rs` (`AuthFlow`) | unverified-live | live builds open the sign-in sheet (email → 6-digit code → recovery code or Skip); codes are never stored or logged; wiremock/fake-backend tests only — no agent has run it against the account | P1 |
| Live provisioning / add account | GTK uses `MockProvisioner` | missing (parity) | add-account/network flows are compiled out of live builds; no live provisioning anywhere | P2 |
| Delete account / notification toggles | `ui/accounts.rs` stubs | mock-only | two-step delete + switches; live shows the refusal toast | P2 |

## Keyboard shortcuts

| Feature | GTK location | Rune status | Evidence | Priority |
|---|---|---|---|---|
| Single shortcut table, help sheet, Escape one layer per press | GTK `ui/mod.rs` key controller | done | `shortcuts.rs` `ROWS`; `tests/keys_shortcuts.rs` (21); `scene-shortcuts-{1000,400}` | P1 |
| Ctrl+Tab MRU cycle, Alt+↑/↓ unread cycle | `switch.rs`, `ui/compact.rs` | done | `AppMsg::CycleRecent/CycleUnread`; tests | P2 |
| Archive current (Ctrl+E) and toggle Archive space (Ctrl+;) | `ui/mod.rs:787,808` | done | `Action::ArchiveCurrent` / `ToggleArchiveSpace` in `ROWS`; the open chat stays open so the second press unarchives, a live backend refuses with the row-action toast; `tests/inbox.rs`, `tests/keys_shortcuts.rs`; `scene-shortcuts-*` | P2 |
| Network filter chords Ctrl+1…6 | `ui/mod.rs:882` | diverged (decided) | ⌘/Ctrl+1…9 stay "the Nth chat of the current filter"; networks are chips/no chords, per the port brief. The help sheet says so | P3 |
| Message selection Ctrl+Shift+↑/↓, reply-to-last Ctrl+Shift+R | `ui/chat.rs:3601`, `ui/mod.rs` | missing | no actions in the table; selection is pointer/selection-only | P3 |
| Compact toggle, rail collapse (Ctrl+S), theme toggle, inbox focus (Ctrl+0) | `ui/mod.rs` | partial | Ctrl+0 (`Action::FocusInbox`) focuses the inbox list from anywhere and brings the compact inbox page back; rail collapse is n/a (no rail); compact pin and theme toggle are still settings/pointer only | P3 |

## Live backend and performance

| Feature | GTK location | Rune status | Evidence | Priority |
|---|---|---|---|---|
| Live read-only safety (no writes reachable) | GTK `live-send` gate | done | `scripts/check-readonly.sh`, `scripts/qa/check-rune-pin.sh`; P12 keeps all writes in one gated module | P0 |
| No spurious stale-tail reseed | core event cache | done | 2 s slack + regression tests; live re-run 0 repairs (`rune-live-smoke.md`) | P0 |
| Live inbox order, previews, names vs `booplet` | GTK live inbox | done (verified live) | live smoke: pinned-first, 32/32 rows matched, 0 UUID labels, DMs unprefixed | P0 |
| Cancel a superseded chat build (not just its publish) | GTK generation guard | partial | generation guard prevents stale installs; stale seed/timeline builds still run (live smoke P1-4) | P1 |
| Idle CPU 0 and 60 fps scroll | GTK measured separately | unverified-live | waker path + `rune-idle.sh` exist; no compositor surface in the smoke host, 30 fps only | P1 |
| Live renderer does not panic / leave frames animating | GTK crash history | done (soak) | 8 live runs, 0 panics; 600 s mock soak; motion lint 0 left animating | P0 |

## Proposed QA probe list

All probes are headless: `--snap`/`--script`/`--trace` on Rune's own renderer for mock, and
one-live-process-at-a-time offscreen runs for live. Live probes are coordinator-run with
`pgrep -af 'booplet|booplet-gtk'` empty first; screenshots stay in `docs/qa/live/`.

1. **`rune-inbox-1000` (mock).** Load 1,000 fixtures, then: All → Unread → DMs → Groups →
   Pinned → Archived → back to All; ↑/↓/Home/End/Enter; archive and unarchive the cursor row;
   middle-click archive. *Pass:* order pinned-first then `ts` desc at every step; counts equal row
   counts; archived row leaves All and appears in Archive; no lost cursor; `tests/inbox.rs` and
   `rune-motion-lint.py` green.
2. **`rune-timeline-rich` (mock).** Open a chat with a reply, reactions, an edit, a redaction, a
   4-tile gallery and a link card; click the quote, toggle a reaction, drag the scrollbar, select a
   bubble body and copy. *Pass:* quote jumps and rings the original; reaction count changes by
   exactly ±1; edit shows `edited` + new body; redaction is a notice, not an empty bubble; gallery
   opens the lightbox from the clicked cell; copied text equals the bubble text; trace has no
   element left animating after 1.2 s.
3. **`rune-emoji-attached` (mock).** Tap the emoji button in the composer, type `sm`, press Enter,
   then type `:tad` and accept; press Escape once. *Pass:* picker's left/right edges and 8 pt gap
   match the composer (`rune-emoji-lint.py`), panel grows from the button and settles within
   700 ms, draft/caret/focus survive, inserted glyph is the expected one, one Escape closes only
   the picker, and the composer keeps the text.
4. **`rune-breakpoint-sweep` (mock).** Trace 400 → 700 → 747 → 748 → 1000 px in one script.
   *Pass:* below 748 the sidebar is unmounted and the chat is full width; at 748+ the sidebar
   mounts with its presence transition; the composer's send button and the last timeline row are
   inside the window at every width (no clipped element, no negative x); `tests/layout.rs` green.
5. **`rune-layer-escape` (mock).** Ctrl+, → Manage accounts → Add account → open the shortcut
   sheet → open the lightbox; press Escape five times with focus in a wizard field.
   *Pass:* exactly one layer closes per press in this order (shortcut sheet, lightbox, wizard,
   accounts, settings); the composer keeps its draft; no layer is orphaned; toast renders above
   whichever layer remains.
6. **`rune-settings-store` (mock, in-process).** Write a settings store, toggle theme/accent/
   density/notifications/privacy, restart `AppState`, then feed a v1 file, a corrupt file and a
   newer-schema file. *Pass:* round-trip equals what was written; v1 migrates and drops geometry;
   corrupt resets and writes `.corrupt` with a banner; a newer store is never overwritten; the
   written key set contains no width/mode/geometry.
7. **`rune-live-inbox` (live read-only).** Sign in in-app, then launch with `--features live`, snap
   the inbox after the first paint, compare against `booplet inbox-report`. *Pass:* pinned-first
   order and row timestamps
   match; 0 UUID/`@user:server` labels in 40 sampled previews; DMs have no sender prefix;
   first paint < 1 s warm; no panic; process exits clean.
8. **`rune-live-media` (live read-only).** Open a chat known to contain an image, a sticker and a
   link preview; scroll so the rows are visible; trace media requests. *Pass:* each visible media
   key is requested at most once, drops out of the in-flight set after delivery, paints a decoded
   texture (not the flat tint), and cancels on chat switch; with `--features heic` an iPhone HEIC
   renders, without it shows the labelled box; no request is retried after failure.
9. **`rune-live-switch-soak` (live read-only).** Ten paced chat opens (≈1.3 s apart), three
   PageUps, then 60 s idle; trace the whole run. *Pass:* no "superseded" build publishes, no
   wrong-room pagination, 0 stale-tail repairs, no frames at rest, motion lint longest run
   ≤ 1.2 s, RSS ≤ 250 MB, no panic.
10. **`rune-live-send` (user-performed, gated).** Coordinator/user builds `--features live,live-send`
    and follows P12's recipe: send a plain text, send a reply, force a failure and retry.
    *Pass:* exactly one `m.text` per attempt, reply relation correct, echo ticks `◷→✓→✓✓`, retry
    reuses the transaction id, a refused send returns the draft. *Agents must not run this.*

## Proposed fix batches

Four non-overlapping batches, ordered by the switch gate. Each is sized for one agent with its own
worktree/ownership and leaves the shared gates green (`cargo test`, read-only, pin, snapshots).

1. **Batch A — live media and HEIC (P0).**
   Files: `crates/ui-model/src/live_media.rs`, `crates/ui-model/src/live.rs`,
   `crates/ui-rune/src/media_live.rs`, `media_heic.rs`, `timeline_heic.rs`, `timeline_media.rs`,
   media fixtures/tests. Work: run probe 8 against the account, fix decode/request/cancel for
   images, stickers, avatars and `og:image`, prove the HEIC feature path, regenerate
   `scene-media-*`/`scene-timeline-*` only where pixels change. Exit: probes 8 passes live,
   `tests/media.rs` + `tests/live_integration.rs` green, no placeholder for a delivered blob.
   **Delivered (2026-11-16), probe 8 run live read-only.** Fixed: every bubble picture is
   requested at one texture size (a sticker's 148 pt box and the planner's 420 pt window used to
   compute different cache keys, so live sticker bytes arrived and never drew); a delivery frees
   the in-flight slot for the next picture; the backend drops a finished fetch from its map; a
   failed HEIC decode keeps the labelled box instead of an empty texture; a link card paints its
   `og:image`; a decode error is not painted as a blank picture; voice/file blobs are no longer
   prefetched for cards that draw none; a failed thumbnail does not pull an original over 12 MB.
   Results and the open gaps (Lottie stickers, inbox room avatars, RSS headroom) are in
   `docs/qa/rune-live-media.md`.
2. **Batch B — attachments and the live send gate (P0).**
   Files: `crates/ui-rune/src/view/composer.rs`, `compose_mode.rs`,
   `crates/ui-model/src/live_send.rs`, `crates/ui-rune/src/send_live.rs`, `Cargo.toml`
   (feature edges only). Work: replace mock staging with a real file picker (portal-free driver in
   QA), add a `live-send`-gated upload path for one attachment plus caption, keep staging refused
   on read-only builds, and hand the user the live-send verification recipe. Exit: probe 10 run by
   the user, mock-server upload/send tests green, `check-readonly.sh` still green.
   **Delivered (2026-11-16), probe 10 not run (agents must not run a live-send build).**
   - **The picker is a seam.** `crates/ui-rune/src/attachment/picker.rs` owns
     `trait FilePicker`; `FakePicker` answers from a queue then a committed fixture, and is what
     every `AppState` test/fixture constructor and `--snap`/`--trace` installs. `SystemPicker`
     (zenity, then kdialog — no new crate, no ashpd/portal handle) exists only in the binary's
     `AppState::new`, and both its constructor and `pick` panic when `cfg!(test)` or a test
     constructor has called `note_test_harness()`. No test can construct the real picker, and no
     test spawns a process: the D-Bus/portal incident cannot recur.
   - **Attach, drop, paste.** The paperclip menu opens the picker for Photo/File/Voice; the whole
     composer is a drop target (`on_drop_files`/`on_drop_hover`, accent border while a drag is
     over it); the field's `on_input_paste` stages a clipboard PNG (bytes travel with the send) or
     a clipboard file and consumes the paste so PNG bytes never enter the draft.
   - **The staged row** shows a real thumbnail (Rune's image cache decodes the picked file where
     the window has a waker; fixtures/mock photos otherwise), name, kind and human size; ✕, and
     Escape at its own layer order (picker → completion → menu → mode → attachment), remove it.
     The composer draft is the attachment's caption. Insert uses `motion::enter_smooth()`; the row
     is a single attachment per send by design.
   - **The size gate** is `Backend::max_upload_size()` (mock/binary default 50 MiB), checked at
     staging and again in the upload; an over-budget file never becomes a row and never reaches
     the network. Staging itself is local and works on the read-only live account; Send refuses
     with the existing toast (`AppState::can_compose`).
   - **The live path** (`live-send` only): `ui-model/src/live_send.rs` gained the typed
     `send_attachment` (caption, reply relation, explicit transaction id) and uses
     `load_or_fetch_max_upload_size()` before the bytes leave, then the send queue for one local
     echo; `live.rs` implements `send_attachment`/`retry_attachment` behind
     `#[cfg(feature = "live-send")]`; `ui-rune/src/send_live.rs` is the gated UI hand-off.
     `BackendEvent::AttachmentRejected` restores the staged row when the queue refuses before an
     echo. Retry unwedges the same queued event (same transaction id), no second upload.
   - **Echo and progress.** Mock: the local echo starts `Tick::Sending` and the bubble draws an
     eight-dot progress ring beside the clock, advancing on the frame clock; it unmounts when the
     tick moves on. Live: the SDK timeline's echo does the same through the ring keyed by the
     transaction id the UI chose. The ring is a time-based working signal — matrix-sdk's queued
     attachment path does not expose per-byte progress to us (gap).
   - **Tests.** `ui-model/tests/live_send.rs` +3 mock-server tests (upload once and caption is the
     media event's body; a too-large file is refused with **zero** upload requests; a 413 retries
     with the same transaction id and one upload); `ui-rune/tests/composer_attach.rs` (11:
     fixture staging, cancel, remove/Escape layering, drop, paste, over-budget refusal, caption
     shape, ring advance/unmount); `send_live` tests prove the hand-off gate and its plain-data
     fields; `attachment/picker.rs` unit tests include the panic guard.
   - **Goldens / motion.** `scene-attach-photo-{400,1000}`, `scene-attach-file-{400,1000}`
     (real fixture thumbnail, name, size, caption), and the insert motion trace
     (`scripts/qa/rune-attach-motion.json`) lints clean (917 ms longest, at rest, in-window).
     Removal is the same spring reversed; it is not traced because growing the composer's
     viewport makes the virtual timeline animate its off-screen rows, which the lint reports as
     off-window.
   - **Gates.** `cargo test -p booplet-ui-model -p booplet-rune`,
     `cargo check -p booplet-rune --features live` and `--features live,live-send`,
     `cargo check -p booplet-app`, `scripts/check-readonly.sh` (extended: the upload API is
     only in `live_send.rs`, must call the media config before uploading, galleries forbidden) and
     `check-rune-pin.sh` are green.
   - **For the user:** `docs/qa/rune-live-attach.md` is the recipe for probe 10 (plain text,
     reply, one file with a caption, a forced failure + retry). No agent has run it.
3. **Batch C — Linux audio and video playback (P1).**
   Files: `crates/ui-rune/src/media_voice.rs`, `media_video.rs`, new `media_audio.rs`,
   `crates/ui-rune/src/view/lightbox.rs` (sole owner; coordinate the HEIC box with Batch A by
   keeping that branch untouched), tests. Work: decode/play voice notes and video on Linux (or a
   documented external-player handoff that keeps transport state), keep 0 frames at rest when
   paused. Exit: probe 8's media room plus a voice/video scenario show audible playback or a
   user-accepted external handoff; `tests/media.rs` green.
4. **Batch D — daily-driver parity UI (P1/P2).**
   Files: `crates/ui-rune/src/view/inbox.rs`, `inbox_chrome.rs`, `inbox_row.rs`,
   `timeline_bubble.rs`, `timeline_reactions.rs`, `shortcuts.rs`, `crates/ui-model/src/live.rs`,
   `crates/ui-rune/src/view/timeline.rs`, `wizard_login.rs`/`wizard.rs` for live login. Work:
   favourites strip; reaction picker + "who reacted"; copy-text/link + view-source menu; live
   typing indicator; archive/network shortcuts; live email/code login. Exit: probes 1, 2, 5, 7
   green; new goldens for the context menu and favourites; no new `unwrap`/`RefCell`. If this
   exceeds one agent-week, split into D1 (inbox + shortcuts) and D2 (timeline menu + typing +
   login) with no shared files.
   - **D1 (inbox half, 2026-11-16):** the favourites grid and the virtual-list arrival motion are
     in (`rune-port.md` P1 addendum; audit rows closed). The shortcuts half (Ctrl+E, Ctrl+;,
     Ctrl+1…6) did **not** land: this pass owned no part of `shortcuts.rs`/`keys.rs`, which P7/P11
     were editing. D2 still owns the timeline menu, typing indicator and live login.
5. **Batch E — small parity polish (2026-11-16, `ui/rune`).** Archive/focus/back chords,
   distinguishable network badges, an accessible mention badge, reaction `senders` (real
   who-reacted names), and the compact shell's two-page navigation. Files:
   `shortcuts.rs`, `app.rs`, `keys.rs`, `motion.rs`, `view/{mod,inbox,timeline}.rs`,
   `view/{widgets,timeline_menu,wizard}.rs`, `inbox_row.rs`, `theme.rs`,
   `ui-model/src/{model,mock,live_map,live,live_diff}.rs`, tests. Exit: `cargo test -p
   booplet-ui-model -p booplet-rune` green, read-only/pin gates green, `cargo check -p
   booplet-app` green, compact motion lint clean, `scene-compact-{inbox,chat}-400.png`.
