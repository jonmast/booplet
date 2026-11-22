# booplet-184 — desktop notifications for new messages (live), and close-to-tray

Status: research / implementation design
Date: 2026-11-22
Issues: `booplet-184` (P2, open) — notifications; `booplet-e16` (P2, open,
blocked by 184) — minimize/close to tray.
Constraint: local only (no account writes); tests drive a recorder, never post.

## TL;DR

1. Notifications never fire in live builds because the live backend publishes
   inbox **diffs**, not `TimelineAppend`, and `Policy.desktop` is off with a
   `Noop` `Desktop`. Add an "arrival" signal where the inbox row is rebuilt:
   `ClassicRoomList::handle_response` already knows the old and new `ts_ms` and
   whether the batch was the first (catch-up) one.
2. Delivery: use the **XDG notification portal**
   (`org.freedesktop.portal.Notification`) on Wayland — its `ActionInvoked`
   carries the `activation-token` needed to focus a window — with
   `org.freedesktop.Notifications` as the X11/other fallback. `zbus` 6.3.0 is
   already compiled into the app through Rune's default `dbus` feature, so this
   adds no new package.
3. Per-chat replacement is free on the portal (reuse the notification id);
   `org.freedesktop.Notifications` needs a remembered `replaces_id` map.
4. Click → `AppHandle::activate(token)` (or `open()`) + `AppMsg::Select(chat)`.
   Rune already implements `xdg_activation_v1` (`platform/activation.rs`).
5. Tray: use **Rune's vendored `Tray`** (SNI + dbusmenu, activation tokens) —
   no `ksni`, no new dependency. Combine with `App::keep_running()`,
   `AppHandle::hide()/open()`, and `release_gpu_when_closed()`. A hidden regular
   window polls but renders zero frames (`WakeWork::Nothing`), so sync keeps
   running and idle CPU stays flat.

Estimated scope: notifications **2–3 days**; tray **1–2 days** on top (shares
the click/focus plumbing).

## 1. What exists today (code map)

| Piece | Where | What it does |
|---|---|---|
| Policy | `crates/ui-rune/src/notify.rs:96` `decide()` | quiet for own echo / open chat / muted; DM or mention → toast (+ desktop if enabled); other group messages badge only |
| Desktop seam | `notify.rs:162` `trait Desktop`, `:169` `Noop`, `:181` `Recording` | `post(&mut Note) -> bool`; nothing ships a real impl |
| App state | `crates/ui-rune/src/app.rs:472-478` | `notify_policy: Policy` (desktop `false`), `desktop: Box<dyn Desktop>` (`Noop`), `last_decision` |
| Entry point | `notify.rs:192-225` `AppState::notify_message` | only caller of `decide`; toasts via `self.toast`, desktop via `self.desktop.post` |
| Callers | `app.rs:2816` (`BackendEvent::TimelineAppend`), mock `stream_tick` | live never emits `TimelineAppend` |
| Live inbox | `crates/ui-model/src/live.rs:765` `list.run(...)` → `:797 publish()` → `BackendEvent::ChatDiffs` | rows arrive as `ChatDiff::Set`; `app.rs:2659` applies them, no policy call |
| Sync loop | `crates/core/src/roomlist.rs:1216` `ClassicRoomList::run` | `:1226 first_batch`; `:1258 handle_response`; `:1024 model.upsert`; `:1527 newest_message_ts` |
| Row data | `roomlist.rs:72` `RoomRow` | `ts_ms` (newest real message only), `preview`, `preview_sender`, `preview_own`, `preview_utd`, `preview_decrypted`, `unread_messages`, `highlights`, `muted`, `low_priority`, `archived`, `hidden` |
| Settings | `crates/ui-rune/src/settings.rs:189` `Notifications`, `:227` `AccountNotify`, `:485` `Pref::get/set` | persisted prefs, currently not read by the policy |
| App id | `crates/ui-rune/src/main.rs:477` `rune::set_app_id("booplet")`; `nix/package.nix:134-149` (`booplet.desktop`, icon) | matches the desktop entry for notification grouping |

Live rows already carry everything the policy needs except "was this genuinely
new", "is the window focused", and "which account".

## 2. Where to detect genuinely new events

### The right seam

`ClassicRoomList::handle_response` (`roomlist.rs:969-1034`) builds a `RoomRow`
per changed room and then calls `self.model.upsert(rows)`. The model merge
(`RoomListModel::upsert`, `:369-388`) already distinguishes `Added`/`Updated`.
Before the upsert, each new row can be compared with the row it replaces:

```
old = self.model.get(&row.room_id)
new_message = old.map(|o| row.ts_ms > o.ts_ms).unwrap_or(true)
```

`ts_ms` is exactly "newest *real message*", deliberately not moved by state,
receipts, reactions, edits or redactions (`roomlist.rs:98-101` and
`newest_message_ts` `:642-678`). So a `ts_ms` advance is a new message, not
backfill of metadata. Exclude `row.preview_own` (our echo from another device is
still ours) and `row.preview_deleted`.

Mention detection: `row.highlights > old.highlights` is the server's own mention
count, and it is populated from the sync timeline. It is more reliable than
parsing the preview text (which has already been through
`preview_line`/`message_preview_from_json`). For DMs, `ChatType::Dm`.

Body: `row.preview` is the decrypted one-line preview already used by the inbox
(`preview_from_events` handles decryption, `preview_utd` marks an undecryptable
event). For UTD, send a placeholder ("New message — unable to decrypt yet"),
never the ciphertext.

### Suppressing startup, backfill and reconnect catch-up

Two independent guards, both cheap:

1. **Never from cached/store/preview passes.** `load_cached()`
   (`live.rs:734`), `reconcile_store()` (`:748`) and `fill_previews`
   (`roomlist.rs:1328`) publish `RoomDiff`s directly; they must not produce
   arrivals. Put arrival detection *inside* `handle_response` only, not in
   `publish`.
2. **Baseline the first response of every sync stream generation.** `run`
   already tracks `first_batch` (`:1226`, reset on each restart of the inner
   stream). Generalise it: `let mut baseline = true;` at the top of each stream
   loop; after the first successful response, `baseline = false`. While
   `baseline` is true, collect no arrivals. That covers cold start, a warm start
   with a stored token (the first response after an offline period is catch-up),
   and a reconnect after a network drop or server error. The second and later
   responses of a healthy stream are genuinely live.

   Optional refinement for long catch-up where the server splits the backlog
   over several responses: also drop arrivals whose `preview_ts_ms` is older
   than `process_start - 60 s`. `preview_ts_ms` is per-message, so this is
   precise; do it only if QA shows a storm.

3. **Persist nothing.** "Which events have I notified for" does not need
   storage: `ts_ms` watermarks live in the in-memory `RoomListModel`, and a
   restart is baseline by definition (the user is at the machine, or the OS
   notification would be stale anyway).

### Emitted shape

Add to `crates/core/src/roomlist.rs`:

```rust
pub struct Arrival {
    pub room_id: String,
    pub chat_type: ChatType,
    pub sender: Option<String>,   // preview_sender, None = DM/unknown
    pub body: Option<String>,     // decrypted preview
    pub utd: bool,
    pub mention: bool,
    pub muted: bool,
    pub low_priority: bool,
    pub ts_ms: i64,
}
// SyncOutcome gains: pub arrivals: Vec<Arrival>
// RoomListEvent gains: Arrived(Vec<Arrival>)
```

`live.rs` forwards it as a new `BackendEvent::Arrived { .. }`
(`crates/ui-model/src/backend.rs:113`), emitted **after** the `ChatDiffs` for
the same batch so the row is already up to date when the UI decides. Then
`app.rs::backend_event` handles `Arrived` by looking up the `Chat` and calling a
new `AppState::notify_arrival(&Arrival)` (or an `Incoming` built directly).

This keeps core UI-agnostic (no `Msg` construction), gives the UI a flat value
that is easy to test, and cannot notify for anything that did not move a row.

## 3. The policy: focus, settings, per-account

Changes in `notify.rs`:

- `Incoming` gains `low_priority: bool` and `account: Option<&'a str>`.
- `AppState` gains `window_focused: bool`, set from Rune's
  `AppSpec::on_focus(|s, focused, _| s.window_focused = focused)`
  (`vendor/rune/crates/rune/src/app.rs:284`). `decide`'s `focused` argument
  becomes `self.window_focused.then_some(self.selected.as_str())`, so the open
  chat is only "on screen" when the window really has focus. This is the
  acceptance criterion "no notification for the open focused chat".
- `Policy` becomes a function of settings:

  ```rust
  pub fn policy_from(prefs: &Notifications, account: Option<&AccountNotify>) -> Policy
  ```

  `enabled` → `desktop`; `in_app` stays true for a live window; `preview: false`
  → `Note::body = "New message"`; `mentions_only` → suppress DM notification?
  (No: the setting means "only mentions", so DMs become badge-only in groups
  but DMs are still direct messages — document the choice; Beeper's wording
  suggests mentions-only *in groups*); `sound` → portal `sound` hint;
  per-account `AccountNotify { notify, preview }` overrides, looked up by
  `Network`/bridge id from the row.
- `low_priority` rooms: send with portal `priority: "low"` or skip the banner
  and let the badge handle it. Recommend priority "low" (still visible in the
  tray), because low-priority is a user request for less interruption, not
  silence.

Keep `decide` pure and keep the existing `Recording` tests; extend
`tests/notify.rs` with live-shaped arrivals (added row, ts unchanged, own echo,
muted, first-batch baseline) instead of adding a new test framework.

## 4. D-Bus delivery: portal vs notification daemon

### What is already in the tree

`Cargo.lock` has **two** zbus versions: `5.19.0` (through `secret-service` 5.2
for the session secret, `crates/core/src/secrets.rs`) and `6.3.0` (through Rune).
Rune's `Cargo.toml` declares `zbus = { version = "6", default-features = false,
features = ["tokio", "proxy", "service"], optional = true }`
(`vendor/rune/crates/rune/Cargo.toml:235`) and the `dbus` feature is **on by
default** (`:6` `default = [..., "dbus", ...]`), so zbus 6 is already compiled
and linked. Add `zbus = "6"` as a direct dependency of `booplet-rune` (or
`ui-model`): no new package, no second copy.

`notify-rust` is not in the lock and is not needed; it is a thin wrapper over
the same interfaces and would not give us the portal's activation token.

### Which interface

| | `org.freedesktop.Notifications` | `org.freedesktop.portal.Notification` |
|---|---|---|
| Where | any daemon (GNOME Shell, Plasma, dunst, mako, swaync) | xdg-desktop-portal (installed on GNOME/KDE; on a bare Hyprland setup only if the portal is installed) |
| Replace | `replaces_id` returned by the previous `Notify` (client tracks per chat) | reuse the same `id`; updates in place by default, `show-as-new` hint to animate |
| Click | `ActionInvoked(id, action)` — no activation token | `ActionInvoked(id, action, parameter)`; parameter[1] is `platform-data` containing **`activation-token`** (portal v2) |
| Sound | `hints["sound-name"]` / server default | `sound: "default"` / `"silent"` |
| Preview hiding | hints / daemon policy | `display-hint: ["hide-content-on-lock-screen"]`, explicit `body` |
| Lifecycle | tied to the app | notifications outlive the app; actions route via D-Bus activation, so a `.desktop` with `DBusActivatable` matters |

Primary sources: the portal spec
<https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Notification.html>
("An `activation-token` for XDG Activation … is passed when activating the
action"; `ActionInvoked` parameter list, version 2); the desktop notification
spec <https://specifications.freedesktop.org/notification-spec/latest/> for
`replaces_id`, `actions`, `ActionInvoked` and `NotificationClosed`.

**Recommendation:** portal first when `XDG_SESSION_TYPE=wayland` (or
`WAYLAND_DISPLAY` is set) and `org.freedesktop.portal.Desktop` owns a name; fall
back to `org.freedesktop.Notifications`. Both behind one `Desktop` impl with two
transport structs, so tests see one seam.

Portal details:

- `AddNotification(id: s, notification: a{sv})`. Use `id = "chat:<room_id>"` so a
  busy chat replaces its own notification. `title` = chat name (DM) or
  `Chat · Sender` (group), matching `notify::note()`. `body` per preview
  setting. `icon`: themed `"booplet"` (the desktop entry installs
  `hicolor/512x512/apps/booplet.png`), or a `file-descriptor` from the icon file
  if the theme name is not found.
- `default-action: "open"`, `default-action-target: <room_id>`, plus
  `buttons: [{label: "Open", action: "app.open"}]`? For a non-exported action use
  `action: "open"`; exported `app.*` actions require D-Bus activation and a
  `.desktop` `Exec` that understands the action. Keep it non-exported
  (`default-action: "open"`) so the click arrives as `ActionInvoked` to our
  connection while the app runs.
- `category: "im.received"` (portal defines this for IMs).
- `priority`: `"normal"` for DMs/mentions, `"low"` for low-priority rooms,
  `"high"` optionally for mentions.

`org.freedesktop.Notifications` details:

- `Notify(app_name, replaces_id, app_icon, summary, body, actions, hints,
  expire_timeout)`; track `replaces_id` per chat in the notifier (HashMap), clear
  on `NotificationClosed`.
- `hints`: `urgency` (1 normal / 0 low / 2 critical), `category = "im.received"`,
  `desktop-entry = "booplet"`, optional `sound-name`.
- `actions = ["default", "Open"]`; `ActionInvoked` gives `("default", …)`.

### Threading and the seam

`Desktop::post(&mut self, …)` must not block the UI thread on D-Bus. Mirror
Rune's tray backend (`vendor/rune/crates/rune/src/tray/sni.rs`): one dedicated
thread with a current-thread Tokio runtime and its own `zbus::Connection`, fed
by a `std::sync::mpsc` command channel. `post` sends a `Command::Show(Note)` and
returns `true` if the send succeeded; a dropped channel returns `false` (the
existing contract: false = nowhere to post). This keeps `Desktop` a plain field
in `AppState` (no `RefCell`, no borrow across callbacks), which is the repo's
standing rule.

New file `crates/ui-rune/src/notify_desktop.rs`:

```rust
pub struct SystemDesktop {
    tx: std::sync::mpsc::Sender<Command>,
    clicks: Arc<Mutex<VecDeque<Click>>>,   // or a channel Receiver in AppState
    // handle injected later (see below), or a WakeFn
}
impl Desktop for SystemDesktop { fn post(&mut self, note: &Note) -> bool; }
pub struct Click { pub chat_id: String, pub token: Option<String> }
```

The click queue is drained in `AppState::poll` (called on every wake, including
while hidden — see §6): pop, `self.update(AppMsg::Select(chat_id), tx)`, then
`handle.activate(token)` / `handle.open()`. Focus must happen **after** the
select so the re-shown window already shows the chat.

`AppHandle<AppState>` is `Clone` over an `Arc` and is documented for background
threads (`vendor/rune/crates/rune/src/app.rs:669-686`). Inject it in
`mac::ready_warm_up` (`crates/ui-rune/src/mac.rs:213-219`), which already
captures `app.handle()`:

```rust
app.on_ready(move |_| {
    let h = handle.clone();
    handle.update(move |s: &mut AppState, tx| { s.attach_handle(h.clone()); s.warm_start(tx) })
})
```

Store it as `Option<rune::AppHandle<AppState>>` in `AppState`. On a notification
click the notifier thread can also call `handle.update(...)` directly, but
routing through `poll` is simpler, testable, and avoids ordering surprises with
`Select`.

### Never mark read

`mark_open_read` (`app.rs:1018`) already returns early unless `can_write()`, so
a read-only `live` build does not write a receipt when the click opens the chat.
With `live-write`, opening a chat marks it read through `TimelineAppend`/reset
paths; that is existing behaviour, not introduced by notifications. booplet-9yd
will refine it with focus/scroll state; note the dependency in the issue.

## 5. Settings wiring

`Notifications { enabled, preview, sound, mentions_only }` already persists
(`settings.rs:189-205`, `Pref::*` at `:245-267`, per-account at `:227-241`).
Add:

- `close_to_tray: bool` (default **false**, per booplet-e16) to `Notifications`
  or a new `Window` group; store it in `StoredNotifications` with
  `#[serde(default)]` (v3 readers ignore unknown fields, so no `STORE_VERSION`
  bump is needed; a test should assert a v3 file without the field loads).
- A "test notification" button in the Notifications pane? Not required; skip.

At startup, build the policy from settings once and after every save
(`AppState::apply_settings` or the existing settings message path) rather than
recomputing per message.

## 6. Minimize/close to tray (booplet-e16)

The tray itself is largely free: **Rune ships `Tray`** with exactly the pieces
this needs.

### Why Rune's tray, not `ksni`

- `vendor/rune/crates/rune/src/tray.rs:1-16`: StatusNotifierItem + a
  `com.canonical.dbusmenu` menu over zbus, on its own thread, "answers while the
  app's window is closed"; `TrayEvent::Activate { token: Option<String> }` — the
  XDG activation token a Wayland host hands over; `TrayEvent::Menu(id)` for the
  menu. `tray/sni.rs:68` implements `provide_xdg_activation_token` (the KDE
  protocol extension) and `:56-60` takes the token on `Activate`.
- It needs no new dependency (zbus 6 is already built) and includes a Windows
  backend (`tray/win32.rs`).
- `ksni` 0.3.7 (crates.io, **Unlicense**, 2026-10-20) is the obvious
  alternative: pure Rust over zbus ^5 (no libdbus), features `tokio`/`async-io`.
  It would reuse zbus 5.19 already in the lock, but adds `arc-swap`,
  `crossbeam-queue`, `pastey`, and does **not** expose the activation token the
  same way. No reason to take it now; keep it as the fallback if Rune's tray is
  insufficient.
- `tray-icon` 0.26 (Tauri, MIT/Apache-2.0) pulls GTK/AppIndicator on Linux —
  exactly the heavy dependency the plan rules out.

Menu: `Show Booplet`, `Mute notifications`(optional), `Quit`. `set_menu` can
update labels (e.g. "Show Booplet (3)"); do not implement a badge/dock badge now.

### Icon

`TrayIcon::rgba(width, height, rgba)`. `AppIcon.png` is already installed and in
the tree (`crates/ui-rune/assets/AppIcon.png`). Decode it once with
`image::load_from_memory` (`image` 0.25 is in the lock through Rune with the
`png` feature) and resize to 22×22 or 32×32 (SNI hosts scale; a 32×32 source is
fine), or ship a small generated RGBA to avoid a resize. `Tray::new` rejects a
pixel buffer whose length is not `w*h*4` (test at `tray.rs:133-138`), so assert
that in our constructor.

### App lifetime and hiding

- `App::keep_running()` (`app.rs:391`): closing the window keeps the app, its
  state and the event loop. `AppSpec::on_close` (`:446`) runs before the hide
  (`window/lifecycle.rs:350-390`). Register the tray and a close policy in
  `mac::run`/`ready_warm_up`.
- **Runtime switch vs startup flag.** `keep_running` is a builder flag. Always
  set it on Linux, and in `on_close` decide: if `close_to_tray` is off, call
  `tx.quit()`; if on, let the default hide happen. This avoids rebuilding the
  app when the setting changes.
- `AppHandle::hide()` (`app.rs:703`) / `show()` (`:698`) / `open()` (`:692`) /
  `activate(token)` (`:730`). On Wayland a hidden toplevel does not exist, so
  Rune destroys it and recreates it on open (`window/lifecycle.rs:411-415`); the
  state lives with the app, not the window (`app.rs:1-8`), so the UI returns
  settled.
- `release_gpu_when_closed()` (`app.rs:399`): release the GPU device and renderer
  when hidden so a tray-only app idles without UI GPU memory; reopening pays one
  device creation. Recommended for a long-running background app.
- **Zero frames while hidden.** `window/wake.rs:43-53`: for a hidden regular
  window (`window=true, launcher=false, visible=false`) the answer is
  `WakeWork::Nothing`, i.e. no render; `window/lifecycle.rs:208` still runs
  `poll_hidden` on a wake, so `AppState::poll` and the notification click queue
  run. Backend events wake the loop through `WakeFn` (`live.rs:82-86`), so sync
  and notifications work with no window. Guard any animation/typing timers in
  `poll` with a `window_visible` flag (from `AppSpec::on_visibility`, `:309`)
  so nothing schedules frames while hidden.

### Where to put it

New `crates/ui-rune/src/tray.rs`:

```rust
pub struct AppTray { tray: rune::Tray, clicks: Arc<Mutex<VecDeque<TrayClick>>> }
pub enum TrayClick { Show { token: Option<String> }, Quit }
pub fn install(...) -> Result<AppTray, rune::TrayError>;
```

`AppState` owns `AppTray` (dropping it removes the icon) and polls its queue in
`poll`; `Show` → `handle.activate(token)` or `handle.open()`; `Quit` →
`handle.quit()`. Keep the on_event handler lightweight (push + wake), per
`tray.rs:88` ("keep it short and hand work to the app").

### No SNI host: GNOME, Hyprland, bare X11

Rune's doc is explicit: "Linux shows the icon only where a tray host runs (KDE,
waybar, most bars; **GNOME needs an extension**). Without one, `Tray::new` still
succeeds and the icon appears once a host starts."

- **GNOME Shell** has no StatusNotifierWatcher by default (needs the
  "AppIndicator and KStatusNotifierItem Support" extension).
- **Hyprland** has none itself; a bar with a tray module (waybar, swaybar's
  tray, etc.) provides the watcher.
- **KDE Plasma / most bars** work.

The issue's requirement is "fall back gracefully … so the app is never invisible
with no way back". Since `Tray::new` succeeds without a host, we need our own
probe:

```rust
// zbus 6: org.freedesktop.DBus.NameHasOwner("org.kde.StatusNotifierWatcher")
```

Re-check on `NameOwnerChanged` for that name, and at the moment the close
happens. Policy:

1. `close_to_tray` on **and** a watcher present → hide, keep running.
2. `close_to_tray` on, no watcher → do not make the window disappear: either
   ignore the setting for this close (quit as today) or keep running but also
   show an in-app notice explaining the missing host and how to reopen. Given
   the acceptance criterion ("with the option off, behaviour is unchanged") and
   "never invisible", recommend: **quit as today**, and in Settings show a
   warning row ("No system tray on this desktop — close to tray is unavailable")
   when the probe fails. Also re-probe when the tray activates.

**The way back without the tray.** A second launch must re-show the running
instance, not fail. Today `/nix/package.nix:155-170` wraps the binary in a
`flock` on `/tmp/blqa/live.lock` and exits 1 if it is held ("Another live
Booplet process holds the store"). With close-to-tray that is the *normal*
state. Required changes:

- `main()` calls `rune::single_instance("org.booplet.Booplet")` **before**
  opening the store/session; it returns `false` when another instance runs, and
  the launch has already been handed over (Rune's Linux backend uses a Unix
  socket under `$XDG_RUNTIME_DIR`, `open_url/instance.rs:1-30,629+`). A later
  launch with no links triggers `WakeEvent::Reopen`, which shows and activates
  the window (`window.rs:376`; `App::on_reopen` at `app.rs:488`).
- Launcher: when the flock is held, do **not** print the "another process"
  error. Exec `booplet-rune --reopen` (a new flag handled before session setup):
  that process handshakes with the running instance and exits 0; if it ends up
  being the first instance (lock held by a QA agent, no app), it prints the
  existing message and exits 1 without touching the store.
- The tray's `Quit` calls `AppHandle::quit()`, releasing the instance name and
  the launcher's lock when the process exits.

This also improves the current headless/QA story: the lock holder is never
confused with the app instance.

### Re-show activation

- Tray click: `TrayEvent::Activate { token }` → `handle.activate(token)` when
  present; else `handle.open()` (compositor may only mark the window urgent).
- Notification click: portal `ActionInvoked` parameter[1] activation token →
  `handle.activate(token)`; daemon `ActionInvoked` has no token →
  `handle.open()` + `request_user_attention` semantics (Rune's `focus()`,
  `app.rs:707-711`, notes exactly this limitation).
- Select the chat *before* showing so the window opens on the right room.

### macOS equivalent

- Closing with `keep_running` hides the `NSWindow`; the app stays in the Dock.
  Clicking the Dock icon triggers `applicationShouldHandleReopen`, which Rune
  maps to its reopen path, so **no status item is required** for a first
  version: keep the Dock icon and hide the window.
- Do **not** use `App::accessory()` (`app.rs:417-426`, no Dock icon) until
  there is a menu-bar item, or the app becomes unreachable.
- Menu-bar item (follow-up): `NSStatusItem` via `objc2-app-kit` and a small
  `NSMenu` (Show, Quit). `objc2-app-kit` is already in the lock (through Rune).
  Rune's tray has no macOS backend (`tray.rs:9`: "macOS isn't supported yet"),
  so this is new code in `crates/ui-rune/src/mac.rs`, not a dependency.
- `AppHandle::set_dock_icon(visible)` (`app.rs:771`) can toggle the Dock icon if
  a "menu bar only" mode is added later.
- Notifications on macOS: `objc2-user-notifications` is already in the lock
  (`UNUserNotificationCenter`), but it needs the app bundle (`scripts/mac-app`,
  default bundle id `com.booplet.rune`) and an authorization prompt plus a
  delegate for click handling. Defer; keep `Noop` on macOS until the bundle and
  signing story is settled. `NSUserNotificationCenter` (deprecated) would be
  less work but is not worth new code in 2026.

### Autostart / start minimized

Out of scope for e16's first cut: XDG autostart is a
`~/.config/autostart/booplet.desktop` written by the app (or offered by the
package), with `Exec=booplet --hidden`. Note as a follow-up, not part of the
acceptance criteria.

## 7. Tests

- `tests/notify.rs`: live-shaped arrivals — first batch produces nothing;
  second batch with advanced `ts_ms` notifies; unchanged `ts_ms` (receipt/edit)
  does not; own echo does not; muted mentions stay quiet; open+unfocused chat
  notifies; open+focused does not; low priority maps to a low-priority note;
  previews off gives the placeholder; per-account override.
- A `Recording` desktop is already the seam; never construct the real notifier
  in tests (mirror `SystemExternal`/`SystemPicker`'s test guard).
- Tray: a `FakeTray` seam (like `FakeExternal`) recording menu events; test
  close policy (on/off), hidden polling does not schedule frames, and the
  second-launch handoff flag path without opening a store.
- Manual/QA (Jon, Hyprland): DM from another device → one notification; click →
  focused window on that chat; second click replaces, not stacks; close to tray
  → hidden, still receives; tray click re-shows; Quit exits; no tray host →
  warning and normal close.

## 8. Implementation order

1. Core arrival signal + baseline guard + `BackendEvent::Arrived` (testable
   without any D-Bus).
2. Policy wiring: `window_focused`, settings → `Policy`, `notify_arrival`.
3. `notify_desktop.rs`: portal transport + daemon fallback, thread, replace
   map, click queue; `AppState::poll` drain + `attach_handle`.
4. Tray: `AppTray`, close policy, host probe, icon decode, launcher
   `--reopen`/`single_instance`.
5. macOS: window hide + Dock reopen (no notification delivery yet); document
   the `UNUserNotificationCenter` follow-up.

Steps 1–2 are the acceptance criteria for booplet-184; 3 delivers them to the
OS; 4 is booplet-e16. Do not close 184 before 3 is verified live by the user
(agents never run against the real account).

## 9. What shipped (2026-11-22)

Implemented for booplet-184, read-only throughout. Where it differs from the
design above:

- **Trigger.** `ClassicRoomList::handle_response` (unchanged signature) fills
  `SyncOutcome.arrivals` via `roomlist::arrival_from(old, row)`, comparing
  `ts_ms` *and* the row's identity rules: no message (`ts_ms == 0`), our own
  echo (`preview_own`), a redacted newest message (`preview_deleted`), a space
  and a hidden room are never arrivals; a moved `highlights` count marks a
  mention. The loop in `run` keeps a per-generation `baseline` that drops the
  first response, and `roomlist::live_arrivals` (pure, unit-tested) drops
  anything timestamped before the stream went live minus a 60 s skew allowance.
  The 60 s rule is in from the start: the research called it optional, but a
  reconnect whose backlog spans several responses needs it. It also covers a
  message that arrives during a brief hiccup (arrival ~20 s late still notifies).
- **Emission order.** Diffs, then reconcile diffs, then accounts, then
  `RoomListEvent::Arrived`; `live.rs` publishes `BackendEvent::Arrived` after
  the `ChatDiffs` of the same batch.
- **Policy.** `Policy` grew `preview`, `sound` and `mentions_only` and is derived
  from the settings store (`notify::policy_from`), not a stored field. The
  open-chat rule now needs `window_focused` (`AppSpec::on_focus`), which starts
  `true` (a launched window is focused). "Only mentions and replies" silences a
  DM that does not name you too, matching the pane's own wording ("Silence
  everything that does not name you").
- **Delivery.** One zbus 6 session connection on a thread with a current-thread
  Tokio runtime. The portal is preferred on Wayland and probed by reading its
  `version` property (the frontend exports the interface only when a backend
  implements it); otherwise `org.freedesktop.Notifications`, warmed with
  `GetServerInformation` so its `ActionInvoked` stream can subscribe. Portal id
  `chat:<room_id>`; the daemon path remembers `replaces_id` per chat and the
  reverse map a click needs. Clicks are queued and drained in `AppState::poll`
  (which also runs for a hidden window), selecting the chat before
  `AppHandle::activate(token)` / `open()`.
- **Settings copy.** The Notifications pane's closing note now says where the
  notification comes from; the golden is regenerated.
- **Not done / follow-ups.** macOS and Windows delivery; withdrawing a
  notification when the chat is read or the window comes forward; a "test
  notification" button; the tray/hide half (booplet-e16). `notify_desktop` is
  Linux-only, so the macOS cross-check is untouched.

## 10. Close to tray shipped (booplet-e16, 2026-11-22)

Where §6 differs from the implementation:

- **One module, one policy.** `crates/ui-rune/src/tray.rs` holds `TrayAction`,
  the `Tray` seam (`NoopTray`, test `SharedTray`, Linux `SystemTray`, macOS
  `PlatformTray`) and `close_action(wanted, registered, host)`. The close
  decision is pure and table-tested; `AppState::closing` saves the visit,
  returns early while Rune is already quitting, and otherwise asks for a hide
  or `tx.quit()`.
- **The ladder is on the icon too.** Hiding needs the setting, a tray icon Rune
  actually registered, and `Some(true)` from the watcher probe. A probe that has
  not answered counts as "no", and the settings pane warns while the switch is on
  but closing would quit.
- **Probe.** A `booplet-tray` thread owns one session connection, subscribes to
  `NameOwnerChanged` for `org.kde.StatusNotifierWatcher` *before* the first
  `NameHasOwner` query, and publishes the answer in an `AtomicU8`; the first
  answer is bounded at 2 s so a broken bus cannot stall the first frame. Rune's
  `Tray::new` still succeeds without a host and shows the icon when a bar starts.
- **Lifetime.** `ready_warm_up` sets `keep_running().release_gpu_when_closed()`
  on every platform and registers `on_visibility` (hide clears focus) and
  `on_quit` (the tray's Quit closes without `on_close`, so the visit is saved
  there too). Rune's `WakeWork::Nothing` for a hidden regular window is what keeps
  frames at zero.
- **Menu.** Show/Hide (the id matches the action, so a stale label cannot
  invert it), a disabled unread-chat count and Quit. `poll` pushes a new menu
  only when the visibility or the count changed.
- **Single instance.** `main` calls `rune::single_instance("org.booplet.Booplet")`
  after the tooling check and before `migrate`, the store or a session. The
  launcher runs `booplet-rune --reopen` with the lock held instead of failing:
  `--reopen` exits 0 on a handoff and 1, without opening the store, when no app
  answers (a QA live run holds the lock). `launch_decision` is unit-tested.
- **Icon.** `assets/AppIcon.png` is decoded with `image` (already in the lock via
  Rune) to 32×32 RGBA; the theme name `booplet` is also advertised.
- **macOS.** `PlatformTray` reports a host so the same policy hides the window
  while the Dock icon remains the reopen path. No `NSStatusItem` yet.
- **Follow-ups.** Start minimized / XDG autostart (filed separately); macOS
  notification delivery; withdrawing a notification when its chat is read.
