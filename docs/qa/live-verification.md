# Live read-only verification — 2026-11-14

> **Historical QA record (2026-11-14 and later run).** Package names are updated to `booplet-*`; env knobs are now `BOOPLET_*` (`BEEPER_LIVE` is unchanged); the `bl` CLI is now `booplet`; the GTK app it mentions was removed on 2026-11-21. Current behaviour: [docs/architecture.md](../architecture.md).
> The fixes below landed in the GTK app's `crates/app/src/live/`; the live adapter is now
> `crates/ui-model/src/live.rs`.

Agent: live-verification agent. Account: real Beeper account, device
`beeperlite_f324ce90` (verified by emoji SAS). Strictly read-only: no messages,
reactions, typing, receipts/read markers, edits, redactions or account-data
writes were performed. Screenshots were local only (`docs/qa/live/`, gitignored)
because they contain private messages; they no longer exist.

## Account / session state

```
recovery: Enabled   device: Verified   cross-signing: master/self/user all true
key backup: Enabled (version 1)
backup key count on the server: 686
room keys imported by the verification run: 664
cached rooms: 245
```

`bl sync-report` (warm): 245 joined rooms, 223 visible / 22 hidden
(6 spaces, 11 empty rooms, 5 bridge-bot service rooms), 9 archived, 1 pinned,
0 muted, 6 unread rooms. Networks: Google Messages 79, LinkedIn 81, WhatsApp 31,
Discord 16, Signal 13, unknown 19. Five bridges RUNNING, one CONNECTED login each.
The warm incremental `/sync` returned no new events, so the "unread 0" line in
that particular report reflects the empty incremental batch, not the cached
counts (`bl inbox-report` reads the row cache and still shows 6 unread rooms).

## Inbox previews: decrypt vs UTD

`bl inbox-report` (warm, 214 visible inbox rows):

| Preview state | Count |
|---|---|
| decrypted/plaintext body (before the retry fix) | 10 |
| **UTD ("Waiting for message keys")** | **175** |
| no message-like event in the fetched window | 29 |

After the retry fix, one 25 s pass (bounded concurrency 3, read-only history
GETs plus `GET /room_keys/keys/...` for rows with a session id):

| Preview state | After |
|---|---|
| decrypted body | **203** |
| UTD | **0** |
| no message-like event | 11 |

The next warm run fills previews in **0.73 s** with 0 UTD. `preview_checked` no
longer blocks a refetch for UTD rows; the session id is persisted and a missing
backup session is remembered (`preview_key_missing`) until a key arrives, at
which point `room_keys_received_stream` clears it and re-derives the row.

But the UTD flag is **stale cache state, not a current decryption failure**.
`bl key-report` (new, read-only) fetched a small latest-event window per joined
room and classified it:

```
rooms: 245   message-like latest events: 109
decrypted: 108   plaintext: 1   utd: 0
```

So every room that has a message-like latest event now decrypts. The 175 UTD
previews were written **before** the emoji verification, persisted in the warm
row cache (`inbox-rows-v1.json`), and are never re-derived: `RoomRow::merge`
keeps a cached UTD preview when a fresh store read has none, and
`preview_checked` suppresses the history fetch. Opening the chat shows the real
messages (verified live), so this is an inbox-only stale flag.

### Is the key backup complete?

Yes. `GET /room_keys/version` reports **686 keys in backup version 1**, and
verification imported 664 distinct sessions (22 more were imported during the
diagnostics). The backup covers the account's actual Megolm sessions: a raw
history scan (no event cache) found **0 UTDs among 1160 events** in the busiest
room and 0 in eight more rooms / five pages each (`bl utd-watch --raw`), and
`bl key-report` found 0 UTD among all 245 latest events. The earlier "171 UTD"
previews were stale client flags, not missing keys.

The account therefore has no missing room keys to request from Fractal right
now. Automatic room-key forwarding (`m.room_key_request` /
`m.forwarded_room_key` to the user's own verified devices) is enabled in
`Cargo.toml` and asserted by `scripts/check-readonly.sh`, so it will cover any
future gap: keep Fractal logged in and verified while beeper-lite is open for a
minute or two.

Fractal 14.1 ships an **Import/Export keys** page (Account Settings →
Encryption), so its store is available as a file fallback:

```console
bl import-keys ~/fractal-keys.txt   # prompts for the export passphrase (hidden)
```

## Open-room timeline (blank chat pane) — root cause and fix

Live observation: the user saw an empty chat pane for every conversation.

Diagnostic (`bl timeline-report --rooms 3`, same matrix-sdk-ui Timeline the app
builds, one room each from Google Messages / WhatsApp / Signal, all already
read):

| Room | cached events | initial items (visible) | after back-pagination |
|---|---|---|---|
| Google Messages DM | 0 | **0** | 56 messages (59 rows) |
| WhatsApp room | 0 | **0** | 2 messages + membership (24 rows, start reached) |
| Signal group | 0 | **0** | 20 messages + 11 redactions (41 rows) |

Root causes:

1. **The event cache was never subscribed.** Nothing in the app called
   `client.event_cache().subscribe()`, so classic `/sync` events were not
   retained for timelines; every newly built Timeline started with 0 items.
2. **Nothing paginated on open.** `run_timeline` only called
   `paginate_backwards` inside the *diff stream* branch, and only while the
   initial snapshot had `< 4` items. For an already-read room there are no new
   diffs, so the branch never ran; the pane is not scrollable with 0 rows, so
   the scroll-to-top trigger could never fire either.

Fixes (in `crates/app/src/live`, not `ui/`):

- `begin_session` subscribes the event cache before classic sync starts.
- `run_timeline` now back-paginates **before** the initial `Reset`: up to 8
  pages of 30 events, stopping at ~40 *visible* rows (state events, profile
  changes, dividers and hidden content do not count) or at room start. A 400 ms
  tick repeats this as a safety net if the event cache was still warming up.
  No UI hook is required: the pane always receives a viewport-sized batch.
- The local mirror of the timeline vector applies diffs so pagination and
  visibility counting stay in sync with the mapper.

Live confirmation: after the fix, opening the Google Messages DM painted the
full conversation immediately (text bubbles, day grouping, "New messages"
divider, delivery ticks, read-only composer). No `POST` requests appeared in
the app log (`RUST_LOG` debug + full log grep), so no receipts or read markers
were sent.

## GTK app on the live account (brief run, then closed)

```
session record loaded      165 ms
matrix client built        363 ms
inbox cache loaded (245)   371 ms
first inbox batch applied  411 ms      <- inbox visible, target < 1 s
store reconcile (100 rows) 1770 ms
RSS ~57 s after launch     262 MB (debug build; code pages dominate)
```

Visual/data problems seen in the live run:

1. **Stale UTD inbox previews** (above): 175 rows said "Waiting for message
   keys" although opening them decrypts. Fixed in core.
2. **Media thumbnails did not render** for a real Google Messages/SMS image:
   the bubble showed the MXC filename and a broken-image placeholder, no image,
   no blurhash. Fixed in `live/`:
   - `bl media-report` shows the requests themselves succeed on the live
     account (authenticated media endpoints = yes; both the thumbnail path and
     the full encrypted file return decrypted bytes, 5.8 MB / 113 KB).
   - The failure was client-side: the app binary is not wrapped by GTK, and the
     GDK pixbuf loader cache on this host has **no JPEG module** (0 jpeg
     entries in `GDK_PIXBUF_MODULE_FILE`). Images that already fit the display
     were passed to `gdk::Texture::from_bytes` as raw JPEG. `downscale_image`
     now always re-encodes to PNG; plain-media thumbnail failures fall back to
     the original file and downscale locally. Unit test asserts PNG output.
3. A WhatsApp room's history is dominated by bridge state/profile-change
   events; after full pagination it only had two real messages. The pane
   correctly reaches "Beginning of conversation", but such chats look almost
   empty by design — worth a "no messages yet" empty state.
4. GTK `Allocation width too small` criticals appear while the window is
   being tiled (a 140 px allocation for a widget needing 217 px). Layout-only,
   batch 2 owns it.
5. App RSS in the debug build is above the 150 MB stretch target (262 MB,
   hard cap 250 MB is also exceeded at this sample); a release build should
   cut the file-backed code pages (~140 MB of the total). **Release RSS not
   measured:** the user was running a full-screen remote-play session and only
   14 GB of disk was free (a release app build + deps would consume most of it).
   This is the one open measurement; run it on request when the machine is idle
   and delete `target/release` afterwards.

## Prioritized issues

1. **P0 (fixed):** blank chat pane — event cache subscription + initial
   back-pagination (diagnostic before/after above).
2. **P0 (fixed):** inbox UTD previews never retried after keys arrive —
   session id persisted, on-demand backup lookup, history refetch, and
   `room_keys_received_stream` re-derive. 175 UTD -> 0.
3. **P1 (fixed):** live bridged image thumbnails — always re-encode PNG (no GDK
   JPEG loader on this host) and fall back to the original file when a
   thumbnail request fails.
4. **P1 (checked):** initial scroll — `TimelineDiff::Reset` triggers
   `scroll_bottom()` when the pane was at the bottom, and the live screenshot
   after the pagination fix shows the newest bubble at the bottom with older
   content above. No code change was needed.
5. **P2:** empty-history state for rooms whose only events are bridge metadata.
6. **P2 (open measurement):** release-build RSS — blocked by the user's active
   full-screen session and 14 GB free disk.

## Room-key forwarding / Fractal fallback

- `matrix-sdk`'s `automatic-room-key-forwarding` feature is enabled in
  `Cargo.toml`; it sends `m.room_key_request` to the user's own verified devices
  on MissingMegolmSession and serves incoming requests. This is to-device crypto
  only; `scripts/check-readonly.sh` documents and asserts it.
- There are currently **no UTDs** on this account to measure: raw history scans
  (1160 events in one room; 8 rooms × 5 pages) found 0, and all 245 latest
  events decrypt. The 686-key backup is sufficient.
- If a future room does show "Waiting for message keys": keep Fractal 14.1 open
  (logged in, device verified) for ~1–2 minutes while beeper-lite is open, then
  reopen the chat. Verify with `bl utd-watch --wait 120 --raw`.
- File fallback: Fractal → Account Settings → Encryption → Import/Export keys →
  Export (choose a passphrase), then `bl import-keys <file>` (hidden prompt).

## Evidence / reproducibility

```console
cd /home/jon/beeper-lite && nix develop
booplet status                        # the CLI (crate booplet-cli), formerly `bl`
booplet sync-report
booplet inbox-report --sample 25 --json
booplet key-report                    # add --try-backup for on-demand key GETs
booplet timeline-report --rooms 3     # item counts/kinds only, no bodies
booplet utd-watch --rooms 8 --pages 5 --raw   # deep history UTD scan
booplet media-report <room-id>        # live media request results, metadata only
```

All commands are read-only; `bl key-report --try-backup` issues
`GET /room_keys/keys/...` and imports downloaded keys into the local crypto
store only. `bl import-keys` is the only user-initiated key import and does not
write to any room.

## Bridged image thumbnails, round 3 — two client bugs (fixed)

The PNG re-encode from the previous round was necessary but not sufficient:
live photos still showed only the gradient/broken-image card. A read-only app
run (headless sway, real store, `BEEPER_MEDIA_TRACE=1`) produced the evidence.
Screenshots were local only and no longer exist: `docs/qa/live/media-fixed.png` (SMS photo),
`media-signal-gallery.png` (Signal photo pair + avatars),
`media-heic-unsupported.png` (WhatsApp HEIC).

1. **The mapper read the pre-attachment placeholder, not the message.**
   Beeper bridges first deliver an `m.notice`
   (`body: "Waiting for attachment 4973226490747614709"`, with the raw
   GMessages proto in `fi.mau.gmessages.raw_debug_data`) and then **edit** the
   event into the real `m.image`. `timeline.rs` built every Beeper extension
   (media URL, blurhash, aspect, link previews, per-message profiles) from
   `EventTimelineItem::original_json()`, which is by definition the event that
   created the item — the placeholder, whose content has no `url`/`file`:

   ```
   [media] no media spec for $b1IQz… (Image): keys=["body",
           "com.beeper.disappearing_timer", "fi.mau.double_puppet_source",
           "fi.mau.double_puppet_ts", "fi.mau.gmessages.raw_debug_data",
           "m.mentions", "msgtype"] url=false file_url=false
   ```

   Fix: use `latest_json()` (latest edit, else original) and unwrap
   `m.new_content` from an edit (`effective_content()`). After the fix the same
   event logs `registered media … kind=Image`, `fetch ok … 5884841 bytes,
   sniffed jpeg`, `decoded Rgb8 3024x4032 -> fit 476x357`.

2. **A texture that arrived after the first paint never repainted the row.**
   GTK4 caches a render node per widget and `queue_draw()` invalidates only the
   widget it is called on; children keep their cached nodes. `queue_redraw`
   queued the timeline list and the pane's header avatar only, so
   `ui texture key=media:…#media@476 … ok=true` left the already-painted
   placeholder untouched (no further draw was logged) until a scroll/resize or
   chat switch re-bound the row. `queue_redraw` now walks the visible widget
   tree under the inbox and chat panes. This also fixes late-arriving avatars:
   inbox and message avatars now show photos instead of initials.

Confirmed live after both fixes: Google Messages/SMS photo, Signal photo pair
(gallery), avatars, and WhatsApp JPEG images render immediately. JPEG, PNG,
WebP and animated GIF (first frame) are covered by
`live::timeline::tests::downscale_decodes_jpeg_png_webp_and_gif`.

Still broken / not implemented (checked live):

- **HEIC/HEIF (iPhone photos via WhatsApp):** served as the original file
  (87–91 MB for a thumbnail request) and undecodable — `image` 0.25 has no HEVC
  decoder and this host has no GDK/GStreamer HEIF loader. The bubble keeps its
  blurhash placeholder; the download still costs the full file size.
- **Stickers:** `MsgLikeKind::Sticker` is mapped and its media id registered,
  but `ui/chat.rs` renders the `MediaKind::Sticker` arm as a text "Sticker"
  label and never calls `ensure_media`, so sticker images never load.
- **Link-preview images:** `link_preview()` exposes only `has_image`; the
  `og:image` URL is never extracted or fetched and the thumbnail widget draws a
  decorative gradient.

## Newest messages missing from an open chat — stale event-cache tail (fixed)

Live report: in one bridged 1:1 DM the timeline showed older messages but not the
newest ones. Reproduced headlessly against the live store (same matrix-sdk-ui
`Timeline` the app builds) and fixed in `crates/app/src/live/timeline.rs`.

### Evidence (timestamps and counts only)

`bl`-style read-only probes on the exited app's store (no app running):

| Room | event-cache events | event-cache newest | `/messages` newest |
|---|---|---|---|
| affected DM | 45 (`14:13:00Z..15:02:01Z`) | **15:02:01Z** | **17:47:08Z** |
| 22 other rooms with a cache | 4–45 each | equal to the server | equal |

- 223 of 245 rooms had an **empty** event cache (they self-heal: an empty cache
  back-paginates from the end of the room, which is why most chats were fine).
- Building the app's timeline for the affected room painted 76 items, 44
  visible, newest **15:02:01Z**; all initial history requests went *backwards*,
  so the pane could never reach 15:21Z/15:26Z, which both `/messages` and the
  store's own inbox row (`ts 17:47:08Z` after a later sync) had.
- The four missing events were ordinary `m.room.message`s from the contact (a
  text and an image plus its two `m.replace` edits). No UTDs, no filter, no
  sent-status oddity: they were simply not in the event cache.
- A fresh `/sync` with the app's filter did not return them either (its only
  timeline event was from another room, 18 minutes *newer*), so the stored sync
  token was already past them: a `/sync` batch had been consumed without its
  events reaching this store. Every `bl` command shares that token; `sync-report`
  subscribes the event cache but exits right after one `sync_once`, so the async
  room-updates task can lose the race, and commands that never subscribe
  (`inbox-report` et al.) cannot store the events at all. The gap predates the
  user's last app run (a later sync still received an event that was already
  40 minutes old), so the app was not dropping updates.

### Root cause

A live matrix-sdk-ui timeline is fed by the event cache and can only paginate
**backwards**. Any event the cache never received at the tail is invisible
forever: the initial fill asks for older pages, which is exactly what the user
saw (older messages present, newest missing).

### Fix

On open, compare the cache tail with the server (one read-only
`GET /rooms/{id}/messages?dir=b&limit=20`) and, when the server is ahead, clear
the event caches and let the now-empty timeline paginate from the newest page.
The stale rows stay on screen until the repaired snapshot arrives, so the pane
never blanks. `forget_room` cannot be used: matrix-sdk 0.19 leaves the room's
state entry behind and every later `event_cache().room()` fails with
`CacheStateAlreadyExists`; `clear_all_rooms()` is the supported clear and keeps
the cache handles alive. The trade-off is that the repair also empties the other
rooms' caches (they re-paginate on open); it only runs when the store is
genuinely behind the server.

Live verification (read-only app build, headless sway, real store, no sends or
receipts):

```
run 1 (stale):   event cache 45 events, 14:13:00Z..15:02:01Z
                 opened: 2 pages, 76 items, 44 visible, newest 15:02:01Z
                 tail check: cache 15:02:01Z; server 17:47:08Z -> STALE TAIL (9907 s)
                 after repair: 4 pages, 109 items, 49 visible, newest 17:47:08Z
run 2 (healthy): event cache 30 events, 00:38:40Z..17:47:08Z
                 tail check: cache 17:47:08Z == server 17:47:08Z, no repair
                 opened: 3 pages, 80 items, 50 visible, newest 17:47:08Z
```

Mock-homeserver regression test:
`live::timeline::tests::stale_event_cache_tail_is_repaired_on_open` (a cached
conversation, two newer events that only exist on the server, then the app's open
path; asserts the first paint is the stale tail, the repaired reset contains the
newest message, and no non-GET room request happens). It fails without the
repair.

### Tracing

`BEEPER_TIMELINE_TRACE=1` prints, per open room: the event-cache chunk/gap
structure, the newest cached event against the newest server event, every
pagination call with its duration, and every diff batch. A `Clear` in that log
is what a limited `/sync`'s gap looks like once it reaches a live timeline. Only
timestamps, counts and hashed room ids are printed — never bodies, names or user
ids.

### Follow-ups

- Opening a room whose event cache is empty pays a fixed **~3.2 s** wait before
  the first page: matrix-sdk's pagination waits `DEFAULT_WAIT_FOR_TOKEN_DURATION`
  (3 s) for a `prev_batch` token from sync that a quiet room never sends, then
  paginates from the end. This affected 223/245 rooms before this fix and is
  unchanged (the repair path inherits it once). Worth a matrix-sdk issue or a
  "prime the pagination token" workaround.
- `clear_all_rooms()` is the only supported per-store clear in 0.19; a per-room
  clear would make the repair cheaper.
- Concurrent processes must not share the live store: a `bl` run during an app
  session can still consume a `/sync` batch the app never sees. The app now
  repairs the resulting gap on open instead of staying truncated.

## Follow-up: diagnostic syncs no longer eat batches; chat opens in one round-trip

Two fixes that came out of the stale-event-cache-tail bug above, both in
`crates/core/src/eventcache.rs` so the app and the CLI share them.

### 1. A `/sync` that advances the token must retain its events

Every process that opens the store shares the persisted sync token, while the
events only reach a timeline through the event cache. A diagnostic that synced
and exited before the cache's background room-updates task handled the response
left the store *ahead of its own cache* - exactly how the DM above lost its
newest messages. All `bl` syncs (`sync-report`, `inbox-report`, `key-report`,
`timeline-report`, `media-report`, `utd-watch --wait`, `import-keys`) now go
through `sync_once_retaining`: subscribe, sync, then wait until every room's
events from the response are readable through the cache (`retain_events`, 20 s
bound, one `find_event` per room).

Live evidence (read-only, `bl sync-report --fresh`, a full initial sync that
actually carries events):

```
sync events retained in the event cache rooms=246 retained=246 missing=0
```

A fresh process reading the same store afterwards:

| | before the run | after |
|---|---|---|
| rooms with events in the event cache | 7 | **246** |
| rooms whose inbox row is newer than their cache | 242 | **0** |

Scripted check: `scripts/qa/check-sync-retention.sh` runs two syncing `bl`
commands and asserts `missing=0` (it refuses to run while the app holds the
store). The invariant is also covered by
`crates/core/tests/eventcache.rs::sync_once_retaining_leaves_the_events_in_the_cache`
(mock homeserver; asserts the cache and a timeline built afterwards both see the
synced event).

### 2. The 3 s empty-cache wait on chat open

matrix-sdk starts a live timeline from the event cache. For a room with no
cached events it waits `DEFAULT_WAIT_FOR_TOKEN_DURATION` (3 s) for a `prev_batch`
from a sync that a quiet room never sends, then paginates from the end anyway -
223 of 245 rooms on this account. `seed_from_history` now fetches the room's
newest `/messages?dir=b` page (30 events, read-only) before the timeline is
built and feeds it to the cache as the limited-sync shape matrix-sdk would have
seen (gap with the page's `end` token, then the page's decrypted events). The
open path also paints the first page as soon as it exists instead of waiting for
a 40-row viewport; the 400 ms fill tick keeps paginating in the background.

Measured (headless app, real store, `BEEPER_TIMELINE_TRACE=1`, same room):

| | first paint |
|---|---|
| before, cold cache (3 s token wait + page) | 3.897 s |
| after, cold cache | **0.716 s** (0.541 s of it is the one history round-trip; ~0.18 s SDK/mapping work in the debug build) |
| after, warm cache (events already cached) | **0.274 s** |

Mock homeserver: the empty-cache first page went from **3.003 s to 1.5 ms**
(`crates/core/tests/eventcache.rs::seed_pagination_makes_the_first_page_immediate`,
which fails if the first page takes over a second). App-level:
`live::timeline::tests::empty_cache_room_opens_without_the_token_wait` asserts the
pane has rows in under a second through the real open path.

Notes:

- `EventCache::handle_room_updates` (the only public way to put events/tokens
  into a room cache) is `#[doc(hidden)]` upstream and documented as
  benchmarking-only. It is a thin passthrough to the SDK's own sync handling; if
  a future matrix-sdk removes it, opening a chat falls back to the 3 s token wait
  (the helper returns `false` instead of failing).
- The seed is durable: the page is stored in the shared event cache, so a
  seeded room is also a retained room.
- Unread counts are unaffected (checked live: `store_unread=2 row_unread=2` after
  opening a seeded room) - the recount uses the room's stored read receipt.
- After the full initial sync above, all 246 rooms have a cached chunk with a
  gap token, so the 3 s wait is gone structurally as well; the seed covers fresh
  stores, cleared caches and the stale-tail repair.
