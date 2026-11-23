# Booplet — master plan

Owner goal: a Linux desktop client for the user's Beeper account that feels like Beeper (not a generic
Matrix client), with first-class bridge handling and Beeper's rich features, at a fraction of the RAM.
The user does not want to approve technical decisions — agents decide within this plan.

Platforms: Linux (Hyprland/Wayland, NixOS) first; **macOS is a second target** (`docs/port/macos.md`).
Keep `crates/core` platform-neutral (no Linux-only deps: secrets behind a trait — Secret Service on
Linux, Keychain on macOS; no hard-coded XDG paths; no D-Bus assumptions).

Research: docs/research/01-environment.md, 02-beeper-protocol.md, 03-tech-stack.md (read the relevant ones).
Work items live in Beads (`bd ready`); this file holds the product requirements and standing constraints.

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
- Priority networks for polish/testing: **Google Messages (SMS/RCS) and WhatsApp** — nearly all of the
  owner's use, Google Messages most. Other networks should work but are not optimised network-by-network.
- Layout is responsive: the full desktop layout (inbox sidebar + chat) stays the default whenever the
  window is wide enough; compact mode is an additional layout, never the only one.
- Compact "side window" mode (primary daily use case!): user often tiles the app as a narrow,
  full-height window beside another app showing a single chat — chat pane full height, composer at the
  bottom, no inbox sidebar, and Ctrl+K to switch chats. Must be excellent at ~360–600px logical width:
  auto-enter by width breakpoint, compact header (chat name + network badge, unread-elsewhere
  indicator), Ctrl+K switcher sized for narrow windows with recent/unread chats first, Ctrl+Tab /
  Alt+Up/Down to cycle recent/unread chats, remembers last open chat across restarts.
- Performance targets (245 joined rooms; 923 incl. left): idle RSS <= 150 MB stretch / <= 250 MB hard;
  cold start to interactive inbox < 1 s from cache; 60 fps scrolling of inbox and timelines.

## Stack (decided)
- Rust, Cargo workspace: `core` (UI-agnostic: auth, sync, room classification, inbox model, bridges),
  `cli` (the `booplet` testing CLI), `ui-model` (plain view models, mock fixtures, the live adapter) and
  `ui-rune` (the app, on the vendored, pinned Rune toolkit — `docs/decisions/ui-toolkit.md`).
  matrix-sdk / matrix-sdk-ui 0.19.x. License AGPL-3.0.
- Sync is classic `/sync` (v2). MEASURED (live, 2026-11-14): Beeper's native Simplified Sliding Sync
  only returns ~12 Synapse shell rooms; all `:beeper.local` bridged rooms are missing. RoomListService
  is NOT usable; the inbox list is built in-house from classic sync. matrix-sdk-ui `Timeline` (per room)
  is used for timelines.
- Beeper endpoints missing: /relations, /timestamp_to_event — degrade gracefully.
- Desktop is Hyprland/Wayland on NixOS (not GNOME): no GNOME-only services; secrets via
  org.freedesktop.secrets (ksecretd is present) with file fallback. Dev env via the flake.nix devshell.

## Builds and account writes
- **Default build (no `live` feature): mock data.** All tests, goldens and headless tooling use it.
- **`live`: the real account, read-only.** It never writes to the account: no messages, reactions,
  typing, receipts/read markers, edits, redactions, room or account-data/tag changes. The only writes
  are login/logout, device verification, and crypto key handling (to-device / key backup).
- **`live-write`: the full read-write client** (decision 2026-11-22). Every write the UI offers is
  enabled here — messages, replies, multi-attachment sends, reactions, edits/deletes of your own
  messages, typing, read receipts and read markers, inbox writes (archive, pin, mute, mark unread),
  leaving rooms, settings — whenever the user performs the action. No read-only gaps, refusal toasts
  or "(read-only)" labels in this build. The owner's installed app and the release builds use it.
- Every write sits in feature-gated code, so the default and `live` builds cannot write;
  `scripts/check-readonly.sh` enforces the shape: a mutating Matrix API may appear only in the one
  `live-write` transport module, and the feature is off by default in every crate.

## Constraints for all agents
- **Agents never write to the live account.** Never run a `live-write` build against the real account,
  never send anything live, and never trigger a write on the user's behalf — not even in a test room.
  Write paths are tested with unit tests and mock servers only; the user verifies them live.
- Live read-only runs are fine, one live process at a time (`docs/AGENT-RULES.md`).
- Disk is ~95% full (11 GB free on 2026-11-22): one shared CARGO_TARGET_DIR
  (/home/jon/beeper-lite/target), debug = "line-tables-only" for the dev profile, no duplicate target
  dirs. Report disk usage after builds.
- Never print or commit tokens or recovery codes. Interactive secrets (email code, recovery code) are
  entered by the user in the app or their own terminal — never ask for them in chat.
- Track work in Beads, not markdown TODO lists. Keep docs/STATUS.md current: what works, live
  measurements and known limits — not a progress log (that is git history).

## Phases
0. Research — done.
1. Spike / go-no-go (core + CLI): login, recovery, sync, decryption, classification, inbox state — done.
2. App shell (Rune): sign-in, inbox, timeline, composer, responsive/compact layout — done.
3. Beeper richness: link previews, media/galleries, voice, per-message profiles, reactions, typing
   (receive), live inbox actions, read receipts with a private-receipt preference and the mute push
   rule — done. Open: room_features gating (booplet-sr9), desktop notifications (booplet-184).
4. Accounts & bridges: accounts screen and state banners done; live add/reconnect flows not built
   (low priority for the owner).
5. Performance & polish: search (booplet-qcv, booplet-2th), keyboard (booplet-x0u), and the rest of
   `bd ready`.
