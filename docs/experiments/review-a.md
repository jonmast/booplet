# Bake-off review — reviewer A

> **History (2026-11-15 bake-off review).** The reviewed SHAs predate the 2026-11-16 history
> rewrite and are not in this repo (the bake-off code survives on the `exp/<tk>-bake` branches);
> `scripts/qa-measure.sh`, `/tmp/rune-bake` and the cited logs are gone. The brief
> (`BAKEOFF.md`) and the review rubric (`REVIEW.md`) were deleted on 2026-11-22; read them with
> `git log --all -- docs/experiments/BAKEOFF.md docs/experiments/REVIEW.md`. Outcome: Rune,
> ADR 0001 ([docs/decisions/ui-toolkit.md](../decisions/ui-toolkit.md)).

*Independent review of the UI-toolkit bake-off against the review rubric `REVIEW.md` (incl. the new
**agent feedback loop** criterion), the brief `BAKEOFF.md` (both deleted, see above), `PLAN.md` and
`docs/archive/2026-11-15-overnight-log.md`. Branch tips reviewed: Rune `76d50dc`, Freya `e626c52`, Iced `b23c3e1`,
Slint `3a16ac8` (+ uncommitted WIP, no report).*

I did not read the scores first and then look for support: every number below was checked against
code, committed screenshots/videos, leftover logs in `/tmp`, and — where the claim was about the
toolkit rather than the slice — the toolkit's own source (crates.io tarballs and the pinned Rune
checkout). Where I could not check, it says so.

**Method limits.** Nothing was rebuilt (8.3 GB free, 29 GB shared `target`). The release binaries for
all three finalists were deleted after measuring, as the brief requires, so release RSS/startup can
only be sanity-checked against committed logs and leftover artifacts; the Rune bench log and the
raw `/tmp/rune-bake` artifacts survived and I used them. I did not run any GUI.

---

## 1. Verification ledger

✓ = confirmed at source/artifact · ✗ = contradicted or wrong number · ? = plausible, not verifiable
now · ! = caveat that changes how the number should be read.

### Rune (`exp/rune-bake`)

| Claim | Verdict | Evidence |
|---|---|---|
| 0 `RefCell`/`Rc`/`Mutex`/`unsafe`; 0 `unwrap`/`expect`/`panic!` in shipping code | ✓ | `grep` over `crates/xui/src`: the only `expect` is `main.rs:534` inside `#[cfg(test)]`, the only `unwrap` is in a `cfg(test)` mock assertion. Handlers are `FnOnce` values taking `&mut State` (`view.rs:316`, `view.rs:808`); no interior mutability anywhere. |
| 3,053-event soak script | ✓ | `crates/xui/scripts/soak.json` parses to exactly 3,053 events. |
| 160-step scroll 65.7 → 118.0 MB, 3.561 s | ✓ | `/tmp/rune-bake/bench.log` — same numbers to the digit. |
| Animation set actually animates | ✓ | `rune-demo.webm` is 13.8 s / 1650×1140 / 60 fps; sampled frames show blur-backdrop palette, the photo mid-`matched` flight into the lightbox, back-pagination with an "older messages" chip, chat switches, send. Not staged stills. |
| ~1 line per motion; hover/press animated | ✓ | 34 `Transition::`/`motion::`/`press_scale`/`hover` sites in 936-line `view.rs`. Hover/press colour is committed through the same spring track pipeline as everything else (`rune/src/runtime/commit/apply.rs:613-614`), so hover fades without app code. |
| "Composer in a real window: auto-grow to two lines, Enter sends, Ctrl+Z, Ctrl+V" | ✗ | `composer.png`, `composer-selected.png`, `composer-sent.png` are **byte-identical** (md5 `3677e99…`). The visible text is `line oneline two done` on **one** line: Shift+Return inserted no newline, Ctrl+A produced no selection, and the "sent" shot is the pre-send shot. This is the same harness defect the report documents elsewhere ("modifier chords from `wtype` did not reach the app"). Gate 2's *composer* half is unverified; its *static selection* half is solid (real drag + real copy asserted against a `MemoryClipboard`). |
| 0.21 s map / 100 MB / 0.00 % idle | ? | No log committed, release binary deleted. Plausible (instrumented run reports at-rest frames = none). **!** measured by `scripts/qa-measure.sh`, which sets `WLR_RENDERER=gles2`, while Freya and Iced measured under Vulkan — not strictly the "same harness". |
| 600 s soak, 0 panics | ? | Log not committed; script and 3,053 events are real; every other Rune artifact I could check matched its report exactly. |
| Screenshots at 1.57 are crisp | ! | True, but they are the app's **own offscreen renderer** (`--snap`), not a compositor capture; the report admits compositor-side fractional scaling was never confirmed. |

### Freya (`exp/freya-bake`)

| Claim | Verdict | Evidence |
|---|---|---|
| 0 `unwrap`/`expect`/`panic!`/`RefCell`/`Rc` | ✓ | `grep` over `crates/ui-freya/src` (incl. bins): none. |
| 24 `write()` sites | ✓ | exactly 24. (Report's "23 `read()`/`peek()`" is 36 — harmless undercount.) |
| Emoji pass incl. VS16 needs a run splitter | ✓ | `freya-vs16-48.png`: `❤️ ✈️ ☎️` colour, `☺️` monochrome outline — the workaround is genuinely required. `src/emojis.rs` is 118 lines (the report says "forty" in the TL;DR, "60-line" in the summary). |
| Every brief animation implemented | ✗ | No sidebar-width animation (layout switches instantly — §6 of the report admits it), no list insert/remove choreography. Both are named items in the brief (`BAKEOFF.md`, deleted). |
| Reaction "spring-ish overshoot" | ✗ | `main.rs:867-874`: `AnimNum::new(1.0, 1.55).time(120)` one-way, and `scale` is only applied while `pop_scale > 1.001` (`main.rs:1441-1442`) — it grows then **snaps** back; no settle. Same for the unread pill (Back on the start). |
| 400 px compact fits | ✓ / ! | Fits, but `freya-compact.png` shows incoming avatars clipped by the left window edge and reaction chips overflowing the bubble bounds. |
| Video captures ~13 fps | ✗ | The committed mp4 is 52 frames / 9.95 s ≈ **5.2 fps**. It proves transitions happen, not pacing (report's own caveat is right, its number is not). |
| 0.15 s / 96 MB / 0.07 % / flat scroll | ? | No logs, release binary deleted. Plausible. **!** soak "48 MB steady" vs 96 MB idle is unexplained; the soak ends after a breakpoint resize, i.e. likely in compact mode, not "allocator returned timeline buffers". |
| One maintainer | ? | Consistent with GitHub (3.4k stars, 46 open issues, daily pushes) but not verified. |

### Iced (`exp/iced-bake`)

| Claim | Verdict | Evidence |
|---|---|---|
| 0 `RefCell`/`Rc`, one `expect`, no stringly properties | ✓ | `app.rs:168` is the only `expect`; 5 `HashMap<String,_>` data maps; Elm loop verified (`update(&mut State, Message) -> Task`, `view(&State)`). |
| Selection = read-only `text_editor` per bubble | ✓ | `app.rs:409-416` applies every action except edits; `app.rs:1101-1115` styles it transparent. The mechanism is real. Drag-select is correctly *not* claimed. |
| 45 `fade()` sites because there is no subtree opacity | ✓ | 45 in `app.rs` (+20 theme, +10 widgets). Only the `float` overlay has a `Transformation` in iced 0.14 (`iced_widget-0.14.2/src/float.rs:229`) — a reusable fade/slide primitive for a subtree **cannot** be written; the per-site alpha threading is structural. |
| Animation evidence | ✗ | `anim-send-3..8.png` are byte-identical, `anim-palette-1..3.png` identical, `phase-2/3` and `4/5` identical. The sheet shows an appended message, not an entry animation. |
| "60 fps, p50 16.00 ms, 0 dropped frames" | ✗ | Self-contradictory with its own next row (~104–113 animation updates/s over the same 900 ms loop; 1,041 ticks/10 s): a 16 ms p50 implies ≤62.5/s. The figure is the *timer interval*, not presentation — iced exposes no present timestamps. |
| 0.43 s / 107 MB / 29.9 MB / 0.00 % idle | ? | No logs, release artifacts deleted. Plausible. |
| No a11y in 0.14 | ✓ | PR #1849 is **open, draft, `mergeable_state: dirty`**, milestone 0.15 (GitHub API). The survey's "AccessKit merged" is wrong; the report is right. |
| Polished 400 px / palette | ✗ | `slice-07-compact400.png`: network badges collide with the header and clip; outgoing bubble alignment is inconsistent. `palette-filtered.png`: the "All" filter chip's label is missing. Typed Elm prevents crashes, not layout defects. |

### Slint, GPUI

* **Slint: unscored** — no `REPORT.md` at review time (only `NOTES.md`), slice is uncommitted WIP
  (`crates/ui-slint`, 993 lines of `.slint`, `animate width { easing: spring }` already in place).
  Per the brief, "score it if present". Its emoji gate currently passes only by bundling
  `Twemoji.Mozilla.ttf` (COLR) app-wide — an attribution/licence obligation and a different emoji
  art set from the system Noto; default femtovg font selection fails, software renderer fails, Skia
  untested.
* **GPUI: not scored.** The earlier report is honest and the survey excludes it; independently it
  fails two required gates (no selectable static text; VS16 monochrome). Its perf is fine.
* Minor accuracy note across reports: the GTK baseline is quoted as 8,073 UI lines (Rune) and 12,694
  (Freya); at the three branch tips it is 8,073 / 14,066 / 13,113 Rust + 1,828 / 2,473 / 2,308 CSS.
  Each report compares against the `main` it forked from. No score impact.

---

## 2. Agent verifiability (new criterion) — what each toolkit actually ships

The user's condition: an agent must be able to (a) drive the UI headless/in-process, (b) render
frame N at time t to PNG, (c) assert interpolated values, (d) reuse a small set of tested primitives.
I checked this in toolkit source, not in the reports.

| Capability | Rune | Freya | Iced 0.14 |
|---|---|---|---|
| In-process headless driver | `Runtime::new(state, view, size, Env::new(headless, scale))`, `frame(dt)`, `set_viewport`, `presented(key)` → rect, `pointer_*`, `key`, `selected_text`, `use_clipboard` — **used by its own gate test** | `freya_testing::TestingRunner` (0.5.2): headless, `find`/`find_many` + `TestingNode::layout()/is_visible()`, click/move/scroll/key/type, accessibility tree | `iced_test::Simulator` (0.14.0): `find`/`click`/`typewrite`/`simulate`, `into_messages()` |
| Injected / virtual clock | **yes**: `frame(dt)` is virtual; CLI `--at SECONDS` (and `--at mark:NAME+0.5`), `--frames N --fps 60 --start S` | **no**: `poll(step,duration)` sleeps real time and `index += elapsed` from `Instant::now()`; `AnimationClock` is a *speed* multiplier (0.05–5×, disable) | **no**: `snapshot()` calls `RedrawRequested(Instant::now())` |
| Frame-at-t → PNG | **yes, first-class**: `--snap out.png --at t` (offscreen, no window), `--frames/--fps/--start/--out DIR`, `--strip out.png --crop … --every K` contact sheets | partial: `render()`/`render_to_file()` → Skia PNG after `poll_n` (wall-clock timing) | partial: `Simulator::snapshot(&theme)` → RGBA → `matches_image()`/`matches_hash()` golden PNG (auto-writes the golden on first run), headless GPU, scale 2 |
| Assert animated values | **yes**: `--trace out.jsonl` is a per-frame *motion lint* (rects, opacity, the tracks sampled, **why** it was animating); `--tree out.json` has animated values; `presented()` gives real rects in-process | pixels + layout rects only (no opacity/introspection of `AnimNum`) | **yes at value level**: `Animation<T>::interpolate_with(f, at)`, `is_animating(at)`, `remaining(at)` are pure functions of `at` — deterministic unit tests with no injection needed |
| Reusable tested primitives | `transition`/`motion` tokens/`press_scale`/`hover`/`matched` — 1–3 lines/site, 34 sites | `use_animation` + `AnimNum`/`AnimColor` + `Function`/`Ease` — 10–20 lines/site | none possible for subtrees: 6 motions need ~95 lines of machinery **plus** 45 alpha sites; `times::every` even needs the non-default `tokio` feature |
| What the bake-off actually used | in-process test + `--script`/`--video`/`--snap`/soak | compositor + `grim` at ~5 fps only | compositor + `grim`; **no** `iced_test`, no goldens |

**Conclusion for the new criterion.** Rune wins it outright: it is the only toolkit where an agent can
say "render t=0.15 s, assert the bubble is at opacity 0.62 and offset 4.1 px, and that no track
jumped" from a JSON trace, and then tile the frames into one PNG without a compositor. Iced is second
and, importantly, **passes the user's condition**: its interpolation is a pure function of time and
`iced_test` gives golden-PNG comparison. Freya is third *in capability* (no time injection, no
`value_at`) and also has the weakest *evidence* here, because the bake-off ignored `freya-testing`
entirely.

**Slint would likely score 9–10 on this column if it reported**: `i-slint-backend-testing` 1.18.1 has
`init_no_event_loop`, `init_integration_test_with_mock_time`, **`mock_elapsed_time`**, click/key
injection, element search by id/type/accessible role, and a `mcp` feature/server; plus a software
renderer that draws to a buffer. The new criterion therefore *favours the unscored candidate* — see
§6.

---

## 3. Animation code, per motion (the brief's question)

| | Code per motion | Cost of "bling everywhere" |
|---|---|---|
| Rune | 1–3 lines (`Transition::… .motion(tok::motion::POP)`, `.press_scale(0.9)`, `.matched(key)`); springs and hover are renderer-owned, no per-frame code and no view re-run | ~34 one-liners for 10 motions. Choreography lives in a token module (`tok::motion`). Verified best-looking in screenshots/video. |
| Freya | ~10–20 lines per motion: hook + `AnimNum`/`AnimColor` + `Function`/`Ease` + `.get().value()`, and the view must be a `Component` or hooks land in the parent scope | ~170 lines for 7 motions, plus component wrappers. No springs, no layout animation (sidebar snaps), no list choreography. |
| Iced | 6 motions: 6 `Animation` fields + 3 `HashMap<String, Animation>` + ~30-line `Tick` arm + ~8-line subscription + 45 `fade()` call sites | ~95 lines of machinery, and every new animated colour must be remembered. No subtree opacity/transform, so no helper can remove that; a continuous full-window overlay costs ~1 core. |
| Slint (unscored) | 1–2 declarative lines (`animate width { duration: 260ms; easing: spring }`) incl. **layout** properties | cheapest in the field by inspection, but no gates/metrics to prove it. |

---

## 4. Capability risks and the workaround each needs

**Rune**
- No releases/tags/semver, 24-day-old repo, five `[patch.crates-io]` entries that must track the
  same rev from the workspace root (verified in `Cargo.toml:58-63`). Workaround: pin + **vendor a
  fork**; a bump is a 40-hex string with a 3.2k-line unreleased changelog.
- No scrollbar widget (`grep` finds no `scrollbar` API, only an a11y role string) and the slice has
  no PageUp/Down/Home/End timeline keys (`main.rs:216-278`). Workaround: build a scrollbar and add
  keybindings in the port (a week, but it is a real usability gap for a message list).
- Silent string keys: 25 `key()` sites + `Cx::layout("root")` + `scroll_to_bottom("timeline")` +
  `matched("photo-…")`; a typo does nothing. `id_index()` returns **0** on a miss (`view.rs:321`),
  i.e. a wrong-chat bug instead of a panic. Workaround: newtype keys + debug key-existence pass +
  lint instead of index access.
- Runtime-only layout: `El` builder constraints are not checked; the 400 px overflow compiled. No
  scrollbar/context-menu/tooltip widgets. Workaround: snapshot CI (cheap with `--snap`).
- No HTTP/GStreamer; `Image`/`Pixels`/`Player` exist but voice/video/thumbs are bespoke.
- IME incomplete — **not a requirement** (LatAm-only/Latin per the brief), so I do not price it in;
  the report over-weights it.
- a11y = AccessKit lazy tree; not re-tested with Orca.

**Freya**
- Needs the emoji run splitter: 118 lines, range-based (`0x2600..=0x27BF`, `0x2190..=0x21FF`,
  `0x25A0..=0x25FF`), so non-emoji `← → ✓ ✂` in a message get the colour-emoji family — visually
  wrong even though it is not tofu. A vendorable ~50-line UTS-#51 table would fix it.
- **`SelectableText` swallows presses nested in the same bubble** (their §6.5) — any pressable
  widget inside message text (links, mentions, code-copy) must be moved outside or hit-tested
  manually. For a messenger this is the biggest capability risk of the three.
- No springs, no layout animation, no list insert/remove. Workaround: vendor the animation step or
  hand-roll; the layout animation is the one the user will notice (sidebar collapse).
- `write()`-while-borrowed and hook-order are runtime panics; the slice itself mutates state during
  render (`main.rs:815-820`). Discipline-only.
- Skia comes as a downloaded prebuilt (18 MB tarball, not pinned); macOS has no menus/.app story.
- `rfd` is pulled into every binary through `freya-winit`.

**Iced**
- VS16 needs a **vendored 15-line cosmic-text patch** (verified in the report's diff form; upstream
  issue still open) — acceptable, but it is a permanent patch until upstream ships.
- No subtree opacity/transform ⇒ 45 alpha sites; no springs/transitions; enter-animation CPU for a
  full-window surface is ~1 core.
- No virtual list (hand-rolled windowing + spacer padding, verified), no a11y at all in 0.14 (PR open
  and dirty), no video/GIF widget, no native menus on macOS.
- Selection needs an editor per bubble; Enter and Shift+Enter are indistinguishable in the action
  stream, and custom `key_binding` **replaces** the defaults.
- Widget IDs (`scrollable::Id`, `text_editor::Id`) are strings; a typo is a silent no-op.

---

## 5. Weighted scoring

Weights follow the user's order, with **agent verifiability inserted just below crash-safety** as
instructed: crash-safety 30, agent verifiability 22, bling 18, performance 12, emoji+selection 8,
macOS 5, maturity 5.

| Criterion (weight) | Rune | Freya | Iced | One-line justification |
|---|---|---|---|---|
| Crash-safety "if it compiles it works" (30 %) | **6** | **5.5** | **9** | Rune: no interior mutability, no `unsafe`, typed props, 0 unwraps in shipping code — but string keys/index/layout fail silently and the framework itself is 24 days old. Freya: typed builders and 0 unwraps, yet hook-order and borrow panics are runtime, and the slice mutates during render. Iced: the only structural answer — `&mut State`, no callbacks, no `RefCell`/`Rc` in app code, compiler-checked styles/messages. |
| **Agent verifiability** (22 %) | **10** | **7** | **7.5** | Rune: virtual-time `--snap --at`, frame dumps + `--strip` sheets, `--trace` per-frame rects/opacity with reasons, in-process `Runtime` used by its own test. Freya: excellent headless runner + PNG + layout queries, but wall-clock only, no `value_at`, and the bake-off never used it. Iced: golden-PNG simulator + pure `interpolate_with(at)`, but no clock injection and no reusable primitive (no subtree opacity). |
| Bling / animation (18 %) | **10** | **7** | **4** | Rune: springs, presence, layout edges, `matched` flight, backdrop blur — best-looking artifacts, 1–3 lines per motion. Freya: real tweens/overshoot/gradients, but no springs, no list or layout animation (sidebar snaps), and clipped bubbles at 400 px. Iced: every animation hand-written and 45 alpha sites, no subtree transform, and the artifacts cannot show a single transition. |
| Performance (12 %) | **8.5** | **8** | **7** | Rune: 0.21 s / 100 MB / 0.00 % idle / +18 MB under scroll — best overall, `gles2`-composited caveat. Freya: 0.15 s / 96 MB / 37.5 MB / flat scroll, but 0.07 % idle and no pacing data. Iced: 0.43 s startup (2–3× slower), 107 MB, 29.9 MB, 0 % idle, bounded scroll, ~1 core for a full-window overlay. |
| Colour emoji + selection (8 %) | **9.5** | **9** | **7** | Rune: everything colour incl. VS16 with no patch; selection proven by a real in-process drag+copy (not `wl-paste`). Freya: same result natively with a real `wl-paste` proof, at the cost of a 118-line splitter that misclassifies some text symbols. Iced: needs a vendored patch + editor-per-bubble; drag unverified; Enter/Shift+Enter ambiguous. |
| macOS (5 %) | **4** | **5** | **6** | Rune: documented `rune-mac`/Metal/`scripts/mac-app`, unbuilt, moving target. Freya: Metal Skia prebuilt exists, winit, but no menus/.app. Iced: pure Rust + wgpu/Metal/Cmd shortcuts, no menus, bundling DIY. All three unverified; low confidence either way. |
| Maturity / churn (5 %) | **2** | **5.5** | **7** | Rune: no tags, no releases, 24 days old, five matched revs, commit hourly — the user waived this. Freya: 0.5.2, one maintainer, 0.x churn. Iced: real 0.14 release, 32k stars, COSMIC. |
| **Weighted total** | **7.88** | **6.66** | **7.12** | |

### Ranked

1. **Rune — 7.9** (recommended)
2. Iced — 7.1
3. Freya — 6.7
4. Slint — not scored (no report)

### Sensitivity (stated because the top two are close)

- Crash-safety at 30 % plus verifiability at 22 %: Rune 7.88, Iced 7.12.
- Raise crash-safety to **≈42 %** (holding verifiability at 22 %, scaling the rest) and Iced ties
  Rune; at 45 % Iced leads. So **if "if it compiles it works" is meant to be ~half the decision, pick
  Iced instead.** I did not read priority #1 that absolutely, because the user also ranked bling
  second and explicitly wants the app to "pop", and because Verifiability (which Iced is good at) now
  favours Rune anyway.
- Treat Rune's contradicted composer claims as a *capability* failure rather than a harness artifact
  and its emoji/selection score falls to 8.5 → total 7.8. Still first. It is not decisive.
- If Slint's report lands with gates passing, it plausibly scores verifiability 9–10, bling 7–8,
  crash 7 (compiled property names) — i.e. it could take second, maybe first. Its emoji workaround
  (bundled Twemoji) and `Rc<RefCell>` model risk are the counterweights.

### Why not Iced (the honest case against my own winner)

The user said they would accept hand-written animations for crash-safety *if agents can verify them*.
Iced meets that condition, and it is the only candidate where all three GTK crash classes are
structurally unreachable. I still do not recommend it because (a) its polish ceiling is structural,
not a matter of effort: no subtree opacity/transform means 45 alpha sites for six animations and no
reusable primitive, so "bling everywhere" stays expensive forever; (b) its artifacts show the least
polished UI of the three even in a slice built by a careful agent, with visible layout defects; (c)
it is 2–3× slower to start and consumes ~a core for a full-window overlay; (d) it has **no a11y at
all** in 0.14 (PR open, draft, dirty) and no virtual list. Iced is the right pick if crash-safety
outranks polish; the brief says it does not.

---

## 6. Winner: Rune

It wins the top two weighted criteria (crash-safety at 6 is close to Freya's 5.5 and behind Iced's 9;
verifiability is 10 vs 7/7.5), and it is the only candidate that is simultaneously best at bling and
best at performance. Its costs are real and concentrated in one place: an unreleased upstream.

The decision is only safe if the "compiles ⇒ works" gap left by string keys/layout is closed
mechanically, which is also exactly what the new agent-feedback criterion asks for.

### Top 3 risks and mitigations

1. **Upstream churn / build breakage.** No tags or releases; HEAD is 12 h ahead of the pin already
   (`9587433` vs `2c4cf4d`); five `[patch.crates-io]` entries must move together; every bump is
   discovered by compiling.
   *Mitigation:* vendor a fork at the pin (in-repo `vendor/rune` or our own GitHub fork) so
   `cargo build --locked` never depends on `anomalyco` history; CI job that builds from a clean
   cache nightly; a written bump checklist whose regression gate is the golden snapshot suite (§2);
   upstream issues for the two harness bugs found (tap swallowed after a commit; modifier chords
   over `zwp_virtual_keyboard_v1`) since they will bite our QA automation; keep the GTK crate
   building until parity.

2. **Silent runtime failures — the remaining hole in "if it compiles, it works".** 25 string keys,
   `id_index()` → 0 on a miss, un-checked layout constraints, index-held invariants, and a
   framework whose internals are the youngest code in the field.
   *Mitigation (mechanical, not discipline):* newtype every key (`RowKey`/`ScrollKey`/`MatchedKey`)
   with `From<…Id>`, forbid raw `&str` in those positions by clippy lint; a debug-only pass that
   walks the tree and asserts every key read via `Cx::layout`/`scroll_*`/`matched` exists (Rune's
   `--tree` makes this a test, not a feature); return `Option` instead of 0 from lookups;
   `#![deny(clippy::indexing_slicing)]` in the UI crate; **golden snapshots at 400/640/980/1340 px ×
   1.0/1.25/1.5/2.0** (free with `--snap`, offscreen) plus `--trace` motion-lint in CI (assert
   opacity/offset monotonic, no jumps > N px/frame, every animated key declared) — this is the
   "agent feedback loop" the user just asked for, and it costs one CI job.

3. **Everything outside the slice is unproven.** The slice is 1,000 mock chats and three photos; the
   real app is 245 joined rooms with media, live sync, voice/video, a11y, a scrollbar, and macOS.
   Fractional scaling was never confirmed through a compositor (screenshots are self-rendered).
   *Mitigation:* a one-week port spike on the **read-only live account** with the perf budgets as
   pass/fail (idle ≤150 MB, 0 % idle CPU, <1 s to interactive, 60 fps inbox scroll at 1,000 rows);
   build scrollbar + PageUp/Down/Home/End and run Orca before calling it a daily driver; build
   macOS on the user's Mac *before* the "planned second platform" claim is repeated; ship the
   `LD_LIBRARY_PATH`/fontconfig workaround in the flake and `.desktop` so packaging cannot regress
   it.

**One procedural recommendation:** the ADR should record that Slint was not scored for lack of a
report, and that the new agent-verifiability criterion is the one axis where it could plausibly
overtake both finalists (`mock_elapsed_time` + element search + MCP + software renderer). If its
report lands before the port starts, re-rank on the same table before writing the toolkit into
`PLAN.md`.

---

## Appendix — evidence index

```text
# code checks
git -C /home/jon/beeper-lite-wt/rune  grep -nE 'RefCell|Rc<|Mutex|unwrap\(|expect\(' crates/xui/src
git -C /home/jon/beeper-lite-wt/rune  grep -n 'key(\|layout("\|id_index' crates/xui/src/view.rs
git -C /home/jon/beeper-lite-wt/freya grep -nE 'unwrap\(|expect\(|RefCell|Rc<' crates/ui-freya/src
git -C /home/jon/beeper-lite-wt/iced  grep -c 'fade(' crates/ui-iced/src/app.rs           # 45
md5sum /tmp/rune-bake/composer*.png /home/jon/beeper-lite-wt/iced/.../shots/anim-send-*.png
ffprobe freya-animations.mp4                                                            # 52 frames / 9.95 s
python3 -c 'import json;print(len(json.load(open(".../soak.json"))["events"]))'          # 3053

# toolkit capability checks
~/.cargo/git/checkouts/rune-*/2c4cf4d/crates/rune/src/tooling/args.rs   # --snap --at, --trace, --strip
~/.cargo/git/checkouts/rune-*/2c4cf4d/crates/rune/src/runtime/{frame,elements}.rs
/tmp/opencode/crates/iced_test/src/{lib,simulator}.rs                    # Simulator, Snapshot, matches_image
/tmp/opencode/crates/freya-testing/src/lib.rs                            # TestingRunner, render_to_file, AnimationClock
/tmp/opencode/crates/i-slint-backend-testing/src/lib.rs                  # mock_elapsed_time, MCP (Slint, unscored)
~/.cargo/registry/src/.../iced_core-0.14.0/src/animation.rs              # interpolate_with(f, at)
~/.cargo/registry/src/.../iced_widget-0.14.2/src/float.rs                # only Transformation in 0.14
api.github.com/repos/anomalyco/rune{,/tags,/releases}                    # no tags, no releases, 7,216 stars
api.github.com/repos/iced-rs/iced/pulls/1849                             # open, draft, dirty
```
