# Rune port — QA probe round 2

- **Date:** 2026-11-16
- **Branch / commit under test:** `ui/rune` @ `3c23b39c2a884570be6417faf564c4419ca30465`
  (`docs(qa): point the round-1 ledger at the re-render commit`), detached worktree
  `/home/jon/beeper-lite-wt/qa-r2`
- **What moved during the pass:** the branch advanced to `9286568` (Batch C: voice/video playback,
  keys, media goldens) while the probes ran. Everything below was measured on `3c23b39`; the Batch C
  delta touches media files only and was not re-built/re-run. The report is committed on top of the
  newer branch.
- **Binaries:** `beeper-lite-rune` mock and `--features live` (debug), plus a `--release
  --features live` build, all copied to `/tmp/blqa/qa-r2/bin/` before each run. The shared target
  dir was never cleaned; `target/release` was deleted after the RSS measurement.
- **Result:** **0 P0, 1 P1, 4 P2, 3 P3.** No crash, no panic, no wrong-room action, no read-only
  violation. All eight round-1 findings re-verified as fixed; **0 regressed**. The live probes that
  round 1 could not run (7–9) now pass functionally; the remaining gate failure is **RSS**.

This is a defect report only: nothing on `ui/rune` was edited by this pass.

## Fix status — round 2 (branch `ui/rune-qa2`, 2026-11-16)

All fixes below were made on `ui/rune-qa2` (based on `fa1afd2`) and are awaiting the
coordinator's merge; the live-timeline work in `ui-model/src/live.rs`, `live_media.rs`,
`timeline_*.rs` and `view/timeline.rs` was left to the other agent.

| Finding | Severity | Status | Evidence |
|---|---|---|---|
| P2-1 inbox hover commits the view | P2 | **fixed** | rows are Rune hover groups; the action pill is always mounted at `group_opacity(0.0, 1.0)`. `tests/inbox.rs::hover_is_paint_only_and_the_action_pill_rests_hidden` asserts the runtime's commit counter does not move while crossing rows (and the painted opacity goes 0 → 1); `scene-inbox-hover-1000.png` is now the same pointer path via `scripts/qa/rune-inbox-hover.json`. |
| P2-2 clippy gate red (`panic!`) | P2 | **fixed** | `attachment/picker.rs`'s guard `debug_assert!`s (release builds return before any subprocess); `cargo clippy -p beeper-lite-rune --all-targets` exits 0; a `clippy` job is in `.github/workflows/ui-rune.yml`. Batch C's audio/video seams already carried scoped `#[allow(clippy::panic)]` and are unchanged. |
| P2-3 inbox avatars are initials | P2 | **fixed in the UI, one live-adapter line blocked by isolation** | `Backend::avatar_mxc` (tiny default-`None` addition), `MediaState::plan_inbox_avatars` (shared request ledger/LRU, own wanted set), `inbox_media_window` on the sidebar's visible rows, and `chat_avatar_for` painting the fetched photo with `motion::overlay_fade`. `tests/inbox_avatar.rs` (scripted live backend) proves one fetch per visible row, cancel on scroll-away, fade-in, and `textures_len <= MAX_TEXTURES`. **Gap:** `LiveBackend` keeps the URI in its private `avatars` map; the forbidden file needs one override: `fn avatar_mxc(&self, id: &str) -> Option<String> { self.avatars.lock().ok().and_then(|m| m.get(id).cloned()) }`. Until then live rows paint initials (mock/tests are complete). |
| P2-4 start to first paint | P2 | **fixed (debug measured; release not run)** | the real window defers mock-photo generation and the live session start to `App::on_ready` → `AppState::warm_start`; headless goldens stay eager. Debug `--first-pixels` (mock, same binary, `BEEPERLITE_DEFER_START=0` vs `=1`): `state_ms` **109 ms → 6 ms** (3 runs each), first frame **1057 → 924 ms**. A release build was aborted: `/` had 6.6–6.9 GB free, below the build headroom; `target/release` was removed. |
| P3-1 six stringly element keys | P3 | **fixed except `upload-ring` (timeline batch)** | `ComposerDropHintKey`, `StagedThumbKey` (all three mounts), `StagedSizeKey` added and used; `scripts/qa/check-element-keys.sh` fails on a string-literal `.key()` outside `keys.rs` and runs in `rune-snap.sh` + CI. The timeline batch owns `timeline_*.rs`/`view/timeline.rs`, so the gate excludes them; `UploadRingKey`/`UploadRingDotKey` are already in `keys.rs` for that batch. |
| P3-2 caret over “Read-only account” | P3 | **fixed** | `input::poll` focuses the composer only when `can_compose()`; `tests/timeline_render.rs::a_read_only_backend_opens_without_a_caret` now asserts the *element* reports `focused=false` and `caret=None` after the boot frames, not just the model. |
| P3-3 badge glyph contrast | P3 | **fixed** | `theme::badge_ink()` is a near-black that clears 4.5:1 on all six brand fills in both palettes, including the rail dot's 90 % fill composited over rail/sidebar. `theme::tests::every_network_badge_glyph_clears_wcag_aa_on_its_brand_fill` measures every slot; all inbox/rail avatars use it. The timeline sender badge is in the timeline batch's file and keeps white ink for now. |

Goldens: **130 rendered from pinned `/tmp/opencode/rune-bin-3a1987e`**, 64 PNGs changed
(rail/avatar badge ink + the script-driven hover still); `RUNE_SNAP_STRICT=1
scripts/qa/rune-snap.sh` exits 0 with no diff. Round-2 gates on the final commit:
`cargo test -p beeper-lite-ui-model -p beeper-lite-rune` (all green), `--features live` and
`--features live,live-send` checks, clippy `--all-targets`, `check-readonly`;
`check-rune-pin`; `check-element-keys`; GTK `cargo check -p beeper-lite-app`; macOS
aarch64 cross-check.

## Fix status — round 1

| Finding | Severity | Round-2 verdict | Evidence |
|---|---|---|---|
| P1-1 `live` feature does not compile | P1 | **verified fixed** | `cargo build -p beeper-lite-rune --features live` and `--features live,live-send` both finish; 12 live chat opens ran |
| P1-2 light text inputs are white on white | P1 | **verified fixed** | every light-palette field reports `#1a1c1fff`: composer, switcher, find, search, both wizard fields; light stills `scene-typing-light-400`, `scene-switcher-light-1000`, `scene-find-light-1000`, `scene-search-light-1000`; `scripts/qa/check-text-input.sh` OK |
| P1-3 92 of 108 goldens stale | P1 | **verified fixed** | re-rendered all 118 committed stills; **118 byte-identical, 0 different** (the 11 extra files are the gitignored motion sheets/strips) |
| P2-1 read ticks invisible on own bubbles | P2 | **verified fixed** | `tick_color`: `Tick::Read if mine => Color::WHITE`; live tree glyphs `✓✓` `#ffffffff`, delivered `#ffffffb8` |
| P2-2 `faint` below WCAG AA | P2 | **verified fixed** | solid `faint` tier; `theme::tests::every_text_tier_clears_wcag_aa…` green in the 441-test run |
| P2-3 rail “99+” overflows the 48 pt rail | P2 | **verified fixed** | every rail badge right edge ≤ **45.0** pt (309, 102, 99+ included) against rail 48 |
| P3-1 three stringly element keys | P3 | **verified fixed** | `PickerScrimKey`, `PickerRingKey`, `AttachScrimKey` are newtypes; **new literals appeared** — see P3-1 below |
| P3-2 `:shortcode` popup stops hugging the caret | P3 | **verified fixed** | at 400 the popup is `x=55 w=220.97` (right edge 276 = caret); at 500 `x=275.97`; at 700 `x=275.97` with the full 300 pt width |

## Findings

### P1-1. Live RSS after ten chats is over the 250 MB budget

**Repro** (release, 1400×1000, software Vulkan, 10 paced opens then idle; RSS sampled from
`/proc/<pid>/status` once a second for the whole process):

```sh
CARGO_TARGET_DIR=/home/jon/beeper-lite/target \
  nix develop -c cargo build --release -p beeper-lite-rune --features live
cp target/release/beeper-lite-rune /tmp/blqa/qa-r2/bin/rune-live-release
# live-ten.json: 10 taps at (200, 338+62*i), 1.6 s apart, last at t=16.2, idle to 22 s
flock -n /tmp/blqa/live.lock nix develop -c env \
  BEEPER_LIVE=1 BEEPERLITE_DATA_DIR=/home/jon/.local/share/beeper-lite BEEPER_TIMELINE_TRACE=1 \
  /tmp/blqa/qa-r2/live-ten-run.sh /tmp/blqa/qa-r2/bin/rune-live-release ten
```

**Expected:** `docs/port/rune-port.md` §2 perf budget: RSS ≤ 250 MB live after ten chats.

**Actual:** **255.6 MiB** (261,740 KiB) peak and plateau after ten chats; the sample is flat at
255.6 MiB for the last 5 s (no leak trend, just a high baseline). A second run that opens 12 chats
(adding Telegram and Discord from the rail) plateaus at **260.0 MiB** (266,284 KiB). Idle in a window
with no chat switches is **228.6 MiB** (234,128 KiB after 60 s at rest). The debug 12-chat run peaks
at **326.0 MiB**.

For comparison, `docs/qa/rune-live-media.md` measured 248.8–250.0 MiB for 10 media-heavy chats +
scroll-ups, so this is a like-for-like 10-open scenario now **5.6 MiB over** the gate; the earlier
report already called the budget “at the limit, not comfortably under it”.

**Evidence:** `/tmp/blqa/qa-r2/rss-ten.csv` (peak 261,740 KiB), `rss-rel.csv` (266,284 KiB),
`win-rune-live-release` RSS 234,128 KiB, `logs/ten-switch.log` (10 opens, 0 repairs, 0 panics).

**Suspected file:** `crates/ui-model/src/live.rs` — retention of the previous room's
`Timeline`/event-cache data across `request_chat`; the media LRU is bounded and already ruled out
in the media report. Follow the media report's follow-up: profile ten opened rooms' retention.

---

### P2-1. Inbox row hover commits the whole view on every row crossed

**Repro:** scroll or arrow through the inbox with the pointer resting over the list (the user's live
run log, debug build, recorded this while scrolling).

**Expected:** hover feedback is a paint-only change; scrolling does not rebuild the view per row.

**Actual:** `inbox_row.rs:228` `.on_hover_change(..)` sends `AppMsg::HoverRow`, which mutates
`AppState` (`app.rs:771`) and therefore commits a new frame: **6 of 9 frames during one scroll were
hover commits**. On this host the release inbox scroll (8 s of Down presses, pointer over the list
vs. pointer over the header) committed 98 frames either way, with 437 vs 425 ms of CPU — the frame
count is input-bound, but each hovered row is a full `view::view` pass. Rune's own suggestion is
`El::hover` / `hover_group` / `Tx::live_only` for a paint-only hover.

**Evidence:** user run log (debug); `crates/ui-rune/src/inbox_row.rs:228-235`,
`crates/ui-rune/src/app.rs:75,771`; release scroll `/tmp/blqa/qa-r2/logs` from `measure-inbox.sh`.

**Suspected file:** `crates/ui-rune/src/inbox_row.rs` (hover handler), with the state in
`crates/ui-rune/src/app.rs`. Hover is also asserted in `tests/inbox.rs`, so the test must read the
paint-only marker instead of `AppState::hovered_row`.

---

### P2-2. The crate's own clippy lint gate is red (`panic!` in the picker)

**Repro**

```sh
CARGO_TARGET_DIR=/home/jon/beeper-lite/target nix develop -c \
  cargo clippy -p beeper-lite-rune --lib
```

**Expected:** `crates/ui-rune/src/lib.rs` denies `clippy::unwrap_used`, `expect_used` and `panic`
outside tests, and `rune-port.md` §3.7 says “no unwrap/expect/panic! outside tests”. The lint is the
gate that keeps the port's crash classes out.

**Actual:** **exit 101**:

```text
error: `panic` should not be present in production code
  --> crates/ui-rune/src/attachment/picker.rs:37:9
   |
37 | /         panic!(
38 | |             "SystemPicker must never be constructed or run in tests; install \
39 | |              attachment::FakePicker instead (see attachment/picker.rs)"
40 | |         );
   = note: `#[deny(clippy::panic)]` implied by `#[deny(clippy::panic)]` in lib.rs:21
```

The comment above it calls this “the one permitted panic”, but no `#[expect(clippy::panic)]` was
added. `cargo test` is green because `cfg(test)` disables the deny; CI does not run clippy
(`.github/workflows/ui-rune.yml` has gates/build/tests/snapshots/gtk only), so this is invisible
today and will bite the next `cargo clippy` run.

**Suspected file:** `crates/ui-rune/src/attachment/picker.rs:33-41` (add the documented
`#[expect(clippy::panic, reason = "test-harness guard; see attachment/picker.rs")]`), or replace the
panic with a `debug_assert!` plus a `std::process::abort` guard. Add a clippy job to CI so the deny
stays enforced.

---

### P2-3. Inbox room avatars are still gradient initials (known gap, confirmed)

**Repro:** live run, look at the sidebar; compare with message sender avatars.

**Expected:** the sidebar requests the same avatar blobs the message rows do
(`docs/port/parity-audit.md` “Live image fetch into bubbles, avatars, previews”, partial).

**Actual:** no media request is made for any sidebar row. In the first live run every `media:` line
appears **after** the first chat opens; the 24 visible inbox rows have no image element and no
`avatar` key. `inbox_row.rs:187` calls `chat_avatar(chat, 40.0, sk)`, which takes no `AppState` and
draws the initials gradient; `inbox_chrome.rs` favourites do the same. Message sender avatars and
the link preview image do load (52 px / 224 px), so the gap is the sidebar's `on_visible_rows` hook
and a state-aware avatar painter, exactly as the media report says.

**Evidence:** `live-inbox.json` (no avatar keys; 0 media lines before the first open), live run log
`logs/live-first.log`.

**Suspected file:** `crates/ui-rune/src/inbox_row.rs`, `inbox_chrome.rs` and
`crates/ui-rune/src/view/widgets.rs` (`chat_avatar`), wired to `media_live`'s avatar planner.

---

### P2-4. Start to first paint is not demonstrated under the 1 s budget

**Repro:** launch the live binary on a private headless sway, time from `exec` to the window
appearing in `swaymsg -t get_tree`; separately run `--first-pixels`.

**Expected:** `rune-port.md` §2: start to interactive < 1 s.

**Actual:** release window map **1,542–1,561 ms** (3 runs); debug **2,316–2,545 ms** (3 runs);
mock debug **2,275–2,284 ms** (2 runs) — so ~1.5 s of the release number is window/GPU/font start,
not the live session. Headless `--first-pixels` is much faster: release **160 ms** (state 25,
GPU init 41, frame 88) and debug **979 ms** (state 111, GPU init 138, frame 724). The user's own
debug run log reports **1,176 ms first frame with 520 ms of setup in `main` before `run`**, which
Rune attributes to blocking work in `AppState::new`/`main` and recommends moving to `on_ready`.

**Expected vs actual (budget):** < 1 s vs ≥ 1.54 s to a mapped release window on this host. The host
is a software compositor (`WLR_RENDERER=pixman`), so this is not a GPU-desktop verdict, but the
headless 160 ms and the user's 520 ms pre-`run` setup show that the live session/store path still
sits in front of the first frame.

**Evidence:** `launch-time.sh` output (archived in `/tmp/blqa/qa-r2/logs`), `--first-pixels`
markers above, user run log.

**Suspected files:** `crates/ui-rune/src/main.rs` / `app.rs` (`AppState::app` /
`LiveBackend::start` blocking before `run`), move session/store warm-up to `on_ready`; add a
first-paint measurement to the QA harness.

---

### P3-1. Six stringly element keys (new since round 1)

`rune-port.md` §3.2 / `lib.rs`: every key is a newtype; a typo is a silent no-op. Round 1's three
composer keys are fixed, but Batch B/E added six literals:

```text
crates/ui-rune/src/view/composer.rs:189   .key("composer-drop-hint")
crates/ui-rune/src/view/composer.rs:441   .key("staged-thumb")
crates/ui-rune/src/view/composer.rs:450   .key("staged-thumb")   (same literal twice)
crates/ui-rune/src/view/composer.rs:487   .key("staged-size")
crates/ui-rune/src/view/composer.rs:512   .key("staged-thumb")   (third time)
crates/ui-rune/src/timeline_bubble.rs:374 .key("upload-ring")
```

They are trace/identity keys today (no `layout_with`/`matched`/scroll lookup uses them), so the
risk is low; the duplicated `staged-thumb` literal is the one that could silently resolve to the
wrong element if a future branch mounts two variants.

**Suspected files:** `crates/ui-rune/src/view/composer.rs`,
`crates/ui-rune/src/timeline_bubble.rs`, `crates/ui-rune/src/keys.rs`.

---

### P3-2. Live read-only composer: caret drawn over the “Read-only account” placeholder

**Repro:** live run, default inbox snapshot; inspect the composer element and the pixels at its text
origin.

**Expected:** the parity audit claims “Read-only composer visually disabled” (done): the live
account should not put a caret in the field.

**Actual:** `AppState::new` sets `composer.focused = live_can_compose(&backend)` (false on a
read-only live build), but `input::poll` focuses `ComposerKey` unconditionally on the first frame.
The element tree therefore reports `composer.focused = true`, Rune draws the caret at
`x=414–415` (pixel scan of `live-first.png`: accent `(50,95,153)`), and the placeholder is drawn
under it because the *model* still says unfocused — “Read-only account” with a caret through the
“R”. The field is focusable and will accept local draft text; Send stays refused.

**Evidence:** `live-inbox.json` `composer.focused=true`; `shots/live-first.png` pixels at
(414..415, 760..784); `view/composer.rs:59-82`; `input.rs` boot focus.

**Suspected files:** `crates/ui-rune/src/input.rs` (only focus the composer when
`can_compose()`), `crates/ui-rune/src/view/composer.rs` (render a disabled card/placeholder while
focused on a read-only backend).

---

### P3-3. Network badge letters are below AA contrast on two brand colours

**Repro:** light or dark rail, read the SMS/WhatsApp badge glyphs (8–9 pt white on the brand fill).

**Expected:** a text label clears 4.5:1 at this size (the port already asserts AA for `faint`).

**Actual:** white on the badge fills is **SMS 2.75:1**, **WhatsApp 2.84:1**, Signal 4.03:1,
Telegram 4.28:1, Discord 4.29:1. SMS and WhatsApp are visibly weak; the same in both palettes
(the fills come from the network brand, not the theme).

**Suspected files:** `crates/ui-rune/src/inbox_chrome.rs` (`badge_pt` / the network badge painter)
and the brand colours in `crates/ui-rune/src/theme.rs`; use a darker ink on light brand fills or
darken the fills.

---

## Probe-by-probe results

| # | Probe | Result | Evidence |
|---|---|---|---|
| 1 | `rune-inbox-1000` (mock) | **pass** | `tests/inbox.rs` green in the 441-test run; light/dark trees; compact 400 two pages |
| 2 | `rune-timeline-rich` (mock) | **pass** | timeline/menu tests green; menu/reaction/reactors trees |
| 3 | `rune-emoji-attached` (mock) | **pass** | reaction picker 272×181 in-window at 400 and 1000; shortcode at 400/500/700 hugs the caret |
| 4 | `rune-breakpoint-sweep` (mock) | **pass** | 400 compact: inbox root has `chat-list`, no `conversation`; chat page has `conversation` + `compact-back`, no sidebar |
| 5 | `rune-layer-escape` (mock) | **pass** | one Escape closes message menu, reaction picker, who-reacted, source sheet, lightbox, attach menu; a staged row drops on one Escape when the key lands after boot |
| 6 | `rune-settings-store` (mock) | **pass** | `tests/settings.rs` green in the 441-test run |
| 7 | `rune-live-inbox` (live) | **pass** | 246 warm rows in 466 ms (debug); 24 visible rows; order pinned-first (see below); 0 id leaks; 0 empty previews |
| 8 | `rune-live-media` (live) | **pass** | 3 bubble pictures, sender avatars, one `og:image` (139 KB, 224 px); 6 switch cancellations, 0 failures; first picture 461–822 ms (debug) |
| 9 | `rune-live-switch-soak` (live) | **pass, except RSS** | 12 opens: 0 supersedes, 0 repairs, 0 panics; latency below; RSS P1-1 |
| 10 | `rune-live-send` | **skipped** | user-only by rule |

### Live probe 7 — inbox order, names, previews

- **Order:** `bl inbox-report --sample 40 --json` vs the 24 mounted rows: mapping was
  `[4,0,1,2,3,5,…,23]` — exactly the pinned room first, then the report's descending order.
  **24/24 match.**
- **Names/previews:** 0 rows with an empty name; 0 previews containing a UUID, `@user:server` or
  raw room id; 3 group previews carry the sender prefix (`Name: …`), which is expected for groups.
  Nothing leaked into this report.
- **Networks:** visible rows were SMS 18, Signal 3, WhatsApp 2, one local/other. The 12-chat run
  additionally opened Telegram and Discord through the rail filters, so all five bridged networks
  were reached.
- **Avatars:** known gap confirmed — P2-3.

### Live probe 8 — media

In the 12-chat run: `a553d019` 512 KB and two more 720 px bubble pictures, six 52 px sender
avatars, and an `og:image` 139,171 bytes / 224 px; six in-flight fetches were cancelled on chat
switch with 0 orphaned requests and 0 `failed` lines. One room's picture painted **461 ms** after
the open, another **687/822 ms** (debug). No sticker or HEIC event occurred in the opened rooms;
the Lottie/HEIC paths remain as documented in `rune-live-media.md`.

### Live probe 9 — switch soak and reactions

- **Opens:** debug 12: p50 **62.0 ms**, p95 **131.7 ms**, max 188.2 ms.
  Release 10: p50 **13.3 ms**, p95 **19.1 ms**, max 19.8 ms.
  Release 12: p50 **16.0 ms**, p95 **20.9 ms**, max 23.4 ms.
- **Stale tail:** 12/12 `tail check` lines had cache == server; **0 repairs**, 0 “superseded”
  lines, 0 panics, no `timeline failed` notices.
- **Reactions:** two of the eight individually opened rooms had chips (14 and 17 variants). Hovering
  a chip mounted the who-reacted panel with **1 row holding a real display name** — not “You + N”.
  (The name is not quoted here; the local tree is in `/tmp/blqa/qa-r2/live-reactors.json.out`.)
- **Typing:** no remote typist was seen in any opened room. The receive path is
  code/test-covered (`timeline_typing.rs`, `tests/timeline_menu.rs`, `typing-motion.jsonl`) but
  **not observed live** this round.
- **Read ticks:** own read messages draw `✓✓` white; sent/delivered draw 72 % white (P2-1 fixed).

## Metrics

| Metric | Value | Budget / verdict |
|---|---|---|
| Tests (`ui-model` + `rune`, mock) | **441 passed / 0 failed / 0 ignored** (28 test binaries) | green |
| Goldens re-rendered | **118 / 118 byte-identical**, 0 differ | green (round-1 P1-3) |
| Live session → 246 warm rows | 466 ms (debug) | — |
| Live open, release 10 chats | p50 13.3 / p95 19.1 ms | < 0.3 s target: pass |
| Live open, debug 12 chats | p50 62.0 / p95 131.7 ms | pass |
| RSS idle, release window | 228.6 MiB after 60 s rest | ≤ 250: pass |
| RSS after 10 chats, release | **255.6 MiB** plateau | ≤ 250: **fail (P1-1)** |
| RSS after 12 chats, release | 260.0 MiB | — |
| RSS after 12 chats, debug | 326.0 MiB | debug reference |
| Idle CPU, release live, 60 s rest | **1 ms = 0.000 %**, **0** frame commits | 0: pass |
| Idle CPU, 20 s tail after scroll | **0 ms = 0.000 %**, **0** commits | 0: pass |
| Idle CPU, mock, 60 s rest | 0 ms = 0.000 %, 0 commits | 0: pass |
| Scroll, release inbox 8 s | 98 commits = **12.2 fps**, 0.55 % CPU | 60 fps: **unverified** (pixman + `WAYLAND_DEBUG`) |
| Scroll, debug timeline 8 s | 98 commits = 12.2 fps, 0.82 % CPU | not a product number |
| First pixels, release headless | 160 ms (state 25, GPU 41, frame 88) | < 1 s: pass |
| First pixels, debug headless | 979 ms (state 111, GPU 138, frame 724) | reference |
| Window map, release live | 1,542–1,561 ms | < 1 s: **at risk** (P2-4) |
| Window map, debug live / mock | 2,316–2,545 / 2,275–2,284 ms | host/software reference |
| Clippy (`--lib`, crate lints) | **exit 101** (picker `panic!`) | **fail (P2-2)** |
| Read-only / pin / text-input gates | OK / OK / OK | green |

### Idle CPU and frame cadence (real compositor)

Private `sway` (`WLR_BACKENDS=headless`, own `XDG_RUNTIME_DIR`, private D-Bus with no serviced
directories, `GDK_DEBUG=no-portals`, `WLR_RENDERER=pixman`), `pointerd` for the wheel, app as the
only window. No process inherited the user's `WAYLAND_DISPLAY`/`XDG_RUNTIME_DIR`; every sway, dbus
and pointerd process was reaped (`pgrep` empty afterwards).

- rest 60 s: **1 ms** of CPU, **0** `wl_surface.commit`s — the waker path really sleeps;
- scroll: 98 commits in 8 s (12.2 fps) with `WAYLAND_DEBUG` on; the app's own headless run reports
  60 fps, but the compositor run is software-rendered and logging, so **60 fps is not verified**;
- tail 20 s after the scroll: **0 ms**, **0** commits — springs settle and the window stops drawing.

## Beyond the list

- **Light palette sweep:** all 90 scenes rendered at 1000×800 light; every textbox reports
  `#1a1c1fff` (composer, switcher, find, search, both wizard fields). No white-on-white text found.
  The only sub-AA text is the network badge glyphs (P3-3). The rail logo is white on the blue accent
  tile (~3.4:1, 15 pt/750 weight = large text, passes).
- **Compact 400:** two-page stack verified: inbox root (`chat-list`, no `conversation`) with the
  rail; chat page covers it (`conversation`, `compact-back`, no sidebar); the reaction picker is
  272×181 at `[95,34.5]` and the staged attachment row at `[63,702,44,32]`, both inside 400×800.
- **Attachments:** the fake picker stages from `composer-attach` → `attach-option-0`; the staged row
  shows a 44×32 thumbnail and `Photo · 9.3 kB` / `File · 110 B`; no `zenity`, `kdialog` or portal
  process was spawned by any run (the six portal PIDs on the host predate the pass, 22:10).
- **Menus:** message menu has Reply / React more / Copy text / View source (other people's messages;
  the “mine” scene adds edit/delete); reaction picker has 6 quick + the full grid; who-reacted lists
  “You”, “Maya”, “Tom” in the fixture and a real display name live.
- **Escape:** one press closes each of message menu, reaction picker, who-reacted, source sheet,
  lightbox, attach menu; a staged row drops on one press. *Harness caveat:* key events placed
  before the first frame are dropped, so early-script Escape probes need `t ≥ 2 s`; this is a
  tooling artifact, not a product bug.
- **Static scan:** no `.unwrap()`/`.expect(`/`panic!`/`RefCell`/`borrow_mut` in non-test code except
  the intentional `panic!` in `picker.rs` (P2-2); no stringly `layout_with`/`matched`/scroll lookups;
  remaining literal keys are P3-1. `rg 'TODO|FIXME|HACK'` empty.
- **Mock RSS (compositor window, debug):** 285 MiB at rest; the offscreen mock run peaks at
  129.2 MiB. The window/compositor path, not the fixture, dominates; the mock budget is normally
  measured offscreen, so this is not compared to 150 MB.

## Not run / unverified

- **Live typing display:** no remote typist during the window; code and tests only.
- **60 fps scroll in a window:** 12.2 fps under pixman + `WAYLAND_DEBUG`; needs a GPU compositor and
  a frame counter that does not itself log every commit.
- **Live Lottie sticker / HEIC / voice / video:** no sample in the opened rooms; see
  `rune-live-media.md` and Batch C.
- **Startup < 1 s on a GPU desktop:** the software host maps at 1.55 s; the user's debug log is
  1.18 s first frame / 520 ms pre-`run`. Needs a paint timestamp on the real compositor.
- **macOS:** not runnable here (P10 cross-check only).
- **Live-send:** user-only by rule; not run.

## Suggested fix batches (non-overlapping files)

1. **Batch R — live RSS (P1-1).** `crates/ui-model/src/live.rs`: drop the superseded room's
   `Timeline`, event-cache window and per-room maps on `request_chat`; measure 10 opens in release
   offscreen and in a window. No shared view files.
2. **Batch H — paint-only hover (P2-1).** `crates/ui-rune/src/inbox_row.rs` (`on_hover_change` →
   `El::hover`/`hover_group`/`Tx::live_only`), `crates/ui-rune/src/app.rs` (remove `HoverRow` if it
   is no longer read), `crates/ui-rune/tests/inbox.rs` (assert the hover paint, not the state).
3. **Batch K — keep the lint gate green (P2-2).** `crates/ui-rune/src/attachment/picker.rs`
   (`#[expect(clippy::panic, …)]` on `refuse_in_tests`), plus a clippy job in
   `.github/workflows/ui-rune.yml`.
4. **Batch S — move startup work off the first frame (P2-4).** `crates/ui-rune/src/main.rs` /
   `app.rs`: defer session/store warm-up to `on_ready`; add a first-paint marker to the QA harness.
5. **Batch V — visual nits (P3-2, P3-3).** `crates/ui-rune/src/input.rs` + `view/composer.rs`
   (read-only focus/placeholder), `inbox_chrome.rs`/`theme.rs` (badge ink/fill contrast).
6. **Batch N — typed keys (P3-1).** `view/composer.rs`, `timeline_bubble.rs`, `keys.rs`: add
   `ComposerDropHintKey`, `StagedThumbKey`, `StagedSizeKey`, `UploadRingKey` and use them; assert
   they resolve in `tests/keys.rs`.
7. **Batch A — inbox avatars (P2-3, with the media owner).** `inbox_row.rs`, `inbox_chrome.rs`,
   `view/widgets.rs`: a state-aware `chat_avatar` plus an `on_visible_rows` request hook, using
   `media_live`'s existing avatar planner and de-dup.

---

Local artefacts (not committed): `/tmp/blqa/qa-r2/{shots,trees,logs,rss-*.csv}`. No live screenshots,
names, bodies or room/event ids are in this report.
