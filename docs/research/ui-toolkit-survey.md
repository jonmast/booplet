# UI toolkit survey — what should replace GTK4/libadwaita?

> **History: pre-bake-off desk survey.** Its ranking was overtaken by the four-toolkit bake-off;
> Rune was chosen (ADR 0001, [docs/decisions/ui-toolkit.md](../decisions/ui-toolkit.md)) and the
> GTK app was removed on 2026-11-21. Experiment reports live on the `exp/*` branches:
> `git show exp/<tk>-bake:docs/experiments/<tk>/REPORT.md` for `rune`, `freya`, `iced`, `slint`.

*Desk research, 2026-11-15 (rev 2: adds crash-safety and animation criteria). No builds were run
(disk ~93 % full); every claim comes from repositories, changelogs, trackers and release metadata
fetched today, plus the three local measurements in the experiment reports. Facts carry a source
link; anything I concluded by reading code/docs rather than measuring is tagged **(INF)**.*

Scope: beeper-lite as it is today — a personal, single-account Beeper/Matrix client, Linux
Hyprland/Wayland first, **macOS second**, GTK as the daily driver until the successor reaches parity.
Target UI surface is `docs/design/ux-spec.md`: three-pane inbox, virtualized 1 000-chat list,
grouped timeline with reactions/replies/media, multiline composer, Ctrl+K switcher, compact
360–600 px mode.

Two criteria were added after the first draft and they carry 26 % of the weight together:

- **"If it compiles, it works."** Our three production crashes were all GTK runtime-only: a
  `RefCell` double borrow from a re-entrant signal handler, a panic from a string-named GObject
  property lookup, and `Gtk-CRITICAL`s from a widget attached twice. A successor must make those
  *unrepresentable*, not just rarer.
- **Animations.** Springs/transitions, list insert/remove, layout animation, frame pacing, idle CPU
  back to 0 after the last frame, and a high "bling" ceiling (shadows, blur, gradients, rounded
  clipping, custom shaders).

---

## TL;DR

**Bake off Freya, Slint and Iced.** They answer three different questions, and each can be killed
cheaply:

- **Freya** — best product fit and the best animation/effects story of the shippable options: Skia
  text (the only non-Parley, non-cosmic-text emoji path), selectable text, multiline input, per-item
  virtual scrolling, GIF/video components, AccessKit, tokio-friendly async. Risk: 0.x churn, one
  maintainer, Skia-on-NixOS friction.
- **Slint** — the stability and compile-time-safety pick: a compiled `.slint` DSL (typos and type
  errors at build time), stable 1.x API, AccessKit, native macOS menu bar and documented macOS
  packaging, good animation primitives, pure-Rust renderers. Risk: emoji and selectable static text.
- **Iced** — the architecture pick and the only true Elm/TEA design here: single-owner state,
  messages as values, **no `Rc<RefCell>` UI state and no stringly property lookups**, which is
  precisely the class of bug that bit us. Best async fit. Risk: cosmic-text VS16, no selectable
  labels, no accessibility yet — likely a fast kill, but it is the only candidate that would make
  "if it compiles, it works" structurally true.

Rune still scores highest on raw capability and is the only candidate whose emoji, selection, idle
CPU and startup are **measured on this machine** — but it is three weeks old with **no releases**,
so it is the reference point, not a finalist. Ranked among shippable options:
**Freya 3.98 · Slint 3.93 · Iced 3.65**, with Rune 4.00 excluded by the release gate.

| # | Toolkit | Weighted (/5) | Ship now? | One-line reason |
|---|---|---|---|---|
| — | **Rune** | **4.00** | **no** | Best measured numbers and view model; zero releases |
| 1 | **Freya 0.5** | **3.98** | yes, with churn | Skia text + selectable text + input + virtual rows + real animation API |
| 2 | **Slint 1.18** | **3.93** | yes | Compiled DSL and stable API; emoji/selection unproven |
| 3 | **Iced 0.14** | 3.65 | marginal | Only true Elm architecture; fails emoji/selection/a11y today |
| 4 | Xilem / Masonry | 3.59 | no (alpha) | Best text stack on paper, no animation API, 0.4 is 12.5 months old |
| 5 | GPUI | 3.15 | no | Best macOS + idle cost; re-entrancy panics, VS16, no selection |
| 6 | Makepad 2.0 | 2.83 | no | Runtime DSL, no a11y, no selectable labels |
| 7 | Dioxus native / Blitz | 2.54 | no | CSS theming is lovely; beta, no widget layer, no virtualization |

> Weighted score = fit, not risk. Rune tops it and still must not be chosen; **Ship now?** is a hard
> gate (releases, API stability, priority tests), not a tie-breaker.

---

## How the scoring works

| Criterion | Weight | Why |
|---|---|---|
| Colour emoji (ZWJ, tones, flags, VS16) | 10 % | measured failure mode of the last two experiments; chat lives on `❤️` |
| Selectable text + multiline input | 10 % | copying a received message is table stakes; composer needs caret/undo/IME |
| Virtualized variable-height lists + images | 8 % | 1 000-chat inbox, timeline, galleries, GIFs |
| Idle CPU / RSS / startup | 10 % | window sits open all day; targets ≤150 MB, <1 s, 60 fps |
| Wayland quality (fractional scale, Hyprland) | 4 % | daily driver platform |
| macOS quality (menus, Cmd, trackpad, .app) | 6 % | planned second target |
| Maturity / release cadence / churn | 9 % | the port takes months; churn is the project risk |
| Accessibility (AccessKit / AT-SPI) | 3 % | shouldn't lose what GTK has |
| **"If it compiles, it works"** | **14 %** | typed state/props/events; no re-entrant callbacks; compile-time layout/style |
| **Animations + bling** | **12 %** | spring/transition/list animation/frame pacing; shadows, blur, gradients, shaders |
| Theming / polish ceiling (tokens, per-chat themes) | 4 % | "feel like Beeper" beyond motion |
| Async fit (tokio + matrix-sdk streams) | 4 % | the app is stream-driven |
| Port effort from `crates/app` | 6 % | inverse score: how much must be hand-built |

Scores 0–5: 5 = best in class for this app, 3 = workable with known gaps, 1 = blocker.

---

## The score table

| | Freya | Slint | Rune | Xilem | Iced | GPUI | Makepad | Blitz |
|---|---|---|---|---|---|---|---|---|
| Colour emoji | **4.5** | 3.0 | **4.5** | 3.5 | 2.5 | 2.0 | 2.5 | 3.0 |
| Selection + input | **5.0** | 3.5 | 4.5 | **5.0** | 3.0 | 2.0 | 2.5 | 2.5 |
| Lists / media | **4.5** | 4.0 | **4.5** | 4.0 | 3.5 | 3.5 | 3.5 | 2.0 |
| Idle / RSS / start | 4.0 | **4.5** | **5.0** | 4.5 | 4.0 | **5.0** | 3.5 | 2.5 |
| Wayland | 4.0 | 4.0 | 4.0 | 3.5 | 4.0 | 4.0 | 3.0 | 3.0 |
| macOS | 3.5 | **4.5** | 3.0 | 3.0 | 3.5 | **5.0** | 4.0 | 2.5 |
| Maturity | 3.5 | **4.5** | 1.5 | 2.5 | 4.0 | 2.5 | 2.5 | 2.0 |
| Accessibility | 3.5 | 4.0 | 3.5 | 4.0 | 1.5 | 3.0 | 1.0 | 3.0 |
| **Compiles ⇒ works** | 3.0 | **4.5** | 3.5 | **4.5** | **5.0** | 2.5 | 1.5 | 2.5 |
| **Animations + bling** | 4.0 | 4.0 | **5.0** | 2.0 | 3.5 | 3.5 | 4.0 | 2.5 |
| Theming | 4.5 | 3.5 | **5.0** | 3.0 | 3.5 | 4.5 | 4.0 | 4.0 |
| Async fit | 4.0 | 3.0 | 4.0 | 4.0 | **5.0** | 3.0 | 2.0 | 3.5 |
| Port effort (inv.) | 4.0 | 3.0 | 3.5 | 2.5 | 3.0 | 2.0 | 2.5 | 1.5 |
| **Weighted** | **3.98** | **3.93** | **4.00** | 3.59 | 3.65 | 3.15 | 2.83 | 2.54 |

Baseline — **GTK4 + libadwaita today**, measured: 134 MB RSS release, 1.1 s release startup, 2.0 %
idle CPU, 90 MB binary, emoji ✅, native selection ✅, full a11y ✅, and the three crash classes above.
On the new criteria GTK scores ≈ 1.5 (safety) and ≈ 3.0 (animations: CSS transitions, no springs, no
blur, no backdrop). A successor has to beat that, not just match it.

---

## Per-toolkit notes

### 1. Freya 0.5 — Skia, Dioxus-style components

**What it is.** `freya = "0.5.2"` (2026-11-11), MIT, Marc Espin; 3.4k stars, 53 open issues, daily
commits. 0.2 (2024) → 0.3 (2025-06) → 0.4 (2026-07) → 0.5 (2026-11-05), patches within a week.
Skia via `freya-skia-safe` (Vulkan/GL/Metal/software).
[0.5 announcement](https://freyaui.dev/posts/0.5) · [crates.io](https://crates.io/crates/freya)

**Emoji.** Skia **SkParagraph** (`textlayout` feature in
[crates/freya-engine/Cargo.toml](https://github.com/marc2332/freya/blob/main/crates/freya-engine/Cargo.toml)):
HarfBuzz + ICU + Skia emoji rasterisation — the same family as Chromium/Pango-class shaping, **not**
Parley and **not** cosmic-text. No emoji bug in the tracker (only "cursor rendering when navigating
emojis", fixed). **Not measured** → first bake-off test. **(INF: expected green.)**

**Selection / input.** `SelectableText`
([source](https://github.com/marc2332/freya/blob/main/crates/freya-components/src/selectable_text.rs));
0.5 added multiline inputs, wrapped-line navigation, whole-word selection dragging, Home/End,
Ctrl+Backspace/Delete; `freya-edit` provides caret/selection/undo/clipboard. IME since 2025.

**Lists / media.** `VirtualScrollView` with **per-item sizes**
([source](https://github.com/marc2332/freya/blob/main/crates/freya-components/src/scrollviews/virtual_scrollview.rs)),
`Lazy`, smooth scrolling and Linux touchpad scrolling (0.5). Components: `ImageViewer`,
`GifViewer`, `Video` (`freya-video`), `Table`, `ContextMenu`, `Popup`, `Tooltip`, `Sidebar`,
`TitleBar`, `ResizableContainer`, and `freya-html` (Blitz, no JS).

**"Compiles ⇒ works" — 3/5.** Typed Rust builders, no CSS, layout via Torin (typed). State is
`use_state` → `Writable<T>` backed by **generational-box**, whose API documents
`BorrowError`/`AlreadyBorrowedMutError`/`AlreadyBorrowedError`
([docs.rs](https://docs.rs/generational-box/latest/generational_box/)) — i.e. **runtime borrow
checking, the same class as `RefCell`**. It is safer in practice because views are pure functions of
state and handlers mutate through a `Copy` handle rather than GTK signals, so re-entrancy is rare —
but `.write()` on an already-borrowed value will still panic, and font/layout assumptions can too.
Fewer stringly lookups than GTK; no GObject property names.

**Animations — 4/5.** `freya-animation` (AnimColor/AnimNum/AnimSequential + easing, `use_animation`
hook) and an animation clock; 0.5 added custom easing functions, smooth scrolling, image blur;
elements support shadows, gradients, rounded clipping and blur. **No spring physics** and no
built-in "list item enter/exit" transition — you animate properties and drive presence yourself.
Idle work was explicitly reduced in 0.5; **(INF: returns to 0 frames after animations, like other
incremental renderers; must be verified with a 10 s `/proc` sample).**

**Wayland / macOS.** winit; 0.5 fixed backend selection "including Linux Wayland systems with
multiple GPUs", dynamic scale factor. Website lists macOS; macOS uses Skia/Metal (`objc2-metal`).
Menus/titlebar are Freya components, **not NSMenu** **(INF)** → consistent look, not native chrome;
Cmd shortcuts and .app bundling are on you.

**Maturity / a11y / async.** AccessKit 0.25.1, improved in 0.5 (actions, announcements, initial
focus). One sponsored maintainer, but a real dogfood: his Wayland desktop (Sanctum) is Freya,
daily driven for six months. Async: `spawn`/`spawn_in_window`/`spawn_global`, reactive
`use_future`, documented tokio integration. Effort: **6–9k lines** **(INF)** thanks to component
coverage.

**Risks.** 0.x churn; Skia is C++ — on NixOS the prebuilt must match exactly or you build Skia from
source, and rust-skia's bundled `gn`/`ninja` are documented as broken on NixOS
([README](https://github.com/rust-skia/rust-skia/blob/master/skia-bindings/README.md)); pin the
tarball in `flake.nix` as [vykar](https://github.com/borgbase/vykar/blob/main/flake.nix) does.

---

### 2. Slint 1.18 — stable 1.x, compiled DSL

**What it is.** `slint = "1.18.1"` (2026-09-21), 24.6k stars, two minors a year, stable API promise,
company-backed (SixtyFPS). [CHANGELOG](https://github.com/slint-ui/slint/blob/master/CHANGELOG.md)

**Emoji.** Text is **Parley** (`i-slint-core` defaults to `shared-parley` in v1.18.1 —
[Cargo.toml](https://github.com/slint-ui/slint/blob/v1.18.1/internal/core/Cargo.toml)); colour
emoji exists in the Skia/FemtoVG renderers, and 1.19 adds it to the software renderer. But the
tracker is not clean: [#8646 "Missing emoji support"](https://github.com/slint-ui/slint/issues/8646),
[#12023 "wrong Unicode variant selector"](https://github.com/slint-ui/slint/issues/12023) (both
open), plus two open emoji-opacity issues. Parley's own VS16 issue
([#692](https://github.com/linebender/parley/issues/692)) is still open. Must be measured.

**Selection / input.** `TextInput` and `TextEdit` have caret, selection, clipboard, undo/redo and
expose text+selection to a11y. **Static `Text` is not selectable** — no `selectable` property in
[builtins.slint](https://github.com/slint-ui/slint/blob/master/internal/compiler/builtins.slint);
the workaround is a read-only `TextEdit` per bubble (measure its cost at 200 rows).

**Lists / media.** `ListView` is virtualized with per-item heights (plus focus fixes in 1.19).
`Image` plays animated GIF/PNG/WebP in 1.19 (not 1.18.1); SVG, drop shadows, gradients, text stroke.

**"Compiles ⇒ works" — 4.5/5.** This is Slint's strongest new score. `.slint` is compiled by
build.rs: property typos, types, element structure and callback signatures fail **at build time**,
not in a CSS parser at runtime. No CSS, no GObject names, no string property lookups. Remaining
runtime surface: binding loops (reported as errors), `Rc<RefCell>` on the Rust model side, and
callbacks. Much closer to "if it compiles, it works" than GTK; not a hard guarantee.

**Animations — 4/5.** `animate { duration, easing, delay, iteration-count }` on properties, plus
`states`/`transitions` with automatic interpolation; layout properties animate; ListView fixes in
1.18/1.19; drop shadows, gradients, rounded clipping, text stroke. No spring physics and no built-in
list insert/remove; no backdrop blur in the default renderers. Frame pacing is winit/vsync;
redraws stop when nothing animates ("Windows no longer redraw continuously", 1.19).

**Wayland / macOS.** winit backend with recent Wayland fixes (taskbar, clipboard without
data-control/GNOME/Flatpak, scale factor). **Best macOS story after GPUI**: native menu bar via
muda, `MenuItem.role` for the application menu, native context menus, Cmd accelerators shown in
menus, default font fixed in 1.19, and an official "macOS Packaging (Rust)" guide in the docs
([docs](https://slint.dev/docs/slint/)).

**Maturity / a11y / async / licence.** Strongest maturity: 1.x, fixed cadence, commercial support,
large issue base. AccessKit is a feature flag with real fixes each release (text-input content and
selection, virtualized-list focus). Async is the weak spot: `spawn_local` + channels, no tokio
integration. Licence: royalty-free desktop, GPLv3, or commercial — fine for an AGPL personal app.
Effort: **8–11k lines** (DSL + Rust glue) **(INF)**.

---

### 3. Iced 0.14 — the Elm architecture candidate

`iced 0.14.0` **2025-12-07** (11 months old; `0.15.0-dev` in-tree), 32k stars, 529 open issues,
COSMIC and a large ecosystem. 0.14 added reactive rendering, IME, headless/e2e testing,
`table`/`grid`, an animation API, markdown, auto-scroll, macOS Cmd shortcuts
([CHANGELOG](https://github.com/iced-rs/iced/blob/master/CHANGELOG.md)).

**"Compiles ⇒ works" — 5/5, the point of this candidate.** Iced is
[The Elm Architecture](https://github.com/iced-rs/iced#the-elm-architecture): one owned `State`, an
`enum Message`, a pure-ish `update`, a `view(&State) -> impl Widget<Message>`. There are **no
callbacks into shared UI state, no `Rc<RefCell>` widget tree, no stringly property lookup and no
CSS**. A re-entrant signal handler cannot exist because there are no signals; a click produces a
value that is processed in one place. Widgets are typed and generic over `Message`. This is the only
toolkit where all three of our crash classes are structurally impossible rather than discouraged.
Caveat: `unwrap`/index panics in app code are still yours, and `Task`/subscription plumbing is
manual.

**Emoji — 2.5.** cosmic-text via a hecrj fork; upstream
[cosmic-text#327 "Inconsistent emoji rendering"](https://github.com/pop-os/cosmic-text/issues/327)
is open — the same family that made GPUI render `❤️` monochrome. This is the likely kill shot.

**Selection / input — 3.** `text_editor` (multiline) has caret, selection, clipboard, undo/redo;
**the `text` widget has no selection** (no select/copy code in
[widget/src/text.rs](https://github.com/iced-rs/iced/blob/master/widget/src/text.rs)). Copying a
received message needs a custom selection layer.

**Lists / media — 3.5.** `Lazy` + `scrollable` virtualize; variable heights work but are fiddly; no
animated GIF widget. **A11y — 1.5**: still not shipped
([#1849](https://github.com/iced-rs/iced/issues/1849) open, updated 2026-11-13).

**Animations — 3.5.** `Animation<T>` with duration, easing (via `lilt`), delay, repeat,
auto-reverse and interpolation
([core/src/animation.rs](https://github.com/iced-rs/iced/blob/master/core/src/animation.rs));
`window::frames()` for frame-driven effects; custom shaders, shadows, gradients, rounded clipping.
No springs, no declarative transitions, no list insert/remove animation — all manual. Reactive
rendering means idle CPU is 0 and returns to 0 after the last frame.

**Wayland / macOS / async.** First-class winit/Wayland; macOS works with Cmd editing shortcuts but
no native menu API and no native feel work. Async is the best in the survey: `Task` and
`Subscription` over streams map 1:1 onto matrix-sdk.

---

### 4. Xilem / Masonry — best text stack on paper

`xilem`/`masonry` 0.4.0, **2025-10-29** — 12.5 months without a release, alpha, six dependents,
"major breaking changes" in the 0.4 notes
([release](https://github.com/linebender/xilem/releases/tag/v0.4.0)). Main is active (2026-11-03;
core team at Canva but funded, [Linebender Q1 2026](https://linebender.org/blog/tmil-25/)).

- **Text:** Parley; `Prose` is a read-only **selectable** widget on Parley's `PlainEditor` (same
  selection/copy path as `TextInput`/`TextArea`) —
  [text_area.rs](https://github.com/linebender/xilem/blob/main/masonry/src/widgets/text_area.rs).
- **Emoji:** Parley/HarfRust, same open VS16 issue as Slint; Parley fixes landed after 0.4.
- **Lists:** `VirtualScroll` + `understory_virtual_list 0.1.2` (variable heights) in **main**, not
  in the 0.4 crate — git pin required.
- **"Compiles ⇒ works" — 4.5:** Elm-style `Message` + typed views/props/lenses, no CSS, typed
  widget tree. Alpha, so internal downcast/ID panics remain possible.
- **Animations — 2:** no animation API in 0.4; timed repaints are hand-rolled. Vello gives clean
  gradients/clipping, but there are no springs, transitions or list animations.
- **macOS:** winit + wgpu works; no menu API, no native-feel work. Effort: **11–15k lines** **(INF)**.

Technically the most "correct" architecture, strategically the worst timing, and the weakest on the
new animation criterion.

---

### 5. GPUI — re-score of the existing experiment

Official `gpui` is **still 0.2.2 (2025-10-22)** — 13 months, no release; `main` is still 0.2.2 and
the readme points at an **unpublished** `gpui_platform` 0.1.0
([crates/gpui_platform](https://github.com/zed-industries/zed/blob/main/crates/gpui_platform/Cargo.toml)).
The de-facto path is the third-party weekly snapshot `gpui-pre 0.3.12` (2026-11-09) + `gpui-component
0.9.1`.

**Measured here:** 0.00 % idle, 130 MB RSS, 0.30 s release startup, `uniform_list` bounded while
scrolling, Wayland clipboard works — but **`❤️ ✈️ ☎️ ☺️` monochrome** (cosmic-text ignores VS16) and
**no selectable static text** (707-line input copied from an example). Both are pass/fail tests.

**"Compiles ⇒ works" — 2.5.** Typed entities and builders, but state lives in `Entity<T>` updated
through `Entity::update`, which **panics on re-entry**: `"cannot update … while it is already being
updated"`
([entity_map.rs](https://github.com/zed-industries/zed/blob/main/crates/gpui/src/app/entity_map.rs)).
That is the same failure class as our `RefCell` crash, just with a nicer message; element IDs are
still stringly (`ElementId::Name`). A solo app also cannot fork GPUI the way Discord does.

**Animations — 3.5.** `Animation` with easing closures — the docs explicitly allow physical easing
"such as springs to overshoot" — plus `with_animation`, `on_next_frame` and frame pacing. No
declarative transitions and no list insert/remove animation; shadows/gradients yes, backdrop blur
only via the platform (Zed uses macOS vibrancy). Idle returns to 0.

macOS remains its best platform (NSMenu via objc2, Cmd shortcuts, trackpad, .app bundling,
AccessKit) — but that cannot fix the text stack.

---

### 6. Makepad 2.0 — the Matrix-client precedent

Repo at 2.0.0, very active (7.3k stars, tag `release-2026-11-05`), but `makepad-widgets` on
crates.io is **1.0.0 from 2025-05-13** — 18 months stale; 2.0 means git. 2.0 uses a **runtime**
`script_mod!` DSL (hot-reloadable, "live-editable UI DSL and runtime script integration" —
[README](https://github.com/makepad/makepad)), `rustybuzz` shaping + SDF atlas, custom shader DSL.

- Precedent: **Robrix 1.0.0-alpha.1 is a Matrix client on Makepad 2.0**, shipping macOS, Windows,
  Linux, iOS, Android ([release](https://github.com/project-robius/robrix/releases/tag/v1.0.0-alpha.1)).
- **"Compiles ⇒ works" — 1.5.** The DSL is evaluated at runtime and widgets are reached through
  `ids!(...)` lookups, so a typo is a runtime failure — the opposite of Slint. Uniquely bad on this
  criterion.
- **Animations — 4:** animator/states in the DSL, shaders, SDF, blur, gradients; strong ceiling,
  frame-driven.
- **a11y: none.** [#196](https://github.com/makepad/makepad/issues/196) open since 2023; label text
  selection still impossible (2025 comment). Text input has selection/IME.
- `PortalList` virtualizes variable heights; GIF/WebP/JPEG/PNG decoders; GStreamer on Linux.

---

### 7. Dioxus native / Blitz — HTML/CSS, not a toolkit yet

`blitz 0.3.0-beta.4` (2026-10-16), `dioxus 0.8.0-alpha.3` (stable 0.7.10, Jul 2026). Blitz is a
modular HTML/CSS renderer (Stylo + Taffy + **Parley 0.13** + Vello/anyrender + AccessKit), beta by
its own README, 464 open issues.

**"Compiles ⇒ works" — 2.5:** `rsx!` markup is compile-checked, but CSS is runtime-parsed and
Dioxus signals have runtime borrow semantics — style mistakes and borrow panics survive compilation.

**Animations — 2.5:** CSS animation/transition support is incomplete in beta; no list
virtualization at all (1 000 rows = 1 000 DOM nodes). Text selection is still being finished
([#1039](https://github.com/DioxusLabs/blitz/issues/1039),
[#1050](https://github.com/DioxusLabs/blitz/issues/1050)); macOS emoji bug open
([#1453](https://github.com/DioxusLabs/blitz/issues/1453)). Highest port effort, unproven timeline
performance.

---

## Cross-cutting findings

### 1. Emoji is a text-stack question, and the field splits three ways

| Stack | Toolkits | Evidence |
|---|---|---|
| Skia SkParagraph (HarfBuzz + ICU) | **Freya** | no emoji issues in tracker; **unmeasured** — best bet |
| Parley / HarfRust | **Slint, Xilem, Blitz, Rune** | Rune measured ❤️/ZWJ ✅ here; Parley #692 open; Slint #8646/#12023 open |
| cosmic-text / swash | **Iced, GPUI** | GPUI measured VS16 ❌; cosmic-text #327 open |

The GPUI report's claim that "Parley/HarfRust and Pango handle VS16" is true of the *measured Rune
build* but overstates Parley's tracker. Treat every Parley-based candidate as "prove `❤️` at 48 px
first".

### 2. "If it compiles, it works": our three crashes, mapped

| Crash we hit | What enabled it | Structurally prevented by | Still possible in |
|---|---|---|---|
| `RefCell` double borrow in a re-entrant signal handler | callbacks + shared mutable widget state | **Iced** (no callbacks into state), **Xilem** (messages) | Freya (`Writable::write` on a borrowed value → panic), GPUI (`Entity::update` re-entry panic), Slint (Rust-side `Rc<RefCell>` models), Rune (runtime asserts) |
| Panic from a string-named GObject property lookup | runtime introspection | every Rust-builder toolkit; **Slint** (compiled property names) | Makepad (`ids!(...)` runtime lookup), GPUI (`ElementId::Name`) |
| `Gtk-CRITICAL` from a widget attached twice | runtime tree invariants | **Iced** (tree rebuilt from state), **Xilem/Masonry** (typed parent/child), **Freya** (diffed element tree), **Slint** (compiled structure) | any toolkit where you keep handles and reparent by hand |

The ranking on this criterion — **Iced 5 · Slint 4.5 · Xilem 4.5 · Rune 3.5 · Freya 3 · GPUI 2.5 ·
Blitz 2.5 · Makepad 1.5** — is the single biggest change from rev 1. It moves Iced into the
bake-off and pushes Makepad down.

No toolkit is a proof: Freya and GPUI both have runtime borrow panics, and Slint's bindings can
loop. What Iced buys is that *the compiler* enforces the single-owner rule instead of a `RefCell`
convention.

### 3. Animations: three tiers

| Tier | Toolkits | What you get |
|---|---|---|
| **Physics + choreography** | Rune | springs on every property, presence/exit transitions, layout/growth animations, per-frame audit, 0 frames at rest |
| **Declarative animation** | Freya, Slint, Makepad | property animation with easing/sequence (Freya), `animate`+states/transitions (Slint), animator/shader DSL (Makepad); list insert/remove mostly manual; idle returns to 0 |
| **Programmatic timeline** | Iced, GPUI | `Animation`/`with_animation` with easing and frame callbacks; transitions and list choreography must be written by hand; 0 idle |

Xilem and Blitz have essentially none. For "good animations throughout", Rune is in a class of its
own; Freya and Slint are the best of the shippable options; Iced/GPUI can get there with more code.

"Bling" ceiling: Rune and Freya (Skia: shadows, gradients, blur, rounded clip, custom paint) ≥
GPUI/Makepad > Slint (shadows/gradients/stroke, no backdrop blur) > Iced (shaders, shadows,
gradients) > Xilem > Blitz.

### 4. Selectable message text is rare

Only **Freya** (`SelectableText`), **Xilem/Masonry** (`Prose`) and **Rune** (text selection) give a
ready-made selectable read-only widget. Slint needs a read-only `TextEdit` per bubble; Iced and GPUI
need a custom selection layer; Makepad and Blitz cannot do it today.

### 5. Every port is the same rewrite; the difference is inventory

`crates/app/src` is 23 185 lines, of which `src/ui` is 12 694 and CSS 2 308. `core`, the `Backend`
trait, `MockBackend` and `model.rs` transfer unchanged everywhere.

| Need | Freya | Slint | Rune | Xilem | Iced | GPUI | Makepad |
|---|---|---|---|---|---|---|---|
| Virtual list, variable rows | ✅ per-item | ✅ ListView | ✅ | ⚠️ git-only | ⚠️ Lazy | ⚠️ uniform/list | ✅ PortalList |
| Selectable static text | ✅ | ❌ | ✅ | ✅ | ❌ | ❌ | ❌ |
| Multiline input + undo | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ build it | ✅ |
| Animated GIF | ✅ | ⚠️ 1.19 | ❌ | ❌ | ❌ | ❌ | ✅ decoder |
| Video / voice | ✅ freya-video | ⚠️ Rust | ✅ Player | ❌ | ❌ | ❌ | ✅ GStreamer |
| Context menu / popup / tooltip | ✅ | ✅ | ✅ kit | ❌ | ⚠️ | ⚠️ | ✅ |
| AccessKit | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ | ❌ |

(✅ shipped; ⚠️ caveats; ❌ build it. From repo trees/changelogs above; **INF** where docs are thin.)

### 6. macOS reality check

- **Best:** GPUI (Zed: NSMenu, Cmd, trackpad, .app), then Slint (native menu bar, Cmd accelerators,
  official macOS packaging guide), then Makepad (Robrix ships macOS).
- **Middle:** Freya (Metal + winit, custom-drawn chrome; consistent, not native), Iced (winit, no
  menu API), Rune (macOS now first-class with `rune-mac` helpers, unreleased).
- **Weak:** Xilem, Blitz.

If "native-ish macOS" outranks "Beeper-like polish", Slint moves to #1. I weighted polish/motion
slightly higher because Linux is the daily driver and the spec is explicitly a Beeper clone.

### 7. NixOS / disk is a gate

Freya's Skia prebuilt must match the crate hash; rust-skia's bundled `gn`/`ninja` are documented as
broken on NixOS. Solvable by pinning `skia-binaries` in `flake.nix` (vykar does), but it is a day of
work and a multi-GB source build if it goes wrong — on a 93 % full disk. Slint's default renderers,
Iced, Xilem, GPUI and Rune are pure Rust. **Prove `cargo build` + an empty window in the devshell
before writing view code.**

---

## Recommendation

### Bake-off: Freya, Slint, Iced

Reuse the `docs/experiments/*/REPORT.md` harness exactly (1 000-chat inbox, grouped timeline,
composer, Ctrl+K, 400 px compact; same mock data; headless sway; `/proc` RSS; 10 s idle CPU; medians
of 3–5) and add three tests, in this order:

1. **Emoji lab (before any UI work).** `❤️ ✈️ ☎️ ☺️`, ZWJ people/family, skin tones, regional flags,
   keycaps — in a message body and at 48 px isolation. Pass = colour, one glyph per ZWJ sequence.
   `❤️` at 48 px is the most informative pixel in this survey.
2. **Selection + composer.** Select a received message with the mouse, Ctrl+C, `wl-paste` in
   headless sway (the GPUI report's loop); composer: click-to-place caret, drag-select, Shift+arrows,
   Ctrl+A/C/V/X, undo/redo across several edits, Enter vs Shift+Enter, emoji inserted at the caret.
3. **Crash soak + motion.** 10-minute scripted soak: rapid chat switching (10/s), resize across the
   720 px breakpoint, scroll 1 000 rows in both directions, type/send/undo in a loop, stream updates
   arriving mid-interaction. Count panics and stderr warnings (a clean run is the point). Then
   measure: one property animation, one list insert/remove, one overlay transition — idle CPU must
   return to 0.00 % and idle frames to 0 after each; capture 60 fps scroll and the animation on
   video.

Plus the existing metrics: debug/release startup (map), idle RSS, scroll bench, binary size,
incremental rebuild, compact screenshot. Run the emoji test on macOS too if a machine is available
(Skia vs Parley vs cosmic-text diverge there; Blitz has an open macOS-only emoji bug).

### Finalist 1 — Freya (best fit, highest ceiling)

Wins on emoji stack diversity, selectable text, multiline input, per-item virtual scrolling,
GIF/video, AccessKit, tokio-friendly async, and a real animation API; 0.5's changelog reads like
this app's requirement list.

Day-1 gates: `freya` builds in the Nix devshell (Skia pinned; record disk delta); colour emoji incl.
VS16 at 1.57 scale on Hyprland; winit IME smoke test (compose key + CJK); 0.00 % idle after
animations. Kill if emoji regresses unfixably, Skia cannot be packaged, idle CPU > 1 %, or IME is
broken.

### Finalist 2 — Slint (stability + compile-time safety)

If Freya fails a gate, Slint is the only candidate that is both shippable today and structurally
safer than GTK: compiled DSL, stable 1.x, AccessKit, native macOS menus, pure-Rust renderers,
animated GIF in 1.19, virtualized `ListView`, declarative property animation.

Its two questions are the same two tests: does `❤️` render in colour, and is a read-only `TextEdit`
per message acceptable (measure cost at 200 bubbles)? If both pass, Slint is the lower-risk
long-term daily driver even with a slightly lower polish ceiling.

### Finalist 3 — Iced (the architecture bet)

Include it because it is the only candidate that would have made all three of our crashes
impossible, and because its async model is the best fit for matrix-sdk. It is also the cheapest to
kill: if `❤️` is monochrome and static text still cannot be selected, stop after the first day. If
(improbably) it passes both, Iced's safety + ecosystem + async likely outweigh its weaker theming.

### Not a finalist — Rune, but keep it as the reference

Rune scores 4.00 and is the only candidate whose emoji, selection, idle CPU and startup are measured
on this machine. It is excluded solely by the release gate (0.0.1, no tags, "revs can move an app's
output"). Re-run the existing `exp/anomaly-ui` slice when there is a tag or a "Wayland text/IME
done" milestone; if that lands before the bake-off finishes, add it as a fourth finalist.

### Triggers to revisit the rest

- **Xilem/Masonry:** a 0.5 release shipping `VirtualScroll`, `Prose` and any animation story; then
  it jumps to #2 on text quality + compile-time safety.
- **Iced:** AccessKit merged (#1849), a cosmic-text VS16 fix, and selectable text.
- **GPUI:** an official ≥0.3 release with `gpui_platform`, selectable text, and a VS16 fix.
- **Makepad:** AccessKit + selectable labels + a compile-time DSL.
- **Blitz/Dioxus:** a widget layer with virtualization and finished text selection.

---

## Sources (fetched 2026-11-15)

**Measurements (local, this repo)**
- `git show exp/anomaly-ui:docs/experiments/anomaly-ui/REPORT.md` — GTK vs Rune numbers, Rune emoji re-check.
- `git show exp/gpui:docs/experiments/gpui/REPORT.md` — GTK vs Rune vs GPUI numbers, VS16 failure, clipboard proof.

**Release metadata**
- crates.io API: [freya](https://crates.io/crates/freya) 0.5.2 (2026-11-11),
  [xilem](https://crates.io/crates/xilem) 0.4.0 (2025-10-29), [masonry](https://crates.io/crates/masonry) 0.4.0,
  [iced](https://crates.io/crates/iced) 0.14.0 (2025-12-07),
  [slint](https://crates.io/crates/slint) 1.18.1 (2026-09-21),
  [makepad-widgets](https://crates.io/crates/makepad-widgets) 1.0.0 (2025-05-13),
  [dioxus](https://crates.io/crates/dioxus) 0.8.0-alpha.3 / 0.7.10,
  [blitz](https://crates.io/crates/blitz) 0.3.0-beta.4 (2026-10-16),
  [gpui](https://crates.io/crates/gpui) 0.2.2 (2025-10-22),
  [gpui-pre](https://crates.io/crates/gpui-pre) 0.3.12 (2026-11-09),
  [gpui-component](https://crates.io/crates/gpui-component) 0.9.1 (2026-11-09).

**Primary docs and trackers**
- Freya: [0.5 announcement](https://freyaui.dev/posts/0.5) ·
  [selectable_text.rs](https://github.com/marc2332/freya/blob/main/crates/freya-components/src/selectable_text.rs) ·
  [virtual_scrollview.rs](https://github.com/marc2332/freya/blob/main/crates/freya-components/src/scrollviews/virtual_scrollview.rs) ·
  [workspace Cargo.toml](https://github.com/marc2332/freya/blob/main/Cargo.toml) ·
  [freya-animation](https://github.com/marc2332/freya/tree/main/crates/freya-animation) ·
  [generational-box docs](https://docs.rs/generational-box/latest/generational_box/).
- Slint: [CHANGELOG](https://github.com/slint-ui/slint/blob/master/CHANGELOG.md) ·
  [1.18.1 core Cargo.toml](https://github.com/slint-ui/slint/blob/v1.18.1/internal/core/Cargo.toml) ·
  [language docs (Animations, macOS Packaging)](https://slint.dev/docs/slint/) ·
  [#8646](https://github.com/slint-ui/slint/issues/8646) ·
  [#12023](https://github.com/slint-ui/slint/issues/12023).
- Iced: [README / The Elm Architecture](https://github.com/iced-rs/iced#the-elm-architecture) ·
  [CHANGELOG](https://github.com/iced-rs/iced/blob/master/CHANGELOG.md) ·
  [animation.rs](https://github.com/iced-rs/iced/blob/master/core/src/animation.rs) ·
  [#1849 accessibility](https://github.com/iced-rs/iced/issues/1849) ·
  [widget/src/text.rs](https://github.com/iced-rs/iced/blob/master/widget/src/text.rs).
- Rune: [README](https://github.com/anomalyco/rune) · [CHANGELOG](https://github.com/anomalyco/rune/blob/main/CHANGELOG.md) ·
  [PLAN.md](https://github.com/anomalyco/rune/blob/main/PLAN.md) ·
  [crates/rune-mac](https://github.com/anomalyco/rune/tree/main/crates/rune-mac).
- Xilem: [v0.4.0 release notes](https://github.com/linebender/xilem/releases/tag/v0.4.0) ·
  [Linebender Q1 2026](https://linebender.org/blog/tmil-25/) ·
  [masonry widgets](https://github.com/linebender/xilem/tree/main/masonry/src/widgets) ·
  [Prose/TextArea source](https://github.com/linebender/xilem/blob/main/masonry/src/widgets/text_area.rs).
- GPUI/Zed: [crates/gpui/Cargo.toml](https://github.com/zed-industries/zed/blob/main/crates/gpui/Cargo.toml) ·
  [entity_map.rs (re-entrancy panic)](https://github.com/zed-industries/zed/blob/main/crates/gpui/src/app/entity_map.rs) ·
  [animation element](https://github.com/zed-industries/zed/blob/main/crates/gpui/src/elements/animation.rs) ·
  [crates/menu](https://github.com/zed-industries/zed/tree/main/crates/menu).
- Parley/cosmic-text: [parley#692](https://github.com/linebender/parley/issues/692) ·
  [cosmic-text#327](https://github.com/pop-os/cosmic-text/issues/327).
- Makepad: [repo](https://github.com/makepad/makepad) ·
  [accessibility #196](https://github.com/makepad/makepad/issues/196) ·
  [Robrix 1.0.0-alpha.1](https://github.com/project-robius/robrix/releases/tag/v1.0.0-alpha.1).
- Blitz: [README/status](https://github.com/DioxusLabs/blitz) ·
  [text selection #1039](https://github.com/DioxusLabs/blitz/issues/1039) ·
  [macOS emoji #1453](https://github.com/DioxusLabs/blitz/issues/1453).
- Skia on NixOS: [skia-bindings README](https://github.com/rust-skia/rust-skia/blob/master/skia-bindings/README.md) ·
  [prebuilt binaries](https://github.com/rust-skia/skia-binaries) ·
  [flake pinning example](https://github.com/borgbase/vykar/blob/main/flake.nix).
