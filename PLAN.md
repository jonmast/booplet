# Booplet — master plan

Owner goal: a Linux desktop client for the user's Beeper account that feels like Beeper (not a generic
Matrix client), with first-class bridge handling and Beeper's rich features, at a fraction of the RAM.
The user does not want to approve technical decisions — agents decide within this plan.

Platforms: Linux (Hyprland/Wayland, NixOS) first; **macOS is a planned second target**. Keep
`crates/core` platform-neutral (no Linux-only deps: secrets behind a trait — Secret Service on Linux,
Keychain on macOS; no hard-coded XDG paths; no D-Bus assumptions). macOS weighs heavily in any future
UI-toolkit decision (native feel, Cmd shortcuts, .app bundling, signing/notarization).

Research: docs/research/01-environment.md, 02-beeper-protocol.md, 03-tech-stack.md (read the relevant ones).

## Product requirements
- Login with Beeper email + 6-digit code (api.beeper.com JWT -> org.matrix.login.jwt). Unlock E2EE with
  the Beeper recovery code (SSSS -> cross-signing + key backup). No bot commands, no Matrix jargon.
- One unified inbox, network icon per chat, bridge bots / management rooms / per-network spaces hidden.
  Inbox semantics exactly like Beeper: archive (com.beeper.inbox.done), pin (m.favourite), low priority,
  mute (com.beeper.mute + push rule), marked unread (m.marked_unread), with Beeper's precedence rules.
- Accounts screen driven by com.beeper.bridge_state; clear disconnected/relogin banners; add/reconnect
  networks via bridgev2 provisioning login flows (QR, code, cookies, display_and_wait).
- Messages: send status (com.beeper.message_send_status, delivered/read ticks), reactions, replies,
  edits, deletes, link previews (com.beeper.linkpreviews), per-message profiles, media/galleries,
  voice messages, stickers, typing, read receipts, disappearing timers. Respect com.beeper.room_features
  (grey out unsupported actions per network).
- Priority networks for polish/testing: iMessage + SMS (Google Messages), WhatsApp, Signal.
- Layout is responsive: the full desktop layout (inbox sidebar + chat) stays the default whenever the
  window is wide enough; compact mode is an additional layout, never the only one.
- Compact "side window" mode (primary daily use case!): user often tiles the app as a narrow,
  full-height window beside another app showing a single chat — chat pane full height, composer at the
  bottom, NO inbox sidebar (at most a thin strip of a few icons), and Ctrl+K to switch chats. Must be
  excellent at ~360–600px logical width: auto-enter by width breakpoint (and a manual toggle), compact
  header (chat name + network badge, unread-elsewhere indicator), Ctrl+K switcher sized for narrow
  windows with recent/unread chats first, Ctrl+Tab / Alt+Up/Down to cycle recent/unread chats,
  remembers last open chat across restarts.
- Performance targets (923-room account): idle RSS <= 150 MB stretch / <= 250 MB hard; cold start to
  interactive inbox < 1 s from cache; 60 fps scrolling of inbox and timelines.

## Stack (decided)
- Rust, Cargo workspace. `core` crate (UI-agnostic: auth, sync, room classification, inbox model,
  bridges) + `ui-model` (plain view models) + `ui-rune` (the Rune UI; vendored, pinned). matrix-sdk /
  matrix-sdk-ui 0.19.x
  (SyncService + RoomListService + Timeline over Simplified Sliding Sync, which Beeper supports).
  Fractal = code donor only. License AGPL-3.0.
- Desktop is Hyprland/Wayland on NixOS (not GNOME): no GNOME-only services; secrets via
  org.freedesktop.secrets (ksecretd is present) with file fallback. Dev env via flake.nix devshell.
- Beeper endpoints missing: /relations, /timestamp_to_event — degrade gracefully.
- MEASURED (live, 2026-11-14): Beeper's native Simplified Sliding Sync only returns ~12 Synapse shell
  rooms; all `:beeper.local` bridged rooms are missing. => Classic `/sync` (v2) is the sync transport.
  RoomListService is NOT usable; the inbox list is built in-house from classic sync (sorted by recency).
  matrix-sdk-ui Timeline (per room) is still fine. Account has 245 joined rooms (Fractal's 923 incl. left).

## Constraints for all agents
- Disk is ~93% full: one shared CARGO_TARGET_DIR (/home/jon/beeper-lite/target), debug = "line-tables-only"
  for dev profile, no duplicate target dirs, run `cargo clean -p` rather than parallel clean builds.
  Report disk usage after builds.
- Live account: STRICTLY READ-ONLY. The user said "don't text anyone": never send messages, reactions,
  typing notifications, read receipts/read markers, edits, redactions, or account-data/tag changes to the
  live account — not even a test room. Disable outgoing read receipts/typing in test builds. Test send
  paths with unit tests / mock servers only.
  EXCEPTION (user request, 2026-11-15, extended 2026-11-21): a `live-send` build may send
  text messages + replies + one attachment, and may add or remove the user's own reaction
  (`m.reaction` annotation; removal redacts only that own reaction event), ONLY when the user
  personally performs the action. Agents still never send anything live, never run a
  live-send build against the real account, and receipts/typing/inbox writes stay disabled.
  Never print or commit tokens/recovery codes.
- Interactive secrets (email code, recovery code) are entered by the user in their own terminal — build a
  CLI/prompt for it; do not ask for them in chat.
- Keep docs/STATUS.md updated with what was done, measurements, and open issues.

## Phases
0. Research — done.
1. Spike / go-no-go (core only, CLI): devshell, Beeper login, recovery-code verification, SSS sync of the
   full account, E2EE decryption of latest messages, bridge_state accounts, room classification
   (network, DM/group, infra-hidden), inbox state. Measure first-sync time, warm start, RSS.
   Fallback if SSS E2EE is broken: classic /sync via matrix-sdk, or gomuks-backend architecture.
2. App shell: Rune window, login + recovery flow, virtualized inbox list with network icons, timeline
   view (text, replies, reactions, edits, send status), composer, read-only by default.
3. Beeper richness: link previews, media/galleries, voice, per-message profiles, room_features gating,
   inbox actions (archive/pin/mute/unread), typing, receipts, notifications (libnotify/portal).
4. Accounts & bridges: accounts screen, state banners, add/reconnect network login flows.
5. Performance & polish pass: memory profiling, image cache bounds, startup, search, keyboard nav.
