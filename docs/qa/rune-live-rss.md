# Rune live RSS — round-3 P1-1 (QA2 prefetch)

> **Historical QA record (2026-11-17 run).** Package names are updated to `booplet-*`; env knobs are now `BOOPLET_*` (`BEEPER_LIVE` is unchanged); the `bl` CLI is now `booplet`; the GTK app it mentions was removed on 2026-11-21. Current behaviour: [docs/architecture.md](../architecture.md).

- **Date:** 2026-11-17
- **Finding:** round 3 P1-1 (live; the probe file `docs/qa/probes/rune-round3.md` was deleted 2026-11-22, see git history) — release RSS over the
  250 MB budget at rest and after ten opens; round 2 measured 228.6 MiB idle and
  255.6 MiB after ten chats.
- **Verdict:** the regression was the QA2 **prefetch look-ahead** merged in
  `ef666f3` (`ui/rune-prefetch`). The planner charged its byte budget from the
  *requested* 720 px thumbnail but the live server often answers with the
  original: a 1024×1024 avatar decodes to 5.3 MiB and a 1080×1350 photo to
  7.4 MiB, so a "32 MiB" texture cache held ~150 MB of decoded pixels — all in
  the Rust heap. Fixed on `fix/rss` (`30a981d`): real decoded weights, a pinned
  viewport, an 8 MiB off-screen budget, and no look-ahead on open/pagination.
  Release offscreen, same method: idle **302.1 → 207.4 MiB**, ten paced opens
  **436.7 → 204.0 MiB** (plateau; peak 255.8 during one room's decode).

## Method

One method for every build, so the round-2 and round-3 numbers are comparable:

- `--release --features live`, live read-only session under
  `flock -n /tmp/blqa/live.lock`, private `XDG_RUNTIME_DIR`, no display, no
  portals, no audio device, one process at a time. `pgrep` was checked before
  every run; nothing sent, no receipts/typing/presence.
- Offscreen Rune tooling: `--realtime --scale 1 --size 1280x900`.
  - **idle:** no script, 30 s (the app restores the last chat and syncs).
  - **opens:** the round-3 ten-tap script (`y = 320 + 62·i`, 1.2 s apart), then
    ~35 s more (20 s of it at rest). Nine distinct chats open; the tenth tap
    lands on the last row.
- `VmRSS` from `/proc/<pid>/status` every 0.5 s; `smaps_rollup` Rss/Pss,
  `Pss_Anon`/`Pss_File`/`Pss_Shmem` every 10 s.
- Bins copied to `/tmp/blqa/rss/bin/<label>` before running; `target/release`
  deleted afterwards. The shared target dir was never cleaned.

The live account is a moving target (the restored WhatsApp group receives
messages between runs), so the bisect numbers below were taken over one
afternoon and the final three builds were re-measured back-to-back. Per-run
variance is ~±10 MiB.

## Bisect

First-parent history after the privacy rewrite; all release, offscreen, same
script.

| # | Commit | What it is | idle MiB | 9 opens, last MiB | peak MiB |
|---|---|---|---|---|---|
| 1 | `6305610` | round-2 equivalent ("qa: Rune probe round 2") | 200.3 | 258.4 | 258.4 |
| 2 | `c7d4dde` | after timeline fix + QA2 (before prefetch) | 216.0 | 256.5 | 256.6 |
| 3 | `ef666f3` | **merge ui/rune-prefetch** | 223.4 | **331.3** | 331.3 |
| 4 | `07dfb49` | post QA3 timeline (main before audio/chips) | 220.2 | **403.9** | 403.9 |
| 5 | `065e5fb` | current `main` | 302.1 | 436.7 | 436.9 |
| 6 | `30a981d` | **fix/rss** | **207.4** | **204.0** | 255.8 |

Rows 1–4 were measured as the merge stack was bisected (the same nine inbox
rows opened in the same order every run). Rows 5 and 6 were re-measured
together at 07:5x after the live state had grown, so their absolute values are
higher; the round-2 code in the same window is **205.2 idle / 224.8 opens**. The
*delta* attributed to prefetch is stable: `+75 MiB` opens at `ef666f3`
(256.5 → 331.3) and `+147 MiB` at `07dfb49` (256.5 → 403.9), with the same
nine rooms.

Reproduce (the harness was local; the repository's `scripts/qa` has the same
private-sway helpers):

```sh
CARGO_TARGET_DIR=$PWD/target nix develop -c \
  cargo build --release -p booplet-rune --features live
cp target/release/booplet-rune /tmp/blqa/rss/bin/rune-live-$(git rev-parse --short HEAD)
# idle:  --realtime --scale 1 --size 1280x900 --duration 30
# opens: --realtime --scale 1 --size 1280x900 --script opens-10.json --duration 50
flock -n /tmp/blqa/live.lock nix develop -c env \
  BEEPER_LIVE=1 BOOPLET_DATA_DIR=$HOME/.local/share/booplet \
  BOOPLET_TIMELINE_TRACE=1 XDG_RUNTIME_DIR=/tmp/blqa/rss/runtime-<tag> \
  /tmp/blqa/rss/measure.sh /tmp/blqa/rss/bin/<label> <tag> opens
```

## Attribution

### heaptrack, prefetch child vs parent (one room, 12–15 s)

| peak consumer | `c7d4dde` (parent) | `ef666f3` (prefetch) |
|---|---|---|
| `rune::image::mips::mip_chain` | 2.33 MiB / 50 calls | **84.26 MiB / 30 calls** |
| `rune::image::decode` (`to_rgba8`, `cast_in_color_space`) | — | **48.77 MiB / 11 calls** |
| `Vec::finish_grow` (heap growth) | 13.93 MiB | **91.16 MiB** |
| `sqlite3MemMalloc` | 30.00 MiB | 11.90 MiB |
| `radv_create_cmd_buffer` + wgpu | ~8 MiB | ~8 MiB |

The prefetch build decodes an order of magnitude more image pixels; the GPU
driver and sqlite did not grow. The `smaps` split agrees: the growth is
**anonymous** (Rust heap), not file-backed:

| build | idle Pss_Anon | idle Pss_File | opens Pss_Anon | opens Pss_File |
|---|---|---|---|---|
| `065e5fb` main | 194.7 | 84.6 | 327.6 | 85.4 |
| `30a981d` fix | **100.7** | 83.9 | **146.2** | 34.0 |

### Why the estimate was wrong

`texture_bytes(720, aspect)` charged 2.1–6.9 MiB per bubble. The live trace
(`BEEPER_MEDIA_TRACE=1`, sizes only) shows what the server actually returns for
a 720 px thumbnail request:

| request | decoded | weight (mips) |
|---|---|---|
| bubble, 720 px | 640×640 | 2.1 MiB |
| bubble, 720 px | 1080×1350 | **7.4 MiB** |
| bubble, 720 px | 1200×1600 | **9.8 MiB** |
| sender avatar, 52 px | 640×640 | 2.1 MiB |
| sender avatar, 80 px | 1024×1024 | **5.3 MiB** |

The old cache counted the estimate, so it admitted 8–15 of those and held
100–150 MB while believing it held 32 MiB. Only the **visible** rows were
planned before `ef666f3`; the prefetch margin added up to a full viewport each
way, and the LRU kept the whole extended window across chats.

## Fix (`30a981d`)

- `WeightedCache` (`ui-model`) now supports **pinning** (the viewport is exempt
  from the byte budget; the budget bounds the off-screen backlog), **re-weighing**
  (a decoded picture replaces its estimate once Rune knows its pixel size), and
  reports entries the budget had to drop.
- `MediaState` (`ui-rune`):
  - the plan pins the visible keys, evicts the off-screen backlog to
    `MEDIA_BYTES = 8 MiB`, and counts in-flight estimates against the budget so
    it never starts a prefetch it would immediately evict;
  - the frame poll (`AppState::poll`) calls `settle_weights`, which re-weighs
    entries when Rune's worker finishes and evicts what no longer fits;
  - **no look-ahead on the first plan of a chat** or when the timeline length
    changed (open, pagination). Eagerly downloading the previous screenful was
    the bulk of the idle regression: a room whose visible window has no pictures
    fetched 6 large originals "for later";
  - a deferred key is not re-requested while the window still wants it (no
    fetch → evict → fetch loop), but is fetched the moment it becomes visible or
    leaves the window;
  - deliveries re-apply the plan's distance order, so the nearest margin—not
    whichever request finished first—is the last to be evicted.
- Tests: `WeightedCache` pin/reweigh/drop/rebalance; `media_live` budget,
  deferred-prefetch and leave-drops-pinned tests; the live integration tests now
  arm the margin on a re-plan/scroll and assert the nearest margin paints with
  zero placeholder frames.

### UX trade-off

Prefetch still runs while the reader scrolls: after the first scroll in a chat,
the planner looks one viewport each way (bounded by the byte budget) and a row
scrolled into view paints from a resident texture. The trade-off is the **first
scroll after opening a room** (and after paginating): that screenful is decoded
into view rather than ahead of it. That is what keeps a room's idle RSS at the
round-2 level; the round-3 "requests at open" observation is intentionally gone.

## Remaining numbers

- Offscreen, release, same method: idle **207.4 MiB** (< 230 target), ten paced
  opens **204.0 MiB** settled (< 250 target), peak **255.8 MiB** for a few
  seconds while one room paints its visible pictures (round-2 code in the same
  window: 228.3 peak). The peak is the cost of painting what round 2 left as
  placeholders; the settled plateau is below both the target and round 2.
- Windowed idle under a private headless sway is **325–331 MiB for the fix and
  313 MiB for round-2 code**: this host's windowed Rune picks **lavapipe**
  (`libvulkan_lvp.so` + `libLLVM.so`, ~120 MiB of software-rasterizer JIT and
  heaps) while the offscreen tooling picks radv. Round 3's windowed 322.8 MiB
  is the same environmental constant, so the windowed figure cannot separate
  builds; the budget gate should be read from the offscreen/real-GPU number.

## Gates

`cargo test -p booplet-ui-model -p booplet-rune` (all green),
`cargo clippy -p booplet-ui-model -p booplet-rune --all-targets`
(exit 0), `cargo check -p booplet-rune --features live,live-write`,
`scripts/check-readonly.sh`, `cargo fmt --check -p booplet-rune
-p booplet-ui-model`, and the GTK app's `cargo check` (since removed). Committed on
`fix/rss`; coordinator merges.
