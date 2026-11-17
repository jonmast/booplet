# Rune port — QA probe round 3

- **Date:** 2026-11-16
- **Branch / commit under test:** `ui/rune` @
  `6164360f94a9eb6178b56725a5f980b28547d2df` (`qa: goldens re-rendered at e69fccd` — the
  merge of the QA2 batch, the live-timeline fix, the deterministic avatar-cancel fix and the
  goldens), detached worktree `/home/jon/beeper-lite-wt/qa-r3`
- **Binary:** `beeper-lite-rune` (mock, debug) built in that worktree with
  `CARGO_TARGET_DIR=/home/jon/beeper-lite/target`, copied to
  `/tmp/blqa/qa-r3/bin/rune-r3` (`sha256 40137b3e…d2015eff`) before any run. A second
  throwaway build carried the temporary `qa-order` scene; it never left `/tmp/blqa/qa-r3/`.
- **Live:** **PENDING** — the user's live-send app (`rune-user-livesend-6164360`, pid 617341)
  held `/tmp/blqa/live.lock` for the whole pass, checked with `pgrep` before every
  candidate live step. No second live process was started. The live items are listed
  explicitly at the end for the follow-up pass.
- **Result:** **0 P0, 1 P1, 4 P2, 5 P3.** No crash, no panic, no wrong-room action, no
  read-only or device-seam violation in any mock/headless run. Audio decodes and plays
  through the fake sink for Opus/Vorbis/MP3/AAC and Matroska; **FLAC and WAV are advertised
  but not compiled in**. The live-timeline fix holds for seeded pages and reply quotes; a
  bridge-late event with an older timestamp still renders in arrival order (and can trip the
  inverted-cache check). **The committed test suite does not compile**: `e69fccd` removed a
  `MessageRowKey` import that the test still uses. The compact inbox page shows the chat's
  info button over its search field, and the button is live for the off-screen chat.

This is a defect report only: nothing on `ui/rune` was edited by this pass.

---

## Findings

### P1-1. `cargo test -p beeper-lite-rune` does not compile at HEAD (`MessageRowKey` import)

**Repro**

```sh
cd /home/jon/beeper-lite-wt/qa-r3
CARGO_TARGET_DIR=/home/jon/beeper-lite/target \
  nix develop -c cargo test -p beeper-lite-rune --test timeline --no-run
```

**Expected:** the committed test target builds; `cargo test -p beeper-lite-rune` (the CI
`tests` job) is green.

**Actual:** **exit non-zero**, before any test runs:

```text
error[E0433]: cannot find type `MessageRowKey` in this scope
  --> crates/ui-rune/tests/timeline.rs:50:20
   |         .presented(MessageRowKey::new(&anchor_id).as_str())
error[E0433]: cannot find type `MessageRowKey` in this scope
  --> crates/ui-rune/tests/timeline.rs:71:20
error: could not compile `beeper-lite-rune` (test "timeline") due to 2 previous errors
```

`e69fccd` *"ui-rune: drop two unused test imports (QA2)"* changed
`use beeper_lite_rune::keys::{MessageRowKey, TimelineKey};` to `…::TimelineKey;` in both
places, but the test still uses `MessageRowKey` at lines 50 and 71. The newtype exists
(`keys.rs`); only the import is missing.

**Impact:** the whole `cargo test -p beeper-lite-rune` invocation fails, so the port's test
gate (and CI's `tests` job) is red at the target commit. With the one-line import restored the
run is green: **436 passed / 0 failed / 0 ignored** in `beeper-lite-rune` (180 unit + 256
integration) and **26 passed** in `beeper-lite-ui-model` (462 total). That is how the rest of
this report measured the suite; the temporary edit was reverted and never committed.

**Evidence:** `/tmp/blqa/qa-r3/logs/timeline-nobuild.log` (`EXIT=101`), transcript above.

**Suspected file:** `crates/ui-rune/tests/timeline.rs:10` (restore `MessageRowKey` to the
import). Introduced by `e69fccd`.

---

### P2-1. FLAC and WAV voice notes are advertised but cannot be decoded

**Repro** (probe test `qa_probe_audio.rs`, temporary):

```sh
QA_AUDIO_DIR=/tmp/blqa/qa-r3/fixtures \
CARGO_TARGET_DIR=/home/jon/beeper-lite/target \
  nix develop -c cargo test -p beeper-lite-rune --test qa_probe_audio \
  -- --nocapture decode_matrix
```

Fixtures generated with `ffmpeg` (5 s 440 Hz mono) into `/tmp/blqa/qa-r3/fixtures/`:
`q-opus.ogg`, `q-vorbis.ogg`, `q-mp3.mp3`, `q-aac.m4a`, `q-flac.flac`, `q-wav.wav`,
`q-vorbis.mka`, `q-opus.mka`, `q-stereo.ogg`.

**Expected:** `docs/port/rune-port.md` P6 and the `media_audio` module doc say the decoder
reads “Ogg/Vorbis, MP3, AAC-in-MP4, WAV, FLAC and Matroska”, and `decode` matches
`CODEC_TYPE_FLAC | CODEC_TYPE_PCM_S16LE` (`media_audio.rs:113-125`).

**Actual:** FLAC and WAV are refused; the other formats decode:

| fixture | result |
|---|---|
| `q-opus.ogg` | **ok** 48 kHz mono, 5.00 s (38 ms debug) |
| `q-vorbis.ogg` | **ok** 44.1 kHz mono, 5.00 s (27 ms) |
| `q-mp3.mp3` | **ok** 44.1 kHz mono, 5.00 s (82 ms) |
| `q-aac.m4a` | **ok** 44.1 kHz mono, 5.04 s (18 ms) |
| `q-vorbis.mka` / `q-opus.mka` | **ok** 3.01 s |
| `q-stereo.ogg` | **ok** 2-channel, 3.00 s |
| `q-flac.flac` | **ERR** `This audio format is not supported: end of stream` |
| `q-wav.wav` | **ERR** `No decoder for this audio: unsupported feature: core (codec):unsupported codec` |

Cause: the workspace `symphonia` features are
`["ogg","vorbis","mp3","aac","isomp4","mkv","wav"]` (`Cargo.toml:71`) — `wav` enables the
RIFF *container*, but the PCM codec (`symphonia-codec-pcm`) and the FLAC bundle
(`symphonia-bundle-flac`) are not enabled. Neither crate is in `Cargo.lock`. The FLAC/PCM
match arms and the P6 doc claim are therefore dead code. Matroska, Ogg/Vorbis, MP3, AAC and
Opus all work as documented.

**Impact:** a voice note bridged as FLAC (or WAV, which some recorders/bridges still send)
shows a decode-error toast instead of playing. The message is misleading (“not supported”
for a format the docs promise).

**Evidence:** probe output above; `grep -n 'symphonia-codec-pcm\|symphonia-bundle-flac'
Cargo.lock` → no match.

**Suspected files:** `Cargo.toml:71` (add `flac` and `pcm` to the feature list) and/or
`crates/ui-rune/src/media_audio.rs:6-17, 113-125` plus `docs/port/rune-port.md` P6 if the
format list is meant to be narrower. A fixture test per codec belongs in `media_audio`'s
unit tests (only Opus/MP3/AAC have one today).

---

### P2-2. A bridge-late message with an older timestamp renders in arrival order (and can repeat the reported “17:37 above 17:36” shape)

**Repro** (probe test `qa_probe_order.rs`, temporary): feed the real `TimelineWindow` a
two-row page for one day, then `SourceDiff::Append` a row whose timestamp is *older* than the
row below it, exactly what a bridge replay/backfill produces; render the same arrival order
through the app's timeline (temporary scene, still local only).

```text
INDAY order=["$a", "$b", "$c"] ts=[1700000000, 1700000060, 1700000030]
INDAY day flag on the late row = false
DESCENDING adjacency pairs: 1
```

**Expected:** within a day, a row whose `ts` is older than its predecessor is either placed
in timestamp order or at least does not render descending; the reported acceptance was “0
descending pairs”.

**Actual:** `SourceDiff::Append`/`Insert` splice rows at the source index and
`BackendEvent::TimelineChanges` inserts at that visible index without looking at `ts`
(`ui-model/src/live_diff.rs:135-196`, `ui-rune/src/app.rs:2208-2214`). Only
`TimelineReset`/`Replace` sorts (and only when local echoes exist, `app.rs:2181-2185,
2199-2205`). A 17:37 row followed by a late 17:36:30 row therefore draws 17:37 above 17:36:30
— the same visual shape as the reported defect, from a different cause.

The day-divider half also fails for a late *yesterday* row:

```text
ORDER [("$today-1", 1700006400), ("$today-2", 1700006460), ("$late", 1700002800)]
DAY flags [("$today-1", true), ("$today-2", false), ("$late", true)]
```

The late row is appended below today's messages and starts a second day section there
(`timeline_rows::plan` compares only the previous row's `day`), so the reader sees
“Today … Yesterday” as two adjacent sections in reverse order.

**Impact:** the seeded-page inversion fixed by `16dc0ca` stays fixed, but a late/backfilled
event (WhatsApp history replay is exactly this shape) can still put an older message below a
newer one, and the day divider no longer describes a continuous timeline.

**Evidence:** `/tmp/blqa/qa-r3/trees/qa-order-utc-r3.json` and the mock still
`/tmp/blqa/qa-r3/shots/qa-order-utc-r3.png` (local only): the three rows render
`see you at six` (y 135), `made it` (y 177), `on my way` (y 216) with the 17:36 meta below
them. The synthetic test uses a WhatsApp `MapContext`.

**Suspected files:** `crates/ui-model/src/live_diff.rs` (`Append`/`Insert` could find the
chronological slot when the incoming `ts` is older than the tail) or
`crates/ui-rune/src/app.rs:2208` (merge by `ts` for same-day rows), with a regression test in
`ui-model/src/live_diff.rs`/`ui-rune/tests/timeline_render.rs`.

---

### P2-3. The inverted-cache check false-positives on one old-ts event at the tail and clears every room

**Repro:** read the check and feed it the arrival shape P2-2 establishes.

**Expected:** the repair (clear + reseed) fires only for a cache whose linked chunk is
actually stored newest-first (`16dc0ca`'s own regression), not for an otherwise ascending
cache that happens to end with one late event.

**Actual:** `cache_is_inverted(first, last, len)` returns `len > 1 && first > last`
(`crates/ui-model/src/live.rs:1403-1405`). A cache `[t1, t2, t3, t_old]` — ascending except
for one late/backfilled event — compares `first > last` and is reported **INVERTED**. The
adapter then calls `client.event_cache().clear_all_rooms()` (every room, not just this one,
`live.rs:1101`) and reseeds from the newest `/messages` page. The late old-ts event is older
than that page, so the rebuild cannot bring it back: the row the user just received
disappears from the visible timeline (it is only reachable by paginating far back), and the
next sync that replays it can trip the same repair again.

A cache with a single out-of-order pair in the middle is the opposite failure: `first < last`
so it is never detected, despite the same rendering defect as P2-2.

**Impact:** only live rooms can hit this, and only when a backfill/replay delivers an older
timestamp out of order; the cost is a global cache clear (all rooms reseed) and a hole in the
timeline rather than a crash. It is the repair path added for the reported bug, so it should
not be able to misfire on a normal sync tail.

**Evidence:** the envelope logic and both call sites above; P2-2's synthetic arrival proves
the tail shape is producible. The live half is **PENDING** (no live process allowed this
pass).

**Suspected file:** `crates/ui-model/src/live.rs:1379-1405` (detect a genuinely reversed
envelope — e.g. require most adjacent pairs to descend, or check the first N events — and
scope the repair to the affected room if matrix-sdk allows it), with unit tests for the
one-late-tail and middle-pair cases.

---

### P2-4. Compact inbox: the chat's round “i” (info) button paints over the search field and is live for the off-screen chat

**Repro** (real compact layout, not just a golden):

```sh
BEEPER_NOW=1763251200 /tmp/blqa/qa-r3/bin/rune-r3 \
  --snap /tmp/blqa/qa-r3/shots/compact-inbox-r3.png --size 400x800 \
  --scene inbox-compact --at 0.8 --tree /tmp/blqa/qa-r3/trees/compact-inbox-r3.json

# and a real tap at the button's centre while the inbox page is showing:
echo '{"events":[{"t":2.0,"type":"tap","x":374,"y":80}]}' > /tmp/blqa/qa-r3/tap-info.json
… rune-r3 --script /tmp/blqa/qa-r3/tap-info.json --size 400x800 --scene inbox-compact \
  --duration 3 --at 2.6 --tree /tmp/blqa/qa-r3/trees/tap-info-r3.json
```

**Expected:** on the compact inbox page the only controls are the inbox's; the chat header's
info affordance appears on the chat page, at the conversation's top trailing corner.

**Actual:** the round `i` is drawn at `[360, 66, 28, 28]`, on top of the search card
(`[61, 67, 327, 32]` → right edge 388) and its `⌘K` hint (`[357.05, 77.06, 15.95, 11.88]`);
it visibly covers the right end of the search field in
`docs/qa/rune/scene-compact-inbox-400.png`; a fresh render at the script's own flags
(`--size 400x800 --scale 1.5 --at 0.4 --scene inbox-compact`) is **byte-identical** to the
committed golden (`cmp` exit 0), so the golden gate passing just means the stills enshrine the
same layout. It is also **hit-testable**:
a tap at (374, 80) on the inbox page opens chat info for the selected, off-screen chat — the
tree then has the `info` panel and `info-*` rows, while `compact-page-inbox` is still the page.

**Cause:** `info::toggle_button` is mounted on the **root**, unconditionally when
`!info_open && !find`, and it computes its position from the chat column:

```rust
// view/mod.rs:131-137
} else if !s.search.find {
    root = root.child(info::toggle_button(s, &sk, w));
}

// view/info.rs:53-57
let wide = w >= crate::app::WIDE_AT;
let right = info_panel::chat_left(wide) + info_panel::chat_width(w, wide, s.info_open);
el().key(InfoToggleKey::raw())
    .absolute(right - 40.0, info_panel::header_h(wide) + 8.0)
```

In compact mode `chat_left(false) = RAIL_W + 1 = 49`, `chat_width(400,false,false) = 351`, so
`right = 400` and the button lands at `x = 360` — the window's trailing edge, which is the
inbox search field while the inbox page is the visible one. The chat page itself is the other
page of the compact stack (`view/mod.rs:82-97`); the button was mounted outside it so it
survives the page switch.

**Impact:** a primary inbox control (search / the ⌘K hint) is partly covered, and pressing
the overlay opens chat info for a chat the user cannot see. Compact only (below `WIDE_AT`
748); in wide mode the same formula places the button correctly in the chat header.

**Evidence:** the render and both trees above; the golden itself. Local only.

**Suspected files:** `crates/ui-rune/src/view/mod.rs:133-137` (gate on
`wide || s.compact_showing_chat()`, or mount the button inside the chat page) and
`crates/ui-rune/src/view/info.rs:49-78` (position relative to the chat page rather than the
window). A `tests/layout.rs` or `tests/info.rs` assertion at 400 should prove the toggle is
absent (or at least not over `search-open`) on the inbox page and present on the chat page;
then re-render `scene-compact-inbox-400.png`.

---


**Repro**

```sh
grep -rn '\.key("' crates/ui-rune/src --include='*.rs' | grep -v keys.rs
scripts/qa/check-element-keys.sh
```

**Expected:** `rune-port.md` §3.2 — every key is a `keys.rs` newtype; the gate fails on a
literal. Round 2's P3-1 said this one was left to the timeline batch, with
`UploadRingKey`/`UploadRingDotKey` already defined.

**Actual:** `crates/ui-rune/src/timeline_bubble.rs:374` still has
`.key("upload-ring")`, and the dot key is `.key(format!("upload-ring-dot-{i}"))` at line 382
(the typed newtypes exist at `keys.rs:297, 302` and `tests/keys.rs:99` asserts their strings).
The gate is green only because it still carries
`EXCLUDE='^crates/ui-rune/src/(timeline_[^:]*|view/timeline)\.rs:'`
(`scripts/qa/check-element-keys.sh:20-24`) for a batch that is now merged. Remove the
exclusion and the gate goes red on the literal.

**Impact:** low today (trace identity only), but the documented gate is weaker than it
claims and the next batch is invited to add another literal. The shipped code no longer
matches either newtype it added.

**Evidence:** the grep and gate output above; `scripts/qa/check-element-keys.sh` prints
`OK` while the literal is present.

**Suspected files:** `crates/ui-rune/src/timeline_bubble.rs:374,382` use
`UploadRingKey::raw()` / `UploadRingDotKey::new(&i.to_string())`; drop the exclusion in
`scripts/qa/check-element-keys.sh`.

---

### P3-2. “Open in player” leaves one staged clip in the temp folder per press

**Repro** (probe test `qa_probe_media.rs`, temporary): open the clip in the lightbox, deliver
its bytes, set `media_handoff_dir` to a private temp dir, click **Open in player** three
times (the real `MediaOpenKey` path through `Runtime`).

**Expected:** pressing the same handoff twice either reuses the staged file or removes the
previous copy; temp storage is bounded.

**Actual:** every press writes a new file because `handoff()` calls
`media_save::save(dir, name, bytes)` (`media_viewer.rs:420-430`) and `save` makes the name
unique (`media_save.rs:92-128`); the path is not remembered in `viewer.saved`, so there is no
reuse and no cleanup on close/exit:

```text
HANDOFF files=["beeper-clip-media-5-1.mp4", "beeper-clip-media-5-2.mp4", "beeper-clip-media-5.mp4"] opened=3
```

A clip can be up to 40 MB (`MAX_BLOB_BYTES`), so repeated presses accumulate tens of MB in
`/tmp/beeper-lite-clips` until reboot. `SystemExternal` hands the path to `xdg-open`, so the
file must outlive the call, but not every *previous* copy.

**Impact:** unbounded temp growth on a long session; no user-visible breakage.

**Evidence:** probe output above (files removed by the test); `media_save::handoff_dir()`
returns `std::env::temp_dir().join("beeper-lite-clips")` and nothing removes it.

**Suspected files:** `crates/ui-rune/src/media_viewer.rs:652-675` (cache the staged path for
the current item, or delete the previous one) and `crates/ui-rune/src/media_save.rs:142-149`
(an age/count sweep on startup).

---

### P3-3. A >30-minute note is refused only after decoding ~173 MiB and stalling 5.4 s (debug)

**Repro** (probe test `qa_probe_audio.rs`): a 31-minute Ogg/Opus note (701 KiB) is passed to
`media_audio::decode`.

**Expected:** the documented guard (P6 gap 2: “a note longer than 30 minutes is refused”) is
cheap: the container's own duration/packet count decides before the PCM is accumulated.

**Actual:** the refusal fires, but only after `too_long()` has seen 30 minutes of samples
(`media_audio.rs:144-181, 199-205`). Under `/usr/bin/time -v` the lone test peaked at
**177,356 KiB (~173 MiB)** and took **5.42 s** in the debug build; the release path is
faster but still decodes and allocates the full buffer. The 16 MB `MAX_AUDIO_BYTES` gate in
the UI does not catch it (the file is 0.7 MB), and when a live spec carries no `size`
(`media_viewer.rs:594`) nothing bounds the download at all.

**Impact:** a long note freezes the UI thread for seconds and roughly doubles a 250 MB RSS
budget, then says “too long”. Not reachable from the normal mock; a bridged recorder file can
produce it.

**Evidence:** `LONG: refused … in 5.416 s; Maximum resident set size 177356 kB` (above).

**Suspected files:** `crates/ui-rune/src/media_audio.rs` — consult `n_frames`/the container
duration (or a packet-count estimate) before the loop; keep `too_long` as the backstop. Also
cap `Fetch::File` on the backend when `spec.size` is `None`.

---

### P3-4. `cargo fmt --check` is red on committed source (no fmt job in CI)

**Repro**

```sh
CARGO_TARGET_DIR=/home/jon/beeper-lite/target \
  nix develop -c cargo fmt -p beeper-lite-rune -p beeper-lite-ui-model \
    -p beeper-lite-core -p beeper-lite-cli -p beeper-lite-app -- --check
```

**Expected:** formatting is kept clean (`207a2ef` is a formatting-only commit; the Rune port
docs ask for small, building commits).

**Actual:** exit 1. Committed files with diffs:

- `crates/ui-rune/src/app.rs:2401`
- `crates/ui-rune/src/media_audio.rs:184, 480, 592, 794, 852, 895, 912`
- `crates/ui-rune/src/media_video.rs:353`
- `crates/ui-rune/src/media_viewer.rs:426`
- `crates/ui-rune/src/view/widgets.rs:35`
- `crates/ui-rune/tests/composer_attach.rs:190`, `tests/inbox.rs:463,476`,
  `tests/inbox_avatar.rs:110,137,144,204`

(Probe test files are excluded from that list.) `cargo fmt --all` also walks the vendored
`vendor/rune/vendor/tiny-skia-path`, which is not this repo's code; the scoped command is
the meaningful one. There is no `fmt` job in `.github/workflows/ui-rune.yml`, so the drift
is invisible to CI.

**Impact:** hygiene only; no functional effect. It does mean a `cargo fmt --check` gate
cannot be added without touching these files.

**Suspected files:** the list above; add a `fmt` step to the workflow once clean.

---

### P3-5. A failed reply-detail fetch is never retried, so a quote can stay `…` for the session

**Repro:** code inspection of the live fix (`ask_for_reply_details`) with a transient
`/event` failure (offline burst, 500, rate limit).

**Expected:** the live-timeline fix promises quotes resolve instead of showing the literal
`…`; a one-off network failure should not pin the placeholder until the room is reopened.

**Actual:** the row id is inserted into `attempted` before the spawned request runs
(`live.rs:1706-1725`), the spawn only traces an error (`live.rs:1690-1697`), and no later
batch re-asks. The row keeps the `…` excerpt until the room is reopened (a new
`reply_attempts` set). The same set also never re-asks after a successful fetch that the
SDK declines to turn into a `Ready` detail.

**Impact:** under transient failure the user's original symptom (“every quote reads …”)
returns for that room, though only until reopen. Not observable in the mock-server test,
which always succeeds.

**Evidence:** the two code paths above; the live half would need a forced failure, so this is
**PENDING** alongside the other live probes.

**Suspected files:** `crates/ui-model/src/live.rs:1680-1726` (remove the id from `attempted`
on failure, or retry with a small backoff/cap).

---

## Audio results (mock/headless, FakeSink only)

Every run used the copied binary or the in-process `Runtime`; `AudioEngine::default()` installs
`FakeSink`, and the real sink refuses the harness.

| Check | Result | Evidence |
|---|---|---|
| Opus decode (Ogg, mock fixture) | **pass** 48 kHz mono, 12.400 s, RMS 0.03–0.9 | `media_audio::tests::decodes_ogg_opus_mp3_and_aac…`, fixture |
| Vorbis / MP3 / AAC / Matroska decode | **pass** (5.00/5.00/5.04/3.01 s) | probe matrix |
| FLAC / WAV decode | **fail** — P2-1 | probe matrix |
| play / pause / seek / replay / end | **pass** | `tests/media.rs` 3 voice tests + `media_audio` 7 unit tests |
| one stream at a time (second note replaces first) | **pass** — one `open` per note, old clip dropped | `one_audio_stream_at_a_time_and_a_chat_switch_releases_it` |
| chat switch stops the stream and releases the clip | **pass** — `voice.id=None`, sink closed, `closes>=1` | same test |
| chat switch cancels a *pending* live fetch | **pass** — `cancel("audio:media:mxc://…:1")`, `pending_key=None` | probe `a_pending_live_note_is_cancelled_on_a_chat_switch` |
| 0 idle frames while paused | **pass** — position frozen, `wake_deadline()==None` after pause | `a_voice_note_plays_pauses_and_rests` |
| FakeSink only in headless (no real device) | **pass** — 3 seam guards panic; `--scene media-voice` exits 0 with `ALSA_CONFIG_PATH=/nonexistent`, `warnings: []`, no toast | `the_real_sink_refuses_the_test_harness`, scene tree |
| 16 MB note size gate | **pass when `size` is declared**; bypassed when it is `None` (P3-3) | `media_viewer.rs:594` |
| malformed / truncated audio | **pass** — no panic on 6 truncated files and 6 single-byte corruptions; truncated Opus/MP3 play their intact prefix, others error | probe |
| >30-minute note | **pass (refused), but late and expensive** — P3-3 | probe + `/usr/bin/time -v` |
| video “Open in player” fake handoff | **pass** — clip staged verbatim, `FakeExternal` called, toast | `open_in_player_writes_the_clip_and_calls_the_external_seam` |
| handoff temp cleanup | **fail** — one file per press (P3-2) | probe |
| decode → stop releases PCM | **pass** — `stop()` drops the clip; `has_clip` false | `ending_keeps_the_clip_for_replay_and_stop_releases_it` |

## Live-timeline fix results (mock/fixture)

| Check | Result |
|---|---|
| seeded `/messages?dir=b` page lands oldest-first | **pass** — `core::tests::eventcache::seeded_history_keeps_the_server_page_in_chronological_order` |
| inverted-cache envelope unit | **pass** — `an_inverted_cache_envelope_is_stale` |
| reply quote resolves sender + body (mock server) | **pass** — `a_reply_quote_resolves_its_sender_and_body` |
| only unresolved quotes asked once; tx echoes skipped | **pass** — `only_unresolved_replies_are_asked_for_once` |
| mock reply bubbles show sender + excerpt, never `…` | **pass** — `scene timeline-replies` tree: 0 elements whose text is `…`; e.g. quote `Maya Chen` / `the view from the roof` under the bubble |
| avatar anchored to the first bubble, not the chip row | **pass** — `the_avatar_hangs_off_the_first_bubble_not_its_chips` |
| incremental insert/update/remove equals a full remap | **pass** — `diffs_produce_the_same_rows_as_a_full_remap` |
| out-of-order insertion (late older event) | **fail** — renders in arrival order (P2-2) |
| bridge-late row across a day boundary | **fail** — second day section below today (P2-2) |
| inverted-cache repair on a live cache | **PENDING** — needs the live lock |
| reported WhatsApp room: 17:36 before 17:37, quotes resolved, newest present | **PENDING** — live |

## QA2 changes

| Change | Verdict | Evidence |
|---|---|---|
| hover is paint-only (no view commits) | **pass** | `hover_is_paint_only_and_the_action_pill_rests_hidden` (commit counter unchanged, pill 0→1); rows use `hover_group` + `group_opacity(0)` |
| startup deferral moves work to `on_ready` | **pass (debug)** | `--first-pixels`, 3 runs each: `state_ms` **113→5 ms**, headless **1006→883 ms**; goldens stay eager (`defer_start()` false under tooling) and reproduce byte-for-byte |
| read-only composer has no autofocus/caret | **pass** | `a_read_only_backend_opens_without_a_caret` (element `focused=false`, `caret=None`) |
| badge glyph contrast | **pass** | `every_network_badge_glyph_clears_wcag_aa_on_its_brand_fill`; rail `99+` right edges now 42.0 and 40.0 pt inside the 48 pt rail |
| typed keys | **partial** | gate green, but `upload-ring` literal + stale file exclusion (P3-1) |
| inbox avatar pipeline (scripted live) | **pass** | 4 tests in `tests/inbox_avatar.rs`: one request per visible row, cancel on scroll-away, fade-in, `textures_len<=MAX_TEXTURES`; probe: rows without an mxc make **0** requests (4 rooms with photos → exactly 4 requests) |
| inbox avatars on a real account | **PENDING** | live |

## Round 1–2 re-verification

| Finding | Round-3 verdict | Evidence |
|---|---|---|
| R1 P1-1 `live` does not compile | **fixed, holds** | `cargo check -p beeper-lite-rune --features live` and `--features live,live-send` both finish |
| R1 P1-2 light text inputs white-on-white | **fixed, holds** | light tree ink `#1a1c1fff` for composer, switcher, find, search; `check-text-input: OK` |
| R1 P1-3 92/108 goldens stale | **fixed, holds** | `RUNE_SNAP_STRICT=1` with a pinned binary: **119 tracked stills + 11 gitignored motion sheets rendered, 0 diffs, exit 0** |
| R1 P2-1 read ticks invisible on own bubbles | **fixed, holds** | own read tick `#ffffffff`; incoming `#eff0f2ff`; delivered 72 % |
| R1 P2-2 `faint` below AA | **fixed, holds** | `every_text_tier_clears_wcag_aa_on_every_surface_it_is_drawn_on` |
| R1 P2-3 rail `99+` overflows | **fixed, holds** | right edges 42.0 / 40.0 ≤ 45 (rail 48) |
| R1 P3-1 stringly keys | **fixed except `upload-ring`** | P3-1 |
| R1 P3-2 shortcode popup hugs the caret | **fixed, holds** | at 400 popup `x=55 w=220.96` right edge 275.96 = caret; 500 `x=275.96`; 700 full 300 pt |
| R2 P1-1 live RSS > 250 MB | **PENDING** | live |
| R2 P2-1 hover commits the view | **fixed, holds** | commit-counter test |
| R2 P2-2 clippy red (`panic!`) | **fixed, holds** | `cargo clippy -p beeper-lite-rune --all-targets` exit **0** |
| R2 P2-3 inbox avatars are initials | **fixed in UI; live adapter present** | `LiveBackend::avatar_mxc` + 4 scripted tests; real live **PENDING** |
| R2 P2-4 start to first paint | **fixed (debug); release not run** | state 113→5 ms; headless 1006→883 ms |
| R2 P3-1 six stringly keys | **5 fixed; `upload-ring` left** | P3-1 |
| R2 P3-2 caret over “Read-only account” | **fixed, holds** | caret test |
| R2 P3-3 badge glyph contrast | **fixed, holds** | theme test |
| **new** committed test target builds | **regressed** | P1-1 (`e69fccd`) |
| **new** `cargo fmt --check` | **red** | P3-4 |

## Regression sweep

- **Suite:** with the P1-1 import restored: `beeper-lite-rune` **436 passed / 0 failed / 0
  ignored** (180 unit + 256 integration, 21 test binaries), `beeper-lite-ui-model` **26
  passed**. Live feature (mock servers, no account): **36 + 3 passed**.
- **Gates:** `check-readonly` OK, `check-rune-pin` OK, `check-text-input` OK,
  `check-element-keys` OK only because of the stale exclusion (P3-1), clippy exit 0 (104
  warning lines, no errors; the two documented `panic!` seams are scoped), GTK
  `cargo check -p beeper-lite-app` OK, `cargo fmt --check` **red** (P3-4).
- **Static scan:** no `.unwrap()`/`.expect(`/`panic!`/`RefCell`/`borrow_mut` outside
  `#[cfg(test)]` except `media_audio::refuse_in_tests` and `media_video::refuse_in_tests`
  (both `#[allow(clippy::panic)]` seam guards). `TODO|FIXME|HACK` in `ui-rune`/`ui-model`:
  none.
- **Light palette:** composer/switcher/find/search inks `#1a1c1fff`; no white-on-white
  text found in the tested scenes; network badge ink is the near-black `badge_ink()`.
- **Compact 400 two-page stack:** inbox root has `chat-list` and the rail, no
  `conversation`; the chat page has `conversation` + `compact-back`, no sidebar; every
  in-window element stays inside 400×800 apart from virtual rows clipped by their viewport.
  **However** the chat's info button is mounted over the inbox search field on the inbox page
  and is live for the off-screen chat — see P2-4.
- **Escape stacks:** one press closes exactly the topmost of message menu, reaction picker,
  who-reacted, source sheet, lightbox, attach menu, find bar, chat info, settings, shortcut
  sheet, wizard/accounts; 12 focused tests green, including find/info with an unfocused
  composer.
- **Menu / picker / reactors / source:** trees show Reply / Copy text / View source, the
  reaction picker, “You / Maya / Tom” who-reacted, and a valid JSON source sheet; all
  `warnings: []`.
- **Idle CPU:** private headless sway (`WLR_BACKENDS=headless`, own `XDG_RUNTIME_DIR`,
  pixman), `scripts/qa/rune-idle.sh 30` under `nix develop`: `window=yes seconds=30 cpu_ms=0
  idle=%0.000` — the waker path sleeps. No surface mode outside the devshell (the binary
  needs the devshell's Vulkan/font env), which is why the first attempt reported
  `window=no`.
- **Render perf:** debug offscreen first frame 655–894 ms, per-frame CPU mean 4.6–20.9 ms
  across the snapshot matrix; 60 fps in a real compositor still not measured (software
  rasteriser + debug build), unchanged from round 2.
- **Mock RSS:** not re-measured this round (no release build; `/` had 10 GB free and a
  release build was not cheap). The round-2 numbers stand.
- **Motion:** every trace lint in the snapshot gate OK — longest 1150 ms, 0 off-window, 0
  left animating; emoji panel anchored 8.0 pt with the composer's width.

## Not run / PENDING (live lock held by the user's app)

1. **The screenshot report on the live cache:** a WhatsApp-bridged group must show 17:36
   before 17:37, quotes resolved (sender + excerpt), and the true newest messages at the
   tail; also confirm the mock P2-2 arrival shape is not present in that room.
2. **Inverted-cache repair on the real cache:** `tail check … order INVERTED` → clear +
   reseed → `order ascending`; a second open must not repair again; no row lost.
3. **Live inbox avatars:** one request per visible row, cancel on scroll-away, bounded LRU,
   no request for rows without an mxc, photo paints (not initials).
4. **Live voice/video:** a real voice note's `audio:` fetch + decode (FakeSink in a headless
   tooling run; a real output device is out of bounds), and a video's **Open in player**
   handoff; no live note was opened this pass.
5. **Live RSS (round-2 P1-1):** 10 paced opens in a release build offscreen, ≤ 250 MB.
6. **Forced reply-detail failure:** does the quote retry, or stay `…` (P3-5)?

Rules for that pass: `pgrep -af 'rune-user-livesend|beeper-lite-rune|rune-live'` empty
first, `mkdir -p /tmp/blqa && flock -n /tmp/blqa/live.lock <cmd>`, headless only, private
XDG runtime/D-Bus, no portals, no audio device, read-only (no sends/receipts/typing/
presence), screenshots under `/tmp/blqa/qa-r3/` and nothing private in the report.

### Out of scope (owned elsewhere)

**Live timeline images load only as rows scroll into view.** A separate agent is fixing the
prefetch margin on `ui/rune-prefetch`; not investigated here. This round has **no new live
latency numbers** (the live lock was held). For context, round 2 measured one live picture at
**461 ms** and another at **687/822 ms** after the chat opened (debug), with six in-flight
fetches cancelled on switch; `docs/qa/rune-live-media.md` has the release-side numbers.

## Suggested fix batches (non-overlapping files)

1. **Batch T — restore the test gate (P1-1).** `crates/ui-rune/tests/timeline.rs`: put
   `MessageRowKey` back in the import (or import it at both use sites). Re-run
   `cargo test -p beeper-lite-rune`. One line; no other file.
2. **Batch A — the audio matrix and the long-note guard (P2-1, P3-3).**
   `Cargo.toml` (symphonia `flac` + `pcm`), `crates/ui-rune/src/media_audio.rs` (early
   duration check from the container; tests for FLAC/WAV/Vorbis fixtures), `docs/port/rune-port.md`
   P6. Also cap a live `Fetch::File` when `spec.size` is `None`
   (`crates/ui-model/src/live.rs` `request_media` — coordinate with Batch O).
3. **Batch O — live ordering and quote retry (P2-2, P2-3, P3-5).**
   `crates/ui-model/src/live.rs` (`cache_is_inverted` envelope + room-scoped repair; retry
   failed reply details), `crates/ui-model/src/live_diff.rs` and/or
   `crates/ui-rune/src/app.rs` (chronological placement for a late same-day row),
   `crates/ui-rune/src/timeline_rows.rs` tests for the day-boundary case.
4. **Batch K — keys, temp files and compact chrome (P2-4, P3-1, P3-2).**
   `crates/ui-rune/src/view/mod.rs` + `crates/ui-rune/src/view/info.rs` (mount/gate the info
   toggle on the visible chat page), `crates/ui-rune/src/timeline_bubble.rs`,
   `scripts/qa/check-element-keys.sh` (drop the exclusion),
   `crates/ui-rune/src/media_viewer.rs`, `crates/ui-rune/src/media_save.rs`
   (reuse/sweep the handoff folder). Re-render `scene-compact-inbox-400.png` after the layout
   fix; the current golden encodes the overlap.
5. **Batch H — formatting hygiene (P3-4).** `cargo fmt` over the files listed in P3-4 and a
   `fmt --check` step in `.github/workflows/ui-rune.yml`.

Local artefacts (not committed): `/tmp/blqa/qa-r3/{shots,trees,logs,fixtures,bin}`. No live
screenshot, name, body or room/event id is in this report; the temporary probe tests and the
`qa-order` scene were deleted/reverted before the report commit.

---

# Live results (addendum)

- **Date:** 2026-11-16, after the user quit the live-send app and cleared the lock.
- **Commit under test:** `07dfb49` on `main` (the round-3 findings re-checked against this
  tree; git history was rewritten for the privacy scrub, so earlier hashes do not resolve).
- **Binaries:** the coordinator's pinned read-only live debug binary
  `/tmp/blqa/qa-r3/rune-live-07dfb49` (`sha256 4143ec14…fccce220`), plus a release build of
  the same tree, `--features live` (`sha256 09990141…c8454612`, copied before
  `target/release` was deleted).
- **Mode:** offscreen Rune (`--realtime --script`/`--snap`/`--tree`), one process at a time
  under `flock -n /tmp/blqa/live.lock`, private `XDG_RUNTIME_DIR`, no display, no portals, no
  audio device, no windows on the user's desktop. The stored session was read through the
  existing session bus's Secret Service (read-only; the session record is not in a file
  fallback). Strictly read-only: no sends, receipts/read-marks, typing, presence or
  account-data writes. `pgrep` was empty before the pass. Nothing below quotes a name, body
  or room/event id; rooms appear only as counts.
- **Result:** the three QA3 timeline fixes and the compact info button hold live. **One new
  P1: live RSS is over the 250 MB budget even at idle.** Live avatars and prefetch work; no
  live voice note was reachable to exercise.

## Live item results

| # | Live item | Result | Numbers / evidence |
|---|---|---|---|
| 1 | Reported WhatsApp group: order, late rows, day sections, quotes, newest | **pass** | 31 mounted rows, 9 day sections, **16 within-section adjacent pairs, 0 descending**; the previously reported run is `17:24, 17:34, 17:34, 17:36, 17:37`; 2 reply quotes, both with sender + excerpt, **0 `…`**; newest row `14:23` local = trace cache newest `19:23:07` = `/messages` newest `19:23:07` |
| 2 | Inverted-cache repair must not fire on a normal open (≥10 opens) | **pass** | **60 timed opens across 5 processes** (one run 14, a scan run 24 distinct rooms), **0 `INVERTED`, 0 `STALE TAIL`, 0 `repaired`, 0 `superseded`**; 14/14 release and 13/13 debug tail checks `order ascending` and cache == server |
| 3 | Live inbox avatars | **pass** | 5 `chat-avatar` elements mounted (4 rows + 1 favourite) among 15 visible rows; **4 unique 80 px requests** (only rows with an mxc; rows without one make none), 6 media cancels while scrolling; `tests/inbox_avatar.rs` still proves one request per visible row and the shared LRU bound |
| 4 | Image prefetch: visible → painted | **pass** | release first picture painted **32, 33, 115, 583 ms** after the chat open (4 media rooms); debug **649, 863, 988, 1476 ms**; requests are issued at open (look-ahead), not only on scroll; no failed/retried media lines. Placeholder-frame counts were not sampled |
| 5 | Live voice note decode (FakeSink only) | **not exercised** | 0 voice/file media rows in 38 room opens (24 distinct in the scan + 14 in the paced run); no `audio:` fetch or play was reachable. The fixture decode + FakeSink path stays as verified in the mock section; no device was opened |
| 6 | Release RSS after 10 paced opens + idle (≤250 MiB) | **fail — new P1** | offscreen idle baseline **304.8 MiB** (peak 308.8); after **14 paced opens + 20 s idle 354.4 MiB** (flat, peak = last); windowed private sway at rest **322.8 MiB** (peak 325.7). The floor is already over budget, so this is resident baseline + per-opened-room growth, not one leak |
| 7 | Open latency p50/p95 | **pass** | release, 14 opens: **min 9.0, p50 12.4, p95 15.6, max 16.1 ms**; warm inbox 248 rows in **21 ms**; debug 8–14 opens: 21–755 ms |
| 8 | Idle CPU | **pass** | live release in a private headless sway: **10 ms of CPU over 30 s = 0.033 %** (one scheduler tick), window mapped, no input |
| 9 | Panics / warnings | **pass** | 0 panics, 0 `timeline failed`, 0 app warnings across 7 live processes; `warnings: []` in every tree |

## New finding

### P1-1 (live). Live RSS is over the 250 MB budget at rest and after ten opens

**Repro** (release live build of `07dfb49`):

```sh
# offscreen: auto-open one chat, then idle 18 s
flock -n /tmp/blqa/live.lock nix develop -c \
  /tmp/blqa/qa-r3/live/run-app.sh /tmp/blqa/qa-r3/rune-live-07dfb49-release \
  rel-base --realtime --duration 18 --scale 1 --size 1280x900
# offscreen: 14 paced inbox-row opens, then ~20 s idle
… rel-twelve --realtime --script /tmp/blqa/qa-r3/live/open-twelve.json \
  --duration 40 --scale 1 --size 1280x900
# windowed idle: private headless sway (pixman), no input for 30 s
… /tmp/blqa/qa-r3/live/idle-live.sh /tmp/blqa/qa-r3/rune-live-07dfb49-release
```

RSS is sampled from `/proc/<pid>/status` (`VmRSS`) every 0.5 s.

**Expected:** `docs/port/rune-port.md` §2: live RSS ≤ 250 MB after ten chats; round 2
measured 255.6 MiB after ten and 228.6 MiB idle (release).

**Actual:**

| scenario | peak | last |
|---|---|---|
| offscreen, one restored chat, 18 s | 308.8 MiB | 304.8 MiB |
| offscreen, 14 paced opens + 20 s idle | **354.4 MiB** | 354.4 MiB |
| windowed private sway, 40 s at rest | 325.7 MiB | 322.8 MiB |

The numbers are flat over the idle tail, so there is no runaway leak; the *baseline* is
already ~55–75 MiB over the budget. The 14-open delta is ~50 MiB (~3.5 MiB/opened room).
Candidates: the prefetch look-ahead plus the 32 MiB decoded-texture budget (CPU copy + wgpu
texture), per-opened-room event-cache/timeline retention, and the 248-row list. This is a
measurement finding, not a root cause.

**Impact:** the switch gate's memory budget fails on this host even with no chat switching;
a 14-open session is ~100 MiB over. Everything else in the live pass passed.

**Suspected files:** `crates/ui-rune/src/media_live.rs` (texture byte budget and look-ahead
margin), `crates/ui-rune/src/app.rs` (media state), `crates/ui-model/src/live.rs` (per-room
retention on `request_chat`). Profile resident bytes per component before changing the
budget; note the offscreen software-Vulkan renderer contributes its own arenas, so compare
like-for-like with round 2.

## Round-3 findings re-checked against `07dfb49`

| Finding | Verdict | Evidence |
|---|---|---|
| P1-1 committed test target does not compile | **fixed** | `cargo test -p beeper-lite-rune --test timeline --no-run` finishes (`b420965`) |
| P2-1 FLAC/WAV advertised but not decoded | **still open** | the audio fixes are not merged; the symphonia feature list is unchanged |
| P2-2 late rows render in arrival order | **fixed** | `live_diff` display order by `(ts, seq)`; `a_late_event_lands_in_timestamp_order`, `a_late_row_from_an_earlier_day_joins_its_block`, `a_bridge_late_row_from_yesterday_joins_its_section` pass; live 0 descending pairs and one divider per section |
| P2-3 inverted-cache false positive on one old tail event | **fixed** | `one_old_tail_event_does_not_look_inverted` passes; 60 live opens, 0 repairs |
| P2-4 compact info button over the inbox search field | **fixed** | rail removed (chips start at x=48); 400 px inbox tree has no `info-toggle`/`info` element |
| P3-1 `upload-ring` literal key + stale gate exclusion | **still open** | audio/timeline fixes not merged |
| P3-2 one staging file per “Open in player” press | **still open** | not merged |
| P3-3 >30-minute note decoded before refusal | **still open** | not merged |
| P3-4 `cargo fmt --check` red | **still open** | 14 `Diff in` entries in `ui-rune`/`ui-model` |
| P3-5 failed reply-detail fetch never retried | **fixed** | `a_failed_reply_detail_is_retried_with_backoff_and_a_cap` passes; live quotes resolved |
| R2 P1-1 live RSS > 250 MB | **worse** | new P1-1 above (354.4 MiB after 14 opens) |
| R2 P2-3 live inbox avatars | **fixed, verified live** | item 3 above |
| R2 P2-4 startup deferral | **holds** | release warm rows 21 ms, chat open 12–16 ms; first picture 32–583 ms |

## Suggested fix batch (live addendum)

- **Batch M — live memory (P1-1).** Profile `media_live`'s resident textures (decoded RGBA
  + GPU copy) against the 32 MiB budget, the look-ahead margin, and `live.rs`'s per-room
  retention after 10–14 opens; then either lower the byte budget / drop prefetch textures
  sooner, or release the superseded room's cache. Measure release offscreen and windowed,
  comparing like-for-like with round 2.

Live artefacts (local only, not committed): `/tmp/blqa/qa-r3/live/{shots,trees,logs}`.
The release binary was copied to `/tmp/blqa/qa-r3/rune-live-07dfb49-release` and
`target/release` was deleted after the pass; the live worktree was removed.
