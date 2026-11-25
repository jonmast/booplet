//! Notification policy: when an arriving message earns a toast, and the seam a
//! desktop notification goes through.
//!
//! The GTK app's notifications were implicit: `state.rs` counted unread rows and
//! every other surface decided for itself whether to flash something. The port
//! puts the decision in one pure function ([`decide`]) so the answer to "why did
//! I not get a toast" is a value a test can assert:
//!
//! * your own echo is never a notification — you just sent it;
//! * the chat you are looking at, in a window that has focus, is never a
//!   notification — it is on screen;
//! * a muted chat is never a notification, mention or not (Beeper still badges
//!   the row; that is the inbox's business, not this module's);
//! * a direct message, or a mention in a group, is: a toast now, and a desktop
//!   note if the build has that turned on;
//! * any other group message only bumps the row's badge.
//!
//! The preferences on the Notifications page drive the policy
//! ([`policy_from`]): the enable switch, previews, sound, "only mentions and
//! replies", and the per-account overrides. Nothing here is persisted twice.
//!
//! Desktop notifications go through [`Desktop`]. [`Noop`] is the shipped
//! implementation for tests, fixtures and headless tooling; the binary installs
//! [`crate::notify_desktop::SystemDesktop`], which posts over D-Bus. Either way
//! the note is plain data, so a test installs a [`Recording`] and proves the
//! tests never post. Portal dialogs are banned in QA for the same reason.
//!
//! The trigger for a *live* arrival is [`booplet_ui_model::backend::BackendEvent::Arrived`]:
//! the inbox row moved because a new message landed. Mock streams keep calling
//! [`AppState::notify_message`] directly.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use booplet_core::classify::ChatType;
use booplet_core::roomlist::Arrival;
use booplet_ui_model::model::Msg;

use crate::settings::{AccountNotify, Notifications};

/// Where a notification may go. `in_app` is the toast stack the shell draws;
/// `desktop` is the OS, which a live build turns on through the settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub in_app: bool,
    pub desktop: bool,
    /// Include the sender and the first line in the note. Off means a
    /// placeholder body, so a locked screen reveals nothing.
    pub preview: bool,
    /// Ask the notification server for a sound.
    pub sound: bool,
    /// "Only mentions and replies": a direct message that does not name you is
    /// badge-only too (the setting's own wording).
    pub mentions_only: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            in_app: true,
            // Off by default: no OS call, no portal, no permission prompt.
            desktop: false,
            preview: true,
            sound: false,
            mentions_only: false,
        }
    }
}

/// The note's body when previews are off, or when a message has no text.
pub const NO_PREVIEW: &str = "New message";
/// The note's body for a message whose keys are not here yet.
pub const UNDECRYPTABLE: &str = "New message — unable to decrypt yet";

/// The message a policy is asked about, as plain values. Borrowed so the caller
/// can hand over a `Chat` and a `Msg` it is about to move on from.
#[derive(Clone, Copy, Debug)]
pub struct Incoming<'a> {
    pub chat_id: &'a str,
    pub chat_name: &'a str,
    pub is_dm: bool,
    pub muted: bool,
    pub sender: &'a str,
    pub body: &'a str,
    pub mine: bool,
    pub mention: bool,
    /// The newest message could not be decrypted: never send its ciphertext.
    pub utd: bool,
    /// A low-priority room: still worth a notification, quietly.
    pub low_priority: bool,
}

/// Why the policy answered the way it did. Named so a test asserts the *rule*,
/// not just its effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The message is our own local echo.
    OwnMessage,
    /// The open chat is on screen and the window has focus; a toast would be noise.
    OnScreen,
    /// A muted chat: the badge still moves, nothing else does.
    Muted,
    /// A direct message: someone is talking to you.
    DirectMessage,
    /// A group message that names you.
    Mention,
    /// A group message that does not: the row's badge is the notification.
    Badge,
    /// "Only mentions and replies" is on and this message does not name you.
    MentionsOnly,
}

/// What to do about one message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub toast: bool,
    pub desktop: bool,
    pub reason: Reason,
}

impl Decision {
    fn quiet(reason: Reason) -> Decision {
        Decision {
            toast: false,
            desktop: false,
            reason,
        }
    }
}

/// The policy itself. `focused` is the chat the window is showing *and* has
/// focus; a message for it is already visible, so it never notifies.
pub fn decide(policy: &Policy, incoming: &Incoming, focused: Option<&str>) -> Decision {
    if incoming.mine {
        return Decision::quiet(Reason::OwnMessage);
    }
    if focused == Some(incoming.chat_id) {
        return Decision::quiet(Reason::OnScreen);
    }
    if incoming.muted {
        return Decision::quiet(Reason::Muted);
    }
    if !incoming.is_dm && !incoming.mention {
        return Decision::quiet(Reason::Badge);
    }
    if policy.mentions_only && !incoming.mention {
        return Decision::quiet(Reason::MentionsOnly);
    }
    let reason = if incoming.is_dm {
        Reason::DirectMessage
    } else {
        Reason::Mention
    };
    Decision {
        toast: policy.in_app,
        desktop: policy.desktop,
        reason,
    }
}

/// The policy a settings page asks for: the global switches, narrowed by one
/// account's overrides. A muted account and a global switch that is off both
/// silence everything; a per-account preview choice wins over the global one.
pub fn policy_from(global: &Notifications, account: Option<AccountNotify>) -> Policy {
    let account = account.unwrap_or_default();
    let enabled = global.enabled && account.notify;
    Policy {
        in_app: enabled,
        desktop: enabled,
        preview: global.preview && account.preview,
        sound: global.sound,
        mentions_only: global.mentions_only,
    }
}

/// One desktop notification's text. Plain data: the seam's implementations map
/// it to whatever their platform wants, and nothing here needs a UI type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The chat, or `Chat · Sender` when the sender is not the chat itself.
    pub title: String,
    pub body: String,
    /// The chat a click opens. Also the replacement key: a busy chat updates its
    /// own notification instead of stacking them.
    pub chat_id: String,
    /// A low-priority room: show it quietly, not silently.
    pub low_priority: bool,
    /// Ask the notification server for a sound.
    pub sound: bool,
}

/// One click on a notification, as the desktop reported it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Click {
    pub chat_id: String,
    /// The XDG activation token the portal forwards (Wayland), so the compositor
    /// lets the window take focus. `None` on a plain notification daemon.
    pub token: Option<String>,
}

/// The toast line: `Maya · WhatsApp — on my way`. The name comes first because a
/// toast is read in a glance, and the network tells you where to answer.
pub fn toast_line(incoming: &Incoming) -> String {
    let body = crate::util::one_line(incoming.body, 90);
    let who = sender_label(incoming);
    if body.is_empty() {
        who
    } else {
        format!("{who}: {body}")
    }
}

/// The note's title: the chat for a DM (the sender *is* the chat), `Chat ·
/// Sender` for a group.
pub fn note(policy: &Policy, incoming: &Incoming) -> Note {
    let body = if !policy.preview {
        NO_PREVIEW.to_string()
    } else if incoming.utd {
        UNDECRYPTABLE.to_string()
    } else {
        match crate::util::one_line(incoming.body, 120) {
            line if line.is_empty() => NO_PREVIEW.to_string(),
            line => line,
        }
    };
    Note {
        title: sender_label(incoming),
        body,
        chat_id: incoming.chat_id.to_string(),
        low_priority: incoming.low_priority,
        sound: policy.sound,
    }
}

/// The tag one chat's notifications replace by: a busy chat updates its own
/// note instead of stacking them. The portal uses it as the notification id; the
/// daemon maps the chat to the `replaces_id` it remembered.
pub fn notify_tag(note: &Note) -> String {
    notify_tag_for(&note.chat_id)
}

/// The notification id a chat's note lives under, without a note in hand. The
/// withdraw path (a chat that has just been read) has only the chat id.
pub fn notify_tag_for(chat_id: &str) -> String {
    format!("chat:{chat_id}")
}

fn sender_label(incoming: &Incoming) -> String {
    if incoming.is_dm || incoming.sender.is_empty() || incoming.sender == incoming.chat_name {
        incoming.chat_name.to_string()
    } else {
        format!("{} · {}", incoming.chat_name, incoming.sender)
    }
}

/// The desktop seam. `&mut self` on purpose: a recorder is a field, not interior
/// mutability, so implementing this cannot smuggle a `RefCell` into the UI.
///
/// A real implementation hands the note to its own thread and never blocks the
/// UI (D-Bus is asynchronous and may not be there at all).
pub trait Desktop {
    /// Post `note`. Returns whether it went anywhere: `false` from [`Noop`] means
    /// the build has no desktop notifications, and `false` from a real notifier
    /// means there is no session bus to post on.
    fn post(&mut self, note: &Note) -> bool;

    /// Clicks the OS reported since the last call, oldest first. The app drains
    /// this in `poll`, which also runs while the window is hidden.
    fn take_clicks(&mut self) -> Vec<Click> {
        Vec::new()
    }

    /// Give the notifier a way to wake the app when a click arrives, so a window
    /// at rest (or a hidden one) still routes it.
    fn attach_wake(&mut self, _wake: rune::Waker) {}

    /// Take back the note this chat posted, if it is still there (booplet-48e):
    /// a chat that has just been read here is read, and a note that still asks
    /// for attention is stale. Best effort: a note the user already dismissed,
    /// or a notifier that cannot withdraw, is not an error.
    fn withdraw(&mut self, _chat_id: &str) {}
}

/// The default: nothing leaves the process.
#[derive(Clone, Copy, Debug, Default)]
pub struct Noop;

impl Desktop for Noop {
    fn post(&mut self, _note: &Note) -> bool {
        false
    }
}

/// A notifier that keeps what it was given, for tests and for a scene that shows
/// the policy's output without touching the OS. It also owns a click queue, so a
/// test can prove that a click selects the chat it names.
#[derive(Clone, Debug, Default)]
pub struct Recording {
    pub posted: Vec<Note>,
    pub withdrawn: Vec<String>,
    pub clicks: VecDeque<Click>,
}

impl Recording {
    /// Queue a click as the OS would: the next `poll` routes it.
    pub fn click(&mut self, chat_id: &str, token: Option<&str>) {
        self.clicks.push_back(Click {
            chat_id: chat_id.to_string(),
            token: token.map(str::to_string),
        });
    }
}

impl Desktop for Recording {
    fn post(&mut self, note: &Note) -> bool {
        self.posted.push(note.clone());
        true
    }

    fn withdraw(&mut self, chat_id: &str) {
        self.withdrawn.push(chat_id.to_string());
    }

    fn take_clicks(&mut self) -> Vec<Click> {
        self.clicks.drain(..).collect()
    }
}

/// A notifier a test can install for a whole `AppState` without naming the
/// recording inside it: the notes and the click queue stay readable through the
/// handle. Nothing here talks to the OS.
#[derive(Clone, Debug, Default)]
pub struct SharedRecorder {
    notes: Arc<Mutex<Vec<Note>>>,
    withdrawn: Arc<Mutex<Vec<String>>>,
    clicks: Arc<Mutex<VecDeque<Click>>>,
}

impl SharedRecorder {
    pub fn click(&self, chat_id: &str, token: Option<&str>) {
        if let Ok(mut clicks) = self.clicks.lock() {
            clicks.push_back(Click {
                chat_id: chat_id.to_string(),
                token: token.map(str::to_string),
            });
        }
    }

    pub fn notes(&self) -> Vec<Note> {
        self.notes
            .lock()
            .map(|notes| notes.clone())
            .unwrap_or_default()
    }

    /// The chats whose note this session withdrew, oldest first.
    pub fn withdrawn(&self) -> Vec<String> {
        self.withdrawn
            .lock()
            .map(|chats| chats.clone())
            .unwrap_or_default()
    }

    /// Forget the notes recorded so far, so a test can assert on the next one.
    pub fn clear(&self) {
        if let Ok(mut notes) = self.notes.lock() {
            notes.clear();
        }
    }
}

impl Desktop for SharedRecorder {
    fn post(&mut self, note: &Note) -> bool {
        if let Ok(mut notes) = self.notes.lock() {
            notes.push(note.clone());
        }
        true
    }

    fn withdraw(&mut self, chat_id: &str) {
        if let Ok(mut withdrawn) = self.withdrawn.lock() {
            withdrawn.push(chat_id.to_string());
        }
    }

    fn take_clicks(&mut self) -> Vec<Click> {
        match self.clicks.lock() {
            Ok(mut clicks) => clicks.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }
}

impl crate::app::AppState {
    /// The policy for one account (a bridge id, as the settings page keys its
    /// overrides): the global switches narrowed by that account's row.
    pub fn policy_for(&self, account: Option<&str>) -> Policy {
        let overrides = account.map(|id| self.settings.account(id));
        policy_from(&self.settings.notifications, overrides)
    }

    /// The global policy, with no account override: what the settings page shows.
    pub fn notify_policy(&self) -> Policy {
        self.policy_for(None)
    }

    /// The window's keyboard focus. A chat is only "on screen" for the
    /// notification policy when it is open *and* the window is focused; an open
    /// chat behind another application still notifies.
    ///
    /// Focus is also half of the read policy (booplet-9yd): gaining it starts
    /// the read marker's debounce, and losing it cancels a pending marker,
    /// because a chat behind another window has not been read.
    ///
    /// Coming back to the window on this chat reads it as far as notifications
    /// go, so its note is withdrawn (booplet-48e). Only the gain withdraws,
    /// because a repeated `true` is not a new visit.
    pub fn set_window_focused(&mut self, focused: bool, tx: &mut rune::Tx) {
        let was_focused = self.window_focused;
        self.window_focused = focused;
        if focused {
            self.note_read(tx);
            if !was_focused && !self.selected.is_empty() {
                let chat_id = self.selected.clone();
                self.desktop.withdraw(&chat_id);
            }
        } else {
            self.read_due = None;
        }
    }

    /// Decide and deliver one message that the mock stream produced. The row's
    /// unread count is the inbox's; this owns only the toast and the desktop note.
    pub fn notify_message(&mut self, chat_id: &str, msg: &Msg, mention: bool) {
        let (decision, line, note) = {
            let Some(chat) = self.chats.iter().find(|c| c.id == chat_id) else {
                return;
            };
            let incoming = Incoming {
                chat_id: &chat.id,
                chat_name: &chat.name,
                is_dm: chat.is_dm,
                muted: chat.muted,
                sender: &msg.sender,
                body: &msg.body,
                mine: msg.mine,
                mention,
                utd: msg.utd,
                low_priority: false,
            };
            let policy = self.policy_for(Some(chat.network.id()));
            let decision = decide(&policy, &incoming, self.focused_chat());
            (decision, toast_line(&incoming), note(&policy, &incoming))
        };
        self.deliver(decision, line, note);
    }

    /// Decide and deliver one genuinely new live message (booplet-184).
    ///
    /// The arrival carries everything the policy needs, so a row that left the
    /// visible filter between the sync and this call still notifies correctly.
    pub fn notify_arrival(&mut self, arrival: &Arrival) {
        let incoming = Incoming {
            chat_id: &arrival.room_id,
            chat_name: &arrival.name,
            is_dm: arrival.chat_type == ChatType::Dm,
            muted: arrival.muted,
            sender: arrival.sender.as_deref().unwrap_or(""),
            body: arrival.body.as_deref().unwrap_or(""),
            // The arrival signal never carries our own echo (core drops it).
            mine: false,
            mention: arrival.mention,
            utd: arrival.utd,
            low_priority: arrival.low_priority,
        };
        let policy = self.policy_for(arrival.network.as_deref());
        let decision = decide(&policy, &incoming, self.focused_chat());
        let line = toast_line(&incoming);
        let note = note(&policy, &incoming);
        self.deliver(decision, line, note);
    }

    /// The open chat only counts as on screen while the window has focus.
    fn focused_chat(&self) -> Option<&str> {
        self.window_focused.then_some(self.selected.as_str())
    }

    /// The in-app toast only ever shows inside the window, where the open chat's
    /// timeline already shows the message, so the open chat never toasts, focus
    /// or not. Focus decides only the desktop note.
    fn deliver(&mut self, mut decision: Decision, line: String, note: Note) {
        if note.chat_id == self.selected {
            decision.toast = false;
        }
        self.last_decision = Some(decision);
        if decision.toast {
            self.toast(line);
        }
        if decision.desktop {
            self.desktop.post(&note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn incoming<'a>(chat: &'a str, dm: bool) -> Incoming<'a> {
        Incoming {
            chat_id: chat,
            chat_name: chat,
            is_dm: dm,
            muted: false,
            sender: "Maya",
            body: "on my way",
            mine: false,
            mention: false,
            utd: false,
            low_priority: false,
        }
    }

    fn all_on() -> Policy {
        Policy {
            in_app: true,
            desktop: true,
            ..Policy::default()
        }
    }

    #[test]
    fn a_dm_toasts_and_only_reaches_the_desktop_when_asked() {
        let policy = Policy::default();
        let a = incoming("maya", true);
        let d = decide(&policy, &a, Some("other"));
        assert!(d.toast);
        assert!(!d.desktop, "desktop stays off by default");
        assert_eq!(d.reason, Reason::DirectMessage);
        assert!(decide(&all_on(), &a, None).desktop);
    }

    #[test]
    fn the_open_chat_your_own_echo_and_muted_chats_are_quiet() {
        let policy = all_on();
        let a = incoming("maya", true);
        assert_eq!(decide(&policy, &a, Some("maya")).reason, Reason::OnScreen);
        let mut mine = a;
        mine.mine = true;
        assert_eq!(decide(&policy, &mine, None).reason, Reason::OwnMessage);
        let mut muted = a;
        muted.muted = true;
        muted.mention = true;
        let d = decide(&policy, &muted, None);
        assert!(!d.toast && !d.desktop, "a muted mention stays quiet");
        assert_eq!(d.reason, Reason::Muted);
    }

    #[test]
    fn a_group_message_badges_unless_it_names_you() {
        let policy = Policy::default();
        let plain = incoming("family", false);
        assert_eq!(decide(&policy, &plain, None).reason, Reason::Badge);
        assert!(!decide(&policy, &plain, None).toast);

        let mut mentioned = plain;
        mentioned.mention = true;
        let d = decide(&policy, &mentioned, None);
        assert!(d.toast);
        assert_eq!(d.reason, Reason::Mention);
    }

    #[test]
    fn mentions_only_silences_what_does_not_name_you() {
        let policy = Policy {
            mentions_only: true,
            ..all_on()
        };
        let dm = incoming("maya", true);
        assert_eq!(
            decide(&policy, &dm, None).reason,
            Reason::MentionsOnly,
            "a DM without a highlight is silence under this setting"
        );
        let mut named = dm;
        named.mention = true;
        assert!(decide(&policy, &named, None).desktop);
    }

    #[test]
    fn the_toast_names_the_chat_and_the_note_names_the_sender() {
        let policy = Policy::default();
        let dm = incoming("Maya Chen", true);
        assert_eq!(toast_line(&dm), "Maya Chen: on my way");
        assert_eq!(note(&policy, &dm).title, "Maya Chen");

        let mut group = incoming("Family", false);
        group.body = "dinner\nat seven";
        assert_eq!(toast_line(&group), "Family · Maya: dinner at seven");
        assert_eq!(note(&policy, &group).title, "Family · Maya");
        assert_eq!(note(&policy, &group).body, "dinner at seven");
    }

    #[test]
    fn previews_off_hides_the_text_and_a_utd_never_leaks_ciphertext() {
        let hidden = Policy {
            preview: false,
            ..Policy::default()
        };
        let dm = incoming("Maya", true);
        assert_eq!(note(&hidden, &dm).body, NO_PREVIEW);

        let policy = Policy::default();
        let mut utd = dm;
        utd.utd = true;
        utd.body = "AwGVsbG8gY2lwaGVydGV4dA";
        assert_eq!(note(&policy, &utd).body, UNDECRYPTABLE);

        let mut empty = dm;
        empty.body = "  \n ";
        assert_eq!(note(&policy, &empty).body, NO_PREVIEW);
    }

    #[test]
    fn the_note_carries_the_room_s_quiet_and_sound_preferences() {
        let policy = Policy {
            sound: true,
            ..Policy::default()
        };
        let mut low = incoming("news", false);
        low.low_priority = true;
        let note = note(&policy, &low);
        assert!(note.low_priority);
        assert!(note.sound);
    }

    #[test]
    fn the_settings_page_drives_the_policy_and_accounts_narrow_it() {
        let global = Notifications::default();
        assert_eq!(
            policy_from(&global, None),
            Policy {
                in_app: true,
                desktop: true,
                preview: true,
                sound: false,
                mentions_only: false,
            }
        );

        let off = Notifications {
            enabled: false,
            ..global
        };
        let quiet = policy_from(&off, None);
        assert!(!quiet.in_app && !quiet.desktop);

        let muted_account = AccountNotify {
            notify: false,
            preview: true,
        };
        assert!(!policy_from(&global, Some(muted_account)).desktop);

        let no_preview = AccountNotify {
            notify: true,
            preview: false,
        };
        assert!(!policy_from(&global, Some(no_preview)).preview);
    }
}
