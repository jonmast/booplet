# STATUS — Booplet

What works today, what was measured on the live account, and the known limits.
This is a snapshot, not a log: history is `git log`, open work is Beads
(`bd ready`, `bd list --status open`). Builds and crate layout:
[README.md](../README.md); product rules: [PLAN.md](../PLAN.md); how it is put
together: [docs/architecture.md](architecture.md).

## Current shape

- Four crates: `core` (UI-agnostic), `cli` (`booplet`), `ui-model` (view
  models, mocks, live adapter, the gated write module) and `ui-rune`
  (`booplet-rune`, the only UI).
- Builds: default (mock data; tests, goldens and headless tooling), `live`
  (real account, read-only; headless tooling refuses to run), `live,live-write`
  (the full read-write client; agents never run it against the account), plus
  `heic` (HEIC stills via libheif).
- Release builds (`.github/workflows/release.yml`) and the Nix package
  (`nix/package.nix`, installed as `booplet`) use `live,live-write,heic`.

## Sync and protocol findings

- **Native Simplified Sliding Sync is incomplete on Beeper.** With the same
  token, `/joined_rooms` and classic `/sync` both list every joined room, but
  SSS reports only the Synapse shells ("Empty Room", "Note to self"). All
  bridged rooms live on the per-user hungryserv (`:beeper.local`) and are
  invisible to SSS. So `RoomListService` is unusable and the inbox is built
  in-house from classic `/sync` (`crates/core/src/roomlist.rs`).
  `whoami.hungryUrlDirect` is an IP URL with a self-signed certificate and is
  not usable as a base URL.
- **Initial sync carries one event per room** (often `com.beeper.room_features`).
  A row with no message in its sync window gets one read-only
  `GET /rooms/{id}/messages` page for a preview, remembered per room. UTD
  previews retry when the key arrives (backup lookup by session ID, or
  `room_keys_received_stream`).
- **Bridges and DMs come from global account data**: `com.beeper.bridge_state`
  (only RUNNING bridges; skip DELETED/LOGGED_OUT logins) and `m.direct`.
  `account_data_raw()` returns the content, not a `{type, content}` envelope.
- **Room names**: `m.bridge.channel.displayname`, then `m.room.name`, then the
  human member's profile name for DMs.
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
  `file."m.image".caption = -2` for RCS and `2` for SMS/MMS, so a captioned
  image there is sent as a picture plus a separate text message.
- **Encrypted avatars**: a chat or per-message profile can carry `avatar_file`
  (`EncryptedFileInfo`) instead of `avatar_url`; both are fetched
  (`MediaSource::Encrypted` for the former).
- Classic sync runs with `set_presence=offline`. Well-known discovery is off
  (the homeserver URL is explicit; discovery cost ~4.4 s on warm start).
- Beeper lacks `/relations` and `/timestamp_to_event`; the client degrades
  gracefully.
- **Bridge provisioning is not proxied** by Beeper's cloud homeserver
  (matrix.beeper.com answers 404); bridgev2 mounts it on each bridge. See
  [research/k6o-new-chat.md](research/k6o-new-chat.md).

## Live account baseline

Last measured: 245 joined rooms (LinkedIn 81, Google Messages 79, WhatsApp 31,
Discord 16, Signal 13, no bridge 19). Types: DM 199, group DM 11, group 29,
space 6. Hidden 22, visible 223, of which 214 in the inbox. Bridges discordgo,
gmessages, linkedin, signal and whatsapp, all RUNNING with one CONNECTED login
each. The account moves; re-measure with `booplet inbox-report` before relying
on exact counts.

## Performance

Targets ([PLAN.md](../PLAN.md)): idle RSS ≤ 150 MB stretch / ≤ 250 MB hard;
interactive inbox < 1 s from cache; 60 fps scrolling.

Classic sync, debug build, headless `booplet sync-report`:

| Metric | Cold (empty store) | Warm |
|---|---|---|
| Cache ready | 0.10 s | 0.21 s |
| E2EE setup ready | 0.70 s | 0.59 s |
| First sync | 6.69 s | 0.82 s |
| Report total (incl. 10 history GETs) | 9.43 s | 3.28 s |
| Peak RSS | 123.2 MB | 79.6 MB |

Store opening (empty store, `BOOPLET_STARTUP_TRACE=1`): the raw-key store
(`store-key-v1`) reaches the first inbox batch in ~0.46 s on first run and
~0.22 s after. A legacy passphrase store (PBKDF2-200k) takes ~4.6 s once, while
it is migrated to the raw key; later opens are the fast path.

Headless `booplet inbox-report`, warm: open session 0.21–0.35 s, first paint
from the row cache 0.56–0.81 s, store reconcile 0.75–1.14 s, RSS 93–100 MB.
Cold `--fresh`: first sync 8.98 s, row diffs applied to the painted cache (no
rebuild), peak RSS 133.4 MB.

Rune app, release, live, offscreen:

- Idle 207.4 MiB; ten paced chat opens settle at 204.0 MiB, peak 255.8 MiB
  while a room decodes its visible pictures
  ([qa/rune-live-rss.md](qa/rune-live-rss.md)).
- Ten media-heavy chats plus scrolling plateau at 248.8–250.0 MiB, i.e. at the
  hard budget ([qa/rune-live-media.md](qa/rune-live-media.md)).
- Windowed runs on the dev host read ~325 MiB because the headless compositor
  falls back to lavapipe; measure offscreen or on a real GPU.

Not yet measured: idle CPU and scroll fps on a real compositor.

## Running and signing in

Commands are in [README.md](../README.md) and [AGENTS.md](../AGENTS.md).

- **In-app sign-in is the normal path**: email → 6-digit code → Matrix JWT
  login → recovery code (or **Skip for now**). A missing or broken session
  shows the sign-in sheet; signing in replaces any stored session and its local
  stores. Recovery unlock can take a few minutes.
- The session lives in Secret Service (Linux) / Keychain (macOS), with a 0600
  file fallback. Email and recovery codes are never stored or logged.
- Data dir: `~/.local/share/booplet` (override `BOOPLET_DATA_DIR`).
- **One live process at a time**: the app and the CLI share one encrypted
  store. Hold `/tmp/blqa/live.lock` for any live run
  ([AGENT-RULES.md](AGENT-RULES.md)); the installed `booplet` launcher takes the
  same lock.

## Account writes

The default and `live` builds write nothing beyond login/logout, verification
and key handling; `scripts/check-readonly.sh` enforces it. The `live-write`
build offers: text messages and replies, multi-attachment sends, reactions,
edits and redactions of your own messages, forwarding, read receipts/markers,
typing notices, the Beeper inbox writes (archive, pin, favourite order, low
priority, mute, mark unread), new DMs, and leaving a room. Its read-only
labels and refusal toasts are compiled out.

- Every write re-checks the room's live `com.beeper.room_features` and refuses
  what the network does not advertise, independently of the UI's greyed state.
  A caption the media type cannot carry is sent as a following `m.text`.
- **The outbox survives restarts.** matrix-sdk persists each queued request
  (text, reply relation, pending upload bytes) in its state store; at session
  start `SendQueue::respawn_tasks_for_rooms_with_unsent_requests()` delivers
  them in order with the same transaction ids. A failed send reopens as a
  failed local echo whose retry works in place.
- Multi-file sends go as one media event per file, not an MSC4274 gallery.
- Agents test write paths against mock servers only; the user verifies them
  live.

## Features

Mechanics are in [docs/architecture.md](architecture.md); protocol notes in
[docs/research/](research/).

- **Forward**: a recent-first chat picker; the copy keeps the media `url`/`file`
  (no re-upload) and drops relations and the reply fallback. Several targets can
  be checked and sent at once; a partial failure names the failed targets. Rows
  that cannot accept the content show the room-features reason.
  ([research/njt-forward.md](research/njt-forward.md))
- **Favourite order** follows the `m.favourite` tag's `order`, so it matches
  Beeper Desktop and mobile. Chips reorder by drag or Alt+arrows.
  ([research/8af-favourites-order.md](research/8af-favourites-order.md))
- **Mentions**: `@` in the composer opens a member picker; a mention is one
  pill. Sending uses the shape bridgev2 connectors read (`formatted_body`
  `matrix.to` link + `m.mentions`), gated on `formatting.user_link`; without it
  (Google Messages) only the plain body goes. Captions, edits and retries carry
  the same shape. Incoming mentions render as chips and highlight when they name
  you. ([research/ifp-mentions.md](research/ifp-mentions.md),
  [qa/ifp-mentions-live.md](qa/ifp-mentions-live.md))
- **New chat** (`+`): pick a network, search its contacts or type a phone
  number / `@username`. An existing DM opens without writing; a new one is
  created via `POST /v3/create_dm` in the write build only. Networks differ:
  WhatsApp, Signal and Telegram have a contact list plus resolve; Slack and
  Meta are search-only; Google Messages has no list but DMs any number; legacy
  iMessage is a different `/v1` dialect. A live build needs the bridge's
  provisioning root in `BEEPER_PROVISION_BASE` or
  `BEEPER_PROVISION_BASE_<BRIDGE>` (bridge running with
  `provisioning.allow_matrix_auth`); without it the dialog lists no contacts and
  says why. The list shows at most 12 rows; `/v3/search_users` is implemented
  but the dialog does not call it yet.
- **Read state**: a chat is marked read only while it is actually being read
  (window focused and visible, timeline at the end, 0.75 s on the newest event).
  "Send read receipts" off sends `m.read.private`; `m.fully_read` is written
  either way. Bridges forward read state unevenly (Google Messages DMs do,
  WhatsApp groups may not).
- **Mute** writes both `com.beeper.mute` and a room-scoped push rule with no
  actions, so the homeserver stops pushing to other clients too
  ([research/02-beeper-protocol.md](research/02-beeper-protocol.md) §3.4).
- **Desktop notifications** (live builds): triggered by inbox sync, never by
  catch-up after start or reconnect. DMs and group mentions notify; plain group
  messages only badge; muted chats, your own messages and the focused open chat
  are quiet; low-priority rooms notify quietly. One chat replaces its own note;
  a click opens and focuses the chat; a note is withdrawn once the chat is read
  here or elsewhere. Delivery is the XDG portal on Wayland with
  `org.freedesktop.Notifications` as fallback. Linux only.
- **Window** reopens at its saved size, and on X11/macOS/Windows also its
  position and maximized state (Wayland exposes neither), clamped to the
  current displays.
- **Close to tray** (opt-in): a StatusNotifierItem with Show/Hide, unread count
  and Quit. Closing hides only when a tray host is confirmed; otherwise it quits
  and settings warn. A second launch re-shows the running window
  (`booplet-rune --reopen` from the launcher). macOS has no status item: closing
  hides and the Dock icon reopens.
- **Start on login** (opt-in) writes `~/.config/autostart/booplet.desktop`
  (`Exec=<launcher> --hidden`, marked `X-Booplet-Managed=true`; unmarked files
  are never touched). It starts hidden only when close-to-tray would hide;
  there may be a one-frame flash on login.
  ([research/dj1-autostart.md](research/dj1-autostart.md))
- **Search**: in-chat over full history, and global search across chats from a
  local encrypted index (`<data_dir>/search-index.sqlite3`, bounded to 365 days
  / 150k rows / 200 MB) filled from the event cache plus a throttled `/messages`
  backfill. Filters: network, DM vs group, time window. A hit older than the
  loaded page opens a read-only `/context` window that pages toward the newest
  messages. A 150k-row scan that matches nothing costs ~85 ms (83–109 ms); a
  matching term costs under 1 ms
  ([research/2th-global-search-index.md](research/2th-global-search-index.md) §9).
- **Saving originals** streams to a hidden part file in Downloads, decrypts
  file-to-file (SHA-256 verified) and renames on completion; a second press
  cancels and a failed save removes the part file. Stale part files (over an
  hour old, not in flight) are swept at launch. Interrupted downloads restart.
- **Chat Info** lists the whole roster (on-demand `/members`) and pages shared
  media from `/messages`. **Reload history** rebuilds a wedged room cache from
  one `/messages` page, locally only.
- **Keyboard**: fully usable without a pointer, with focus rings, named Tab
  stops, modal focus trapping and remappable shortcuts (Settings → Shortcuts).
  Chords and gaps: [docs/architecture.md](architecture.md) §7 and
  [qa/keyboard-audit.md](qa/keyboard-audit.md).
- **macOS auto-update**: pushes to `main` publish the `.app` to the rolling
  `edge` prerelease with an Ed25519-signed `latest.json`; the app checks,
  verifies, stages and offers **Restart to update**. Network code is the
  off-by-default `self-update` feature. Setup:
  [research/auto-update.md](research/auto-update.md).

## E2EE recovery and verification

Preferred: the recovery code, in the app's sign-in or `booplet recover`.

Without the code, verify against another signed-in device (Fractal or the
Beeper app). Quit Booplet first (shared store), then:

1. `booplet verify` (sends a SAS emoji request to your own devices).
2. In Fractal: **Verifications → Login Request → Verify**.
3. Compare all seven emoji; answer `y` if they match.
4. Wait for: device verified, cross-signing complete, key backup enabled, room
   keys imported.

If Fractal shows nothing, run `booplet verify --incoming` and start it from
Fractal (Account Settings → Encryption → Verify… → Compare Emoji). If the other
device lacks the secrets, use `booplet recover` or export room keys from
Fractal/Element and run `booplet import-keys <file>`. `booplet key-report
[--try-backup]` diagnoses remaining UTDs. Verification uses to-device events
only.

## Awaiting the user's live check

Agents never run the write build against the account, so these are
implemented and mock-tested but not verified live:

- **Write build**: sends, reactions, edits, the outbox after restart.
- **Mentions**: network notification on the recipient's side.
- **New chat**: with a provisioning base, `+` → WhatsApp or Google Messages →
  contact → DM opens with the composer focused → send. Read-only live: existing
  chats show "Existing chat"; a new one shows the read-only reason.
- **Read state**: a focused chat at the bottom reads elsewhere after ~1 s;
  unfocused, hidden or scrolled-up stays unread; receipts off syncs position
  without telling the contact; mute silences the phone.
- **Notifications** (Hyprland): one note per DM, click opens the chat, repeats
  replace, quiet cases stay quiet, the note disappears when the chat is read.
- **Close to tray / start on login** (with a tray host such as waybar): close
  hides and notifications keep coming; tray click and relaunch re-show; without
  a host closing quits and login starts visible.
- **Search** (in-chat and global), **Chat Info**, **saving a large original**,
  and **tooltips** on icon-only buttons (read-only checks).
- **macOS auto-update**: the workflow, swap/relaunch and `mac-install` on a
  real Mac; keyboard pass on macOS.

## Known limits

- No in-app video playback on Linux: a clip shows its poster with Save and
  **Open in player**. On macOS/Windows a saved clip plays in place.
- Desktop notification delivery on macOS/Windows is not implemented.
- Maximized state and window position are not persisted on Wayland.
- Global search has chat-name results only for chats the backfill has not
  reached yet.
- New chat needs a configured provisioning base on a live account; group
  creation (`/v3/create_group`) is out of scope.
- Adding or reconnecting networks is not planned for live builds (low
  priority). The bridgev2 provisioning wizard exists in the mock build only
  (`crates/core/src/provision.rs`); it assumes Beeper's cloud iMessage and does
  not implement `webauthn` / `client_http` steps. Live builds show bridge state
  only.
- RSS sits at the 250 MiB hard budget under media-heavy use.

## Where to look

- [PLAN.md](../PLAN.md) — product requirements, builds, constraints.
- [AGENTS.md](../AGENTS.md), [AGENT-RULES.md](AGENT-RULES.md) — commands and
  standing rules.
- [architecture.md](architecture.md) — how the app is put together.
- [port/macos.md](port/macos.md) — macOS target.
- [research/](research/) — Beeper protocol, environment, toolkit research.
- [decisions/](decisions/) — ADRs.
- [qa/](qa/) — live QA notes and Rune goldens.
- [design/ux-spec.md](design/ux-spec.md) — UX spec.
