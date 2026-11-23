//! The real desktop notifier: the XDG portal on Wayland, the freedesktop
//! notification daemon everywhere else.
//!
//! Both live behind the one [`crate::notify::Desktop`] seam, so the rest of the
//! app never knows which one answered. D-Bus is asynchronous, can be missing
//! entirely, and must never block the frame loop, so one dedicated thread owns a
//! current-thread Tokio runtime and one session bus connection (the same shape as
//! Rune's tray backend):
//!
//! * [`Desktop::post`] only queues a note on an unbounded channel;
//! * the thread posts it, remembers the id so a busy chat replaces its own
//!   notification instead of stacking, and listens for `ActionInvoked`;
//! * a click is queued back to the UI, which wakes `poll` through the window's
//!   [`rune::Waker`] — so a click still routes while the window is hidden.
//!
//! **Which interface.** On Wayland the portal's `ActionInvoked` carries the
//! platform-data dictionary with an `activation-token`: forwarding it to
//! `AppHandle::activate` is what lets the compositor give the window focus. A
//! plain `org.freedesktop.Notifications` daemon has no token, so a click only
//! opens and raises the window (wlroots compositors may just mark it urgent).
//! A Wayland session whose portal has no notification backend falls back to the
//! daemon. Either way the app keeps working with neither: `post` answers `false`.
//!
//! **Replacement.** The portal replaces a notification when the same id is used
//! again; the daemon needs the previous `replaces_id` back, so the thread keeps
//! that map (and the reverse id → chat map a click needs).
//!
//! **Read-only.** Nothing here writes to an account. A click selects a chat,
//! which is exactly what clicking its row does; read markers still need
//! `can_write` and are not this module's business.
//!
//! Tests never construct [`SystemDesktop`] (it panics under the harness, like
//! the picker and the external player). The message shapes are pure functions
//! and are unit-tested; everything else is the user's live check.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use tracing::debug;
use zbus::{Connection, Message, Proxy, Structure, Variant};

use crate::notify::{Click, Desktop, Note};

const APP_NAME: &str = "Booplet";
/// The desktop entry (`nix/package.nix`) installs this icon name, so the
/// notification groups under the app in a notification list.
const APP_ICON: &str = "booplet";
const PORTAL_SERVICE: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_INTERFACE: &str = "org.freedesktop.portal.Notification";
const DAEMON_SERVICE: &str = "org.freedesktop.Notifications";
const DAEMON_PATH: &str = "/org/freedesktop/Notifications";
const DAEMON_INTERFACE: &str = "org.freedesktop.Notifications";
/// One D-Bus call may take this long before the notifier gives up on it.
const RPC_TIMEOUT: Duration = Duration::from_secs(5);
/// The IM category both interfaces define, so a notification list files the
/// note with messages rather than with generic notices.
const CATEGORY: &str = "im.received";
/// The freedesktop sound-naming-spec event a message uses.
const SOUND_NAME: &str = "message-new-instant";

/// A note to post or take back, in the seam's plain shape (the channel must be
/// `Send`).
enum Command {
    Show(Note),
    /// The chat was read here: remove its note if it is still up (booplet-48e).
    Withdraw(String),
}

/// The binary's notifier.
pub struct SystemDesktop {
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
    clicks: Arc<Mutex<VecDeque<Click>>>,
    wake: Arc<Mutex<Option<rune::Waker>>>,
    /// Set once the thread knows there is no session bus (or no notification
    /// service): `post` then answers `false`, as [`crate::notify::Noop`] does.
    unavailable: Arc<AtomicBool>,
}

impl SystemDesktop {
    /// Start the notifier thread. Panics under the test harness by design: no
    /// test may post a real notification.
    // No `Default`: constructing one is a desktop side effect, and a default
    // that panics under the harness would only hide that.
    #[allow(clippy::new_without_default)]
    pub fn new() -> SystemDesktop {
        refuse_in_tests();
        let (commands, receiver) = tokio::sync::mpsc::unbounded_channel();
        let clicks: Arc<Mutex<VecDeque<Click>>> = Arc::default();
        let wake: Arc<Mutex<Option<rune::Waker>>> = Arc::default();
        let unavailable = Arc::new(AtomicBool::new(false));
        let spawned = {
            let (clicks, wake, unavailable) = (clicks.clone(), wake.clone(), unavailable.clone());
            std::thread::Builder::new()
                .name("booplet-notify".into())
                .spawn(move || {
                    let runtime = match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => runtime,
                        Err(_) => {
                            unavailable.store(true, Ordering::Release);
                            return;
                        }
                    };
                    runtime.block_on(run(receiver, clicks, wake, unavailable.clone()));
                })
        };
        if spawned.is_err() {
            unavailable.store(true, Ordering::Release);
        }
        SystemDesktop {
            commands,
            clicks,
            wake,
            unavailable,
        }
    }
}

impl Desktop for SystemDesktop {
    fn post(&mut self, note: &Note) -> bool {
        if self.unavailable.load(Ordering::Acquire) {
            return false;
        }
        self.commands.send(Command::Show(note.clone())).is_ok()
    }

    fn withdraw(&mut self, chat_id: &str) {
        if self.unavailable.load(Ordering::Acquire) {
            return;
        }
        let _ = self.commands.send(Command::Withdraw(chat_id.to_string()));
    }

    fn take_clicks(&mut self) -> Vec<Click> {
        match self.clicks.lock() {
            Ok(mut clicks) => clicks.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn attach_wake(&mut self, wake: rune::Waker) {
        if let Ok(mut slot) = self.wake.lock() {
            *slot = Some(wake);
        }
    }
}

/// The seam guard, shared with the picker and the external player.
#[allow(clippy::panic)] // The one permitted panic: a desktop-seam guard.
fn refuse_in_tests() {
    if crate::attachment::picker::tests_active() || crate::settings::tooling_run() {
        panic!(
            "SystemDesktop must never be constructed or run in tests or headless runs; \
             install notify::Noop or notify::Recording instead"
        );
    }
}

/// Ids both halves need: the chat → notification id map the command loop keeps
/// for replacement, and the reverse map a click reads.
type ById = Arc<Mutex<HashMap<u32, String>>>;

async fn run(
    mut receiver: tokio::sync::mpsc::UnboundedReceiver<Command>,
    clicks: Arc<Mutex<VecDeque<Click>>>,
    wake: Arc<Mutex<Option<rune::Waker>>>,
    unavailable: Arc<AtomicBool>,
) {
    let Ok(Ok(conn)) = tokio::time::timeout(RPC_TIMEOUT, Connection::session()).await else {
        debug!("no session bus: desktop notifications are off");
        unavailable.store(true, Ordering::Release);
        return;
    };
    let Some(session) = open(&conn).await else {
        debug!("no notification service on the session bus");
        unavailable.store(true, Ordering::Release);
        return;
    };
    let by_id: ById = Arc::default();
    let clicked: ById = by_id.clone();
    // Two disjoint halves: the command loop owns the transport, the signal loop
    // owns the click queue. Neither borrows the other's state.
    let show = async move {
        let mut transport = session.transport;
        let mut ids: HashMap<String, u32> = HashMap::new();
        while let Some(command) = receiver.recv().await {
            match command {
                Command::Show(note) => {
                    if let Err(error) = transport.show(&note, &mut ids, &by_id).await {
                        debug!(%error, "could not post a desktop notification");
                    }
                }
                Command::Withdraw(chat_id) => {
                    if let Err(error) = transport.withdraw(&chat_id, &mut ids, &by_id).await {
                        debug!(%error, "could not withdraw a desktop notification");
                    }
                }
            }
        }
    };
    let listen = listen(session.signals, clicks, wake, clicked);
    tokio::join!(show, listen);
}

/// Whatever the session offered: the bus connection plus the transport and the
/// signal stream a click arrives on.
struct Session {
    transport: Transport,
    signals: SignalStream,
}

/// A signal subscription as a boxed stream, so both interfaces fit one field.
type SignalStream = futures_util::stream::BoxStream<'static, Message>;

async fn open(conn: &Connection) -> Option<Session> {
    if prefer_portal()
        && let Some(portal) = Portal::open(conn).await
        && let Some(signals) = subscribe(conn, PORTAL_SERVICE, PORTAL_PATH, PORTAL_INTERFACE).await
    {
        return Some(Session {
            transport: Transport::Portal(portal),
            signals,
        });
    }
    let daemon = Daemon::open(conn).await?;
    let signals = subscribe(conn, DAEMON_SERVICE, DAEMON_PATH, DAEMON_INTERFACE).await?;
    Some(Session {
        transport: Transport::Daemon(daemon),
        signals,
    })
}

/// Wayland's portal is the one interface whose click carries an activation
/// token, so it is preferred there. Elsewhere the daemon is the native path.
fn prefer_portal() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|kind| kind == "wayland")
        || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
}

async fn subscribe(
    conn: &Connection,
    service: &'static str,
    path: &'static str,
    interface: &'static str,
) -> Option<SignalStream> {
    let proxy = Proxy::new(conn, service, path, interface).await.ok()?;
    let stream = proxy.receive_signal("ActionInvoked").await.ok()?;
    Some(Box::pin(stream))
}

enum Transport {
    Portal(Portal),
    Daemon(Daemon),
}

impl Transport {
    /// Take back one chat's note. The portal is addressed by the app-side id it
    /// was posted under; the daemon needs the numeric id `Notify` returned, so
    /// the `replaces_id` map is also the withdraw index. A note that is not up
    /// (already replaced, dismissed or expired) has no id and nothing is sent.
    async fn withdraw(
        &mut self,
        chat_id: &str,
        ids: &mut HashMap<String, u32>,
        by_id: &ById,
    ) -> zbus::Result<()> {
        match self {
            Transport::Portal(portal) => portal.withdraw(chat_id).await,
            Transport::Daemon(daemon) => {
                let Some(id) = ids.remove(chat_id) else {
                    return Ok(());
                };
                if let Ok(mut map) = by_id.lock() {
                    map.remove(&id);
                }
                daemon.withdraw(id).await
            }
        }
    }

    async fn show(
        &mut self,
        note: &Note,
        ids: &mut HashMap<String, u32>,
        by_id: &ById,
    ) -> zbus::Result<()> {
        match self {
            Transport::Portal(portal) => portal.show(note).await,
            Transport::Daemon(daemon) => {
                let replaces = ids.get(&note.chat_id).copied();
                let id = daemon.show(note, replaces).await?;
                ids.insert(note.chat_id.clone(), id);
                if let Ok(mut map) = by_id.lock() {
                    map.insert(id, note.chat_id.clone());
                }
                Ok(())
            }
        }
    }
}

struct Portal {
    proxy: Proxy<'static>,
}

impl Portal {
    /// The portal frontend exports the Notification interface only when a
    /// backend implements it, so its `version` property is the honest probe: a
    /// name-owned portal without a notification backend answers an error here.
    async fn open(conn: &Connection) -> Option<Portal> {
        let proxy = Proxy::new(conn, PORTAL_SERVICE, PORTAL_PATH, PORTAL_INTERFACE)
            .await
            .ok()?;
        let version = tokio::time::timeout(RPC_TIMEOUT, proxy.get_property::<u32>("version"));
        match version.await {
            Ok(Ok(_)) => Some(Portal { proxy }),
            _ => None,
        }
    }

    /// The portal replaces a notification in place when its id repeats, so no
    /// remembered id is needed for it.
    async fn show(&self, note: &Note) -> zbus::Result<()> {
        let body = (notification_id(note), portal_notification(note));
        let call = self.proxy.call::<_, _, ()>("AddNotification", &body);
        match tokio::time::timeout(RPC_TIMEOUT, call).await {
            Ok(result) => result,
            Err(_) => Err(zbus::Error::Failure("AddNotification timed out".into())),
        }
    }

    /// `RemoveNotification(id)`; the portal ignores an id it does not know.
    async fn withdraw(&self, chat_id: &str) -> zbus::Result<()> {
        let body = (crate::notify::notify_tag_for(chat_id),);
        let call = self
            .proxy
            .call::<_, _, ()>("RemoveNotification", &body);
        match tokio::time::timeout(RPC_TIMEOUT, call).await {
            Ok(result) => result,
            Err(_) => Err(zbus::Error::Failure("RemoveNotification timed out".into())),
        }
    }
}

struct Daemon {
    proxy: Proxy<'static>,
}

impl Daemon {
    async fn open(conn: &Connection) -> Option<Daemon> {
        let proxy = Proxy::new(conn, DAEMON_SERVICE, DAEMON_PATH, DAEMON_INTERFACE)
            .await
            .ok()?;
        // A daemon is normally activated on demand: this starts it, which also
        // makes the name owned in time for the signal subscription, and answers
        // with its identity. A bus with no daemon installed times out.
        let probe =
            proxy.call::<_, _, (String, String, String, String)>("GetServerInformation", &());
        match tokio::time::timeout(RPC_TIMEOUT, probe).await {
            Ok(Ok(_)) => Some(Daemon { proxy }),
            _ => None,
        }
    }

    /// The daemon needs the previous id back to replace a notification; the
    /// return value is this notification's own id for the next one.
    async fn show(&self, note: &Note, replaces: Option<u32>) -> zbus::Result<u32> {
        let body = daemon_notify(note, replaces.unwrap_or(0));
        let call = self.proxy.call::<_, _, u32>("Notify", &body);
        match tokio::time::timeout(RPC_TIMEOUT, call).await {
            Ok(result) => result,
            Err(_) => Err(zbus::Error::Failure("Notify timed out".into())),
        }
    }

    /// `CloseNotification(id)` for the id `Notify` returned.
    async fn withdraw(&self, id: u32) -> zbus::Result<()> {
        let body = (id,);
        let call = self.proxy.call::<_, _, ()>("CloseNotification", &body);
        match tokio::time::timeout(RPC_TIMEOUT, call).await {
            Ok(result) => result,
            Err(_) => Err(zbus::Error::Failure("CloseNotification timed out".into())),
        }
    }
}

fn notification_id(note: &Note) -> String {
    crate::notify::notify_tag(note)
}

/// The portal's notification dictionary (spec: `AddNotification(id, a{sv})`).
///
/// Pure so a test can assert the shape without a bus. `default-action` is a
/// non-exported action, so a click arrives as `ActionInvoked` on our own
/// connection while the app runs.
fn portal_notification(note: &Note) -> HashMap<&'static str, Variant<'static>> {
    let mut map: HashMap<&'static str, Variant<'static>> = HashMap::new();
    map.insert("title", Variant::from(note.title.clone()));
    map.insert("body", Variant::from(note.body.clone()));
    map.insert("icon", Variant::from(APP_ICON));
    map.insert("category", Variant::from(CATEGORY));
    map.insert("default-action", Variant::from("open"));
    map.insert("default-action-target", Variant::from(note.chat_id.clone()));
    map.insert(
        "priority",
        Variant::from(if note.low_priority { "low" } else { "normal" }),
    );
    map.insert(
        "sound",
        Variant::from(if note.sound { "default" } else { "silent" }),
    );
    map
}

/// The daemon's hint dictionary: urgency, category, the desktop entry (for
/// grouping and icon lookup) and the sound choice.
fn daemon_hints(note: &Note) -> HashMap<&'static str, Variant<'static>> {
    let mut hints: HashMap<&'static str, Variant<'static>> = HashMap::new();
    hints.insert(
        "urgency",
        Variant::from(if note.low_priority { 0u8 } else { 1u8 }),
    );
    hints.insert("category", Variant::from(CATEGORY));
    hints.insert("desktop-entry", Variant::from(APP_ICON));
    if note.sound {
        hints.insert("sound-name", Variant::from(SOUND_NAME));
    } else {
        hints.insert("suppress-sound", Variant::from(true));
    }
    hints
}

/// The `Notify` body: `(app_name, replaces_id, app_icon, summary, body, actions,
/// hints, expire_timeout)`. `-1` keeps the server's own expiry.
type NotifyBody = (
    String,
    u32,
    String,
    String,
    String,
    Vec<String>,
    HashMap<&'static str, Variant<'static>>,
    i32,
);

fn daemon_notify(note: &Note, replaces: u32) -> NotifyBody {
    (
        APP_NAME.to_string(),
        replaces,
        APP_ICON.to_string(),
        note.title.clone(),
        note.body.clone(),
        vec!["default".to_string(), "Open".to_string()],
        daemon_hints(note),
        -1,
    )
}

/// Parse one `ActionInvoked` from the portal. The parameter list is
/// `(u32 platform_id, a{sv} platform_data)` and platform data may carry
/// `activation-token`.
fn portal_click(message: &Message) -> Option<Click> {
    let body = message.body();
    let structure = body.deserialize::<Structure<'_>>().ok()?;
    let fields = structure.fields();
    let id = match fields.first()? {
        Variant::Str(id) => id.as_str(),
        _ => return None,
    };
    let chat_id = id.strip_prefix("chat:")?.to_string();
    let token = fields.get(2).and_then(activation_token);
    Some(Click { chat_id, token })
}

/// Parse one `ActionInvoked` from the daemon: `(u32 id, s action_key)`. The id
/// is ours (the one `Notify` returned), so the map recovers the chat; a daemon
/// click has no activation token.
fn daemon_click(message: &Message, by_id: &ById) -> Option<Click> {
    let body = message.body();
    let (id, _key) = body.deserialize::<(u32, String)>().ok()?;
    let chat_id = by_id.lock().ok()?.remove(&id)?;
    Some(Click {
        chat_id,
        token: None,
    })
}

/// `parameter[1]` is the platform data dictionary; only the portal provides the
/// activation token, and only on versions that implement XDG activation.
fn activation_token(parameter: &Variant<'_>) -> Option<String> {
    let Variant::Array(array) = parameter else {
        return None;
    };
    let Variant::Dict(platform) = array.inner().get(1)? else {
        return None;
    };
    for (key, value) in platform.iter() {
        if let (Variant::Str(key), Variant::Str(token)) = (key, value)
            && key.as_str() == "activation-token"
        {
            return Some(token.to_string());
        }
    }
    None
}

/// Wake the app and queue the click. Runs on the notifier thread.
fn deliver_click(
    click: Click,
    clicks: &Arc<Mutex<VecDeque<Click>>>,
    wake: &Arc<Mutex<Option<rune::Waker>>>,
) {
    if let Ok(mut queue) = clicks.lock() {
        queue.push_back(click);
        if queue.len() > 16 {
            // A click nobody drained must not grow without bound.
            queue.pop_front();
        }
    }
    let waker = wake.lock().ok().and_then(|slot| slot.clone());
    if let Some(wake) = waker {
        wake();
    }
}

/// The signal half: one click in, one queue entry and a wake out.
async fn listen(
    signals: SignalStream,
    clicks: Arc<Mutex<VecDeque<Click>>>,
    wake: Arc<Mutex<Option<rune::Waker>>>,
    by_id: ById,
) {
    let mut signals = signals;
    while let Some(message) = signals.next().await {
        if let Some(click) = portal_click(&message).or_else(|| daemon_click(&message, &by_id)) {
            deliver_click(click, &clicks, &wake);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note() -> Note {
        Note {
            title: "Family · Maya".into(),
            body: "dinner at seven".into(),
            chat_id: "!fam:beeper.local".into(),
            low_priority: false,
            sound: false,
        }
    }

    /// One dictionary value as text, the way both interfaces type their strings.
    fn text(map: &HashMap<&'static str, Variant<'static>>, key: &str) -> Option<String> {
        match map.get(key)? {
            Variant::Str(value) => Some(value.to_string()),
            _ => None,
        }
    }

    #[test]
    fn the_portal_note_replaces_by_chat_and_opens_it() {
        let note = note();
        let map = portal_notification(&note);
        assert_eq!(notification_id(&note), "chat:!fam:beeper.local");
        assert_eq!(text(&map, "title").as_deref(), Some("Family · Maya"));
        assert_eq!(text(&map, "body").as_deref(), Some("dinner at seven"));
        assert_eq!(text(&map, "default-action").as_deref(), Some("open"));
        assert_eq!(
            text(&map, "default-action-target").as_deref(),
            Some("!fam:beeper.local")
        );
        assert_eq!(
            text(&map, "category").as_deref(),
            Some("im.received"),
            "notification lists file it with messages"
        );
        assert_eq!(text(&map, "priority").as_deref(), Some("normal"));
        assert_eq!(
            text(&map, "sound").as_deref(),
            Some("silent"),
            "off by default"
        );
    }

    #[test]
    fn a_low_priority_room_is_quiet_and_a_sound_setting_asks_for_one() {
        let mut note = note();
        note.low_priority = true;
        note.sound = true;
        let map = portal_notification(&note);
        assert_eq!(text(&map, "priority").as_deref(), Some("low"));
        assert_eq!(text(&map, "sound").as_deref(), Some("default"));

        let hints = daemon_hints(&note);
        assert_eq!(
            hints.get("urgency").and_then(|v| u8::try_from(v).ok()),
            Some(0),
            "urgency 0 is low"
        );
        assert_eq!(text(&hints, "sound-name").as_deref(), Some(SOUND_NAME));

        let mut quiet = note;
        quiet.low_priority = false;
        quiet.sound = false;
        let hints = daemon_hints(&quiet);
        assert_eq!(
            hints.get("urgency").and_then(|v| u8::try_from(v).ok()),
            Some(1)
        );
        assert!(
            hints
                .get("suppress-sound")
                .and_then(|v| bool::try_from(v).ok())
                == Some(true),
            "a silent preference is explicit"
        );
    }

    #[test]
    fn the_daemon_body_carries_the_app_identity_the_replaces_id_and_open() {
        let (app, replaces, icon, summary, body, actions, hints, timeout) =
            daemon_notify(&note(), 7);
        assert_eq!(app, "Booplet");
        assert_eq!(replaces, 7, "a repeat replaces the chat's own note");
        assert_eq!(icon, "booplet");
        assert_eq!(summary, "Family · Maya");
        assert_eq!(body, "dinner at seven");
        assert_eq!(actions, ["default", "Open"]);
        assert_eq!(text(&hints, "desktop-entry").as_deref(), Some("booplet"));
        assert_eq!(timeout, -1, "the server's own expiry");
    }

    #[test]
    #[should_panic(expected = "SystemDesktop must never be constructed")]
    fn the_real_notifier_refuses_the_test_harness() {
        crate::attachment::picker::note_test_harness();
        let _ = SystemDesktop::new();
    }
}
