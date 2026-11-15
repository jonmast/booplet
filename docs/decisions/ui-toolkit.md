# ADR 0001 — UI toolkit for the beeper-lite port: Rune

- **Status:** accepted (2026-11-15)
- **Deciders:** coordinator, from two independent bake-off reviews
- **Scope:** every surface currently in `crates/app` (GTK4 + libadwaita); `crates/core` and the
  `live-send` policy are unaffected.

## Context

`crates/app` is a ~24k-line GTK4/libadwaita client (≈8.1k UI Rust + 1.8k CSS) and is the user's
daily driver. It works, but three crash classes are *runtime-only* and cost real time: re-entrant
signal handlers double-borrowing a `RefCell` (d55cf10), a string-named GObject property lookup
panicking (1cbf00a), and `Gtk-CRITICAL`s from widgets attached twice. Separately, the user wants
"bling": springs and presence animations throughout, an emoji picker that grows out of its button,
and a responsive sidebar — none of which GTK gives cheaply.

The user's decision order (docs/OVERNIGHT.md):

1. "If it compiles, it works" — typed properties/events, a single-owner state model, no
   `Rc<RefCell<_>>`, few panicking call sites, layout/style errors caught at build time.
2. Animation ("bling") and agent verifiability: an agent must be able to drive the UI headless,
   render frame *N* at time *t*, assert interpolated values, and reuse tested primitives.
3. Performance: 0 idle CPU, < 1 s cold start from cache, 60 fps scrolling, ≤ 150 MB RSS mock /
   ≤ 250 MB live.
4. Colour emoji (including VS16/ZWJ) and selectable message text.
5. macOS as a planned second platform; Cmd shortcuts and `.app` bundling.
6. Maturity/churn — explicitly waived once by the user for the bake-off, then kept in the score as
   the price of that waiver.

Four finalists were built as the *same slice* (inbox of 1,000 chats, variable-height timeline,
composer, Ctrl+K, 400 px compact + wide sidebar) plus the full animation set and measured:
Freya, Slint, Iced and Rune. Evidence lives in `docs/experiments/{freya,slint,iced,rune}/REPORT.md`,
`docs/experiments/review-a.md` and `docs/experiments/review-b.md`.

## Options and scores

Reviewer A weighted crash 30 / verifiability 22 / bling 18 / perf 12 / text 8 / macOS 5 /
maturity 5. Reviewer B weighted crash 24 / verifiability 20 / bling 18 / perf 13 / text 10 /
macOS 6 / maturity 9. Both scored independently; B scored Slint from its finished report, A did not.

| Toolkit | A (weighted) | B (weighted) | Rank (A / B) | One line |
|---|---|---|---|---|
| **Rune** | **7.88** | **8.02** | **1 / 1** | Best bling *and* best verifiability; price is an unreleased upstream. |
| Iced 0.14 | 7.12 | 6.82 | 2 / 4 | The correctness answer (`&mut State` + messages); no subtree transform/opacity, so animations cost ~45 alpha sites per six motions. |
| Slint 1.18 | not scored | 7.55 | — / 2 | Compiled DSL and the best deterministic test primitive; no springs, no scroll anchoring, focus-stealing popup, emoji needs a bundled font. |
| Freya 0.5 | 6.66 | 6.90 | 3 / 3 | Nice text/input and Skia polish; hook-order/borrow panics, instants instead of springs, manual picker. |

Both reviewers agree on the top two columns and on the direction: Rune wins bling (10/10 from both)
and agent verifiability (10/10 from both). The disagreement is only about the runner-up
(A: Iced, B: Slint), which does not change the decision. Sensitivity, stated because the top two are
close:

- If crash-safety is meant as ~42 % of the weight (and verifiability stays at 22 %), Iced ties Rune;
  above ~45 % Iced leads. The brief orders "if it compiles it works" *first* but also says polish is
  the point of the port, and Rune's state model is `&mut State` + value handlers, so the GTK
  re-entrancy class is already unreachable. The remaining Rune hole is *silent* string-key/layout
  failure, not panics.
- If an unreleased dependency is unacceptable, Slint is the choice (B's sensitivity: at crash 40 /
  maturity 20 / verifiability 15 / bling 10 / perf 5 / text 5 / macOS 5, Slint wins 7.6–6.8).
  The user explicitly waived the release gate for this app.

## Decision

**Port the UI to Rune** (`anomalyco/rune`), in a new crate `crates/ui-rune`, branch `ui/rune`,
bin `beeper-lite-rune`. GTK (`crates/app`) remains the daily driver and must keep building until
parity; nothing is removed from it.

**Pin:** Rune rev `2c4cf4d91a1a696408a5dc2d4d4699a18fa25b91` (`dev`, 2026-11-15 03:51 UTC), the
rev the bake-off was measured and gate-tested on. All five `[patch.crates-io]` entries
(`winit`, `parley_engine`, `wgpu-hal`, `accesskit_windows`, `accesskit_macos`) must point at the
same rev, from the workspace root only. `Cargo.lock` is committed.
The pin is asserted by `scripts/qa/check-rune-pin.sh`.

**Vendoring:** measured source is 27 MB of Rune crates + 6.8 MB of patched third-party crates
(the 143 MB `.git` is not needed). That is cheap in bytes but not in build-graph risk: a path
vendor replaces the five `[patch.crates-io]` entries for the *whole workspace*, including the GTK
app and `crates/core`, and Rune is not on crates.io, so `cargo vendor` is all-or-nothing and would
pull the entire Matrix/GTK tree (≫ 1 GB). Decision: pin the rev + lockfile now, keep the local
checkout as the offline copy, and add the vendoring step to the first upstream bump work package
(P9) with the snapshot matrix as its regression gate. A bump is a tested event, never a
`cargo update`.

## Consequences

Positive:

- Springs, presence enter/exit, layout-edge animation, `matched` shared-element flight,
  `backdrop_blur`, analytic shadows and gradients are one or two lines per call site. "Bling
  everywhere" is the default, not a per-screen project.
- The agent loop is a feature of the app, not a harness we build: `--snap out.png --at 1.25`
  renders frame `t*fps` on a **virtual clock**, `--trace out.jsonl` is a per-frame motion lint
  (rects, opacity, the tracks sampled, *why* it animates), `--strip` makes contact sheets, and
  `Runtime::frame(dt)` / `presented(key)` / `selected_text()` give in-process assertions.
  This is what caught the bake-off's own unproven composer claim.
- `virtual_rows` + `virtual_rows_version` + `scroll_anchor()` are real APIs for the inbox and
  the variable-height timeline, the two places GTK needed hand-written `GtkListView` plumbing.
- A window at rest draws **no frames** (0.00 % idle CPU, reported by the runtime), and startup/RSS
  already beat GTK in the slice (0.21 s, 100 MB vs 1.1 s, 134 MB).
- `&mut State` + handlers run between frames: the GTK `RefCell` double-borrow and
  widget-attached-twice classes cannot be expressed in app code. No `unsafe`, `Rc`, `RefCell`,
  `Mutex`, `unwrap`/`expect`/`panic!` in the bake-off's 1,511 lines of app code.
- Emoji, including VS16/ZWJ/skin tones/flags/keycaps, passes with no font bundle; selection is
  proven by a real in-process drag + copy test.

Negative / accepted:

- **Unreleased upstream.** No tags, no semver, five matched revs, issues-only. Upgrades are
  40-hex strings; the changelog is 3.2k lines with no versions. This is the dominant risk and the
  reason for P9 below.
- **Silent failures remain.** Rune's `El` builder is runtime layout; `key()` / `Cx::layout()` /
  `scroll_to_bottom()` / `matched()` are strings, and `id_index()` returns 0 on a miss. Layout
  overflow compiles. Mitigations are mechanical: newtype keys, `Option`-returning lookups,
  clippy denies for `unwrap`/`expect`/`panic`, a debug key-existence pass, and the snapshot +
  motion-lint CI matrix below.
- **No widget library for Beeper idioms.** Every row, avatar stack, reaction pill, tick, scrollbar,
  tooltip and context menu is hand-built. `rune-kit` is OpenCode-shaped.
- **Media is bespoke.** `Image`/`Pixels`/`Player` exist; there is no HTTP client, no GStreamer, no
  video thumbnails. Voice/video and HEIC are separate packages.
- **Debug frames are slow** (0.8–1.4 s first frame, ~30 ms/frame); release builds are ~7–12 min
  cold. Development uses release snapshots and the in-process runtime, not a debug window.
- **IME on Wayland** is incomplete upstream. The brief says non-Latin IME is not required; it is
  recorded as an explicit follow-up, not a blocker.

## Risks and mitigations

1. **Upstream churn / build breakage.**
   *Mitigation:* exact rev + committed `Cargo.lock` + `scripts/qa/check-rune-pin.sh` asserting the
   git dep and all five patches resolve to one rev; keep the local checkout; a bump checklist whose
   regression gate is the golden snapshot matrix + trace diff; upstream issues filed for the two
   harness bugs the bake-off found (a tap swallowed after a state-changing commit; modifier chords
   over `zwp_virtual_keyboard_v1`). Vendor the 34 MB source (P9) before the first bump.
2. **Silent runtime layout/string-key failures.**
   *Mitigation:* newtype keys (`RowKey`, `ScrollKey`, `MatchedKey`) in `ui-rune::keys`; no raw
   `&str` in those positions; `#![cfg_attr(not(test), deny(clippy::unwrap_used,
   clippy::expect_used, clippy::panic))]`; a test that walks every key the view uses and asserts
   `rt.presented(key).is_some()`; `scripts/qa/rune-snap.sh` rendering goldens at 400/700/1000/1400 px
   × 1/1.5/2; `scripts/qa/rune-motion-lint.py` over `--trace` failing on off-window rects, durations
   over budget, NaN, and frames still animating at rest.
3. **Everything outside the slice is unproven.**
   *Mitigation:* the foundation crate ships the same surface against mock + a read-only live
   adapter; the port doc splits parity into independently ownable work packages, each with file
   ownership and the GTK reference file; perf budgets are pass/fail in the same QA scripts; the
   scrollbar, PageUp/Down/Home/End and the composer's real key semantics are proven by in-process
   tests rather than screenshots (the bake-off's identical composer PNGs are the reason).
4. **Emoji/fontconfig is an environment contract.**
   *Mitigation:* the devshell puts fontconfig/freetype/vulkan on `LD_LIBRARY_PATH` (without it
   fontique `dlopen`s fontconfig silently and falls back to tofu); the emoji lab scene is part of
   the snapshot script so a packaging regression is a red build. macOS bundling is P10.

## Why not the others

- **Iced 0.14** — structurally the safest (no callbacks, typed messages) and would be the pick if
  crash-safety were ~half the decision. But it has no subtree opacity/transform, so six animations
  need ~95 lines of machinery plus 45 alpha call sites; the bake-off's animation evidence was
  byte-identical frames; 0.43 s startup (2–3× Rune); no virtual list and no anchor API; no a11y in
  0.14 (PR open/draft/dirty); and "scale out of the emoji button" becomes hand-computed layout.
  The user's top-two priorities are correctness *and* bling; Iced trades away the second permanently.
- **Slint 1.18** — the mature, semver choice, with the field's best single test primitive
  (`mock_elapsed_time`, element search, embedded MCP) and the best binary/startup. But no springs,
  no scroll anchoring, list insert/remove animation missing, `PopupWindow` steals focus and does
  not flip/clamp, and its emoji gate passes only with a bundled Twemoji COLRv0 font (an art-set and
  attribution change). Its slice also had a runtime binding-loop panic and a silent −24 px composer.
- **Freya 0.5** — good text/input and real Skia polish, but hook-order and `Writable::write()` borrow
  panics are representable and were hit, the sidebar switches instantly (no layout animation), no
  springs, no anchoring, and `SelectableText` swallows presses nested in a bubble (links/reactions
  must move out). One maintainer, 0.x churn, and its animation reel was ~5 fps.

## Follow-ups

- P9 (bump/vendor) owns the vendored fork, the CI rev assertion and the first upgrade.
- P10 (macOS) owns Cmd mapping, `rune-mac` menus and `.app` bundling; unbuilt until the user's Mac.
- Add the Rune pin, the headless snapshot matrix and the motion lint to `scripts/check-readonly.sh`'s
  CI companions so a default build cannot send (the `live-send` feature gate is unchanged and
  `scripts/check-readonly.sh` now also scans `crates/ui-rune`).
