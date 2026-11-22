# Rune live smoke and perf spike — 2026-11-15

> **Historical QA record (2026-11-15 run).** Package names are updated to `booplet-*`; env knobs are now `BOOPLET_*` (`BEEPER_LIVE` is unchanged); the `bl` CLI is now `booplet`; the GTK app it mentions was removed on 2026-11-21. Current behaviour: [docs/architecture.md](../architecture.md).

First **live read-only** run of the Rune port (`booplet-rune`, `--features live`; the
`live-write` feature stayed off). Account: the real Beeper session, strictly read-only — no
messages, reactions, typing, receipts/read markers, edits, redactions or account-data writes.

This is a smoke and measurement pass. It is **not** a parity claim: the port still has no live
media fetch, and one chat-open path is slow under rapid switching.

## Method

- Builds:
  - function: debug, `cargo rustc -p booplet-rune --features live` (shared target dir);
  - numbers: release, same command `--release` (built once, `target/release` deleted afterwards,
    per the coordinator's disk rule).
- Runs are **offscreen** (`--snap`/`--trace` + Rune's own headless loop), never on the user's
  compositor. `--realtime` with `--script` paces input on the wall clock, so the live sync and the
  timeline are real; a nested headless sway (private `XDG_RUNTIME_DIR`) was tried for a windowed
  run and **could not create a Wayland surface** (`gl support not compiled in` in this wgpu build;
  Vulkan/lavapipe has no usable surface), so idle CPU could not be sampled from a resting window.
- One live process at a time: checked `pgrep` for any process with `BEEPER_LIVE=1` before every
  run; each scenario was a separate process.
- Screenshots were local only (they contain private content) under the gitignored
  `docs/qa/live/` (`rel-warm.png`, `rel-cold.png`, `rel-ten-paced.png`,
  `spike-04-inbox-tall.png`, `spike-image-room.png`); they no longer exist.
  Nothing below quotes a name, a body, a room id or an event id; rooms are sha256-prefix hashes,
  times and counts only.

Account shape at the time of the runs: 246 cached room rows, 215 visible inbox rows, 22 hidden,
9 archived, 1 pinned, 5 bridge accounts (Google Messages, WhatsApp, Signal, LinkedIn, Discord), 1 login each,
all `RUNNING` (the room list also carries Telegram rooms; no Telegram bridge entry was reported). Previews: 204 plaintext/decrypted, 11 with no message in the window, 0 UTD.

## Budgets (release, 1280×900, software Vulkan)

| Metric | Budget | Measured | Verdict |
|---|---|---|---|
| start → first painted inbox, warm | < 1 s | **~0.18 s** (246 cached rows at 142 ms; first frame 56 ms CPU, 143 ms process→readback; rows in frame 1, +33 ms) | pass |
| start → first painted inbox, cold (row cache moved aside) | < 1 s | **~0.20 s** (246 store rows at 118 ms; first frame 71 ms, 169 ms process→readback; rows in frame 1) | pass |
| RSS after the inbox loads (includes the software Vulkan driver's arenas) | ≤ 250 MB | **162 MB** at 9 s (max 166 MB over 14 s), 9 threads | pass |
| RSS after 10 chats + 3 pages back | ≤ 250 MB | **180 MB** (164.5 MB at 9 s → 180.0 MB after 9 chats + PageUp×3; max 180.2 MB), 36 threads | pass |
| idle CPU over 60 s | 0 | **not measurable here** (no window surface). Rune reports 0 draws at rest; the live poll still asks for a wake every 500 ms (`app.rs:1343`), i.e. 2 poll turns/s and no commit when nothing changed | unverified |
| first page on chat open | one round-trip, ~0.3 s warm | **92–615 ms** over 9 paced opens: p50 **272 ms**; cached-tail rooms 92–180 ms, seeded (empty cache) rooms 274–615 ms. First open after launch: 403 ms (seeded) / 1,016 ms (timeline build + room state). Under 1.3 s switching: final open 1.32 s | marginal |
| 60 fps inbox/timeline | 60 fps | not measured at 60; the runs held 30 fps with frame CPU p50 1.8 ms, p95 2.6 ms at rest | unverified |

Debug build (function, same offscreen path): idle RSS 221 MB, after 10 chats + scroll 233–243 MB;
chat opens 97 ms–7.13 s; first frame ~1.04 s (software rasterizer dominates). The slow debug opens
were builds of several rooms in flight at once (P1-4); the spurious repair (P1-1) adds a
clear+reseed on top of that in either profile.

## Functional checks (counts)

| Check | Result |
|---|---|
| Inbox order matches `bl inbox-report` | **pass** — the pinned room first, then all 32 mounted rows match `bl`'s timestamp-descending order exactly (32/32) |
| Previews: no UUID/opaque sender labels | **pass** — 40 sampled previews, 0 matches for UUID/`@user:server`/raw room ids; 24 rows inspected visually |
| DMs have no sender prefix | **pass** — core's `preview_line` returns the body verbatim for `ChatType::Dm` (`crates/core/src/roomlist.rs:289`). Three shortcode rooms show a name-like prefix in the body itself (`X: …`), not a client-added label |
| Images load in open chats | **fail** — 2 image messages opened (1 incoming, 1 own): both render a flat tinted placeholder; no fetch call path exists, so 0 bytes are requested (see P1-3) |
| Stickers load | **fail by code** — `timeline_bubble.rs:465` (`Media::Sticker => {}`) draws nothing for `Media::Sticker`; no sticker existed in the opened rooms to photograph |
| Newest message in each opened chat matches the server | **pass** — 10/10 rooms: cache tail == `/messages` tail; 2 confirmed from the screenshot (server 19:23:07Z = 14:23 local; 23:02:39Z = 18:02 local) |
| No panics | **pass** — 0 panics, 0 `timeline failed` notices across 8 live runs |
| No stuck animations (`--trace`) | **pass at rest; fail on budget** — the last frame has `animating: false` and 0 elements left animating in every run, but chat switches run 277 row-enter animations at **1300 ms**, over the 1.2 s cap (P1-5) |
| Read-only | gates green (`scripts/check-readonly.sh`, `check-rune-pin.sh`); no outgoing timeline/room API is reachable from `ui-model`/`ui-rune`; receipt tracking is observation-only (matrix-sdk-ui's receipt sends are explicit API, never called). HTTP verbs could not be logged: the binary installs no tracing subscriber for matrix-sdk |

## Defects

### P0
None found. No crash, no stuck frame, no wrong-room write, no panics.

### P1

1. **A "stale tail" repair fires on a 0 ms difference** — `live.rs` compared the event-cache tail
   with the `/messages` tail in milliseconds and any positive difference triggered
   `clear_all_rooms()`, a reseed and a full refill. Live sync landing while the probe is in flight
   produced a sub-second difference: two repairs at **"server is 0 s ahead"** in one 30 s run,
   each clearing *every* room's event cache (the next rooms then re-seed). Hypothesis:
   `remote_tail`'s page and the cache hold the same event with different rounding.
   **Fixed** (2 s slack, with a regression test) — later runs re-opened the same room with 0
   repairs.
2. **A slow open for an older room could replace and cancel the live timeline.** `request_chat`
   cancelled only the *already published* timeline; builds in flight published on completion, in
   whichever order they finished (`*slot = Some(...)` drops the newer one, whose loop then exits
   via the dropped cancel sender). Under 1.3 s taps, 4 opens took 4.05–7.13 s (debug), and
   `request_older` paginated whatever was in the slot, which could be another room.
   **Fixed** (per-request generation: a superseded build never publishes; `request_older` now
   requires the slot's room to match). Live re-run prints `superseded … not publishing` and no
   wrong-room pagination.
3. **Live images and stickers never load.** `crates/ui-rune/src/media_live.rs` (request de-dup,
   sizes, keys) is not called from anywhere; `ui-model::live_media::fetch` has no caller; the
   bubble paints `s.photos` only when `msg.photo` is set, which only the mock sets
   (`mock.rs:568`); a live `MediaSpec` therefore stays a static tint.
   Owner: P2/P6 wiring onto P8's plumbing (`timeline_media::picture`,
   `crates/ui-model/src/live_media.rs:82`).
4. **Chat opens are not cancelled while building.** The generation guard stops stale *publishes*
   but the stale builds still run (seed + timeline build) against the shared client/event cache, so
   the room the user actually wants waits behind them: 6 of 10 rapid requests never painted and the
   last took 1.32 s; with paced taps every open completes in 92–615 ms. Follow-up for P8: cancel
   the build's awaits, not only its result.
5. **Row-enter motion exceeds the budget on chat switches.** `rune-motion-lint` on the paced live
   trace: **277 animations ran 1300 ms** (> 1200 ms), 0 off-window, 0 left animating. Every row in
   a freshly mounted page carries the same long tail. Owner: P2 (`motion::history`, timeline rows).

### P2

6. **Stickers render as an empty bubble** (`timeline_bubble.rs:465`): no image, no fallback label,
   only the timestamp. Verified by code; no live sticker available to screenshot.
7. **The image placeholder is a flat tint with a tiny glyph.** A real photo bubble is a solid
   block the size of the photo with a ~16×11 white rounded rectangle in the middle (the camera
   outline in `timeline_media::photo_glyph`); no blurhash, no filename, no "loading" state, and it never
   resolves. It reads as a broken image, not as a photo arriving.
8. **The read-only composer looks editable.** It is focused on launch, draws a caret and accepts
   text; "Read-only account" is a *placeholder* shown only when unfocused (`view/composer.rs:69`).
   On live it should be visibly disabled (or the label should stay visible while focused).
9. **The chat header fabricates presence.** Every DM header says `"<network> · online"`
   (`view/timeline.rs:63`) — observed as `SMS · online` and `Telegram · online`, which the client
   has no data for.
10. **`ConversationKey` is used twice**: the shell's chat column (`view/mod.rs:56`) and the inner
    conversation body (`view/timeline.rs:169`). Rune resolves keys by name, so a layout/motion
    lookup can hit the wrong element; the typed-key rule assumes one owner per key.

### P3

11. **Rail badges for SMS and Signal are both "S"** (`inbox_chrome.rs`), so the two filters are
    indistinguishable at a glance.
12. **Mentions and unread counts share one blue pill** (a mention row showed `76`). Beeper
    distinguishes mentions; the colour should differ from a plain unread count.
13. **Two "Today" dividers surround the "New messages" marker** in one chat, with no date change
    between them.
14. **Rail unread counts and the filter chips' room counts look like the same number but are not**
    (rail `SMS 8` vs chip `SMS 11`; `iMessage 1` vs `56`). They should be labelled or aligned.
15. **One preview ends in a tofu box** where an emoji should be (font fallback), the known
    monochrome/fallback gap.
16. **Launch selects the first inbox row (the pinned room), not the last-used chat**; no chat
    selection is persisted (P5's ui-state store is the natural home).
17. **The first-open path pays a full room-state fetch** (403 ms–1.0 s) even with a warm event
    cache; it is the only open in a session that misses the 0.3 s target.

## Fixes in this commit (`crates/ui-model/src/live.rs`)

- `stale_tail` with a 2 s slack + two unit tests (`live::tests::*`) — no more 0 ms repairs.
- Per-request generation (`LiveBackend::generation`): a build that was superseded by a newer
  `request_chat` never installs the slot, never sends a reset and never cancels the newer
  timeline; `request_older` only paginates the room it was asked about.
- `fill_initial` reports a pagination failure with the page count and visible rows instead of
  swallowing it, so a room that cannot paginate is diagnosable from `BEEPER_TIMELINE_TRACE`.
- Inbox timings in the trace (`inbox: N warm rows in …`, `inbox: N store rows in …`) — counts and
  durations only.

Verified live after the changes: 9 paced opens with 0 supersedes and 0 repairs; the rapid-switch
run shows the guard firing ("superseded before it opened" ×5, "superseded after building in 4.1 s;
not publishing") with no stale reset.

Unit tests: `cargo test -p booplet-ui-model --features live` green (29 + 3 + 2 tests),
`cargo test -p booplet-rune` green, `scripts/check-readonly.sh` and
`scripts/qa/check-rune-pin.sh` green.

## Unverified / next

- **Idle CPU in a real window**: blocked by the missing Wayland surface in this wgpu build. Needs a
  compositor host with a working GPU backend, then `perf stat`/`/proc` over 60 s.
- **60 fps** scroll: measured at 30 fps only.
- **Sticker visuals**, **video**, **voice playback**, **link-preview images**, **HEIC**: no live
  sample inspected; media fetch is unwired, so all of them currently show placeholders or nothing.
- **Receipt/GET-only proof** is static (gates + code); the binary has no matrix-sdk log subscriber.
  A `RUST_LOG`-capable build or a proxy would make it observable.
- Slack of 2 s in `stale_tail`: chosen well above observed jitter (< 1 s) and far below the real
  incident (9,907 s); if a bridge ever posts an event with a server timestamp two seconds newer
  than the copy in the cache, the repair would run once — harmless, just slow.
