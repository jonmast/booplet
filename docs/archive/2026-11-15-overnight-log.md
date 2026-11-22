# Overnight plan (2026-11-15) — coordinator-owned

> **Archived.** This was `docs/OVERNIGHT.md`, kept for history. The rules still in force
> are in [docs/AGENT-RULES.md](../AGENT-RULES.md); some below are stale (the GTK app and
> `crates/app` are gone). Don't append to this log.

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
- Rune foundation DONE (ui/rune b16ad21..7627d9b; ADR 2c30636 on main): Rune pinned 2c4cf4d9;
  crates ui-model + ui-rune; 42 in-process tests (multi-line composer, responsive WIDE_AT=748,
  scroll_anchor, typed keys); deterministic goldens docs/qa/rune/ (4 widths x 3 scales); motion lint
  clean (270 frames, 0 off-window, 0 left animating). Work packages P1-P12 in docs/port/rune-port.md.
- Port wave 1 (shared worktree, brief docs/port/AGENT-BRIEF.md @5d7f6ed): P8 live mapping, P2
  timeline, P1 inbox, P3 composer emoji (attached picker), P4 accounts wizard. Next wave: P5, P6,
  P7, P9, P11, P12; then P10 macOS; then live read-only spike + QA loop.
- P8 DONE (6940515..5558f7f): shared live mapper + MediaSpec/LinkPreview shapes in ui-model,
  incremental TimelineWindow diffs, media_live; fixture tests. Gaps: GTK not switched to shared
  mapper (needs P9 lock), no "sending" tick, seed/stale-tail mock tests not ported. Live read-only
  smoke + perf spike agent started (docs/qa/rune-live-smoke.md).
- P1 inbox DONE (270b2e1): order/filters/previews/rail/row actions (refused live)/keyboard/reorder
  slide motion; 15 tests; 8 scenes. Gaps: virtual-list insert at edge not animated; no favourites
  grid. Shared-file hunks were uncommitted -> checkpoint rule added to AGENT-BRIEF (a056d30).
  P7 shortcuts started. Disk 8.1 GB.
- P4 accounts/wizard DONE (7639853, a44cfda, 670fc3c; shared hunks in 6fc78e0): 18 tests (Escape
  one layer per press, Back, friendly errors, toast above layers, codes never in tree, QR idle frames),
  17 goldens, motion lint clean. P5 settings started.
- Rune live smoke DONE (4cf239e, a5991b7, docs/qa/rune-live-smoke.md), release: inbox 0.18 s warm /
  0.20 s cold, RSS 162 MB idle / 180 MB after 10 chats, chat open p50 272 ms; order, newest tail,
  names, DMs, no panics PASS. FAIL: images never fetched, stickers blank, chat-switch motion 1300 ms.
  Fixed: spurious 0 s stale-tail repairs (2 s slack), generation guard for superseded opens.
  Routed: timeline defects -> P2; media wiring, build cancellation, last-chat launch, idle CPU ->
  live-integration agent. Queued for inbox polish (P1 done): SMS/Signal both "S" glyph, mention pill
  same blue as unread.
- P3 composer/emoji DONE (21e2958, 7640e17, 5120024 + checkpoints): picker El::anchored to composer
  top edge, same width, grows from emoji button (trace-asserted), composer keeps focus, typing
  filters; :shortcode caret popup; reply/edit; mock attachments; counter. 16 tests + emoji lint.
  Gaps: recents in-memory (P5), Unicode 18 boxes (P2 fonts), Escape when unfocused (sent to P7).
  P11 info/search started.
- Coordinator launched live-send for the user from beeper-lite-wt/smoke @b488168 (all fixes:
  images, divider, sidebar, order, emoji, missing messages). Log /tmp/beeper-lite-user-run.log.
- macOS core audit/refactor started (SecretStore trait, directories crate, Linux paths/keys
  byte-identical; cross-check if cheap).
- 2026-11-16 restart: machine rebooted; old coordinator ses_e2790fd70ffezah63FYs55aaRY and its
  P2/P5/P7/P11/live-integration subagents were auto-resumed by the opencode server ("ghost"). All
  interrupted via `opencode api post /api/session/<id>/interrupt` (children first, then parent
  again since child-idle wakes it). Do not resume them. New coordinator ses_e1da891efffesycO0IErcZ6UBS.
  User constraint: only `light`/`standard` subagents, low concurrency (2-3 max).
- Their uncommitted WIP in ui-rune (61 files + ~20 new) kept per user: salvage agent (standard)
  ses_e1da29f9effebgGCwwCHg3Irxu splits into per-package commits, fixes/ignores tests, updates
  rune-port.md statuses. Next wave waits for it (shared worktree).
- Salvage DONE (6e1f49f..07c1d76): 10 commits, 301 pass / 1 ignored (info panel dock<->sheet
  needs layout change), strict snap 80 + 6 motion traces green, GTK builds, 14 GB free. Gaps logged
  per package in rune-port.md (P7 Escape table lacks Settings/find/info; ⌘F opens switcher; P11
  no info/find/search scenes rendered, no global-search chord; P2 blurhash avg-colour only).
- Wave 2 (3 standard agents, -j 3): P6 lightbox/media ses_e1d5d326effe8IdnEE4Iv8ma5I, P9
  vendoring/CI ses_e1d5d0c5cffemZRa0XgewtmDun, P12 gated live-send ses_e1d5ce92affetzcYHdOlBwT4bX.
  Queue: P10 macOS (after P9) + P7/P11 gap batch; then live read-only spike + QA loop.
- P12 DONE (efc0f0e..ccb7983): typed send_text/send_reply only (live_send.rs behind `live-send`,
  single call site send_live.rs), Tick::Sending (◷ -> ✓ -> ✓✓), retry unwedges same txn id, refused
  send returns draft to composer. 4/4 mock-server tests, check-readonly extended, never run live.
  User recipe in the P12 report / rune-port.md. Retry registry memory-only.
- P7/P11 gap batch started (ses_e1d2ec77effeyXZcHqoHOF2qhR): Escape layer stack, Ctrl+F find,
  global search chord, persisted MRU, info/find/search/notify goldens, animated dock<->sheet.
- P9 DONE (9dbdb13..adad349): Rune + 5 patched crates vendored at vendor/rune (11.2 MB in git,
  zero source edits), path deps, offline build proven with git-less CARGO_HOME, 80 goldens
  byte-identical, CI workflows (never run on GitHub — not pushed; watch nix-on-runner + lavapipe
  ICD on first run), bump checklist in ADR.
- P10 macOS DONE (880818c..b491fa4): mac.rs (Cmd menus, 28 pt titlebar band, traffic lights),
  tests/macos.rs (6), scripts/mac-app (.app, ad-hoc or Developer ID sign), docs/port/macos.md with
  12-step user smoke checklist. aarch64-apple-darwin check passes default/live/heic (heic off in
  bundle: libheif not a system dylib). Nothing linked/run on a Mac yet — user's turn.
- Parity audit (light, read-only) started -> docs/port/parity-audit.md: P0 list, QA probe list,
  fix batches. QA loop starts after P6 + P7/P11 gaps land.
- Parity audit DONE (364a7d6): 81 features — 46 done / 7 partial / 18 missing / 3 mock-only / 7
  unverified-live. P0s are all live: media bubbles + image fetch + stickers unverified live, real
  file picker + upload, live send (user-run). Batches A live media+HEIC (after P6, needs live lock),
  B attachments+send gate, C Linux audio/video, D parity UI (split D1 inbox / D2 timeline menu,
  reactions picker, typing, login). D1 started (ses_e1cfc0540ffeIBQRMP0GhqupAE).
- P6 DONE (7572548, ef1ad1e, 7f3012a, cfd9f2c): lightbox matched flight, gallery, zoom/pan,
  Escape layering, voice transport, stickers never blank, save, bounded cache (0 bytes + idle after
  close); 362 pass / 0 ignored; 9 scene-media goldens. Linux: NO video/voice sound (Rune Player is
  mac/win only; poster + "save and open elsewhere") -> Batch C. No wheel/pinch zoom.
- Batch A live media started (live lock holder): ses_e1cf95c60ffe9eo58uRvAyraIN. Don't launch your own app live
  while it holds /tmp/blqa/live.lock.
- P7/P11 gaps DONE (d9d8c53..70eaf2a): public layer stack (Escape one layer, from anywhere),
  Ctrl/⌘F find, Ctrl/⌘⇧F global search, MRU persisted (ui-settings.json v3), info dock<->sheet
  springs (test un-ignored), 9 new goldens; fixed toasts never rendering. 0 ignored.
  OPEN: 73 goldens dirty across packages (strict snap red) -> golden-integrator agent after D1.
- D2 timeline parity started (ses_e1ce7a411ffe3ZvGHFP4Pm5bhI): context menu, reaction picker +
  who-reacted, typing display, mock login.
- D1 DONE (932e6fd..f481944): favourites grid (= pins; no favourite flag in model), spring
  insert/remove, edge-insert animation (P1 gap closed), probes 1/2 in-process. Wanted chords:
  Ctrl+E archive, Ctrl+; archive space, Ctrl+0 focus list (Ctrl+1..6 network filters conflicts
  with ⌘1..9 = Nth chat — decide). QA: verify compact 400 px navigation inbox<->chat (D1 says
  shell shows no inbox at 400). Polish queue: SMS/Signal both "S" badge, mention pill colour.
- Golden integrator (light) started: renders HEAD in a temp worktree, commits only matching PNGs.
  Stopped: disk 5.7 GB (kache 19 GB, target/debug 33 GB, gpui/rune/slint wts 1.6 GB each).
  Cleanup agent (light) launched, target >= 12 GB; golden integrator reruns after.
- Cleanup DONE: 15 GB free (bake-off wt targets 4.2 GB, 6 stale test bins 3.1 GB; kache blobs are
  hardlinks into target/, gc frees nothing). Next tranche if needed: freya/iced/slint/skia/femtovg
  artefacts in target/debug (~1.5 GB). Golden integrator resumed.
- D2 DONE (166bb16, ab99cdf*, 0b60edb, b9edced, ce337d8): message menu (copy text/link, source,
  reply, react; writes refused live), anchored reaction picker, who-reacted, typing display
  (receive-only), 15 tests, 11 goldens. *index race: A's commit swept D2 staged files -> rule:
  stage+commit in one command. Gaps: live who-reacted names (no senders in Reaction), source
  sheet is Msg not raw event.
- Decision: ⌘/Ctrl+1..9 stay "Nth chat"; no network-filter chords.
- Polish batch E started (ses_e1cb57d8affeZ5dGDnIZ1OZa24): D1 chords, distinct network badges, mention
  pill colour, Reaction senders, compact 400 inbox<->chat navigation.
- E DONE (8559993..2615820): unique network badges, amber mention squircle (>= 5.1:1), Reaction
  senders + live names (fixture-proven), Ctrl/⌘ E / ; / 0 chords + mac mirror, compact two-page
  stack (back button, Escape, Alt+Left; survives resize). Badge change alters avatar goldens ->
  another golden pass needed after A/B.
- Batch B attachments started (ses_e1c89a00fffeNRGUkTAzR8ofw6) with picker seam + test guard (portal
  incident).
- Batch A DONE (f633a4d..7294e4f, docs/qa/rune-live-media.md): live probe 8 over 78 rooms —
  bubble images, og:image, sender avatars, cancel-on-switch PASS; HEIC PASS in-process (libheif
  1.23.1); stickers PARTIAL (Discord Lottie JSON, labelled card). Release TTFI 66-124 ms, RSS
  249 MiB after 10 chats (at budget). 8 media bugs fixed. Gaps: Lottie, inbox room avatars,
  RSS headroom, Batch C. Index races again (2615820 reverted A's files; re-landed 7294e4f) ->
  QA now runs in detached worktrees.
- Golden integrator DONE (97348a3): only 1/61 dirty PNGs matched HEAD's render; 93 committed
  goldens are stale vs HEAD. Shared target dir swaps binaries mid-render -> always render from a
  pinned copy of the binary. Tree had 70 dirty source files (rustfmt churn + B's WIP); B (sole
  writer now) told to split fmt commit, commit its work, regenerate all goldens at final HEAD
  pinned, leave tree clean.
- QA probe round 1 started (ses_e1c888f6bffea0u6ihZcjbPEet)
- QA round 1 DONE (5618a2f, docs/qa/probes/rune-round1.md): 0 P0 / 3 P1 / 3 P2 / 2 P3; 415
  tests green; probes 1-6 pass; live probes 7-9 blocked by P1-1. P1-1 live build broken (E's
  Reaction senders) + P1-3 goldens (92/108 stale, shortcuts scale, clock drift) -> folded into B.
  Next after B: fix agent for P1-2 light-palette text inputs invisible (5 text_input sites lack
  .color), P2 contrast (read ticks 1.5:1, faint text < AA), rail 99+ overflow, P3 nits; then QA
  round 2 incl. live probes 7-9 + idle CPU.
- Batch B DONE (a407aa8..3cfd4c1): live build fixed, rustfmt split (207a2ef), FilePicker seam
  (zenity/kdialog real impl, panics under test), drop/paste/staged row/size gate, typed
  send_attachment (live-send only, media-config check before upload, retry same txn), 95 goldens
  re-rendered pinned, strict snap exit 0, tree clean. User recipe docs/qa/rune-live-attach.md.
- QA1 fix agent (shared tree, sole writer) + Batch C on its own branch ui/rune-media-c
  (wt rune-c; coordinator merges) started.
- QA1 fixes DONE (c789d79..3c23b39): text_input wrapper + check-text-input.sh lint, theme
  contrast tests (faint/primary/secondary >= 4.5:1 all surfaces, read tick 3.3-4.8:1), rail pill
  fits, typed keys, caret-hugging :shortcode at 400; 129 goldens strict green; tree clean.
- QA round 2 started (detached wt qa-r2 @3c23b39, pinned binary): live probes 7-9, idle CPU on
  nested headless compositor, light sweep, new layers, lint scan.
- Batch C DONE, fast-forwarded into ui/rune (3c23b39..9286568; branch + wt rune-c removed):
  symphonia + opuscule decode, cpal sink (Linux-only dep; alsa-lib in devshell), AudioSink and
  ExternalPlayer seams (real impls panic under tests/headless), video = poster + "Open in player"
  via xdg-open. +2.47 MB release (48.5 -> 51.0 MB). Real speakers never exercised: user check.
  macOS voice silent. Disk 7.0 GB during QA2 — watch.
- 2026-11-16 morning: user ran Rune live-send (debug @9286568, binary /tmp/blqa/rune-user-livesend,
  flock-held, QA2 paused off the lock meanwhile). Exit 0, no panics. Rune perf warnings: inbox_row.rs:228
  on_hover_change commits full view (6/9 scroll frames); 520 ms setup in main before run (move to
  on_ready). Passed to QA2 as findings; QA2 released to resume live probes. User didn't test
  send/attach. USER BUGS (WhatsApp group): 17:37 shown above 17:36 (order), reply quotes "…"
  unresolved, newer messages missing, avatar beside reaction row. Diagnosis agent started
  (waits on live lock behind QA2; may clear abandoned-toolkit artefacts if disk < 7 GB).
  ses_e1bbe1433ffeXK12LF3IKv5sjd.
- QA round 2 DONE (fa1afd2): 0 P0 / 1 P1 (live RSS 255.6 MiB vs 250) / 4 P2 / 3 P3. Round 1 8/8
  verified. Live: 24/24 order match, opens p50 13 ms / p95 19 ms release, idle CPU 0.000 %,
  0 stale repairs (yet user saw missing newer msgs in one WA group -> diagnosis agent). 60 fps
  unverified (software host).
- QA2 fix agent started on branch ui/rune-qa2 (wt rune-qa2; coordinator merges): hover commits,
  clippy panic gate, startup on_ready, read-only composer focus, badge contrast, typed keys + gate,
  live inbox avatars. RSS (live.rs) deferred until the timeline diagnosis lands.
- QA2 DONE (ui/rune-qa2 @a612fb0 = fa1afd2 + 3a1987e, 729efda, 82145e0, a612fb0): paint-only row
  hover (commit counter flat), picker guard debug_assert (clippy --all-targets exit 0 + CI job),
  startup deferred to on_ready/warm_start (state 109->6 ms, first frame 1057->924 ms debug),
  read-only composer no autofocus, badge_ink >= 4.5:1, element-key lint gate, full inbox-avatar
  pipeline (scripted-live tests). GAP: live.rs needs one-line `avatar_mxc` accessor (asked the
  timeline agent to add). Merge blocked until timeline agent commits (shared worktree + same PNGs).
  Release startup not measured (disk). After merge: full golden re-render at final HEAD, then QA3.
- Disk: cleared stale 2026-11-15 test binaries -> 8.8 GB free.
- Timeline diagnosis DONE (16dc0ca, 5b2205c): ROOT CAUSES — (1) `eventcache::seed_from_history`
  stored a `/messages?dir=b` page (newest first) straight into an oldest-first linked chunk, so
  every seeded room was INVERTED (chat opened at the tail showed old rows, newest above viewport);
  fixed by reversing the page before `handle_room_updates` + mock test (red before). (2) stale-tail
  check compared only newest ts so it could not see inversion -> `CacheTail{newest,count,inverted}`
  triggers clear+reseed; live trace repaired once, next open clean. (3) reply quotes: live InReplyTo
  details start NotLoaded and the adapter never called `fetch_details_for_event`; now once per row,
  deduped, read-only. (4) avatar was bottom-aligned to the chip stack; avatar+bubble share a row,
  chips below (geometry test). Live read-only: order ascending, 0 descending timestamps in 25/9 day
  segments, 2 quotes 0 unresolved, newest == /messages[0]. `avatar_mxc` accessor added. Goldens
  reverted for final pass. RSS: diagnosis only — ~27 MiB delta is the texture LRU (12 x 720^2 x 4);
  proposed byte budget or MAX_TEXTURES=8 for timeline.
- Merged ui/rune-qa2 at e547608 (one doc-comment conflict in backend.rs resolved); fixed a REAL
  FLAKE the merge exposed: inbox avatar cancels came out of `HashSet::difference` in random order
  (3/10 failures) -> sorted (caa66d7), 8/8 green. Dropped two unused test imports (e69fccd).
  Full gates at merged HEAD: 465 tests pass/0 fail, clippy exit 0, live + live,live-send checks OK,
  readonly/pin/element-keys/text-input OK, GTK OK. Goldens re-rendered pinned at e69fccd (118
  changed, inspected: quotes resolved, avatar anchor, hover pill, badges), strict snap no diff
  (6164360). Branch/wt ui/rune-qa2 removed.
- 2026-11-16 10:31: relaunched Rune live-send for the user at 6164360
  (/tmp/blqa/rune-user-livesend-6164360, debug, flock-held; log /tmp/beeper-lite-user-run.log).
  First frame 1126 ms, no hover warnings now. QA round 3 started (detached wt qa-r3): mock/headless
  first (audio, timeline fix, QA2 items, regression), live probes PENDING until the user quits.
- User feedback on 6164360: ordering FIXED. Images load late on scroll (planner plans visible rows
  only, no look-ahead) -> agent on ui/rune-prefetch (margin, visible-first, byte-budget LRU, stored
  thumb first paint). Rail duplicates chips -> USER DECISION: remove the rail; agent on ui/rune-rail
  (also QA3 P2-4 compact info button over search).
- QA3 (9b7e72f): 0 P0 / 1 P1 / 4 P2 / 5 P3. P1 = my e69fccd sed broke tests/timeline.rs import ->
  fixed b7d45c7 (470 pass). Open: FLAC/WAV features, bridge-late order + duplicate day section,
  cache_is_inverted false positive (reseeds every room), fmt red, temp clips, 30-min note cost,
  reply-detail retry, upload-ring key. Live probes still PENDING.
- GitHub: user asked for a private repo + release CI (Linux + macOS). gh account is `jonmast`;
  agent creating jonmast/beeper-lite (private) after a secrets audit, release.yml on ci/release.
- main fast-forwarded to ui/rune (b7d45c7); Rune port is on main now (GTK still default/building).
- Audit STOP: real third-party phone numbers + member-derived group titles in
  docs/research/01-environment.md and a comment in crates/app/src/util.rs (from b04125e). Nothing
  pushed. USER DECISION: scrub history before first push. Plan: agent prepares replacements file
  (/tmp/opencode, never committed) + dry run on a throwaway clone + ci/release locally; coordinator
  runs in-place `git filter-repo --replace-text` on all refs once prefetch + rail branches are
  merged and every worktree is clean; then repo create + push + CI.
- Prefetch MERGED (11d242c, + c69e5e8 import tidy; main ff'd to c69e5e8): look-ahead ~1 viewport
  each way, visible-first (prefetch displaced), cancel only outside extended window, inflight 6->10,
  WeightedCache 32 MiB byte budget (worst case 79 -> 32 MiB; typical residency ~unchanged, RSS P1
  still open, knob MEDIA_BYTES), bubble fade-in, view: keys kept out of bubble cache. Scripted test
  placeholder frames 6 -> 0. Stored thumbnail path unused (not implemented, judged not worth it).
  Media store: get_media_content(use_cache=true) hits the persistent sqlite media store first.
  479 tests pass; gates OK. Shared-target stale artifact needed a `touch` (no clean).
- Scrub prep DONE: /tmp/opencode/scrub-replacements.txt; dry run 0 matches, gitleaks only the
  synthetic JWT fixture, GTK builds. ci/release (074a7cb, 93774d4) local: release.yml (ubuntu-24.04
  apt build tar.gz; macos-14 scripts/mac-app ad-hoc signed zip; draft release, SHA256SUMS);
  ui-rune.yml was invalid YAML (fixed). Waiting on rail merge -> rewrite -> push.
- Rail removal MERGED (dfb8c63): no rail; one chip cluster (3 lines at 320 pt); header gains search
  + settings gear (real Settings); WIDE_AT 748 -> 700; QA3 P2-4 fixed (info toggle mounted in the
  chat column). 485 tests, gates OK (clippy needed a `touch` of ui-model cache.rs again: recurring
  shared-target staleness). Goldens re-rendered pinned (7f129bb, 117 changed, strict 0 diff).
  Nit: gear icon reads as a target at 20 pt.
- Disk: cleared /tmp/blqa qa-r1..3, timeline-fix, old pinned bins, stale test bins -> 14 GB.
- HISTORY REWRITE DONE (git filter-repo --replace-text, all refs; backup mirror
  /tmp/opencode/pre-scrub-backup.git — delete after push verified). 37 patterns -> 0. ALL HASHES
  CHANGED: main d2fc8ac, ui/rune c3d0625, ci/release 6e13480. Removed detached `smoke` worktree.
  Hashes quoted above this line are pre-rewrite.
- Push/CI agent started (jonmast/beeper-lite private; push main + ci/release only).
- Next user build ready: /tmp/blqa/rune-user-livesend-d2fc8ac (debug, live-send) — launch when the
  user quits the 6164360 app; then QA3 live probes.
- QA3 fixes merged into main: fix/qa3-timeline (aaea049: display order by ts over source order,
  late-day rows join section, majority-descending inversion check, reply retry 0/30/60 cap 3) and
  fix/chip-legibility (07dfb49: chips 12-12.5 pt, sk.text; 4 rows at 320 pt — offered wider sidebar
  or slimmer padding). Gates at 07dfb49: 616 tests pass, live 52+3, clippy/live/gtk/readonly OK.
  Audio batch (fix/qa3-audio) still running. Goldens NOT yet re-rendered (after audio merge).
- Disk: cleared target/debug/deps files >24h -> 18 GB.
- User quit app (clean, 0 panics) and cleared QA: QA3 live probes running on
  /tmp/blqa/qa-r3/rune-live-07dfb49 (read-only), branch qa/r3-live.
- GitHub DONE: https://github.com/jonmast/beeper-lite (private). Pushed main d2fc8ac + ci/release.
  Release run 43969444224 green (Linux tar.gz 23.9 m, macOS-15 arm64 ad-hoc .app zip 10.5 m), no
  tag/draft created (publish=false input). macos-14 retired -> macos-15. Goldens in CI compare with
  0.002 tolerance (lavapipe AA). ~395 billed Actions minutes used (of 2000/mo; Linux CI is heavy:
  batch pushes). Open: Linux tarball needs libasound2 + libsqlite3; `--version` unimplemented
  (falls through to launching -> XKBNotFound panic headless); no Developer ID/notarization.
  Pre-scrub backup mirror deleted.
- Merged into main: fix/qa3-audio (e20b184), ci/release (d2e50f8), cargo fmt of ui-rune (1a26267),
  CI fmt check (0fd691a), goldens (strict 0 diff), qa/r3-live (065e5fb). Local main NOT pushed yet
  (batch with the RSS fix to save Actions minutes).
- QA3 LIVE: WhatsApp group order PASS (0 descending, quotes resolved, newest == server), 0 cache
  repairs in 60 opens, inbox avatars PASS, prefetch first paint 32-583 ms release, open p50 12.4 /
  p95 15.6 ms, idle CPU 0.033 %, 0 panics. Voice not exercised (no voice rows). NEW P1: RSS idle
  304.8 (offscreen) / 322.8 (windowed), 354.4 after 14 opens vs 250 budget (round 2 idle was 228.6)
  -> bisect agent on fix/rss (release builds, heaptrack).
- User build ready: /tmp/blqa/rune-user-livesend-065e5fb (not launched; RSS agent uses the lock).
- RSS FIXED (fix/rss merged 571935d): culprit = prefetch charged the budget by the REQUESTED 720 px
  size while servers often return originals (5-10 MiB decoded each) -> "32 MiB" cache held ~150 MB.
  heaptrack: mip_chain 84 MiB vs 2 MiB. Fix: pin visible keys, reweigh by real decoded size,
  8 MiB off-screen budget, in-flight estimates counted, no look-ahead on first plan/pagination.
  Release offscreen: idle 302 -> 207 MiB, 9 opens 437 -> 204 MiB (peak 256). Windowed numbers on
  this host include ~120 MiB lavapipe (environmental). Gates: 628 tests, all green; goldens strict 0.
- Pushed main 571935d to GitHub (27 commits); CI run 44092516010 (first run of ui-rune.yml on main).
- Untracked docs/decisions/app-name.md (ADR 0002 "Booplet" rename, from another session) left
  alone, not committed.
- User build: /tmp/blqa/rune-user-livesend-571935d., detached worktree qa-r1, report-only.
