# Booplet — plan

Goal: a desktop client for the owner's Beeper account that feels like Beeper (not a generic Matrix
client), with first-class bridge handling and Beeper's rich features, at a fraction of the RAM.
The owner does not want to approve technical decisions: agents decide within this plan.

Platforms: Linux (Hyprland/Wayland on NixOS, not GNOME) first; macOS second
([docs/port/macos.md](docs/port/macos.md)). Keep `crates/core` platform-neutral: secrets behind a
trait (Secret Service on Linux, Keychain on macOS, file fallback), no hard-coded XDG paths, no
D-Bus or GNOME-only assumptions.

Research: [docs/research/02-beeper-protocol.md](docs/research/02-beeper-protocol.md),
[03-tech-stack.md](docs/research/03-tech-stack.md). Work items live in Beads; progress and known
limits in [docs/STATUS.md](docs/STATUS.md).

## Product requirements

- Login with Beeper email + 6-digit code (api.beeper.com JWT → `org.matrix.login.jwt`). Unlock
  E2EE with the Beeper recovery code (SSSS → cross-signing + key backup). No bot commands, no
  Matrix jargon.
- One unified inbox with a network icon per chat. Bridge bots, management rooms and per-network
  spaces are hidden. Inbox semantics match Beeper, including its precedence rules: archive
  (`com.beeper.inbox.done`), pin (`m.favourite`), low priority, mute (`com.beeper.mute` + push
  rule), marked unread (`m.marked_unread`).
- Accounts screen driven by `com.beeper.bridge_state`, with clear disconnected/relogin banners.
  Add/reconnect networks via bridgev2 provisioning login flows (QR, code, cookies,
  display_and_wait).
- Messages: send status (`com.beeper.message_send_status`, delivered/read ticks), reactions,
  replies, edits, deletes, link previews (`com.beeper.linkpreviews`), per-message profiles,
  media/galleries, voice messages, stickers, typing, read receipts, disappearing timers. Respect
  `com.beeper.room_features`: grey out actions a network does not support.
- Priority networks: **Google Messages (SMS/RCS) and WhatsApp**, Google Messages most. Other
  networks should work but are not tuned one by one.
- Responsive layout: the full desktop layout (inbox sidebar + chat) is the default whenever the
  window is wide enough. Compact mode is an extra layout, never the only one.
- Compact "side window" mode is the primary daily use: a narrow, full-height window beside another
  app, showing one chat full height with the composer at the bottom and no sidebar. It must be
  excellent at ~360–600 px logical width: auto-enter by width breakpoint; compact header (chat
  name, network badge, unread-elsewhere indicator); a Ctrl+K switcher sized for narrow windows with
  recent/unread chats first; Ctrl+Tab and Alt+Up/Down to cycle recent/unread chats; the last open
  chat is remembered across restarts.
- Performance (245 joined rooms, 923 including left): idle RSS ≤ 150 MB stretch, ≤ 250 MB hard;
  cold start to an interactive inbox < 1 s from cache; 60 fps scrolling of inbox and timelines.

## Stack

- Rust workspace: `core` (UI-agnostic: auth, sync, room classification, inbox model, bridges),
  `cli` (the `booplet` testing CLI), `ui-model` (view models, mock fixtures, the live adapter) and
  `ui-rune` (the app, on the vendored, pinned Rune toolkit —
  [docs/decisions/ui-toolkit.md](docs/decisions/ui-toolkit.md)). matrix-sdk / matrix-sdk-ui
  0.19.x. License AGPL-3.0-or-later.
- Sync is classic `/sync` (v2). Beeper's Simplified Sliding Sync returns only a few Synapse rooms
  and none of the `:beeper.local` bridged rooms, so `RoomListService` is not usable. The inbox list
  is built in-house from classic sync; matrix-sdk-ui `Timeline` drives each room's timeline.
- Beeper lacks `/relations` and `/timestamp_to_event`: degrade gracefully.

## Builds and account writes

- **Default build: mock data.** All tests, goldens and headless tooling use it.
- **`live`: the real account, read-only.** No messages, reactions, typing, receipts/read markers,
  edits, redactions, room or account-data/tag changes. The only writes are login/logout, device
  verification and crypto key handling (to-device, key backup).
- **`live-write`: the full read-write client.** Every write the UI offers works when the user acts:
  messages, replies, multi-attachment sends, reactions, edits/deletes of your own messages, typing,
  read receipts and markers, inbox writes (archive, pin, mute, mark unread), leaving rooms,
  settings. No read-only gaps, refusal toasts or "(read-only)" labels. The owner's installed app
  and release builds use it.
- Every mutating Matrix API sits in the one feature-gated `live-write` transport module, and the
  feature is off by default in every crate. `scripts/check-readonly.sh` enforces this.

## Constraints for all agents

- **Agents never write to the live account.** Never run a `live-write` build against it, never send
  anything live, never trigger a write on the user's behalf — not even in a test room. Test write
  paths with unit tests and mock servers; the user verifies them live.
- Live read-only runs are fine, one live process at a time
  ([docs/AGENT-RULES.md](docs/AGENT-RULES.md)).
- Disk is tight: one shared `CARGO_TARGET_DIR`, `debug = "line-tables-only"` in the dev profile,
  no duplicate target dirs (details in docs/AGENT-RULES.md). Report disk usage after builds.
- Never print or commit tokens or recovery codes. The user enters interactive secrets (email code,
  recovery code) in the app or their own terminal; never ask for them in chat.
- Keep docs/STATUS.md current: what works, live measurements and known limits. It is not a
  progress log; that is git history.

## Open direction

- Open work is in `bd ready`; known limits are in docs/STATUS.md.
- macOS: a real session pass on a Mac, then desktop notifications and a status item.
- Adding or reconnecting networks in live builds is low priority for the owner.
