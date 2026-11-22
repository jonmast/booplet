# Rune live timeline — order, reply quotes, newest tail and the avatar anchor

> **Historical QA record (2026-11-16 run).** Package names are updated to `booplet-*`; env knobs are now `BOOPLET_*` (`BEEPER_LIVE` is unchanged); the `bl` CLI is now `booplet`; the GTK app it mentions was removed on 2026-11-21. Current behaviour: [docs/architecture.md](../architecture.md).
> `9286568` predates the history rewrite and is not in this repo.

2026-11-16 · branch `ui/rune` @ `9286568` + this change · debug build
(`cargo build -p booplet-rune --features live`; `live-write` stayed **off**).

Live **read-only** run against the real Beeper account: no sends, reactions,
receipts/read markers, typing, presence, edits, redactions or account-data
writes. The run was headless (Rune's offscreen renderer, private
`XDG_RUNTIME_DIR`, no display, no portals) and held
`flock /tmp/blqa/live.lock` for its whole duration. One live process at a time
was checked with `pgrep`. Nothing below quotes a body, a name, a room id or an
event id; the probe room is `753535d6` (the same hash the timeline trace uses).

## Reported and reproduced

A WhatsApp-bridged group (the room above) showed all four symptoms in one
still/tree dump:

1. a day's messages rendered **newest-first** (`17:37` above `17:36`), and a
   five-message run that should read `17:24, 17:34, 17:34, 17:36, 17:37` came
   out descending;
2. every reply quote read only `…` — the quoted sender and body never resolved;
3. the chat opened at its tail showed **older** rows and the true newest
   messages were above the viewport (reported as "newer messages missing");
4. in a run whose first bubble had reactions, the sender avatar sat beside the
   **reaction chips** instead of the bubble.

The feedback loop was the live element tree plus `BEEPER_TIMELINE_TRACE`:
both are counts/timestamps only, and the tree is local-only (never committed).

## Root causes

### 1. A seeded `/messages` page was inserted upside down (`core::eventcache`)

`/messages?dir=b` returns its chunk **newest first** (verified for this account
with a read-only probe: index 0 had the largest `origin_server_ts`), while a
sync timeline — and therefore the event cache's linked chunk — is oldest first.
`seed_from_history` fed `page.chunk` straight into matrix-sdk's room-update
handler as a `limited` timeline, so the seed chunk was stored backwards. A live
timeline can only paginate backwards, so a freshly seeded room stayed
upside down: the newest rows rendered at the top of the page and the oldest at
the bottom, which is exactly what a chat opened at its tail shows.

Evidence:

- live trace on the reported room:
  `tail check: cache 30 events, newest …, order INVERTED; server newest …`;
- the cache probe printed a descending page (`index 0` newest), and the same
  cache flattened newest-first;
- the new mock-server test
  `seeded_history_keeps_the_server_page_in_chronological_order` failed before
  the fix with `["$newest", "$middle", "$oldest"]` (synthetic ids) and passes
  after it.

Fix: reverse the page before handing it to the cache, exactly as
matrix-sdk's own back-pagination does.

### 2. The stale-tail repair could not see an inverted cache

The existing repair compared only the newest cached timestamp with the server's
newest `/messages` timestamp. An inverted cache has the **same** newest event,
so the check reported "equal" and never repaired it. `cache_tail` now returns a
`CacheTail` envelope (newest, count, and whether the first cached event is
newer than the last). An inverted cache takes the same clear-and-reseed path as
a stale tail, and the trace says which condition fired. This is what heals
caches written by the pre-fix seed without a manual cache wipe.

### 3. Live reply quotes were never resolved

`decode_item` mapped `in_reply_to.event` only when matrix-sdk-ui had already
loaded it. Live items start with `TimelineDetails::NotLoaded`; the sender and
body arrive only after `Timeline::fetch_details_for_event` (one read-only GET,
or a local hit). The adapter never asked, so `live_map::reply_ref` produced an
empty sender and the `…` excerpt — the literal `…` in every quote.

Fix: after a page/batch, `ask_for_reply_details` collects reply rows whose
sender is empty or whose excerpt is still `…`, and asks the timeline once per
row (tracked in a `HashSet`, so a batch does not re-ask; a local echo's
transaction id is skipped because it is not an event id). The request is
spawned, so it never blocks the diff loop; the timeline's follow-up
`Set`/`Reset` diff updates the row in place. The quote sender now falls back to
the room's member store or the user id's localpart, never a raw `@user:server`
id.

### 4. The avatar was bottom-aligned to the whole row

For an incoming message the layout was
`row(items_end)[avatar, body(name, stack(bubble, chips))]`. `items_end` aligns
the 26 pt avatar to the bottom of the **stack**, so a second copy of the chips
or the action bar dragged it down beside the chips. The GTK reference keeps the
avatar in the message's own row and the chips inside/under the bubble.

Fix: the avatar and the bubble share one row (`items_end`), and the action bar
and reaction chips sit under that row with the old 3 pt rhythm, indented past
the 26 pt avatar column. Grouping semantics (avatar only on `plan.first`) are
unchanged.

## Regression tests

- `crates/core/tests/eventcache.rs::seeded_history_keeps_the_server_page_in_chronological_order`
  — a three-event `dir=b` page (newest first) must land in the cache and in the
  built timeline oldest-first. Red before the fix; green after.
- `crates/ui-model/src/live.rs::tests::a_reply_quote_resolves_its_sender_and_body`
  — mock homeserver: the newest page holds only the reply, the quoted event is
  older and served by `/event`. The initial row carries the `…` placeholder;
  after the adapter's request the follow-up diff resolves sender and body.
- `…::only_unresolved_replies_are_asked_for_once` — resolved quotes and
  transaction-id echoes are not asked for; the same row is asked once.
- `…::an_inverted_cache_envelope_is_stale` — the envelope check, including
  equal timestamps in one page not being evidence of inversion.
- `crates/ui-rune/tests/timeline_render.rs::the_avatar_hangs_off_the_first_bubble_not_its_chips`
  — in the rendered tree the avatar's bottom is above the first bubble's
  reaction chip row.
- The existing `live_diff::tests::diffs_produce_the_same_rows_as_a_full_remap`
  already pins incremental `VectorDiff` insertion/update/removal against a full
  remap; the defect was in the **source order** the diffs are derived from, not
  in applying them, so the seed test is the correct seam.

## Live verification (read-only, headless)

| Check | Result |
|---|---|
| cache repair on the reported room | **pass** — `tail check … order INVERTED`; clear + reseed; `repaired: 1 late batches, 56 rows`; `repaired cache: 30 events, order ascending` |
| no repair on the next open | **pass** — `tail check … order ascending`; no clear |
| message order within each day | **pass** — 25 visible timestamps across 9 day segments, **0 descending pairs**; the previously descending five-message run is `…17:34, 17:34, 17:36, 17:37` |
| reply quotes | **pass** — 2 quotes (4 text lines), **0** unresolved; the `…` placeholder is gone |
| newest messages vs the server | **pass** — cache newest `19:23:07` = `/messages` newest `19:23:07`; the bottom tree row's event id is `/messages` index 0 |
| read-only | **pass** — no send/receipt/typing call is reachable; `scripts/check-readonly.sh` and `scripts/qa/check-rune-pin.sh` green |

The repaired cache is shared by every client using the store. The repair clears
all rooms (the matrix-sdk 0.19-safe path the stale-tail repair already used), so
the first open of an inverted room pays one reseed; later opens are warm.

Gates run on the final tree:

- `cargo test -p booplet-ui-model -p booplet-rune` — green.
- `cargo test -p booplet-ui-model --features live` — 36 + 3 tests, green.
- `cargo check -p booplet-ui-model --features live` — green.
- `cargo test -p booplet-core` — green (the new event-cache test included).
- the GTK app's `cargo check` (app since removed) — green.
- `scripts/check-readonly.sh`, `scripts/qa/check-rune-pin.sh` — green.

## Goldens

The avatar/chip restructure changes the timeline's pixels (the avatar moves up
one chip row; the chips keep their old rhythm). A local render from a **pinned
copy** of the built debug binary (`RUNE_BIN` pointing at the copy,
`RUNE_SNAP_NO_BUILD=1`) put the change at 50 stills and 3 motion sheets, with
`rune-motion-lint` OK (432 frames, 31 animations, longest 917 ms, 0 off-window,
0 left animating). Those images are **not committed here**: the final golden
pass re-renders everything at the merged HEAD from a pinned binary, and
committing them now would collide with that pass (and with QA2's inbox-avatar
stills). Scenes this fix changes:

- every scene built on `timeline_fixtures::reactions`: `timeline-reactions`,
  `context-menu`, `context-menu-mine`, `reaction-picker`,
  `reaction-picker-mine`, `reactors`, `typing`, `typing-indicator`,
  `typing-light`, `source`;
- the default mock conversation (the same chat with one reacted bubble):
  `wide-{400,700,1000,1400}-{1.5x,2x}`, `inbox-{unread,zero,hover,archive,
  pinned,disconnected,favourites,network}`, `history`, `attach-*`, `emoji-*`,
  `find`, `info`, `notify`, `compact-chat`;
- the `timeline-motion`, `timeline-menu-motion` strips.

`scene-timeline-replies`, `scene-timeline-media` and the other timeline
close-ups without a reacted first bubble are pixel-identical.

## Follow-ups

- ~~Port the `CacheTail` check to the GTK app (`crates/app/src/live/timeline.rs`).~~
  Moot: the GTK app was removed on 2026-11-21.
- On a seeded room the initial history fill stopped after two pages in the
  10 s probe (27 visible rows, no further `fill paginated` line before exit).
  This is older-history pagination, not the reported newest-tail defect; it was
  left alone and is worth a separate probe with a longer run.
- `LiveBackend::avatar_mxc` is now the one-line live override QA round 2 needs
  for the inbox avatar pipeline (`Backend::avatar_mxc` was added as a default
  `None`, so mock rows are unchanged). QA2's branch adds the same trait method;
  the merge is a one-hunk duplicate.

### Live RSS plateau (QA round 2, P1) — diagnosis only

The reported numbers (release, 255.6 MiB after ten paced opens, 260.0 at 12,
228.6 idle, flat over the last 5 s) do not look like a timeline leak in
`live.rs`:

- one timeline is retained at a time (`open: Option<OpenTimeline>`), a new
  publish drops the old `Arc<Timeline>` and its cancel sender, and the old
  `run_timeline` exits and drops its stream, so old rooms are not kept by this
  adapter;
- matrix-sdk's event cache auto-shrinks a room to its last chunk when the last
  subscriber drops, and this adapter never calls `forget_room` (the 0.19 path
  that leaves a broken state entry);
- the delta from idle (≈27 MiB) is almost exactly the decoded-texture LRU:
  `media_live::MAX_TEXTURES = 12` textures at `BUBBLE_PX = 720` RGBA
  (12 × 720 × 720 × 4 ≈ 24.8 MiB), plus a few MiB of per-room cache objects.

Proposed bound for a dedicated pass (not done here: it needs a release
measurement, and a release build would cost most of the remaining disk): give
`MediaState::textures` a **byte budget** (e.g. 24 MiB) instead of a fixed count,
evicting by decoded size, or drop `MAX_TEXTURES` to 8 for the timeline planner
while the inbox-avatar set keeps its own small bound. Either should recover
~8 MiB and put the ten-chat plateau under 250 MiB without touching timeline
retention. The measurement harness already exists in QA2
(`measure-inbox.sh`/`rss-sample.sh`).
