# QA backlog (coordinator-owned)

> **Historical:** this backlog drove the GTK app's headless QA loop. The GTK app and its harness
> were removed on 2026-11-21 (booplet-e6y); Rune QA is `scripts/qa/rune-snap.sh` plus the
> in-process tests.

Loop: small parallel QA probes on headless displays (scripts/qa) -> triage -> serialized fix batches
(one fix agent at a time) -> headless re-verify -> periodic real-display (Hyprland) verification.

Each probe: one narrow area, mock data only, frozen binary, report to docs/qa/probes/<id>.md
(P0-P3 issues with repro, expected/actual, screenshot, suspected code location).

Harness: scripts/qa (commit 585d2c8). Probe rules: docs/qa/PROBE.md.
Wave 1 (running, light agents): timeline-text, timeline-rich, media, voice, composer,
accounts-wizard, onboarding, inbox-scroll, rail-filters.
Held back until in-flight fixes land: inbox-rows/inbox-hover/chat-info (fix batch 1), switcher/
layout/compact (compact-mode agent), stress, a11y.

CONCURRENCY CAP (user): at most 5 subagents running at once.
Probe queue (resume existing sessions when a slot frees): media ses_e23fd1fd9ffel9qWsnEJfLCzlT,
voice ses_e23fd18fcffegX3mchalkhuv7b, inbox-scroll ses_e23fcf61dffeJckSzVQyAjSbZL,
rail-filters ses_e23fcee37ffeBTRox3xpp1cEZl, accounts-wizard ses_e23fd0802ffeEGhHbz4YIx4Hrt,
onboarding ses_e23fcfed6ffeX3WLs7fn0jb5Vj; later: 3-instance stress, a11y, compact, chat-info.

## Queued experiments
- GPUI (Zed) port experiment: same slice/metrics as exp/anomaly-ui REPORT.md, own worktree
  /home/jon/beeper-lite-wt/gpui on branch exp/gpui, crate name beeper-lite-gpui, shared target dir.
  Must-test: COLOR EMOJI rendering (incl. ZWJ sequences, skin tones, flags), text selection/copy,
  idle CPU, RSS, compact 400px layout. User: non-Latin scripts and IME are NOT requirements
  (personal use, Latin + emoji only) — note them but don't weight them.
  User reports the Discord desktop app was recently rewritten on GPUI — verify from primary
  sources (Discord eng blog / announcements) and mine it for lessons: chat timeline virtualization,
  media/embeds, emoji, memory numbers, any open-sourced components.
  Also re-check Rune with the same narrowed criteria: was emoji tofu a font-fallback config issue
  (e.g. Noto Color Emoji not registered) or a renderer limitation? Start when a slot frees (after live P0s).
  DONE (exp/gpui 529fcd2). Verdict: stay on GTK; Rune > GPUI on fit.
- Toolkit desk survey (no builds): Iced, Slint, Freya, Xilem, Makepad, Dioxus-native (egui dropped:
  poor fit on looks/colour emoji). User WANTS to move off GTK to a newer toolkit (for the fun of it);
  goal is picking the successor, GTK stays the daily driver until the new UI reaches parity (+ re-score GTK, Rune, GPUI). NEW CRITERION: macOS is a
  planned second target — score macOS support quality (native feel, menus/Cmd keys, emoji, text
  selection, packaging/notarization) alongside Linux RAM/CPU/emoji/selection. Also audit core for
  Linux-only deps (Secret Service, XDG paths, D-Bus) and list what a macOS port of core needs.

## Packaging backlog
- App binary isn't GTK-wrapped: host GDK_PIXBUF_MODULE_FILE has no JPEG loader (worked around by PNG
  re-encode in live/timeline.rs — costs CPU). Proper fix: Nix package with wrapGAppsHook4 +
  glycin/gdk-pixbuf loaders, a .desktop file, icon, and `nix run`/home-manager install for daily use.
- Release-build RSS on live still unmeasured (blocked while user was gaming; needs idle machine).

## Safety backlog
- Secret Service session record is keyed only by app name, so BEEPERLITE_DATA_DIR does not isolate
  the session; a throwaway-dir smoke test opened the real session. Key the record by data dir.

## Perf backlog (from Rune experiment, exp/anomaly-ui 549032a)
- GTK app idles at 2.0% (release) / 4.7% (debug) CPU — should be ~0. Find the frame clock / timer /
  animation (typing dots? spinner? tick callback?) that keeps redrawing.
- Release binary 90 MB — strip, LTO, panic=abort, codegen-units=1 review.
- BEEPER_BENCH scroll bench reports steps=1 at HEAD — fix so scroll smoothness is measurable.
- Live GUI debug RSS ~220 MB (headless core 95 MB) — measure release, find GTK-side cost.

## Probe areas
| id | area | status |
|----|------|--------|
| inbox-rows | row anatomy, truncation, badges, unread/pin/mute indicators, light+dark | todo |
| inbox-hover | hover archive/pin, middle-click archive, row selection | todo |
| inbox-scroll | wheel scroll 1000 chats, jank timing, keyboard Up/Down/Enter | todo |
| rail | spaces, network filters, Ctrl+1..6, tooltips, badges, collapse Ctrl+S | todo |
| filters | chips All/Unread/DMs/Groups, Archive/Low priority spaces, empty states | todo |
| timeline-text | grouping, timestamps, day/unread dividers, long text, emoji, RTL, links | todo |
| timeline-rich | replies, reactions, link previews, edits, notices | todo |
| media | gallery, viewer zoom/pan/Esc, video, blurhash | todo |
| voice | voice note play/pause/scrub, single active player | todo |
| composer | Enter/Shift+Enter, auto-grow, paste, reply bar, emoji, focus | todo |
| switcher | Ctrl+K search quality, keyboard flow | todo |
| accounts | settings popout, state chips, actions, attention banner | todo |
| wizard | add-network flows (QR, pairing, user_input, cookies, errors, cancel, timeout) | todo |
| chat-info | panel open/close, participants, media grid, toggles | todo |
| compact | narrow side-window mode 360/420/500/600px x scale 1/1.5: chat-only, Ctrl+K flow, cycling, unread-elsewhere indicator, composer, long messages, media fit | todo (after feature lands) |
| layout | 600/900/1340/2560 widths x scale 1/1.5/2, collapse, crispness | todo |
| onboarding | email/code/recovery screens (mock), validation, errors | todo |
| stress | rapid switching/random clicks 5 min, criticals, RSS leak | todo |
| a11y | keyboard-only reachability, focus rings, labels | todo |
