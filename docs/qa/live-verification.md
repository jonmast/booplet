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
bl status
bl sync-report
bl inbox-report --sample 25 --json
bl key-report                    # add --try-backup for on-demand key GETs
bl timeline-report --rooms 3     # item counts/kinds only, no bodies
bl utd-watch --rooms 8 --pages 5 --raw   # deep history UTD scan
bl media-report <room-id>        # live media request results, metadata only
```

All commands are read-only; `bl key-report --try-backup` issues
`GET /room_keys/keys/...` and imports downloaded keys into the local crypto
store only. `bl import-keys` is the only user-initiated key import and does not
write to any room.

## Bridged image thumbnails, round 3 — two client bugs (fixed)

The PNG re-encode from the previous round was necessary but not sufficient:
live photos still showed only the gradient/broken-image card. A read-only app
run (headless sway, real store, `BEEPER_MEDIA_TRACE=1`) produced the evidence.
Screenshots are local only: `docs/qa/live/media-fixed.png` (SMS photo),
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
