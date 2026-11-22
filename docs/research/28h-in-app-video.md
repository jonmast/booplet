# booplet-28h — playing video in-app: spike findings

Status: research / decision input
Date: 2026-11-22
Issue: `booplet-28h` (P3, open) — "Play videos inside the app"
Constraint (quoted from the issue NOTES): no heavy or gnarly system
dependencies (GStreamer plugin sets, system ffmpeg, libmpv are out), no binary
download, time-box the spike, keep `xdg-open` as the fallback, and "only do this
if it drops in cleanly".

Everything below was read from source; **nothing was built** (the research brief
reserves the machine for another agent's build). Version numbers are what the
locked tree would resolve today.

## Verdict in one paragraph

**Conditional go, Linux-only, behind a cargo feature.** The dependency story is
better than expected: `openh264` 0.9.10 (BSD-2-Clause) compiles Cisco OpenH264
**v2.7.0 from bundled C++ source with `cc`** — no system library, no download at
build or run time. It decodes Baseline, Main and Constrained High (CABAC, 8×8
transform, intra 8×8, weighted prediction) at 8-bit 4:2:0, and v2.0+ decodes
B-frames, which covers essentially all phone/bridge H.264. Frames can be pushed
straight into `rune::Pixels` from a worker thread, and audio already decodes
through the existing `symphonia` + `cpal` path. The one real gap is the
container: **symphonia's isomp4 demuxer does not expose the video track's avcC
or codec parameters**, so a small pure-Rust MP4 reader (`mp4` crate) is needed
for the video track (openh264-rs ships an official example for exactly this
pairing). Estimated 3–5 days for a production-quality player with tests. If the
first real clip fails to decode, stop and keep the handoff — the fallback path
is already correct.

macOS is *not* part of this: Rune's own `Player` already decodes video there
(AVPlayer), and `media_viewer` uses it (`player_ready`, `Player::file`). Only
Linux, where `vendor/rune/crates/rune/src/video/mod.rs` selects the
`unsupported` backend, needs a decoder. That also keeps the macOS cross-check
free of the C++ build.

## 1. `openh264` crate: licence, build, platforms

Primary sources:

- crates.io API, `openh264` 0.9.10, published 2026-11-10:
  <https://crates.io/api/v1/crates/openh264> — `license: "BSD-2-Clause"`,
  `rust_version: "1.85"`, default features `["source"]`, optional
  `libloading` (`openh264-sys2/libloading`).
- docs.rs crate docs: <https://docs.rs/openh264/0.9.10/openh264/> —
  "Compile Features: `source` — Uses the bundled OpenH264 source; works out of
  the box (default). `libloading` — You'll need to provide Cisco's prebuilt
  library." FAQ: "We directly ship OpenH264 source code and provide simple,
  hand-crafted compilation via `cc` in `build.rs`. … should compile via
  `cargo build` out of the box on most platforms".
- `openh264-sys2` 0.9.10 `build.rs`:
  <https://docs.rs/crate/openh264-sys2/0.9.10/source/build.rs> — globs
  `upstream/codec/**/*.cpp` and compiles them with `cc::Build::cpp(true)`;
  optionally compiles NASM `.asm` if a `nasm` binary is found (`try_compile_nasm`;
  failure prints "Failed to compile NASM files, not using any assembly" and
  continues). No `curl`, no prebuilt blob, no `download`.
- `openh264-sys2` 0.9.10 `upstream/VERSION` pins
  `https://github.com/cisco/openh264` at commit `1bca623`, which is the
  **v2.7.0** release commit:
  <https://github.com/cisco/openh264/commit/1bca62311e447fd9c39fc93de2c4b96cd5ce971c>.

**Build behaviour.** Bundled C++ compiled by `cc` in the dependency's `build.rs`.
It needs a C++ compiler on the build host (the Nix devshell's stdenv provides
`g++`; `cc` and `cmake` are already in `flake.nix`). The optional `nasm_rs`
path only adds speed; without `nasm` the build still succeeds and decoding is
correct, just slower. Cross-compiling needs `CXX_<target>` set, exactly like
`aws-lc-sys`/`blake3` today — `flake.nix` already exports
`CC_aarch64_apple_darwin` and `CXX_aarch64_apple_darwin` for `macos-check`.

**Nix packaging.** `nix/package.nix` builds dependencies in `buildDepsOnly`
first, so the C++ compile lands in the reused `cargoArtifacts` derivation. The
crate's C sources are vendored with the crate, so the sandbox stays offline.
`nativeBuildInputs` has no `nasm`, which is fine (see above). Add nothing; only
`stdenv.cc`, which crane provides by default. Expect a one-off build of a few
minutes and roughly +0.8–1.5 MB of binary.

**Licence vs patents (important).**

- The **source** (and therefore this crate's static build) is BSD-2-Clause:
  <https://raw.githubusercontent.com/cisco/openh264/master/LICENSE>.
- Cisco's no-cost AVC patent licence covers **only the Cisco-provided binary**,
  and only if it is downloaded separately by the end user, can be
  enabled/disabled, and carries the notice text:
  <https://www.openh264.org/BINARY_LICENSE.txt> — "The binary form of this
  Software is distributed by Cisco under the AVC/H.264 Patent Portfolio License
  from MPEG LA"; conditions 1–4.
- The FAQ is explicit: "**If I use the source code in my product, and then
  distribute that product on my own, will Cisco cover the MPEG LA licensing
  fees?** … No. Cisco is only covering the licensing fees for its own binary
  module". <https://www.openh264.org/faq.html>

So building from source means **we** are responsible for any applicable AVC
patent royalties if binaries are distributed. For a personal, unremunerated
client this is the ordinary personal-use position; for a public release it is a
licensing decision the user must make deliberately. The alternative — `libloading`
plus a runtime fetch of Cisco's binary — contradicts the issue's "no binary
download" constraint and is worse engineering. Record the decision in the issue
before shipping.

## 2. Which H.264 profiles does it actually decode?

Primary sources:

- Cisco `README.md` Decoder Features: "Constrained Baseline Profile up to Level
  5.2 … YUV 4:2:0 planar output".
  <https://raw.githubusercontent.com/cisco/openh264/master/README.md>
- Cisco `RELEASES`: **v1.5.0** "Decoder support of 'Constrained High Profile' of
  H.264", where the note defines CHP as constrained baseline **plus** CABAC,
  intra 8×8, 8×8 transform, QP scaling matrices, per-chroma QP and weighted
  prediction. **v2.0.0** "B-frame decoding support for Main and High Profile".
  <https://raw.githubusercontent.com/cisco/openh264/master/RELEASES>
- Maintainer answer (cisco/openh264#3328): "baseline profile is fully supported
  in both encoder and decoder. However, for main profile, we do not claim on
  that because only parts of tools in Main profile are supported (like CABAC).
  … contributors are doing B-frame decoding support".
  <https://github.com/cisco/openh264/issues/3328>

Practical reading for v2.7.0:

| Input | Result |
|---|---|
| H.264 Baseline / Constrained Baseline, 8-bit 4:2:0 | full support |
| H.264 Main (CABAC, B-frames), 8-bit 4:2:0 | decoded in practice, not formally claimed |
| H.264 Constrained High / High (8×8 transform, intra 8×8), 8-bit 4:2:0 | CHP is a listed feature since v1.5; effectively supported |
| High 10 / 4:2:2 / 4:4:4, interlaced (MBAFF/PAFF), SVC layers | **not supported** |
| HEVC/H.265, VP9, AV1 | **not supported** — keep the fallback |

The README is stale relative to `RELEASES`; both are quoted above. **Do not
hard-code a profile allow-list.** Probe by decoding: the first few packets can
legitimately error on an openh264 stream, so treat "N consecutive errors before
any frame" as unsupported and hand off to `xdg-open` with the existing card.
This is also what the crate's docs recommend ("if only some frames fail … do not
terminate on the first error").

Measured figures from the crate docs (Ryzen 9 7950X3D, single-threaded):
1080p decode 5.7 ms/frame without `nasm`, 2.8 ms with; YUV→RGB 1.4 ms/frame at
1080p with `target-cpu=native`. 30 fps therefore costs ~17 % of one core while
playing, and zero while paused.

## 3. Container: symphonia's isomp4 does not expose the video track

Read of the locked source
(`~/.cargo/registry/.../symphonia-format-isomp4-0.5.5/src`):

- `demuxer.rs:459-470` instantiates a `Track` for **every** `trak`, video
  included, and `next_packet` demuxes its samples.
- `atoms/stsd.rs:57-78` recognises only audio sample entries
  (`mp4a`, `alac`, `flac`, `Opus`, `mp3`, `lpcm`, `qtWave`, …). Everything else —
  including `avc1`/`avc3` — becomes `SampleEntry::Other`.
- `fill_codec_params` (`stsd.rs:84-121`) therefore fills nothing for video:
  `codec == CODEC_TYPE_NULL`, no `extra_data`, no dimensions.
- `atoms/trun.rs:300` even notes composition offsets are ignored: "since it's a
  video thing".

So symphonia can hand back video *sample bytes*, but not the SPS/PPS from the
`avcC` box, not the codec, not sync-sample flags, and not PTS (it uses decode
timestamps). Reconstructing that from a private demuxer is more work than
parsing the MP4 again with a reader that already exposes it.

**Recommendation:** use the `mp4` crate for the video track and keep symphonia
for audio.

- `mp4` 0.14.0, MIT, 2023-08-01, ~16 M downloads:
  <https://crates.io/api/v1/crates/mp4>. It has `Mp4Reader::read_header`,
  `Mp4Track` with `trak.mdia.minf.stbl.stsd.avc1.avcc` (SPS/PPS/length size),
  `sample_count`, `read_sample`, width/height and media type. Docs:
  <https://docs.rs/mp4/0.14.0/mp4/>.
- The openh264-rs repo ships **exactly this pipeline** as an official example:
  <https://github.com/ralfbiedert/openh264-rs/blob/master/openh264/examples/mp4/main.rs>
  plus `mp4_bitstream_converter.rs` (length-prefixed → Annex B, inserts
  SPS/PPS before IDR, ~170 lines, copy into our tree).
- Newer alternative: `re_mp4` 0.5.1 (Rerun), MIT, 2026-07:
  <https://crates.io/api/v1/crates/re_mp4>. It handles fragmented MP4 better and
  is actively maintained. `mp4` is older but has the copy-paste example and is
  what openh264-rs itself tests against. Use `mp4` for the spike; swapping later
  is contained in one module.

**Audio** stays on the existing path: `media_audio::decode(bytes)`
(`crates/ui-rune/src/media_audio.rs:102`) probes the container with symphonia,
picks the AAC track (`:118-130`), skips video packets by `packet.track_id()`
(`:161`), and returns an interleaved `Clip`. It already refuses clips longer
than 30 minutes; for video, cap at ~10 minutes (a 10-min stereo 48 kHz clip is
~115 MB PCM — decode audio lazily or cap harder if memory hurts).

## 4. Getting frames into Rune

No native surface is needed. Rune's streaming pixel path is the right seam:

- `rune::Pixels` is a cloneable, replaceable RGBA buffer
  (`vendor/rune/crates/rune/src/image/pixels.rs:21-36`).
- `Pixels::set(width, height, rgba)` (`:86-103`): "Call it from any thread: it
  wakes only the windows and overlays showing the image, and their next frame
  uploads it. Sets between two frames coalesce into one wake and one upload of
  the latest image." This is documented as the video streaming path.
- Draw it with `El::pixels(&Pixels)` or `El::pixels_fit(&Pixels, Fit)`
  (`el/visuals.rs:215-228`).

The viewer already owns per-item textures
(`crates/ui-rune/src/media_viewer.rs`, `TextureCache` for stills). A video frame
is *not* a cache entry: it is one mutable `Pixels` created when the viewer opens
the clip and dropped on `clear_item()`. The decoder thread writes YUV→RGBA
straight into it; no channel hop to the UI thread, no `RefCell`, no per-frame
allocation after the first (reuse a `Vec<u8>` sized `w*h*4`).

Layout impact is small: `media_video::transport` (`media_video.rs:37-112`)
currently reads `s.viewer.player()` (Rune's `Player`). It needs a second source
of truth for the Linux player (`position_ms`, `duration`, `playing`) and
`media_video::plays_here` (`:202-204`) becomes "Rune backend OR our decoder is
ready". `MediaMsg::VideoToggle`/`VideoSeek` (`media_viewer.rs:858-875`) branch
to the local player.

## 5. A/V sync

Master clock = **audio**, because it is the one output with a hardware clock and
the existing `CpalSink` already exposes `position_ms`
(`media_audio.rs:316-331`). Rune's frame clock is used only when the clip has no
audio track.

Pipeline:

1. On open: read the MP4 header (`mp4`), build the Annex B converter, decode the
   audio track once into a `Clip` (existing code), open the `AudioSink` lazily on
   first play (existing seam; `FakeSink` in tests).
2. Worker thread decodes video ahead into a bounded queue (e.g. 8–12 frames) of
   `(pts_ms, rgba)`. `pts` comes from the sample table (`mp4` gives
   decode-time `start_time`; for the clips in question, DTS≈PTS after
   reordering). The queue is the only buffering; no "decode everything".
3. Each `AppState::poll` frame while playing: read `audio.position_ms()`, pop
   frames with `pts <= position + 1 frame`, keep the latest, `Pixels::set` it,
   drop older ones. Late frames are discarded, never queued forever.
4. Pause: stop the audio sink, stop presenting frames. `AppState::poll` must
   return without requesting another frame — the zero-idle-CPU contract already
   used by voice notes (`media_voice::VoicePlay::tick`).
5. Seek: stop audio, flush the frame queue and decoder, find the nearest
   preceding sync sample (`stss`, exposed by `mp4`; else scan `is_sync`),
   re-create the decoder or reset it, decode from that IDR (the converter
   re-injects SPS/PPS), then restart audio at the same position.
6. End of stream: audio drains, `PlayerState` → ended, transport shows the last
   frame (poster-ish), no further frames requested.

Audio/video start alignment: start the audio sink first, then present video
once `position_ms >= first_frame_pts`. A fixed 60–100 ms audio lead avoids
"first frame flashes then stalls".

## 6. Proposed files and scope

| File | Change | ~lines |
|---|---|---|
| `crates/ui-rune/src/media_video_decode.rs` (new) | `Mp4Video`: open/probe, converter, decoder, worker thread, frame queue, seek/play/pause, clock; `Pixels` owner. A `VideoDecoder` seam so tests use a synthetic frame source. | 450–600 |
| `crates/ui-rune/src/media_viewer.rs` | `video: Option<Mp4Video>` on `Viewer`; open on `MediaMsg::Open`; `VideoToggle`/`VideoSeek`; `player_ready`; `clear_item` drops it. | 80–120 |
| `crates/ui-rune/src/media_video.rs` | transport reads the local player when present; fallback card only when the probe fails; keep `SystemExternal` untouched. | 40–60 |
| `crates/ui-rune/src/app.rs` (`poll`) | pump the video clock only while playing; `tx.wake_at` at frame cadence. | 30 |
| `crates/ui-rune/Cargo.toml` | `[target.'cfg(target_os = "linux")'.dependencies] openh264 = { version = "0.9", default-features = false, features = ["source"] }`, `mp4 = "0.14"`; both behind a `video` feature enabled by the Nix package/release, off in default/mock builds. | 6 |
| `flake.nix` | optional `nasm` in the devshell for speed (not required). | 1 |
| tests | state machine with a fake decoder (open/play/pause/seek/end, no frames when paused); optional `#[ignore]` test decoding a small fixture. | 150–250 |

Estimate: **3–5 focused days** including tests and Nix verification, plus one
build to measure binary size/compile time. The C++ compile is the only new
build cost; there is no new system dependency and no network.

## 7. Risks and stop conditions

- **Profile/format surprises.** If the user's real clips are HEVC (iPhone
  default for some settings), 10-bit, or VP9, decode fails and the fallback is
  correct. Stop if the first live clip does not decode.
- **Seeking accuracy.** Without composition offsets, a seek can land a frame or
  two early. Acceptable for chat clips; if not, read `ctts` via `re_mp4`.
- **Memory.** One 1080p RGBA frame is 8 MB; the decoder's DPB plus the queue is
  tens of MB while playing, freed on close. Cap by refusing clips over ~10
  minutes and by the existing 40 MB blob cap (`MAX_BLOB_BYTES`).
- **Patent/licence.** Source build = no Cisco royalty coverage; a distribution
  decision, documented in the issue before release.
- **Build fragility on Nix.** `cc` compiles C++ at dependency build time; if a
  future nixpkgs hardening flag breaks it, `OPENH264_NO_ASM=1` and per-crate
  `NIX_CFLAGS_COMPILE` are the escape hatches. Windows is unverified (out of
  scope; `mp4`/openh264 both support it, but nothing here was tested there).

## 8. Recommendation

Go, gated on a **one-day decode spike**: add the two Linux-only dependencies
behind a `video` feature, copy the ~170-line MP4→Annex B converter from the
openh264-rs example, decode one real bridge MP4 to a `Pixels`, and play its AAC
through the existing sink. If that works with audio-master sync and a seek, build
the rest (transport, fallback probing, tests). If it does not, keep the
`xdg-open` handoff and record the exact failure (profile, error) on the issue.
