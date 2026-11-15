# Live read-only verification — 2026-11-14

Agent: live-verification agent. Account: real Beeper account, device
`beeperlite_f324ce90` (verified by emoji SAS). Strictly read-only: no messages,
reactions, typing, receipts/read markers, edits, redactions or account-data
writes were performed. Screenshots are local only (`docs/qa/live/`, gitignored)
because they contain private messages.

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
| decrypted/plaintext body | 10 |
| **UTD ("Waiting for message keys")** | **175** |
| no message-like event in the fetched window | 29 |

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

Yes, as far as the server has it: `GET /room_keys/version` reports **686 keys
in backup version 1**, and verification imported 664 distinct sessions (22 more
were downloaded/imported later during this session's diagnostics). The backup
therefore holds only ~2.8 Megolm sessions per room for a 245-room account with
years of history — Beeper's backup does not contain most historical sessions,
so older history genuinely cannot decrypt (MissingMegolmSession, withheld
code absent). This is not a client download bug; matrix-sdk's `OneShot`
strategy performs a single non-paginated `GET /room_keys/keys` and imported the
whole backup.

On-demand per-session download is available and read-only
(`GET /room_keys/keys/{room}/{session}`); `bl key-report --try-backup` will use
it once stale preview flags carry a session id. That wiring is the remaining
fix (see issues).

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

1. **Stale UTD inbox previews** (above): 175 rows say "Waiting for message
   keys" although opening them decrypts.
2. **Media thumbnails do not render** for a real Google Messages/SMS image:
   the bubble shows the MXC filename and a broken-image placeholder, no image,
   no blurhash. (Mock media works; live encrypted/plain media path needs work.)
3. A WhatsApp room's history is dominated by bridge state/profile-change
   events; after full pagination it only had two real messages. The pane
   correctly reaches "Beginning of conversation", but such chats look almost
   empty by design — worth a "no messages yet" empty state.
4. GTK `Allocation width too small` criticals appear while the window is
   being tiled (a 140 px allocation for a widget needing 217 px). Layout-only,
   batch 2 owns it.
5. App RSS in the debug build is above the 150 MB stretch target (262 MB,
   hard cap 250 MB is also exceeded at this sample); a release build should
   cut the file-backed code pages (~140 MB of the total). Not re-measured here
   because disk is at 91%.

## Prioritized issues

1. **P0 (fixed):** blank chat pane — event cache subscription + initial
   back-pagination (diagnostic before/after above).
2. **P0 (open):** inbox UTD previews never retry after keys arrive. They should
   store the UTD session id, call `Backups::download_room_key` for each missing
   session (read-only GET), refetch that room's history once, and persist
   "not in backup" so rooms whose keys the server does not have stop retrying.
3. **P1:** live image/video thumbnails for bridged media (Google Messages/SMS
   image rendered as filename + broken placeholder).
4. **P1:** timeline opens scrolled to a position that cut off the previous
   bubble at the top in one screenshot; verify the initial scroll anchors to
   the newest message after pagination.
5. **P2:** empty-history state for rooms whose only events are bridge metadata.
6. **P2:** debug-build RSS > 250 MB; measure a release build when disk allows.

## Evidence / reproducibility

```console
cd /home/jon/beeper-lite && nix develop
bl status
bl sync-report
bl inbox-report --sample 25 --json
bl key-report                    # add --try-backup for on-demand key GETs
bl timeline-report --rooms 3     # item counts/kinds only, no bodies
```

All commands are read-only; `bl key-report --try-backup` issues
`GET /room_keys/keys/...` and imports downloaded keys into the local crypto
store only.
