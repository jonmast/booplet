# Rune live media and HEIC — Batch A (probe 8), 2026-11-16

> **Historical QA record (2026-11-16 run).** Package names are updated to `booplet-*`; env knobs are now `BOOPLET_*` (`BEEPER_LIVE` is unchanged); the `bl` CLI is now `booplet`; the GTK app it mentions was removed on 2026-11-21. Current behaviour: [docs/architecture.md](../architecture.md).

Live **read-only** run of `booplet-rune --features live` against the real Beeper account:
no sends, reactions, receipts, typing, presence, edits, redactions or account-data writes. The
`live-write` feature stayed off. Probe 8 (from the former `docs/port/parity-audit.md`, "rune-live-media").

Screenshots were kept **local only** in `/tmp/blqa/live/` and are not committed: they contain real
message content and contacts. This file carries counts, hashes, formats and timings only.

## Method

- Build: debug `cargo build -p booplet-rune --features live` (shared target dir), copied to
  `/tmp/blqa/bin/rune-live` so another agent rebuilding `target/debug` could not replace it with a
  mock-only binary mid-run. The RSS/timing numbers also have a **release** build
  (`--release`, same feature) copied beside it; its `target/release` artefacts were deleted after
  the measurement.
- Runs are headless: Rune's own offscreen renderer (`--snap --realtime --script`), never a window
  on the user's compositor; no display, no portals (`XDG_RUNTIME_DIR` private under `/tmp/blqa`).
- One live process at a time: `pgrep -af 'target/debug/booplet-rune|target/(debug|release)/bl'`
  was checked before every run (a mock snapshot from another agent is not an app process), and
  every run held `flock -n /tmp/blqa/live.lock` for its whole duration.
- `BEEPER_TIMELINE_TRACE=1` prints per-room media counts, one line per fetch (hashed key, bytes,
  sniffed format, kind, display px, duration), cancellations, and time-to-first-picture. No body,
  name, room id or event id is printed.
- Discovery: 78 distinct rooms were opened across sweeps of the unfiltered inbox and the WhatsApp,
  Discord, Signal, iMessage and Telegram filters, looking for an image, a sticker and a link
  preview.

## Probe 8 — pass/fail per criterion

| Criterion | Result | Evidence |
|---|---|---|
| each visible media key requested at most once | **pass** | the 10-chat run fetched 10 distinct blobs (1.81 MB total); every `media:` line is a different hash, no duplicate request |
| a delivered blob drops out of the in-flight set | **pass** | `map.remove` on completion + re-plan; trace cancel lines show the count falling (e.g. `3 → 2 → 1 → 0 still in flight`); `tests/live_integration.rs` |
| paints a decoded texture, not a flat tint | **pass for images, sender avatars and `og:image`**; **labelled card for the one live sticker** | screenshots: an SMS/WhatsApp photo bubble (a real photograph, not the camera glyph), a link card whose 54 pt tile is the fetched `og:image`, message sender avatars as photos |
| cancels on chat switch | **pass** | 6 individual cancellations across the 10 switches, 0 orphaned fetches; the unit tests cover scroll-out and switch |
| HEIC with `--features heic` renders, without it a labelled box | **pass in-process** (see below); no live HEIC sample was served | `tests/live_integration.rs::a_heic_without_a_decoder_keeps_its_labelled_box_and_stops_asking` in both feature modes |
| no request retried after failure | **pass** | failure is remembered per key; no fetch failed live (0 `media: … failed` lines) |

## What was broken, and the fixes

1. **Stickers never drew even when their bytes arrived.** The planner requested a bubble picture
   at the timeline column's width (e.g. 420 pt → 720 px), while the sticker painter asked for a
   148 pt box (→ 296 px). Both are *different cache keys for the same mxc*, so the blob was stored
   under a key the row never looked up. Every bubble picture is now fetched at one shared size
   (`BUBBLE_PX = 720`, 360 pt at 2×) and every painter (single image, gallery cell, sticker, info
   grid) looks it up through the same function. Live result: the Discord sticker's 173 KB blob was
   fetched once under the same key the bubble reads.
2. **Only the first six pictures in a window ever loaded.** The in-flight cap is 6; a delivery
   removed the key from the in-flight set, but no new plan ran until the reader scrolled, so the
   seventh picture waited forever. A delivery (and a failure, which also frees a slot) now re-plans
   the same window, which asks for the next batch.
3. **A finished fetch stayed in the backend's map for the session.** `request_media` de-duplicates
   on that map and never removed a completed entry. If the texture was later evicted from the LRU
   and the row asked again, the request was silently ignored. The task now removes its own entry
   before sending the delivery.
4. **An undecodable blob was painted as an empty picture.** `Image::error()` was ignored, so a
   HEIC or Lottie blob replaced the labelled placeholder with nothing. The accessors now treat a
   failed decode as absent, which keeps the reserved box and its `HEIC`/`STICKER` chip.
5. **A link card never painted its `og:image`.** The card fetched the preview image but always drew
   the gradient + `✦` regardless. It now draws the texture when present.
6. **Voice notes and file cards downloaded their whole blobs to draw nothing.** They are excluded
   from the picture planner; playback/save ask on demand.
7. **A failed thumbnail could pull an 87 MB original.** The full-file fallback is capped at 12 MB
   when the event carries a size, so a bridged iPhone HEIC that the thumbnail endpoint refuses
   keeps its labelled box instead of downloading tens of megabytes.
8. **The HEIC decoder's bubble path is now wired.** A HEIF blob is decoded through libheif when
   `--features heic` is on and handed to Rune as RGBA; without the feature the key is failed so
   the reserved box (with its `HEIC` chip) stands and the row stops asking.

## HEIC (`--features heic`)

The nix devshell does not put libheif on its link path, but the store has
`libheif-1.23.1-lib/lib/libheif.so`. With

```sh
HEIFLIB=$(dirname "$(find /nix/store -path '*libheif-1.23.1-lib/lib/libheif.so' | head -1)")
LIBRARY_PATH=$HEIFLIB LD_LIBRARY_PATH=$HEIFLIB \
  cargo test -p booplet-rune --features heic heic
```

the crate builds and links, and both the container probe and the decoder pass:

- `timeline_heic::the_fixture_decodes_to_rgba_pixels` — `tests/fixtures/tiny.heic` (24×16) decodes
  to RGBA8; the top row is red-dominant, the bottom row blue-dominant, every row one colour across
  its width, opaque. (`ffmpeg` reads the same fixture as (199,30,43) at the top; libheif gives
  (197,33,44).) The old assertion had assumed a horizontal gradient and had never run with the
  feature; it is corrected in this batch.
- `media_heic::with_the_feature_the_fixture_becomes_pixels` and the `MediaState` path in
  `tests/live_integration.rs` — the bubble gets a 24×16 texture, not the label.
- Without the feature, the same blob yields the labelled box and is not requested again.

No live event on this account served HEIC bytes: the iPhone photos arrived as server-side JPEG
thumbnails, so the live screenshot of a HEIC still remains unverified. The WhatsApp HEIC that the
GTK app (since removed) hit (87 MB original, undecodable) is the case the 12 MB fallback cap and the labelled box
are for.

## Live numbers (debug build, 1000×800, 1×)

| Metric | Measured |
|---|---|
| session → 246 warm inbox rows | 258–264 ms |
| first image painted after a chat open (non-avatar textures, warm cache) | debug **483 / 561 / 1,016 ms**; release **66 / 67 / 124 ms** on the three opens that had a picture |
| link-preview `og:image` fetch | 139 KB JPEG, 224 px, 108 ms |
| bubble image fetches | 10 blobs / 1.81 MB for 10 chats; largest 510 KB; each once |
| sticker fetch | 173 KB, 720 px, 57–83 ms, one request |
| avatar fetches | 52 px JPEG/PNG, 17–61 ms each |
| peak RSS after 10 media-heavy chats + 3 scroll-ups + 12 s idle, debug | **315 MB** (48 MB before the live session loaded; 238 MB once the inbox and first chat painted) |
| peak RSS, same scenario, **release** | **248.8 MiB** (254,816 KiB); a repeat run under heavier CPU load read 250.0 MiB (256,024 KiB) |
| release timeline | 22/3 MB at start → 177 MB once the inbox and first chat painted → 211 MB after the first media opens → a 249 MB plateau from ~15 s through the 12 s idle |
| release frames | 2,041 frames at 60 fps, frame CPU mean 1.45 ms (p50 1.15, p95 3.08), 1,179 at-rest frames |
| budget | ≤ 250 MB live (`docs/architecture.md`, "Performance budgets") |

**Release RSS is at the budget, not comfortably under it.** The first release run passed at
248.8 MiB; a second run in the same scenario read 250.0 MiB (24 KiB over) while other agents were
compiling, so the honest verdict is "at the limit within measurement noise". The media share is
bounded (12 textures at 720 px, ~35 MB with mips), and lowering the bound to 8 changed nothing:
the plateau is dominated by the live session (177 MB after the inbox and first chat alone), the
ten opened rooms' timeline/event data and the software Vulkan arenas, not by the texture cache.
The debug figure is 315 MB for the same scenario, which is why the release run matters. Follow-up:
profile the event-cache/timeline retention across ten opened rooms before claiming headroom.

## Scenarios kept for reproduction

Scripts (in `/tmp/blqa/live/`, not committed): `sweep.json` (unfiltered 40-room sweep),
`whatsapp.json`/`discord.json`/`signal.json`/`imessage.json`/`telegram.json` (network sweeps),
`sticker3.json` (opens the one Discord sticker room), `preview.json` (opens the 12-preview WhatsApp
room), `ten.json` (10 media-heavy chats + 3 scroll-ups). Each is a `--script` file of taps/scrolls
at fixed coordinates; none carries a room name or id.

## Remaining gaps

1. **Live Lottie stickers are not rendered.** The only sticker on the account arrives as
   `application/json` (Discord Lottie, sniffed `json`, 173 KB) and has no stored thumbnail. Rune
   has no Lottie renderer, so the row shows the reserved box + `STICKER` chip (never an empty
   bubble). The texture path (PNG/WebP sticker) is covered by `tests/media.rs`; no decodable live
   sticker existed to photograph.
2. **No live HEIC sample**; the feature path is proven with a fixture only.
3. **Release RSS headroom.** At the 250 MB budget (248.8–250.0 MiB across two runs); the
   follow-up is to profile the ten opened rooms' retention, not the texture cache.
4. ~~**Inbox room avatars** are still gradient initials.~~ Since fixed: the live backend keeps
   each room's avatar mxc (`LiveBackend::avatar_mxc`/`request_avatar` in
   `crates/ui-model/src/live.rs`) and the inbox fetches one per visible row
   (`crates/ui-rune/tests/inbox_avatar.rs`).
5. **Voice/video bytes** are no longer prefetched (they were, wastefully). Playback and save still
   fetch on demand, and Linux audio/video playback remained Batch C's gap at the time.
6. The `media: first picture painted` metric excludes avatar and viewer textures by key prefix; it
   measures the first *bubble/link* texture per chat.
