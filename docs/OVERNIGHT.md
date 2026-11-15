# Overnight plan (2026-11-15) — coordinator-owned

User brief (signed off for the night): thoroughly evaluate UI toolkit candidates with several review
rounds and DECIDE the winner (needs "bling" + our performance targets + good animations throughout);
add macOS support; use subagents for all work; loop QA until polish is really good.

## Standing rules
- Max 5 subagents at once. All work by subagents; coordinator only plans/reviews/decides.
- Live account read-only (no sends/receipts/typing/account-data). Never run live-send. Single-writer
  store: one live process at a time, ever (only one agent may hold the live lock — use
  `/tmp/blqa/live.lock` via `flock`).
- Disk tight: shared CARGO_TARGET_DIR unless a toolkit forces otherwise; never `cargo clean`; delete
  release artifacts after measuring; check `df` before big builds (keep >= 6 GB free).
- GTK app (crates/app) stays the user's daily driver and must keep building. New UI goes in its own
  crate (`crates/ui-<toolkit>`) on branch `ui/<toolkit>` in a worktree under /home/jon/beeper-lite-wt/,
  merged to main only when it builds and passes QA; GTK stays selectable until parity.
- Commit small and often (provider outages).
- Agent reuse (user): don't resume a subagent that has already done a lot of work (full context) or
  has been idle a while (cold cache). Start a fresh agent with a self-contained brief instead; point
  it at commits/docs for history. Resume only short-lived agents interrupted mid-task (e.g. a 503)
  or for a one-line instruction while still running. Ask finishing agents to leave state in the repo
  (report/doc + commits) so a fresh agent can pick up.

## Heavily weighted criterion (user, added late)
"If it compiles, it works." Today's GTK crashes were runtime-only: RefCell double-borrow via
re-entrant signal handlers (d55cf10), string-named GObject property lookup panic (1cbf00a),
Gtk-CRITICALs from widgets attached twice. Score each toolkit on: typed properties/events vs
stringly-typed; ownership/state model (single-owner state + message passing / Elm-style or
signals that can re-enter; need for Rc<RefCell>); runtime panics in its API surface; layout or
style errors caught at compile time vs at runtime (CSS parser errors); count of panicking calls
in a typical port. In the port: forbid RefCell borrows across callbacks, `unwrap()` on UI paths,
and stringly-typed lookups; enforce with clippy lints where possible.

## Phases
1. Desk survey -> top 2-3 (ses_e22785352ffez1LQjLZMb5HAV9) -> docs/research/ui-toolkit-survey.md
2. Bake-off: same slice per finalist (inbox 1000 rows, variable-height timeline with images,
   composer, Ctrl+K, 400px compact + wide sidebar layout) PLUS an animation set: list insert/remove,
   chat switch transition, hover/press states, reaction pop, sidebar collapse, smooth scroll, message
   send (sending -> sent). Metrics: startup, idle/scrolled RSS, idle CPU, frame times during
   animations, binary size, emoji (ZWJ/skin/flags/VS16), selection/copy, macOS build story.
   Worktrees exp/<toolkit>-bake.
3. Reviews: 2 independent reviewer agents score finalists blind-ish from reports + screenshots;
   coordinator decides; write docs/decisions/ui-toolkit.md (ADR).
4. Port: core-facing Backend trait reused; build the winner UI to feature parity with GTK (inbox,
   rail filters, timeline, media, composer w/ emoji + :shortcode, reactions/replies/edits view,
   Ctrl+K, compact + wide responsive, chat info, accounts) with animations throughout; mock + live
   (read-only) backends; live-send feature gate preserved.
5. macOS: core platform audit (secrets trait: Secret Service / Keychain via `keyring`, dirs via
   `directories`, no D-Bus assumptions), cfg-gated code, Cmd shortcuts, .app bundle recipe.
   Verify with `cargo check --target aarch64-apple-darwin` where feasible; actual run needs the user's Mac.
6. QA loop: probes on headless sessions for the new UI -> fix batches -> re-probe until no P0/P1
   and polish review passes.

## Status log
- Survey done: Rune scored top but excluded (0.0.1, untagged). Finalists Freya / Slint / Iced.
  Iced = only design where our 3 GTK crash classes are structurally impossible.
- Bake-off brief: docs/experiments/BAKEOFF.md. Freya started (ses_e226cf3fdffeXhXJngoN7BZv9O).
  Slint + Iced queued for the next free slots (bug-fix agents still running: images, emoji, layout,
  new-messages divider).
- User overrode the release gate: Rune is back in as a 4th finalist (pin an exact git rev; churn is
  acceptable for an unreleased app). Rune bake-off extends the existing exp/anomaly-ui slice
  (fontconfig fix applied) with the BAKEOFF.md animation set, crash soak and metrics. Queue order for
  free slots: Rune, Iced, Slint.
- accounts-wizard probe (GTK) done: 0 P0 / 1 P1 / 5 P2 / 6 P3 (docs/qa/probes/accounts-wizard.md).
  Not fixing in GTK (mock-only feature, GTK being replaced); fold into the port's acceptance criteria:
  Settings/wizard need close buttons + Escape that closes the topmost layer only; toasts on top;
  friendly validation errors; Back works in multi-flow chooser.
- Rune bake-off started (ses_e22636449ffeaRNKZMZcLtHtNR), branch exp/rune-bake from exp/anomaly-ui.
- Sidebar bug FIXED (8fcbd17, af37574, c251879): a stale "compact" pin in ui-state.json (written by a
  preview/mock run) was honoured at any width. Now versioned (v1 pins reset), preview overrides never
  persist, narrow pins expire on widening, "Compact pinned" pill when pinned wide. 22-check
  scripts/qa/layout-responsive.sh passes. User's file already migrated to mode:auto.
- Iced bake-off session created then paused (cap): resume ses_e225e7801ffesMjYlgdJKiT9K1 when a slot
  frees. Running: images, emoji, new-messages divider, Freya, Rune.
- 00:24 provider 503 outage errored all 6 agents. Resumed by session ID (5, at cap): images
  ses_e22811b39ffeuQESBk8NbxNhvO, emoji ses_e2280f1aaffeBJDe6Ma9NSUM2f, divider
  ses_e2276dad2ffe2W2zJIwY8LxDg8, Freya ses_e226cf3fdffeXhXJngoN7BZv9O, Rune
  ses_e22636449ffeaRNKZMZcLtHtNR. Queued: Iced ses_e225e7801ffesMjYlgdJKiT9K1, voice probe
  ses_e23fd18fcffegX3mchalkhuv7b (its session /tmp/blqa/voice-33 is still up), then Slint.
  Main tree had uncommitted WIP from emoji/images/divider agents; each told to commit only its hunks.
- Images FIXED (ff68bdb, a777c43, 49e0ede, accee65): bridges send a "Waiting for attachment" notice and
  then edit it into the image; mapper read the original placeholder. Also late textures never
  repainted rows. Verified live (SMS, Signal, WhatsApp JPEGs, avatars). Open: HEIC (iPhone photos;
  needs libheif), stickers rendered as text, og:image link previews not fetched -> port acceptance
  list + GTK follow-up batch. Iced bake-off resumed in the freed slot.
- Divider FIXED (c175cdd). User reported bad inbox order (must be most-recent-message first, pinned
  on top): queued as the divider agent's next task (ses_e2276dad2ffe2W2zJIwY8LxDg8), fix in core.
- Rune bake-off DONE (exp/rune-bake 76d50dc, docs/experiments/rune/REPORT.md): all gates pass
  (VS16 colour emoji, selection test, 600 s soak 0 panics, idle 0.00 %), 0.21 s, 100 MB idle,
  41.8 MB binary, springs everywhere. Scores perf 9 / bling 10 / crash 6 / macOS 4 / maturity 2 /
  ergonomics 9; 8-12 weeks to parity. Its "IME hard blocker" doesn't apply (IME not required).
  Slint bake-off started in the freed slot.
- INCIDENT: "attach a file" picker kept popping up on the user's real desktop. Cause: QA
  dbus-run-session private buses inherit XDG_RUNTIME_DIR=/run/user/1000 + WAYLAND_DISPLAY=wayland-1
  (the user's Hyprland) and D-Bus-activate xdg-desktop-portal-kde when a test clicks Attach.
  Killed 334 leaked portal processes (scripts/qa/kill-leaked-portals.sh), stopped stale voice-33
  session. Harness fix (private runtime for the bus, no service activation, GDK_DEBUG=no-portals)
  assigned to the emoji agent as top priority; all bake-off agents warned; Freya told to reap ~30
  leaked sway sessions.
- User live-send test #2 (worktree beeper-lite-wt/smoke @18ea43c, launched by coordinator, exit 0).
  Bug: latest messages missing in a bridged DM -> agent ses_e2007b578ffeXNMjixU4fb3ttf (Slint paused
  to free the slot; resume ses_e201a9e24ffe6nvWxVvao2erFF). Log also shows a GTK layout flood at
  ~701 px wide: "GtkStack exceeds AdwApplicationWindow width: requested 765 px, 701 available" and
  Gtk-CRITICAL "Allocation width too small ... AdwBin needs 217" -> sidebar+chat minimum widths exceed
  the 640 breakpoint. DEFERRED per user (GTK is being replaced); carry the lesson into the port:
  breakpoint must exceed sidebar min + chat min.
- Policy (user): no more GTK-only UI fixes. Keep fixing core/live bugs (sync, timeline, sort, media)
  since they carry over to the new UI.
- DISK EMERGENCY: 2.3 GB free. Cause: flake.nix shellHook forced CARGO_TARGET_DIR=$PWD/target, so
  every worktree built its own target. Deleted gpui/rune/slint/smoke worktree targets -> 9.5 GB free.
  Fixed flake to respect an existing CARGO_TARGET_DIR (a5c985a, verified). Slint paused at 2da6cce
  (emoji: femtovg needs Noto Color Emoji primary and breaks Latin advances; software renderer fails;
  Skia untested) — resume when disk allows.
- Inbox order FIXED (9aacac0, 3662316, d8a5647, 96e2d68, 3248447): sort key was the newest of ANY
  event (state/reactions/edits bumped chats; message-less rooms mapped to "now"). Now pinned first,
  then newest real message (reactions/edits/state/bridge notices don't reorder); cache v3 migration.
  Live: 0 rows with key > 60 s above latest message. Divider work complete (c175cdd..18ea43c).
  QA harness portal isolation landed (091bba2).
- Second 503 outage: resumed timeline, emoji, Freya, Iced. Slint held (disk 6 GB; needs Skia
  build) until Freya frees target/release (3.5 GB). 4/5 slots used deliberately for disk headroom.
- Emoji DONE (b741f64, 816b38d, ed133f6, 4be65b9, 3276c1d): empty picker = GtkEmojiChooser (itself a
  popover) nested inside another popover, never allocated. Own picker + Slack-style :shortcode:
  completion; data/ranking/trigger logic in beeper-lite-core::emoji (16 tests) for reuse by the
  new UI. Slint resumed (disk 14 GB) with Skia emoji gate first.
- Freya bake-off DONE (exp/freya-bake, docs/experiments/freya/REPORT.md): all text gates pass
  (☺️ needs a 60-line emoji-run span split), 10-min soak 0 panics, 0.15 s startup, 96 MB idle,
  0.07 % idle CPU, 37.5 MB binary. Crash-safety 5.5 (runtime hook-order/borrow panics possible),
  ergonomics 5 (several footguns), maturity 5.5 (one maintainer). 6-9 weeks to port.
- User: port estimates in human-weeks are wrong. Calibration: the GTK app (~24k lines in crates/app)
  went from first commit 2026-11-14 02:15 to feature-rich in about a day of parallel agent work.
  Reviewers/ADR must estimate in agent-hours relative to that; effort is NOT a deciding factor
  between finalists, only per-feature risk (things the toolkit can't do) is.
- Iced bake-off DONE (exp/iced-bake): VS16 needs a 15-line vendored cosmic-text patch; selection via
  read-only text_editor per bubble; crash-safety 9 (all 3 GTK crash classes impossible); animations
  expensive (bling 4: no subtree opacity/transform, 45 manual fade sites); 0.43 s, 107 MB, 0.00 %
  idle, 29.9 MB binary.
- Review round 1: reviewer A started (docs/experiments/REVIEW.md brief); reviewer B after Slint.
- Reviewer A DONE (f896484, docs/experiments/review-a.md): Rune 7.88 > Iced 7.12 > Freya 6.66
  (Slint unscored). Rune 10/10 agent verifiability (--snap --at t virtual time, frame strips,
  --trace per-frame rects/opacity, Runtime::frame(dt)). Caught overclaims: Rune composer multiline/
  Enter/undo unproven (identical screenshots); Iced animation frames duplicated, frame-time claim
  inconsistent; Freya pop/sidebar animations weaker than claimed. Flips to Iced if crash weight
  >= ~42 %. Reviewer B starts when Slint reports.
- macOS core DONE (f9273df, 74f447c, docs/research/macos-port.md): SecretStore trait (Linux Secret
  Service unchanged, byte-identical attributes tested; macOS Keychain via keyring), directories crate
  (Linux paths asserted identical), /proc gated. `nix develop .#macos-check -c cargo check -p
  beeper-lite-core --target aarch64-apple-darwin` passes. Live session verified loading after change.
  Linking/running needs a real Mac.
- Disk at 3.6 GB again -> cleanup agent (light) launched. Result: 22 GB free (dedup 13.3 GB etc.).
- Missing latest messages FIXED (2a7d674, b488168): event cache tail was 2h45m behind the server
  because our own `bl` diagnostics advanced the shared sync token without storing events; timeline can
  only paginate backwards. Fix: on open, compare cache tail vs /messages and clear+repaginate if
  stale. Live verified (newest 15:02 -> 17:47). Follow-ups assigned to same agent: bl sync-token
  hygiene; ~3.2 s first-page delay for empty-cache rooms (223/245).
- Port acceptance (user feedback on GTK emoji picker: works, but "disconnected", pops up centred in the
  message pane): in the new UI the picker must be visually attached to its origin — anchored to the
  emoji button, opening upward from the composer edge, same width as/aligned to the composer
  (Slack/Discord style), grows out of the button with a spring (scale+fade from the button's
  position), composer stays visible and focused, typing filters the picker. The :shortcode popup
  likewise hugs the caret/composer top edge. Not fixing in GTK.
- Slint bake-off DONE (exp/slint-bake, docs/experiments/slint/REPORT.md): emoji passes only with a
  bundled Twemoji COLRv0 font behind Latin in fontique (parley ignores VS16, #692; software renderer
  draws nothing); selection via read-only TextInput per bubble (lost on row recycle); compiler caught
  all .slint mistakes, but a runtime binding-loop panic and a silent -24 px composer collapse were hit;
  157 ms start, 103 MB, 0 % idle; new-message animations 4-8 fps in lazy mode, no spring, no scroll
  anchoring; soak incomplete. Reviewer B (fresh agent) started on all four.
- Signal UUID preview senders FIXED (110fb7f, 1775f37, dd14adb, 88259f4): core resolves member ->
  on-demand m.room.member -> per-message profile -> global profile -> "Someone"; DMs no prefix;
  cache v4 migration. Live: 4 UUID labels -> 0. Residual localpart fallback at timeline.rs:1291
  left for the port.
- Reviewer B DONE (0e4fb84): Rune 8.02 > Slint 7.55 > Freya 6.90 > Iced 6.82 (adjusted after reading
  A: Rune 7.91 / Slint 7.55 / Iced 7.02 / Freya 6.81). New: Slint PopupWindow steals composer focus;
  its 4-8 fps is a metrics mode, unproven either way; Slint slice had zero tests.
- DECISION: **Rune** (both reviewers first). Foundation agent started: ADR docs/decisions/ui-toolkit.md,
  branch ui/rune (wt beeper-lite-wt/ui-rune), pinned rev, crates/ui-rune with state model, backend
  adapter, live-send gate, animation primitives, responsive shell, snap/trace harness + motion-lint,
  mock slice with proven multi-line composer, docs/port/rune-port.md work packages. Feature agents fan
  out from those packages.
- Sync hygiene + open delay FIXED (32b53e0..e49db3b): every bl sync retains events in the event
  cache (live: retained 246/246, missing 0); empty-cache rooms seeded with one /messages call; first
  paint cold 3.9 s -> 0.72 s (one round-trip), warm 0.27 s. Git tangle: dangling dd14adb/88259f4
  re-applied as 8e620a7. Rule: agents never reset/amend main.
- Coordinator launched live-send for the user from beeper-lite-wt/smoke @b488168 (all fixes:
  images, divider, sidebar, order, emoji, missing messages). Log /tmp/beeper-lite-user-run.log.
- macOS core audit/refactor started (SecretStore trait, directories crate, Linux paths/keys
  byte-identical; cross-check if cheap).
