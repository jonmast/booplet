# Bake-off review B — independent scoring

> **History (2026-11-15 bake-off review).** The reviewed SHAs predate the 2026-11-16 history
> rewrite and are not in this repo (the bake-off code survives on the `exp/<tk>-bake` branches);
> `scripts/qa-measure.sh`, `/tmp/rune-bake` and the cited logs are gone. The brief
> (`BAKEOFF.md`) and the review rubric (`REVIEW.md`) were deleted on 2026-11-22; read them with
> `git log --all -- docs/experiments/BAKEOFF.md docs/experiments/REVIEW.md`. Outcome: Rune,
> ADR 0001 ([docs/decisions/ui-toolkit.md](../decisions/ui-toolkit.md)).

*Reviewer B. Scores were fixed before reading `review-a.md`; the disagreement section at the end
was added afterwards. Nothing was built for this review: 15 GB free, so I read the four reports,
the slices' source, the screenshots/videos, and the toolkit sources in `~/.cargo` (registry +
git checkouts). No `cargo clean`, no release build, no live account.*

Inputs read: the brief `BAKEOFF.md` (deleted, see above), `docs/research/ui-toolkit-survey.md`, the four
`docs/experiments/<toolkit>/REPORT.md` (now `git show exp/<tk>-bake:docs/experiments/<tk>/REPORT.md`), and `git -C /home/jon/beeper-lite-wt/<t>` for each slice.
Claim-level checks are cited inline; anything I could not check is marked **unverified**.

---

## 1. Weights

| # | Criterion | Weight | Why this weight |
|---|---|---|---|
| 1 | Crash-safety ("if it compiles, it works") | **24** | User priority 1; highest single weight. |
| 2 | Agent verifiability (headless driver, injected clock, frame-at-t, assertable values) | **20** | Cross-cutting axis the user added; explicitly "just below crash-safety". |
| 3 | Bling / motion + the three new product requirements | **18** | Priority 2, and the new emoji-picker/sidebar/timeline asks are motion *and* capability questions. |
| 4 | Performance (startup, idle CPU, RSS, long lists) | **13** | Priority 3; all four are already good enough, so it separates less than it used to. |
| 5 | Colour emoji + selectable text | **10** | Priority 4, but binary-ish: three of four pass. |
| 6 | macOS second platform | **6** | Priority 5, documentary only in every report. |
| 7 | Maturity / churn | **9** | Priority 6, but a daily driver that cannot be upgraded is a different kind of risk; 9 not 5. |

## 2. Scores

| Criterion (weight) | Rune | Slint | Freya | Iced |
|---|---|---|---|---|
| Crash-safety (24) | **7** | **7** | **5.5** | **9** |
| Agent verifiability (20) | **10** | **8** | **7.5** | **6** |
| Bling + product requirements (18) | **10** | **6.5** | **8** | **3.5** |
| Performance (13) | **9** | **8.5** | **8** | **8** |
| Emoji + selectable text (10) | **9.5** | **7** | **8** | **8** |
| macOS (6) | **4** | **8** | **5** | **6** |
| Maturity (9) | **2** | **9** | **5.5** | **7** |
| **Weighted /10** | **8.02** | **7.55** | **6.90** | **6.82** |

### Crash-safety
- **Rune 7** — app code has 0 `unwrap`/`expect`/`panic!`, 0 `Rc`/`RefCell`, 0 `Mutex`; state is a
  plain `&mut State` and handlers are values run *between* frames, so the GTK re-entrancy class
  cannot be expressed (verified: `crates/xui/src/main.rs`, whole crate grep). Docked for 24
  string-key sites (`key("timeline-…")`, `Cx::layout("root")`) that fail silently, guarded
  indexing, runtime-only `El` layout, and Rune-internal asserts.
- **Slint 7** — the compiled DSL genuinely catches property/type/callback errors (eight real
  catches listed in the report, each reproducible in a GTK/GPUI world as a runtime bug), and the
  widget-tree crash classes are structurally gone. But the model layer is still `Rc<VecModel>`
  (3 sites, `RefCell` underneath), a plausible layout typo **panicked on window show**
  (`Recursion detected`, `i-slint-core/properties.rs:641`), `alignment: center` silently produced
  a **−24 px** editor, and `winit` `unwrap`s on a foreign virtual-keyboard event (`XKBNotFound`)
  — a platform panic *reachable by an automation client*, which matters for this project.
- **Freya 5.5** — typed builders, 0 unwraps, no handles to reparent; but `Writable::write()`
  borrow panics are representable, and the slice hit the React-style runtime hook-order panic
  ("Hook functions must follow these rules") in practice. Safer than GTK, not compiler-proved.
- **Iced 9** — the only candidate where all three GTK crash classes are *structurally*
  impossible: no callbacks into state, no string-named properties, no widget handles; 0
  `RefCell`/`Rc`/`unwrap` in 2 126 lines, 1 `expect` after its own `insert`. Docked one for
  framework-internal `unwrap`/`expect` paths and silent `Id`-string typos.

### Agent verifiability (the column that decided this review)
- **Rune 10** — everything is a flag on the app, not a harness: `--snap out.png --at 1.25`
  renders frame `t*fps` on a **virtual clock** (`crates/rune/src/tooling/headless.rs`, `snap_t`,
  `start_frame`), `--trace out.jsonl` is a *motion-lint* JSONL of per-frame element geometry,
  effects and goals (`tooling/trace.rs`), plus `--tree`, `--script` (scripted input, same clock),
  `--frames/--strip/--video`, `--keys`/`--pointer` overlays and `--html`. In-process:
  `Runtime::frame(dt)`, `rt.presented(key)` rects, `rt.selected_text()`, `rune::clipboard::memory()`
  — used by 2 real UI tests (`dragging_a_message_selects_it_and_copy_takes_the_text`,
  `compact_breakpoint_swaps_the_sidebar_for_the_rail`) plus 2 mock-data tests.
  `Cx::time_scale(0.0)` freezes animations
  exactly, which is frame-N-at-t without a fake clock. The 600 s soak prints
  `36600 frames … p50/p95/…` in one line of stderr.
- **Slint 8** — the *best single primitive in the field*: `slint::testing::mock_elapsed_time(Duration)`
  advances the animation tick, fires timers **and instantiates pending repeaters**
  (`i-slint-backend-testing-1.18.1/testing_backend.rs:50`), with `ElementHandle::find_by_element_id/
  type_name/accessible_label`, `invoke_accessible_default_action`, `get_mocked_time()`. The
  embedded MCP server (18 tools: `take_screenshot`, `drag_element`, `dispatch_key_event`,
  `set_element_value`, `start_event_recording`) is in-process and is what made the selection gate
  verifiable at all. Docked hard because **the slice contains zero tests** and drove none of this
  from Rust: verification was an external Python MCP client + sway + `grim`, and both 9–10 minute
  soak attempts took the app, the compositor *and* the driver down.
- **Freya 7.5** — `freya-testing` 0.5.2 is much better than the report implies: `TestingRunner`
  exposes `animation_clock() -> &mut AnimationClock`, `poll_n(Duration, n)` (documented "useful
  for animations"), `render_to_file`, `render_to_surface`, `find`, `write_text`, `press_key`,
  `scroll`, `sync_and_update`. That is frame-at-t to PNG. The slice wrote **0 tests** and instead
  recorded through a compositor at ~5 fps (52 frames / 9.95 s), so the capability is
  documented-but-undemonstrated.
- **Iced 6** — `iced_test` 0.14 exists (`Simulator`, `click`, `find`, `tap_key`, `typewrite`,
  `snapshot`, `run`) and gives headless behaviour tests and image snapshots — the report's
  "no snapshot/headless test mode" is wrong as stated. What is missing is a clock: no
  `advance(time)`. Animation values *are* assertable by passing a synthetic `now` to
  `Animation::interpolate_with`, and any interpolated frame can be snapshotted by setting the
  state directly, but a frame sequence has to be constructed, not stepped. The slice's only test
  sleeps on the wall clock (`std::thread::sleep(120ms)`) — the wrong shape, and it shows.

### Bling + the three new requirements
- **Rune 10** — springs (`rune_motion::tokens::POP/SMOOTH`), presence enter/exit, layout-edge
  animation, `El::matched` shared-element flight, `backdrop_blur`, analytic shadows, and
  `El::origin(x,y)` so a thing scales about its own corner. The picker requirement is a
  near-literal mapping: `El::above("composer-emoji", 8.0)` / `El::anchored(key, Side::Top,
  Align::Start, gap)` already flips when there is no room and clamps 8 pt inside the window
  (`el/anchor.rs`, implemented like Floating UI's `flip`/`shift`/`size`), `origin(0.0, 1.0)` +
  `Transition::scale(...)` on `POP` is "springs out of the emoji button", and focus is app state
  so the composer keeps it. Sidebar collision is `Transition::move_edge` + `motion::REFLOW`.
  Screenshots (`rune-wide-dark.png`, `rune-compact-400-dark.png`) and `rune-demo.webm` are the
  most polished of the four; `rune-lightbox.png` and `rune-send-tick-sheet.png` show the motion
  actually happening. Not flawless: the composer caret is drawn on top of the "Message…"
  placeholder (visible at x≈614, y≈1260 in the wide shot).
- **Slint 6.5** — `animate` on any property with `duration`/`easing`/`delay`, `states`/
  `transitions`, animatable layout properties, gradients, `drop-shadow-*`, `transform-origin`.
  Missing: springs, list insert/remove animation, backdrop blur, smooth wheel scrolling (the
  slice sets `content-y` directly), and **scroll anchoring**. For the picker: `PopupWindow` does
  take `x`/`y` (relative to the parent item — verified in `i-slint-core-1.18.1/window.rs:2035`),
  but it is a **child window of `WindowKind::Popup`**, and `show_popup` calls
  `take_focus_item(FocusOut(PopupActivation))` for every kind except `ToolTip`
  (`window.rs:2168`) — so opening it **blurs the composer**, and the position is placed literally
  with no flip and no clamping in the core position logic. An emoji picker that keeps composer
  focus therefore has to be an in-window absolute overlay with hand-written placement, and the
  pop-out is a cubic-bezier overshoot, not a spring.
  It can be built; it will not feel like Rune's.
- **Freya 8** — real animation API (easing incl. `Function::Back`, sequences, `AnimColor`),
  Skia gradients/blur/shadows/rounded clip, and `transform_origin` (`freya-core/src/data.rs:92`)
  so the picker can scale from the button. But `Popup`/`PopupBackground` are dialog-shaped, not
  anchored/flip panels, so picker placement is manual; no springs; no layout animation (the
  report admits the sidebar width change is instant); no scroll anchoring.
- **Iced 3.5** — the requirement is close to impossible to do well: there is no subtree opacity
  and no transform on arbitrary widgets, so "scale 0.94 from the button origin" becomes a
  hand-computed layout plus alpha-multiplying every colour in the panel (the report counts **45**
  `theme::fade(…)` sites for six animations — I verified `grep -c` = 45). Every animation is
  state + message + interpolate + repaint. It works; it is the most expensive bling in the field,
  and the picker is the worst case for it.

### Performance
- **Rune 9** — 0.21 s map (release), 100 MB idle, 0.00 % idle CPU (0.40 % with the live stream),
  bounded scroll RSS (100→118 MB), at-rest frames *reported* rather than inferred.
- **Slint 8.5** — best static numbers of all (0.157 s, 103 MB release, 30.4 MB binary, 0.00 %
  idle) but no frame-timing percentiles and the animation pacing is unresolved (see §4).
- **Freya 8** — 0.15 s, 96 MB, 37.5 MB binary, +0.4 MB over 160 scroll steps; 0.07 % idle (not
  zero), 4.5 % while scrolling.
- **Iced 8** — 0.43 s release, 107 MB, 0.00 % idle, flat scroll RSS, p50/p95/p99 = 16.0 ms with 0
  drops; but a continuous full-window animation costs 104–113 % of a core and the timer stream
  over-fires at ~110 updates/s.

### Emoji + selectable text
- **Rune 9.5** — all cases colour at 48/15/13.5 pt including VS16, ZWJ flags and keycaps; the
  previous tofu was a fontconfig `dlopen` failure, fixed by `LD_LIBRARY_PATH`. Selection is a
  *test*: drag → exact string → Ctrl+C → `MemoryClipboard`, cross-bubble via
  `.selection_group(true)`, Cmd+A takes the conversation.
- **Slint 7** — passes only with an app-owned font stack (bundled Twemoji COLR + a hand-built
  `fontique` generic list); with the system stack it is worse than GPUI (Unifont hex boxes for
  flags), and the software renderer cannot do colour at all in 1.18. Selection is a read-only
  `TextInput` per bubble: no cross-message drag, and **selection does not survive row recycling**.
- **Freya 8** — everything colour including VS16 with a 118-line emoji run splitter; `☺️`
  monochrome without it. `SelectableText` + multiline `Input` is the nicest text combination
  here, but a pressable chip inside a selectable bubble breaks (Freya `REPORT.md` §6 item 5), so
  reactions had to move out of the bubble.
- **Iced 8** — passes with a 15-line vendored cosmic-text patch (mark VS16 clusters in non-emoji
  fonts as missing); the patch is small and upstreamable. Selection via read-only `text_editor`
  per bubble; drag-selection unverified in the harness, and Enter vs Shift+Enter are
  indistinguishable in the action stream.

### macOS / Maturity
- macOS: Slint 8 (winit + femtovg/Metal or Skia, `muda` menus, official packaging guide) › Iced 6
  (wgpu/Metal + winit, no menus, DIY `.app`) › Freya 5 (prebuilt `aarch64-apple-darwin` Skia
  exists; no menus/accelerators/`.app`) › Rune 4 (documented `rune-mac` + Metal backend, unbuilt,
  and five patched revs make it a moving target).
- Maturity: Slint 9 (1.18.1, semver, company-backed) › Iced 7 (0.14 release, 32k stars, COSMIC)
  › Freya 5.5 (0.5.2, daily commits, one maintainer, 0.x churn) › Rune 2 (24 days old, no tags,
  no crates.io, issues-only, 3.2 k-line unreleased changelog).

## 3. Ranked

1. **Rune — 8.02.** Wins the two columns the user weighted first-and-a-half (verifiability 10,
   bling 10) and is competitive on performance and text. Pays 2/10 on maturity.
2. **Slint — 7.55.** The rational choice if a 24-day-old dependency is unacceptable: stable 1.x,
   best binary/startup, compiled DSL, and the field's best deterministic testing primitive. Pays
   for it in motion (no springs, no anchoring, a focus-stealing popup, unresolved animation pacing) and in text
   (owned font stack, per-bubble selection that dies on recycle).
3. **Freya — 6.90.** Best text+input out of the box, real Skia polish, and a genuinely good
   headless runner nobody used. Held back by runtime borrow/hook panics, a manual picker, no
   anchoring, and 0.x churn.
4. **Iced — 6.82.** The correctness answer ("compiles ⇒ works" is real here) and the best async
   fit for matrix-sdk, but it is the weakest on both halves of the user's priority 2 and on the
   new picker requirement; its animation tax is ~1 500 lines of the eventual port.

Sensitivity, stated plainly: the gap between #1 and #2 is 0.47, and it is almost entirely
"bling + verifiability" (38 points of weight) against Slint's maturity. Re-weight to
crash-safety 40 / maturity 20 / verifiability 15 / bling 10 / perf 5 / text 5 / macOS 5 and
**Slint wins 7.6 to 6.8**. Re-weight to crash-safety 40 / verifiability 30 / bling 20 / rest 10
and **Rune still wins**. I keep Rune because the brief says rev-pinning is acceptable and because
Rune's animations are declarative springs, not the hand-written animations the user was
bracing to trade away.

## 4. Slint: what I believe, and what I don't

The report is unusually honest, but three claims need correcting before it is used to decide.

1. **"4–8 rendered frames per second in lazy mode" is not a Slint limitation, and it is not
   evidence of a defect either.** `refresh_lazy` is a *metrics* mode, not a frame-rate mode:
   `RefreshMode::Lazy` only means the collector measures rendered frames. The 1.18 winit backend
   requests a redraw from `about_to_wait` whenever `window().has_active_animations()`
   (`i-slint-backend-winit-1.18.1/event_loop.rs:254`) and on Wayland uses
   `WinitBasedFrameThrottle`, which requests an immediate redraw rather than a 16 ms timer
   (`frame_throttle.rs:96`). There is no 4–8 Hz cap anywhere in the crate. So the number is a
   headless-sway artefact, a 240 ms animation sampled across a mostly idle second, or both.
   **Verdict: animation smoothness on Slint is UNPROVEN, not proven bad.** And it is cheaply
   provable: `mock_elapsed_time(16ms)` × 15 + `take_screenshot` is a 240 ms frame sheet in a
   `cargo test`. The agent had the instrument and did not use it — which is itself the finding.
2. **The soak is 150 s, not 10 minutes,** and both long runs lost the app *and* the compositor
   *and* the external driver with no panic in the log. That is consistent with external cleanup,
   as claimed, but it means the only multi-minute stability evidence for Slint is 2.5 minutes.
   Contrast Rune (600 s, 3 053 events, frame percentiles printed) and Iced/Freya (620 s/600 s).
3. **The composer collapse is fixed but the composer is still wrong.** The final
   `component Composer` is a fixed 56 px `Rectangle` containing a fixed `height: 22px`
   `TextInput` with `single-line: false; wrap: word-wrap` (`crates/ui-slint/ui/app.slint:488-555`).
   The `alignment: center` + `width: parent.width - 92px` binding that panicked is gone, and the
   −24 px case is gone with it — but a multi-line composer now has one line of visible height and
   no auto-grow or internal scrolling, which the report admits in passing ("losing auto-grow and
   scrolling in the composer"). Every other finalist auto-grows to 5 lines.

Also worth recording: `NOTES.md` is stale (it says `app.slint` "currently contains a height
probe"), so it cannot be used as evidence for any of the above; and the slice has **no tests at
all**, which is the single largest gap between Slint's capability and its demonstrated state.

## 5. Corrections to the other reports

- **Iced**: "no snapshot/headless test mode" is wrong — `iced_test` 0.14 ships `Simulator`,
  `snapshot`, `run` and image comparison. The real gap is a clock, and the slice's
  wall-clock-sleep test is the wrong shape (it will flake on a loaded box: 50 ms animation,
  120 ms sleep).
- **Freya**: "not directly measurable in this harness" understates `freya-testing` 0.5.2 —
  `TestingRunner::animation_clock`, `poll_n(Duration, n)` and `render_to_file` give offscreen
  frame sheets without a compositor. The ~5 fps `wf-recorder` route was a choice, not a limit.
- **Rune**: "0 panics" is well evidenced, but the report's own "wrong chat instead of a crash"
  (`id_index()` → 0) and 24 string-key sites are the same silent-failure class it criticises in
  GPUI; it should not be scored as if the state model were Elm.

## 6. Product requirements, per toolkit

| Requirement | Rune | Slint | Freya | Iced |
|---|---|---|---|---|
| Emoji picker: opens upward, edge-aligned, springs out of the button, composer keeps focus | `above`/`anchored` (flip + 8 pt clamp + `anchored_fit`), `origin(0,1)`, `POP` spring; focus is state. **Native fit.** | `PopupWindow` positions relative to its parent but is a focus-stealing `WindowKind::Popup` with no flip/clamp; `transform-origin` + `animate` gives scale/fade but cubic-bezier; focus-keeping picker must be a hand-placed in-window overlay | `transform_origin` + `use_animation`; no anchored/flip primitive (`Popup` is a dialog) — manual placement and flip | No subtree transform/opacity; overlay exists but "scale from origin" is manual layout + alpha at every colour |
| Responsive sidebar / narrow layouts | Animated collapse (`move_edge` + `REFLOW`), verified at 400 pt | Animated widths in `states`, verified at 400 px | Works, but **instant** (not implemented) | Works, sidebar width animated |
| Virtualised long timeline, variable heights, anchor on older-load | `virtual_rows` + `virtual_rows_version` **and** `scroll_anchor()` — anchor is a real API and is used | `ListView` variable heights; **no anchor API**; observed viewport jump and lost selection on recycle | `VirtualScrollView` + `ItemSize::Dynamic` from precomputed heights; no anchor; "load older" button | Hand-windowed with `Viewport` spacers; anchor by hand; no virtual-list widget |

That table is why bling is 10/6.5/8/3.5 rather than a flat "who has prettier easing".

## 7. Winner: Rune — top 3 risks and mitigations

**Risk 1 — no releases; a 24-day-old rev, five `[patch.crates-io]` entries at the same SHA.**
*Mitigation:* pin the rev in the workspace **and** `Cargo.lock`, vendor the five crates via a
mirror (`[patch]` already does this), and add a CI step that asserts `cargo metadata` resolves all
five to the same rev. Make upgrades a tested event, not a compile-and-pray: Rune's own
`--snap --at` + `--trace` make a bump cheap — render the reference scene matrix before and after
and pixel-diff, and diff the trace JSONL for geometry drift. Keep a fork branch so a bad upstream
commit is a revert, not a rewrite.

**Risk 2 — silent runtime layout and string keys.**
*Mitigation:* the 400 pt overflow bug and `id_index() → 0` are the shape of failure to expect.
Put the scene matrix in CI: `--snap` at 360/400/640/860/1200/1600 and `--scale 1.5/2`, dark and
light, diffed against golden PNGs; run `--trace` on the motion scenes and fail on NaNs,
zero-size keyed elements and off-window rects. Replace literal keys with `const` items, and add
one test that walks every key the view uses and asserts `rt.presented(key).is_some()`.

**Risk 3 — the emoji/font path is an environment contract, and IME is unresolved.**
*Mitigation:* emoji works only because `LD_LIBRARY_PATH` lets fontique `dlopen` fontconfig —
a Nix wrapper/Flatpak that forgets it fails *silently*. Bundle Twemoji (as the Slint slice does)
so the app owns its emoji, and put the emoji lab scene in the headless CI so a packaging
regression is a red build, not a screenshot nobody looks at. Treat Wayland IME
(`text-input-v3`, still incomplete in winit/Rune) as an explicit spike **before** committing:
the brief says non-Latin IME is not required, but a dead IME is a daily-driver blocker for the
emoji-picker workflow too.

If the team cannot accept Risk 1, take **Slint** and budget: a bundled font stack, a per-bubble
`TextInput` selection layer with an anchor lifted into the row model, a hand-rolled anchored
picker, and a `cargo test` harness on `mock_elapsed_time` to replace the external MCP driver.
If instead "if it compiles, it works" is meant absolutely, take **Iced** and accept that the
picker and the animation layer are hand-built — it is the only toolkit where the crash classes are
impossible rather than discouraged.

---

## Disagreements with A

Read after the table above was written and saved. A reviewed earlier tips (Rune `76d50dc`, Freya
`e626c52`, Iced `b23c3e1`, Slint `3a16ac8` + uncommitted WIP) and **did not score Slint**; I
reviewed the four finished reports. That is the source of most of the difference.

**1. Slint is scored, and it is second.** A ranks Rune 7.88, Iced 7.12, Freya 6.66 and leaves
Slint out. A's own §2 predicted Slint at "verifiability 9–10, bling 7–8, crash 7 — could take
second, maybe first", and the finished report lands at 8 / 6.5 / 7 → **7.55, second**. The
capability was always there; what the report adds is the price: an owned font stack, per-bubble
`TextInput` selection that dies on recycle, no spring, no anchoring, and a focus-stealing popup.
That is why I put it second rather than first. A's procedural recommendation — "record that Slint
was unscored and re-rank if its report lands" — is now the live decision, not a footnote.

**2. Iced is not second; it is fourth, tied with Freya.** A's table predates the three new
product requirements, and those are the worst fit for Iced of any toolkit: no subtree opacity or
transform (so "scale out of the emoji button" is hand-computed layout plus 45 alpha sites), no
virtual list, no anchor, no anchored overlay placement. A's bling 4 and my 3.5 agree on the cause; the new
requirements make it decisive rather than merely expensive.

**3. On verifiability A is right about Iced, and I under-scored it — but not to 7.5.** I had 6;
`iced_test::Simulator::snapshot` plus `Animation::interpolate_with(at)` being a pure function of
`at` does let an agent assert any frame it computes, and I missed that. I move to **7**, not 7.5,
because the missing clock means an agent cannot replay a *given* interaction timeline and step it
— it can only assert values it already derived. That verifies the renderer, not that the app
reaches the state. Rune's `--snap --at` + `--trace` remains the only loop that checks both.

**4. Weights: maturity at 5 % is too low.** A: crash 30 / verif 22 / bling 18 / perf 12 / text 8 /
macOS 5 / maturity 5. Mine: 24 / 20 / 18 / 13 / 10 / 6 / 9. For a dependency with **no tags, no
releases and five matched revs**, "pin and move on" and "own a fork" are different projects; 5 %
cannot express that. At 9 Rune still wins, so this is a difference of reasoning, not outcome.
The other gap is text: A gives Freya 9 and I give 8, and A is arguably right on the raw score
(`SelectableText` + `Input` is the best combination) — I dock it for the 118-line range-based
emoji splitter that reclassifies `← → ✓ ✂` into the colour-emoji family.

**5. Rune crash-safety 6 vs my 7.** A's 6 is defensible. I give 7 because the two silent-failure
mechanisms he cites (`id_index()` → 0, 25 string keys) are exactly what the `--tree`/`--trace`
CI he proposes makes *findable*, i.e. they sit inside the agent-verifiability loop rather than
outside it. No decision impact — we both rank Rune first.

**6. Corrections of A's that I reproduced and accept** (all three checked in this session):

| A's finding | My check | Effect on me |
|---|---|---|
| Rune `composer.png`, `composer-selected.png`, `composer-sent.png` byte-identical | all three `md5 3677e99f…` | Gate 2's composer half is unverified; static selection still proven by the in-process drag+copy test. Rune text 9.5 → **9**. |
| Iced `anim-send-3..8.png` and `anim-palette-1..3.png` byte-identical | confirmed (`anim-send-3`…`-8` all `20d49568…`; palette 1–3 all `b703a731…`); `phase-2/3`, `phase-4/5` too | Iced has **no** animation evidence, only an appended message. Confirms bling 3.5. |
| Freya's reel is ~5 fps, not 13 | `ffprobe`: 52 frames / 9.948 s = **5.2 fps** | Freya bling 8 → **7.5**. |
| Rune measured under `WLR_RENDERER=gles2` | plausible; I cannot re-measure without a build | Rune perf 9 → **8.5**. |

Adjusted totals with only those changes: **Rune 7.91, Slint 7.55, Iced 7.02, Freya 6.81.** The
winner and the runner-up do not move; #3 and #4 swap. (If I also took A's Freya text score of 9
rather than my 8, Freya would be 6.91 — still fourth by a hair.)

**7. Where I hold my ground.** A's "Iced passes the user's condition" overstates it — it passes
the *assertion* half, not the *drive a frame sequence* half. And A's claim that Iced's artefacts
are the least polished "of the three" was made without Slint's: Slint's wide shot is flatter than
Iced's (placeholder media, detached grey reaction chips) though it has better chrome. Neither
observation changes a score by more than half a point.
