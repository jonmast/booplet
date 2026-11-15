# UI toolkit bake-off brief (shared by all finalist agents)

Finalists (from docs/research/ui-toolkit-survey.md): **Freya, Slint, Iced**. Reference numbers: GTK,
Rune, GPUI in `git show exp/anomaly-ui:docs/experiments/anomaly-ui/REPORT.md` and
`git show exp/gpui:docs/experiments/gpui/REPORT.md` (reuse their slice/mock data as a template:
`git show exp/gpui:crates/gpui-ui/...`).

## Setup (mandatory)
- Worktree: `git -C /home/jon/beeper-lite worktree add /home/jon/beeper-lite-wt/<tk> -b exp/<tk>-bake`
  from current main. Never edit the main checkout.
- Crate `crates/ui-<tk>` (package `beeper-lite-<tk>`), depend on `beeper-lite-core` for types; mock
  data only (no live account, no D-Bus secrets: unset DBUS_SESSION_BUS_ADDRESS).
- Shared `CARGO_TARGET_DIR=/home/jon/beeper-lite/target`. Never `cargo clean`. Check `df -h /` before
  release builds; keep >= 6 GB free; delete `target/release` artifacts of your crate after measuring.
  Build via `nix develop -c cargo ...` (edit the worktree's flake for extra libs only).
- Headless GUI: /home/jon/beeper-lite/scripts/qa (README) or a private headless sway; GPU toolkits may
  need `WLR_RENDERER=vulkan` + LD_LIBRARY_PATH for libvulkan/libEGL/libfontconfig (see GPUI report).
  Don't touch the user's Hyprland session. Kill every process you start.
- Commit small and often on your branch.

## Gate tests first (stop and report early if a gate fails hard)
1. Emoji lab at 48 px and 15 px: ZWJ family/couple, skin tones, flags, **VS16 (❤️ ☺️ ✈️ ☎️) in colour**.
2. Selection: select static message text with mouse and copy (verify via `wl-paste`); composer
   multiline caret/selection/clipboard/undo.
3. 10-minute soak (scripted scroll/switch/type via wtype + pointer) with zero panics; idle CPU returns
   to ~0 after animations stop.

## Slice
- Inbox: 1000 chats, virtualized, avatars, network badge, unread pill, preview, time.
- Responsive: >= 640 px sidebar + chat; < 640 px single chat full height + thin icon strip; Ctrl+K
  switcher with fuzzy search.
- Timeline: variable-height bubbles (short, long wrapped, reply quote, image 3:2 and tall, reactions),
  day separators, grouping, back-pagination, stick-to-bottom.
- Composer: multiline, Enter sends (mock), Shift+Enter newline.
- Animations (the user wants "bling" + good animation throughout): new message slide/fade in;
  sending -> sent tick transition; chat switch transition; hover/press states on rows and bubbles;
  reaction pop (spring/overshoot); sidebar collapse/expand on resize; Ctrl+K palette open/close;
  smooth scroll/kinetic; unread pill count change. Look polished: rounded clipping, soft shadows,
  gradient/accent, dark theme like Beeper (see docs/design/ux-spec.md).

## Metrics (same method as previous reports)
startup (release), idle RSS, RSS after 160-step scroll, idle CPU, CPU + frame times during animations
(p50/p95/p99 if measurable; note dropped frames), release binary size, cold release build time,
emoji/selection results with screenshots, Wayland fractional scaling, macOS build story (deps,
bundling; try `cargo check --target aarch64-apple-darwin` if the target is installable cheaply, else
document), **crash-safety notes**: every runtime panic/assert hit, count of `unwrap`/`expect`/
`RefCell`/string-keyed lookups your slice needed, how state flows (messages vs callbacks), what the
compiler caught for you.

## Deliverable
`docs/experiments/<tk>/REPORT.md` in the worktree: numbers table vs GTK/Rune/GPUI, screenshots
(emoji lab, wide, 400 px, animations as frame sequences or short webm), honest pros/cons, effort
estimate for a full port, and a 1-10 score on: performance, bling/animation, crash-safety, macOS,
maturity, dev ergonomics. Reply with a ~20-line summary.
