# STATUS — Booplet

What works today, what was measured on the live account, and the known limits.
This is a snapshot, not a log: history is `git log`, open work is Beads
(`bd ready`, `bd list --status open`).

Last verified 2026-11-24 (booplet-wm1, booplet-kz1, booplet-qql, booplet-nhu, booplet-i9a, booplet-wz9, booplet-8zm, booplet-x0u.6).

## Current shape

| Crate | Package / binary | Role |
|---|---|---|
| `crates/core` | `booplet-core` | UI-agnostic: auth, classic-sync room list, classification, inbox state, bridges, E2EE, verification |
| `crates/cli` | `booplet` | Test and diagnostics CLI |
| `crates/ui-model` | `booplet-ui-model` | Plain view models, mock fixtures, the live adapter and the gated write module |
| `crates/ui-rune` | `booplet-rune` | The desktop app, on the vendored Rune toolkit; the only UI |

The GTK app (`crates/app`) was removed on 2026-11-21. The largest source files
are split by capability into submodules (booplet-wz9: `app/`, `live/`;
booplet-8zm: `roomlist/`, `search_index/`, `shortcuts/`, `settings/`,
`media_live/`, `timeline_bubble/`, `wizard/`, `search_state/`), with `live_write.rs`
kept as the one write module the read-only guard names.

| Build | Features | Account |
|---|---|---|
| default | none | Mock data. Tests, goldens and headless tooling (`--snap`, `--script`, …) use it. |
| live | `live` | Real account, read-only. No mock data compiled in; headless tooling refuses to run. |
| write | `live,live-write` | The full read-write client: every message, reaction, edit, receipt, typing notice and inbox action the UI offers. Agents never run it against the account. |
| HEIC | `+heic` | Decodes HEIC stills via libheif. |

Release builds (`.github/workflows/release.yml`) and the Nix package
(`nix/package.nix`, installed as `booplet`) use `live,live-write,heic`. Product
rules: [PLAN.md](../PLAN.md); build/check commands: [AGENTS.md](../AGENTS.md).

## Sync and protocol findings

Measured on the live account on 2026-11-14 (read-only).

- **Native Simplified Sliding Sync is incomplete on Beeper.** With the same
  token, `GET /joined_rooms` returns 245 rooms and classic `/sync` returns 245
  joined, but the SSS endpoint reports `count = 12`. The 12 are Synapse shells
  ("Empty Room", "Note to self"); all 233 bridged rooms live on the per-user
  hungryserv (`:beeper.local`) and are invisible to SSS. `RoomListService` is
  therefore unusable; the inbox is built in-house from classic `/sync`
  (`crates/core/src/roomlist.rs`). `whoami.hungryUrlDirect` is an IP URL with a
  self-signed certificate and is not usable as a base URL.
- **Initial sync carries one event per room** (often `com.beeper.room_features`).
  Rows with no message in their sync window get one read-only
  `GET /rooms/{id}/messages` page for a preview; the result is remembered per
  room. UTD previews retry when the key arrives (backup lookup by session ID,
  or `room_keys_received_stream`).
- **Bridges and DMs come from global account data**: `com.beeper.bridge_state`
  (only RUNNING bridges; skip DELETED/LOGGED_OUT logins) and `m.direct`.
  `account_data_raw()` returns the content, not a `{type, content}` envelope.
- **Room names**: `m.bridge.channel.displayname` first, then `m.room.name`, then
  the human member's profile name for DMs.
- **DM heuristic**: some bridges omit `com.beeper.room_type.v2`; a bridged room
  with one human counterpart (plus bot and self) is a DM.
- **Hidden rooms**: spaces, personal-filtering spaces, bridge-bot management
  rooms, Beeper service users (`@:beeper.local`), left-over "Empty Room" shells,
  `com.beeper.exclude_from_timeline`. A bot-only room with a remote channel name
  (e.g. a WhatsApp channel) stays visible.
- **Google Messages** bridge IDs `gmessages-sms` / `gmessages-rcs` normalise to
  `gmessages`.
- **`com.beeper.room_features`** is parsed in full (`crates/core/src/features.rs`)
  and gates the UI: replies, edits, redactions, reactions, typing, each media
  type and its MSC2530 caption, and the formatting map. gmessages advertises
  `file."m.image".caption = -2` for RCS and `2` for SMS/MMS, which is why a
  captioned image there is sent as a picture plus a separate text message.
- **Encrypted avatars**: a chat or per-message profile can carry `avatar_file`
  (`EncryptedFileInfo`) instead of a plain `avatar_url`. Both forms are carried
  through the models and fetched with `MediaSource::Encrypted` (booplet-rf5).
- Classic sync runs with `set_presence=offline`; well-known discovery is off
  (the homeserver URL is explicit; discovery cost ~4.4 s on warm start).
- Beeper lacks `/relations` and `/timestamp_to_event`; the client degrades
  gracefully.

## Live account baseline (2026-11-14)

- **245 joined rooms** (Fractal's 923 rows include left/historical rooms).
- Networks: LinkedIn 81, Google Messages 79, WhatsApp 31, Discord 16, Signal 13,
  no bridge 19 (16 hidden system/empty rooms, 3 native rooms).
- Types: DM 199, group DM 11, group 29, space 6.
- Hidden 22 (space 6, empty room 11, bridge-bot/service 5); visible 223, of
  which 214 in the inbox.
- Inbox: archived 9 (raw `inbox.done` 14; marked-unread precedence verified),
  pinned 1, low priority 0, muted 0, unread rooms 6.
- Bridges: discordgo, gmessages, linkedin, signal, whatsapp — all RUNNING, one
  CONNECTED login each.

The account is a moving target; re-measure with `booplet inbox-report` before
relying on exact counts.

## Performance

Targets (PLAN.md): idle RSS ≤ 150 MB stretch / ≤ 250 MB hard; interactive inbox
< 1 s from cache; 60 fps scrolling.

Classic sync, debug build, headless `booplet sync-report` (2026-11-14):

| Metric | Cold (empty store) | Warm |
|---|---|---|
| Cache ready | 0.10 s | 0.21 s |
| E2EE setup ready | 0.70 s | 0.59 s |
| First sync | 6.69 s | 0.82 s |
| Report total (incl. 10 history GETs) | 9.43 s | 3.28 s |
| Peak RSS | 123.2 MB | 79.6 MB |

Store opening (empty store, `BOOPLET_STARTUP_TRACE=1`):

| Store | Session ready | First inbox batch |
|---|---|---|
| raw-key store (`store-key-v1`), first run | 456 ms | 460 ms |
| raw-key store, second run | 214 ms | 218 ms |
| legacy passphrase store (PBKDF2-200k; migrated to the raw key once on open) | 4579 ms | 4583 ms |

A legacy store pays its last slow open once: `store_migration` re-encrypts each
database's cipher row onto the raw key in place (no value is re-encrypted), and
the `store-key-v1` marker is written only after the whole store opens with the
key. The next launch is the raw-key row (~0.2 s).

Headless inbox core, `booplet inbox-report` (warm, row cache present): open
session 0.21–0.35 s, first paint from row cache 0.56–0.81 s, store reconcile
0.75–1.14 s, RSS 93–100 MB. Cold forced full sync (`--fresh`): first sync
8.98 s, 237 row diffs applied to the painted cache (no rebuild), peak RSS
133.4 MB.

Rune app, release, live, offscreen (2026-11-16/17):

- Idle 207.4 MiB; ten paced chat opens settle at 204.0 MiB, peak 255.8 MiB
  while a room decodes its visible pictures
  ([docs/qa/rune-live-rss.md](qa/rune-live-rss.md)).
- Ten media-heavy chats plus scrolling: 248.8–250.0 MiB plateau, i.e. at the
  hard budget ([docs/qa/rune-live-media.md](qa/rune-live-media.md)).
- Windowed runs on this host read ~325 MiB because the headless compositor
  falls back to lavapipe; use offscreen or a real GPU for the budget.

GTK-era GUI numbers are dropped. Open: idle CPU and scroll fps never measured
on a real compositor (booplet-6yv); RSS headroom (booplet-fcu). A chat now
paints the event cache's rows at once and fills history in the background
(booplet-wm1).

## Running and signing in

Inside `nix develop` (shared `CARGO_TARGET_DIR=./target`):

```console
cargo run -p booplet-rune                       # mock app
cargo build -p booplet-rune --features live     # live, read-only
cargo build -p booplet-cli                      # the `booplet` CLI
```

**In-app sign-in is the normal path.** Email → 6-digit code from Beeper →
Matrix JWT login → recovery code to unlock encrypted messages (or **Skip for
now**). A missing or broken session shows the sign-in sheet; signing in replaces
any stored session and its local stores. The session lives in Secret Service
(Linux) / Keychain (macOS), with a 0600 file fallback; email and recovery codes
are never stored or logged. Recovery unlock can take a few minutes. Data dir:
`~/.local/share/booplet` (override `BOOPLET_DATA_DIR`).

CLI (`booplet help <command>`):

- `login`, `recover`, `verify [--incoming]`, `status`, `logout`, `probe`.
- Read-only diagnostics: `sync-report [--sss] [--fresh]`, `inbox-report`,
  `inspect`, `key-report`, `media-report`, `timeline-report`, `utd-watch`.
- `import-keys <file>` imports an Element/Fractal room-key export.

**One live process at a time.** The app and the CLI share one encrypted store.
Hold `/tmp/blqa/live.lock` (`flock -n`) for any live run; the installed
`booplet` launcher takes the same lock. See
[docs/AGENT-RULES.md](AGENT-RULES.md).

## Account writes

Per PLAN.md "Builds and account writes": the default and `live` builds never
write to the account (only login/logout, verification and crypto key handling).
Every write sits in `live-write`-gated code; `scripts/check-readonly.sh` enforces
it.

The write build (`live-write`) enables every write the UI offers: text messages
and replies, multi-attachment sends, the own-reaction toggle
(`Timeline::toggle_reaction`), edits and redactions of your own messages, read
receipts/read markers, typing notices, the Beeper inbox writes (archive, pin,
low priority, mute, mark unread), leaving a room, and local settings. The
read-only labels, dimmed info rows and refusal toasts are compiled out of this
build.

Every write also checks the room's live `com.beeper.room_features` and refuses
an action the network does not advertise, independently of the UI's greyed
state. A caption on a media type whose `caption` level is not supported (for
example gmessages RCS) is sent as a following `m.text` instead of an MSC2530
caption; the bridge then has nothing to reject.

**The send outbox is the SDK's, and it survives restarts** (booplet-kns).
matrix-sdk persists each queued request — text, reply relation and a pending
upload's bytes — in the SQLite state store, so nothing is journaled twice. At
session start the gated transport calls
`SendQueue::respawn_tasks_for_rooms_with_unsent_requests()`, which delivers
what an earlier run queued, in order and with the same transaction ids (the
homeserver de-duplicates a send that actually arrived). A send that failed
reopens as a failed local echo in its chat; `note_echoes` re-registers its
handle and the bubble's retry unwedges it in place.

Known refinements are tracked separately. Multi-file sends go as one media
event per file, not an MSC4274 gallery event. Agents test write paths against
mock servers only; the user verifies them live.

## Forwarding and favourite order

**Forward (booplet-njt).** The message menu offers Forward, which opens a
recent-first chat picker filtered by name. The copy is the source event's
content with `m.relates_to`, `m.new_content` and the legacy reply fallback
removed; the media `url`/`file` and `info` are kept, so a picture or file is not
downloaded or re-uploaded (the target bridge fetches the same blob). Each target
row carries its room's `com.beeper.room_features` reason when it cannot accept
the msgtype or a caption at `-2`; the transport re-reads the target event and
posts one `send_raw` message. Space checks a row and Ctrl+Enter (or **Send to
N**) sends every checked chat, one copy per target; a partial failure names the
failed targets (booplet-njt.1). A read-only build greys Forward; the mock keeps
a local copy. Details and citations: [research/njt-forward.md](research/njt-forward.md).

**Favourite order (booplet-8af).** The favourites strip is ordered by the
`m.favourite` tag's `order` (an unordered pin last, recency as the tie-break).
Dragging a chip writes the midpoint of its new neighbours; a missing order, an
inverted pair or a gap under `1e-4` renormalises every pin to evenly spaced
values in `(0, 1)`. Alt+Left/Right and Alt+Up/Down on a focused chip move it one
slot. The write build sends one tag write per changed row, so Beeper Desktop and
mobile read the same order; the mock applies the plan locally. Details and
citations: [research/8af-favourites-order.md](research/8af-favourites-order.md).


## Mentions (`@` autocomplete)

Typing `@` in the composer opens a member picker anchored at the caret, the
same surface as the `:shortcode:` completion
(`crates/ui-rune/src/mention.rs`, `view/composer.rs`). It filters the open room's
joined members by display name and localpart (mock: the fixture roster; live:
the member store, fetched read-only on chat open and on demand), shows the
member's avatar and `@localpart`, and takes Up/Down/Enter/Tab/Escape or a click.
The inserted mention is one Rune pill: the body carries the display name, the
pill carries the Matrix user id, and one Backspace removes the whole token.

Sending builds the shape every bridgev2 connector reads: `format:
org.matrix.custom.html`, `formatted_body` with
`<a href="https://matrix.to/#/@user:server">Display Name</a>`, `m.mentions` with
the same id, and the display name in `body` as the fallback. The room's
`formatting.user_link` capability gates the rich shape; without it (GMessages /
SMS-RCS) the plain body is sent, because that is the only part the bridge reads.
Per-bridge evidence is in [research/ifp-mentions.md](research/ifp-mentions.md).

Incoming mentions (WhatsApp, Signal, Discord all emit the same shape) are
recovered from `formatted_body`, drawn as chips in the timeline, and highlighted
when they name this account. The user's live pass is
[docs/qa/ifp-mentions-live.md](qa/ifp-mentions-live.md); as of 2026-11-22 the
write build has not been run against the account by an agent, so the
network-notification half is awaiting that check.

The rich shape is not text-send only (booplet-n6t): an attachment caption (the
MSC2530 caption on the media event, or the split `m.text` when the bridge rejects
captions), an edit (`m.new_content`) and the re-queue fallback of a failed-send
retry all carry the same `formatted_body`/`m.mentions` pair under the same
`formatting.user_link` gate. Entering edit mode re-seeds an existing mention as a
pill, so saving an unchanged edit does not silently strip it. The wire half is
tested on `MatrixMockServer` in `ui-model/tests/live_write.rs`.

## New chat (start a DM)

The inbox header's `+` opens a New chat dialog (booplet-k6o): pick a network with a
set-up account, then search that bridge's contact list, or type a phone number /
`@username` and let the bridge resolve it. A contact the bridge already has a DM
with opens it and writes nothing; a new one is created through the bridge in the
write build only. Arrows/Enter pick, Escape closes one layer, and the composer
regains focus. The wire protocol and the per-network differences are in
[research/k6o-new-chat.md](research/k6o-new-chat.md).

- **Reads vs the write.** `GET /v3/capabilities`, `/v3/contacts` and
  `/v3/resolve_identifier/{id}` are read-only (`crates/core/src/contacts.rs`,
  `ui-model/src/live_contacts.rs`). `POST /v3/create_dm/{id}` creates a room and
  can send a message request on the remote network, so it lives only in
  `ui-model/src/live_write.rs`; `scripts/check-readonly.sh` now rejects a
  provisioning create in any other module, and the dialog's create is compiled
  out of the read-only builds (greyed action + reason, like the other gates).
- **Reachability.** bridgev2 mounts provisioning on each *bridge*, and Beeper's
  cloud homeserver does not proxy it to clients (matrix.beeper.com answers 404;
  measured in the research note). So a live build needs the bridge's provisioning
  root configured: `BEEPER_PROVISION_BASE`, or `BEEPER_PROVISION_BASE_<BRIDGE>`
  (e.g. `BEEPER_PROVISION_BASE_WHATSAPP`) for one network, pointing at
  `…/_matrix/provision` of a bridge that runs with `provisioning.allow_matrix_auth`
  (the session token is the bearer, `?user_id=`/`?login_id=` name the login).
  Without it the dialog lists no contacts and says why.
- **Networks differ** (each connector's own `GetCapabilities`): WhatsApp, Signal
  and Telegram have a contact list plus phone/username resolve; Slack and Meta are
  search-only; Google Messages has no list and no lookup but DMs any phone number;
  the legacy iMessage bridge (`/v1/resolve_identifier`, `/v1/start_chat`) is a
  different dialect with no contacts endpoint. The dialog reads the flags instead
  of guessing.
- The mock build has per-network fake contacts, half of them linked to existing
  mock DMs, so both branches are testable; it also has a read-only variant for the
  refusal test. Contact avatars are real in a mock build too: `ui-model::mock_media`
  generates a deterministic picture per avatar URI and the mock backend serves it
  through the normal `Media` event, so only the contacts without one keep the
  initials (booplet-80y). Scenes: `new-chat`, `new-chat-lookup`, plus a
  light-palette still.
- The list draws at most 12 rows (typing narrows it); remote name *search*
  (`/v3/search_users`) is read but the dialog does not call it yet — the resolve
  row covers phone/username lookups.
- **Contact avatars** (booplet-ta9): `/v3/contacts` carries each ghost's
  `avatar_url`, which `Contact.avatar` takes through the one avatar media
  pipeline (an `mxc://` URI; an `http(s)://` URL keeps the initials rather than
  adding a second downloader). The dialog plans one square fetch per row at
  28 pt, the decoded textures stay in the shared cache, and a filter change or a
  reopen asks for nothing twice; the last book per account paints immediately
  while a fresh bridge answer arrives. A contact with no picture keeps the
  seeded initials disc. The mock fixtures mix both kinds.

**The user's live check (write build, never run by an agent):** with a
provisioning base configured, `+` → WhatsApp or Google Messages → a contact →
the DM opens with the composer focused → send the first message. Read-only live:
`+` lists the contacts and shows "Existing chat" on those that already have one;
selecting one opens it; selecting a new one shows the read-only reason and writes
nothing. Not yet verified live by the agent.

Group creation (`POST /v3/create_group`) is out of scope: booplet-iam. Contact
avatars are the seeded disc for now (booplet-ta9), and a Desktop-API-shaped
path would remove the per-bridge base (booplet-9k6).

## Read state, privacy and mute

- **A chat is marked read only while it is being read** (`booplet-9yd`,
  `crates/ui-rune/src/read_policy.rs`). The receipt waits 0.75 s of the reader
  staying on the newest event, with the window focused, on screen (not hidden to
  the tray) and the timeline at its end; the narrow layout's inbox page does not
  count as the chat. Scrolling up sends nothing new, and the newest event already
  reported is remembered per chat, so a tick-only batch, a repaired page or a
  chat switched away and back never repeats or rewinds the marker. The write
  itself is one `POST /rooms/{id}/read_markers` (`m.read` + `m.fully_read`) plus
  clearing `m.marked_unread`.
- **"Send read receipts"** (Privacy, on by default, persisted) switches the
  receipt to `m.read.private`: it still syncs the position to this account's own
  devices, but the other side is never told. `m.fully_read` is written either way.
- **Mute has both halves** now: `com.beeper.mute` (the Beeper UI) and the
  room-scoped push rule `global`/`room`/`{roomId}` with no actions, enabled
  (deleted on unmute), which is what makes the homeserver stop pushing to
  clients that ignore the Beeper account data. Shape per
  [research/02-beeper-protocol.md](research/02-beeper-protocol.md) §3.4 and the
  reference client's `setRoomMuteRule`.
- **A read chat's desktop note is withdrawn** (`booplet-48e`'s read path): the
  portal gets `RemoveNotification(chat:…)`, the daemon `CloseNotification(id)`.

**The user's live check (write build, never run by an agent):** open a chat with
unread messages and leave it focused at the bottom → it reads on the phone and in
another Beeper client after ~1 s; leave it unfocused or hidden to the tray, or
scroll up → it stays unread; turn "Send read receipts" off and read a chat → the
position syncs to your other devices but the contact does not see "read"; mute a
chat → the phone stops notifying for it, unmute → notifications return. Note
that bridged networks forward read state unevenly (Google Messages DMs do,
WhatsApp groups may not); a chat whose note was still on screen should disappear
when it is marked read.

## Desktop notifications

Live builds post real desktop notifications (booplet-184). There are two halves:

- **The trigger** is the inbox sync, not the timeline: a live backend publishes row diffs, so
  `ClassicRoomList::handle_response` compares the rebuilt row's newest real-message timestamp
  with the row it replaces and publishes `Arrived` after the batch's diffs. Receipts, edits,
  reactions, redactions and unread changes never move that timestamp, and our own message from
  another device is dropped. The first response of every sync-stream generation (cold start,
  warm start, reconnect) and anything timestamped before the stream went live are catch-up and
  never notify, so startup and backfill are silent.
- **The policy** (`crates/ui-rune/src/notify.rs`) notifies for a DM or a group mention; a plain
  group message only moves the row's badge; a muted chat, your own echo, and the open chat while
  the window has focus are quiet. The Notifications settings page drives it: enable, previews
  (a placeholder body when off), sound, "only mentions and replies", and the per-account rows.
  A low-priority room is a quiet note (`priority: low` / `urgency: 0`), and an undecryptable
  message says so instead of showing ciphertext.
- **Delivery** (`crates/ui-rune/src/notify_desktop.rs`) is the XDG notification portal on
  Wayland — whose `ActionInvoked` carries the activation token the compositor needs to let the
  window take focus — with `org.freedesktop.Notifications` as the fallback. One busy chat
  replaces its own notification instead of stacking. A click selects the chat, then opens and
  focuses the window. Nothing is written to the account: a read-only `live` build never marks
  the chat read (read markers still need `can_write`, booplet-9yd).
- **Withdrawal** (booplet-48e) takes a chat's note back once the chat is read here or on
  another device: opening the chat, gaining window focus on it, the read marker settling, or a
  synced row whose unread count drops to 0. The portal gets `RemoveNotification('chat:<id>')`;
  the daemon transport closes the id it returned. Only a notifier that cannot withdraw (or a
  note already dismissed) is a no-op.

The notifier runs on its own thread and session-bus connection and answers `false` when there is
no session bus, so a missed notification server costs nothing. Tests and headless tooling install
a recorder (`notify::Noop` by default) and cannot construct the real notifier.

**The user's live check (Hyprland):** with the window unfocused, a DM from the phone shows one
notification; clicking it opens that chat in a focused window; a second message in the same chat
replaces the first instead of stacking; a muted chat, your own message from another device, and
the open *focused* chat produce none; a group mention notifies and a plain group message only
badges; turning desktop notifications off (or one account's switch) makes it quiet. Not yet
verified live by the agent — agents never run the write build and never post from tests.

## Window

The window reopens at the frame it closed at (booplet-4da): content size,
maximized state, and the outer position where the platform reports one. The
frame lives in the versioned settings store (`window`, schema v4) and is read by
`Settings::launch_frame` *before* Rune builds the window, so the size is the one
it opens at rather than a visible resize; `App::window_options` takes the
position and `App::maximized` the flag. On the first ready frame the frame is
bounded to the display it opened on (`window_frame::clamp`): a monitor that
shrank, a saved size that no longer fits, or a position off every display moves
or shrinks the window once, and a frame that fits changes nothing. A layout
*mode* is still never stored (8fcbd17): wide/compact is re-derived from the
current width every frame.

Wayland hides window positions from clients, so Rune's
`WindowHandle::placement()` is `None` there: the size still restores (from the
drawn viewport) and the compositor does the clamping, but no position is
written, and the maximize state cannot be read through Rune's window API, so it
is not persisted on Wayland either. X11, macOS and Windows get all three.

## Close to tray

The Notifications page's **Close to tray** switch (off by default, booplet-e16) makes closing
the window hide it instead of quitting, so the sync loop and desktop notifications keep
running with no visible window.

- **The icon** is Rune's StatusNotifierItem (`crates/ui-rune/src/tray.rs`), created only while
  the switch is on. Its menu is Show/Hide, the unread-chat count (a disabled status row) and
  Quit. A primary click brings the window back with the host's XDG activation token; a
  notification click selects its chat first, then re-shows.
- **The way back is checked, not assumed.** Before hiding, the app probes
  `org.kde.StatusNotifierWatcher` and requires a registered icon and a host. Without a host
  (GNOME without the AppIndicator extension, a bare Hyprland, no bar) closing quits exactly as
  before and the settings pane shows a warning; the probe follows `NameOwnerChanged`, so a bar
  that starts later enables the switch. The window is never left invisible with no route back.
- **The process** keeps Rune's event loop, backend, media and notifier. A hidden window runs
  `poll` but renders zero frames, releases the GPU while closed, and hiding clears
  `window_focused`, so the open chat stops counting as on screen for notifications.
- **Single instance:** Rune's `single_instance` makes a second launch hand off and re-show the
  running window instead of failing. The Nix launcher's live lock no longer reports "another
  process" for a hidden Booplet: when the lock is held it runs `booplet-rune --reopen`, which
  exits 0 after the handoff (or 1, without touching the store, when a QA run holds the lock and
  no app answers).
- **macOS** has no status item yet: closing hides the window and the Dock icon reopens it.
  Notification delivery on macOS remains a follow-up.

**The user's live check (Hyprland, with a bar tray such as waybar's `tray` module):** enable
Close to tray, close the window, send a DM from the phone → one notification while no window
shows; click it → the window comes back on that chat; click the tray icon → the window comes
back; use the menu's Hide and Quit → hide keeps notifications, Quit exits; launch `booplet`
again while hidden → the existing window reappears instead of an error; disable a tray host
(stop waybar) → the settings pane warns and closing quits. Not yet verified live by the agent.

## Start on login

The Notifications page's **Start on login** switch (off by default, booplet-dj1) writes an XDG
autostart entry, `~/.config/autostart/booplet.desktop` (`$XDG_CONFIG_HOME` when set and
absolute), with `Exec=<launcher> --hidden`
([research/dj1-autostart.md](research/dj1-autostart.md)). Turning it off removes the file.

- **Ownership:** the entry carries `X-Booplet-Managed=true`. Only a file with that marker is
  ever overwritten or deleted; a user's own entry, or a hand-edit that dropped the marker, is
  left in place and the switch says so. No Qt, GTK or new dependency: plain file I/O.
- **The start:** `--hidden` (or `--start-minimized`) is read by `main`; `AppState::start_hidden`
  runs from `on_ready` and hides the window only when the close policy would hide it too (setting
  on, icon registered, tray host present). Without a tray the login starts visible — an
  autostarted app is never invisible with no way back. The window is created and hidden a frame
  later, so a login may show a one-frame flash on a compositor that maps before the first frame.
- **Which program:** the packaged `booplet` launcher (single-instance live lock plus the
  wrapper's library/font environment), written bare and resolved through `$PATH` like the
  package's own desktop entry; a development build writes its absolute path.
- **Store:** `start_on_login` is a `#[serde(default)]` field, so an older `ui-settings.json`
  keeps it off without a schema bump. A Settings reset turns it off and removes the file.

**The user's live check (Hyprland, with waybar's tray):** switch it on, confirm the file and
`Exec=… --hidden`, log out and back in → Booplet appears only as a tray icon with sync and
notifications running; click the icon → the window opens. Switch it off → the file is gone and
the next login starts nothing. Stop the tray host and log in with the switch on → the window
opens visibly. Not yet verified live by the agent.

## macOS auto-update

Branch `feat/auto-update` ([research/auto-update.md](research/auto-update.md)): an in-app Rust
updater (not Sparkle). Pushes to `main` build the `.app` into the rolling `edge` prerelease with
an Ed25519-signed `latest.json` (`.github/workflows/edge.yml`); the app checks at start, hourly
and on focus, verifies the signature, hash, bundle id and build, stages beside the installed
bundle and offers **Restart to update** (or swaps at quit). The network half is the
off-by-default `self-update` feature; mock/default builds open no connection. `scripts/ship`
(Linux) pushes; `scripts/mac-install` is the one manual install on the Mac.

- **One-time setup:** `scripts/update-keygen`, the `BOOPLET_UPDATE_SIGNING_KEY` secret, a
  committed `crates/ui-rune/assets/update-key.pub`; optionally `--codesign-cert` and the
  `MACOS_SIGNING_P12`/`MACOS_SIGNING_PASSWORD` secrets for a stable signing identity (no Keychain
  prompt after each update).
- **Not yet run:** the workflow, the swap/relaunch and `mac-install` on a real Mac.

## E2EE recovery and verification

Preferred: the recovery code, in the app's sign-in flow or `booplet recover`.

Without the code, verify against another signed-in device (Fractal 14.1 or the
Beeper app). Quit Booplet first (shared store), then:

1. `booplet verify` (sends a SAS emoji request to your own devices).
2. In Fractal: **Verifications → Login Request → Verify**.
3. Compare all seven emoji; answer `y` if they match.
4. Wait for the result: device verified, cross-signing complete, key backup
   enabled, room keys imported. Secrets arrive by gossip automatically.

If Fractal shows nothing, run `booplet verify --incoming` and start it from
Fractal (Account Settings → Encryption → Verify… → Compare Emoji). If the other
device lacks the secrets, fall back to `booplet recover`, or export room keys
from Fractal/Element and run `booplet import-keys <file>`.
`booplet key-report [--try-backup]` diagnoses remaining UTDs. Verification uses
to-device events only; nothing is posted to a room.

## Keyboard

The app is fully usable without a pointer (booplet-x0u; the audit, per-surface
table and remaining gaps are in [docs/qa/keyboard-audit.md](qa/keyboard-audit.md),
and the scripted run is `crates/ui-rune/tests/keyboard.rs`).

- **Focus:** every focusable control draws the palette's focus ring on keyboard
  focus (`Cx::focus_ring`), Tab/Shift+Tab follow the layout across buttons, chips,
  favourites, the list and the composer (`Cx::web_focus` + `App::tab_visits_controls`),
  and every Tab stop has a name (the tooltip's text is the accessible name,
  `Tip::tip`). Rows are one Tab stop, not one per chat.
- **Inbox:** ↑/↓/Home/End walk the cursor, Enter opens; **Menu**/**Shift+F10** opens
  the focused/Ctrl+0-cursored row's menu (Archive, Pin, Mute, Mark unread) with
  arrows/Return/Escape and focus restored; **Ctrl+U** opens the newest unread;
  **Ctrl+Shift+U** marks the open chat unread; **Ctrl+Shift+E** archives read chats
  (pinned stay, write-gated).
- **Timeline:** **Ctrl+Shift+↑/↓** select messages (the pinned action bar is the
  selection, the composer keeps focus), **Ctrl+Shift+M** opens the selected
  message's menu focused on its first item (Return on a quick reaction reacts),
  **Ctrl+Shift+R** replies to the selected/newest message, **Ctrl+Shift+C** copies
  its text, **Ctrl+Shift+O** opens its picture/clip/voice note or saves a file
  attachment (the menu's **Save file** item is the same handler), **Ctrl+Shift+S**
  saves a file or voice note's original (the menu's **Save voice message** is the
  same handler), **Ctrl+Shift+H** opens its first link. A voice note's waveform is
  a keyboard slider (arrows one bar, Page keys ten, Home/End the ends;
  booplet-x0u.3). **Ctrl+Shift+T** flips light/dark.
- **Composer:** Tab to the attach button and Space opens the attachments menu
  focused on its first kind; arrows rove, Return stages, Escape returns to the
  composer (booplet-x0u.4).
- **Remapping:** Settings → **Shortcuts** lists every action with its chord(s);
  **Change** captures one new chord, a chord another action that can be active
  at the same time already owns is refused with that action named, and **Reset**
  / **Reset all** restore the defaults. Remaps live in `ui-settings.json`
  (`shortcuts`, a `#[serde(default)]` field, so no schema bump; an unknown id in
  a stored file is ignored with a log line). The sheet, the search row's keycap
  and dispatch read the same `Keymap` overlay (booplet-x0u.6).
- **Layers:** the settings surface, switcher, new-chat dialog, wizard, lightbox,
  source sheet and help sheet are Rune modals: focus is trapped while they are up
  and returns to the opener on close, and Escape closes exactly one layer per
  press (the message menu and the reaction picker are separate layers).
- **Open:** macOS needs a real session pass (x0u.5).

## Known limits

Open, tracked:

- Write build incomplete (see above): booplet-sr9. Read state, private receipts
  and the mute push rule are implemented (booplet-9yd) and need the user's live
  check.
- Desktop notifications (booplet-184), close to tray (booplet-e16) and
  notification withdrawal (booplet-48e) wait on the user's live check;
  macOS/Windows notification delivery is still a follow-up.
- Window size and position are remembered (booplet-4da); the maximize state is
  not persisted on Wayland because Rune exposes no maximize query there (size
  and, on X11/macOS/Windows, position/maximized are).
- Search: in-chat over full history (booplet-qcv) and global message search across chats
  (booplet-2th) are implemented and mock-tested; both still need the user's read-only live
  check. Global search reads a local encrypted index (`<data_dir>/search-index.sqlite3`,
  bounded to 365 days / 150k rows / 200 MB) filled from the decrypted event cache plus a
  throttled `/messages` backfill, so a chat the backfill has not reached yet has chat-name
  results only. A live hit older than the loaded page opens a read-only `/context` window:
  Escape returns to the newest messages with a writable composer, and Ctrl+Shift+N (or the
  banner's Newer) pages the window toward the tail (booplet-38b). The floating pill in that
  window says **Newest here** and pages forward when pressed at the window's bottom (booplet-us9);
  the live timeline keeps its **Latest** label. The global layer's filter row
  (booplet-cup) narrows both chats and messages by network, DM vs group and a time window
  (any/day/week/month/year); the index filters in SQL over `rooms.network`, `rooms.is_dm` and
  `messages.ts`, and the continuation repeats the request's filter snapshot. Schema v2 added
  `rooms.is_dm`; a v1 index file migrates in place without losing rows. The chip choices are
  persisted in `ui-settings.json` (`search`, booplet-qql); the relative time chip is re-anchored
  at open. The index's keyset order is served by a `(ts, event_id)` index (schema
  v3), and a measured 150k-row scan costs ~85 ms worst case — a needle that matches
  nothing, 83–109 ms across runs — versus under a millisecond for a term that matches; the
  backfill pauses while the layer is open. Numbers and the bench are in
  [research/2th-global-search-index.md](research/2th-global-search-index.md) §9.
- New chat from the + button is implemented (see "New chat (start a DM)"): it
  needs a configured bridge provisioning base for a live account, and its create
  path waits on the user's live check. Contact avatars use the bridge's
  `avatar_url` through the shared media pipeline (booplet-ta9); group creation is
  booplet-iam, and reaching cloud provisioning without a configured base is
  booplet-9k6.
- Tooltips for icon-only buttons (booplet-rog) are implemented on every action control and
  need the user's hover check.
- Saving an attachment's original streams it (booplet-nhu): the live backend writes the
  download to a hidden part file in Downloads chunk by chunk, decrypts an encrypted
  attachment file-to-file through matrix-sdk's `AttachmentDecryptor` (SHA-256 verified), and
  renames it into the next free name when the last byte lands. The card and one toast line
  show progress, a second press cancels, and a failed or cancelled save removes the partial
  file. A killed process cannot run the `Drop` guard, so the next launch sweeps Downloads
  once before the window exists (booplet-i9a): only a regular file whose name is exactly the
  hidden `.part`/`.part.enc` pattern, older than an hour and not owned by a save in flight is
  removed; an interrupted download restarts rather than resumes (Range is optional on Matrix
  media). Mock-tested against the mock homeserver (a 12 MiB encrypted original, a 500, a
  corrupted ciphertext), the chunked-write bound and the sweep; it needs the user's live check
  with a large PDF or clip.
- No in-app video playback: booplet-28h.
- Chat Info lists the whole roster and pages the whole chat's shared media
  (booplet-rb8) and needs the user's read-only live check: the member list comes
  from an on-demand `/members` read when lazy loading left the store short, and
  the media grid walks `/messages` one bounded batch at a time with "Load more".
  The mock covers both in tests; the live path is untested against the account.
  Chat info's **Reload history** rebuilds a wedged room cache from one read-only
  `/messages` page and is local-only (booplet-wm1); matrix-sdk 0.19.1 has no
  reusable per-room clear, so it clears the cache and reseeds that room.
- Performance gaps: booplet-6yv, booplet-fcu.

Not planned for now (owner: low priority): adding or reconnecting networks in
live builds. The bridgev2 provisioning wizard exists in the mock build only
(`crates/core/src/provision.rs`); it assumes Beeper's cloud iMessage (Apple ID +
2FA) and does not implement `webauthn` / `client_http` steps. Live builds show
bridge state only.

## Where to look

- [PLAN.md](../PLAN.md) — product requirements, builds, constraints.
- [AGENTS.md](../AGENTS.md), [docs/AGENT-RULES.md](AGENT-RULES.md) — commands
  and standing rules (live lock, disk, subagents).
- [docs/architecture.md](architecture.md) — how the app is put together.
- [docs/port/macos.md](port/macos.md) — macOS target.
- [docs/research/](research/) — Beeper protocol, environment, toolkit research.
- [docs/decisions/](decisions/) — ADRs (UI toolkit, app name).
- [docs/qa/](qa/) — live QA notes (RSS, media, timeline order, verification)
  and Rune goldens.
- [docs/design/ux-spec.md](design/ux-spec.md) — UX spec.
