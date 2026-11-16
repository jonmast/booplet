//! Notification policy: when an arriving message earns a toast, and the seam a
//! desktop notification would go through.
//!
//! The GTK app's notifications were implicit: `state.rs` counted unread rows and
//! every other surface decided for itself whether to flash something. The port
//! puts the decision in one pure function ([`decide`]) so the answer to "why did
//! I not get a toast" is a value a test can assert:
//!
//! * your own echo is never a notification — you just sent it;
//! * the chat you are looking at is never a notification — it is on screen;
//! * a muted chat is never a notification, mention or not (Beeper still badges
//!   the row; that is the inbox's business, not this module's);
//! * a direct message, or a mention in a group, is: a toast now, and a desktop
//!   note if the build has that turned on;
//! * any other group message only bumps the row's badge.
//!
//! Desktop notifications are *optional* and off by default. They sit behind
//! [`Desktop`], and the only implementation shipped here is [`Noop`]: nothing in
//! this module spawns `notify-send`, talks to a portal or asks for permission.
//! A real backend (libnotify / a portal) is one impl away and has to opt in by
//! setting [`Policy::desktop`]; `tests/notify.rs` drives a recorder and proves
//! the tests never post. Portal dialogs are banned in QA for the same reason.

use beeper_lite_ui_model::model::Msg;

/// Where a notification may go. `in_app` is the toast stack the shell draws;
/// `desktop` is the OS, which a live build has to turn on deliberately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub in_app: bool,
    pub desktop: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            in_app: true,
            // Off by default: no OS call, no portal, no permission prompt.
            desktop: false,
        }
    }
}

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
}

/// Why the policy answered the way it did. Named so a test asserts the *rule*,
/// not just its effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The message is our own local echo.
    OwnMessage,
    /// The open chat is on screen; a toast for it would be noise.
    OnScreen,
    /// A muted chat: the badge still moves, nothing else does.
    Muted,
    /// A direct message: someone is talking to you.
    DirectMessage,
    /// A group message that names you.
    Mention,
    /// A group message that does not: the row's badge is the notification.
    Badge,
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

/// The policy itself. `focused` is the chat the window is showing, if any: a
/// message for it is already visible, so it never toasts.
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
    let reason = if incoming.is_dm {
        Reason::DirectMessage
    } else if incoming.mention {
        Reason::Mention
    } else {
        return Decision::quiet(Reason::Badge);
    };
    Decision {
        toast: policy.in_app,
        desktop: policy.desktop,
        reason,
    }
}

/// One desktop notification's text. Plain data: the seam's implementations map
/// it to whatever their platform wants, and nothing here needs a UI type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The chat, or `Chat · Sender` when the sender is not the chat itself.
    pub title: String,
    pub body: String,
    pub chat_id: String,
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
pub fn note(incoming: &Incoming) -> Note {
    Note {
        title: sender_label(incoming),
        body: crate::util::one_line(incoming.body, 120),
        chat_id: incoming.chat_id.to_string(),
    }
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
pub trait Desktop {
    /// Post `note`. Returns whether it went anywhere: `false` from [`Noop`] means
    /// the build has no desktop notifications.
    fn post(&mut self, note: &Note) -> bool;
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
/// the policy's output without touching the OS.
#[derive(Clone, Debug, Default)]
pub struct Recording {
    pub posted: Vec<Note>,
}

impl Desktop for Recording {
    fn post(&mut self, note: &Note) -> bool {
        self.posted.push(note.clone());
        true
    }
}

impl crate::app::AppState {
    /// Decide and deliver one arriving message. The row's unread count is the
    /// inbox's (P1); this owns only the toast and the desktop note.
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
            };
            let focused = Some(self.selected.as_str());
            (
                decide(&self.notify_policy, &incoming, focused),
                toast_line(&incoming),
                note(&incoming),
            )
        };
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

        let on = Policy {
            in_app: true,
            desktop: true,
        };
        assert!(decide(&on, &a, None).desktop);
    }

    #[test]
    fn the_open_chat_your_own_echo_and_muted_chats_are_quiet() {
        let policy = Policy {
            in_app: true,
            desktop: true,
        };
        let a = incoming("maya", true);
        assert_eq!(
            decide(&policy, &a, Some("maya")).reason,
            Reason::OnScreen
        );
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
    fn the_toast_names_the_chat_and_the_note_names_the_sender() {
        let dm = incoming("Maya Chen", true);
        assert_eq!(toast_line(&dm), "Maya Chen: on my way");
        assert_eq!(note(&dm).title, "Maya Chen");

        let mut group = incoming("Family", false);
        group.body = "dinner\nat seven";
        assert_eq!(toast_line(&group), "Family · Maya: dinner at seven");
        assert_eq!(note(&group).title, "Family · Maya");
        assert_eq!(note(&group).body, "dinner at seven");
    }
}
