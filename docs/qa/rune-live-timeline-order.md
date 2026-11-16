# Rune live timeline — order, reply quotes, newest tail and the avatar anchor

2026-11-16 · branch `ui/rune` @ `9286568` + this change · debug build
(`cargo build -p beeper-lite-rune --features live`; `live-send` stayed **off**).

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

- `cargo test -p beeper-lite-ui-model -p beeper-lite-rune` — green.
- `cargo test -p beeper-lite-ui-model --features live` — 36 + 3 tests, green.
- `cargo check -p beeper-lite-ui-model --features live` — green.
- `cargo test -p beeper-lite-core` — green (the new event-cache test included).
- `cargo check -p beeper-lite-app` (GTK) — green.
- `scripts/check-readonly.sh`, `scripts/qa/check-rune-pin.sh` — green.

## Goldens

The avatar/chip restructure changes the timeline's pixels (the avatar moves up
one chip row; the chips keep their old rhythm). 53 committed stills/motion
strips were re-rendered from a **pinned copy** of the built debug binary
(`RUNE_BIN` pointing at the copy, `RUNE_SNAP_NO_BUILD=1`), and `rune-motion-lint` is OK
(432 frames, 31 animations, longest 917 ms, 0 off-window, 0 left animating).
Files whose diff was encoding-only (0 differing pixels) were left at HEAD.

## Follow-ups

- The **GTK app** shares `core::eventcache::seed_from_history`, so new seeds are
  fixed for it too. It does not yet have the inverted-cache envelope check; a
  room cached by the old seed stays inverted for GTK until its cache is
  rebuilt. Porting the `CacheTail` check to `crates/app/src/live/timeline.rs`
  is the natural follow-up.
- On a seeded room the initial history fill stopped after two pages in the
  10 s probe (27 visible rows, no further `fill paginated` line before exit).
  This is older-history pagination, not the reported newest-tail defect; it was
  left alone and is worth a separate probe with a longer run.
