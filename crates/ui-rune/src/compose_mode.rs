//! Composer-side reply and edit mode.
//!
//! P2 owns the timeline gestures that *start* a reply or an edit (swipe, context menu, ↑ on an
//! empty composer); this is the composer half, against the mock: what the bar above the input
//! says, what Escape puts back, and how Submit applies an edit instead of sending. The state is
//! one `Option<Mode>` on `AppState`, so the bar cannot disagree with the draft.
//!
//! Live is read-only: `AppState::submit` refuses an edit when `can_compose()` is false, exactly
//! as `send` refuses a message. An edit is a local write to the mock timeline (`edited` is
//! already part of `Msg`), never a matrix-sdk call.

use beeper_lite_ui_model::model::{Msg, ReplyRef};

#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    Reply {
        sender: String,
        excerpt: String,
        /// The message being replied to, when the UI knows it.
        msg_id: Option<String>,
    },
    Edit {
        msg_id: String,
        /// The message's body as it was, which is what the bar shows and what a failed edit
        /// leaves alone.
        original: String,
        /// The draft that was in the composer before the edit started; Escape puts it back.
        backup: String,
    },
}

impl Mode {
    pub fn reply(
        sender: impl Into<String>,
        excerpt: impl Into<String>,
        msg_id: Option<String>,
    ) -> Mode {
        Mode::Reply {
            sender: sender.into(),
            excerpt: excerpt.into(),
            msg_id,
        }
    }

    pub fn edit(msg: &Msg, backup: impl Into<String>) -> Mode {
        Mode::Edit {
            msg_id: msg.id.clone(),
            original: msg.body.clone(),
            backup: backup.into(),
        }
    }

    pub fn is_edit(&self) -> bool {
        matches!(self, Mode::Edit { .. })
    }

    /// The bar's eyebrow: what the composer is about to do.
    pub fn label(&self) -> &'static str {
        match self {
            Mode::Reply { .. } => "Replying to",
            Mode::Edit { .. } => "Editing message",
        }
    }

    /// The bar's headline: who, for a reply; the message itself, for an edit.
    pub fn headline(&self) -> &str {
        match self {
            Mode::Reply { sender, .. } => sender,
            Mode::Edit { original, .. } => original,
        }
    }

    /// The second line of the bar.
    pub fn detail(&self) -> &str {
        match self {
            Mode::Reply { excerpt, .. } => excerpt,
            Mode::Edit { .. } => "Enter saves · Esc cancels",
        }
    }

    pub fn reply_ref(&self) -> Option<ReplyRef> {
        match self {
            Mode::Reply {
                sender,
                excerpt,
                msg_id,
            } => Some(ReplyRef {
                sender: sender.clone(),
                excerpt: excerpt.clone(),
                event_id: msg_id.clone(),
            }),
            Mode::Edit { .. } => None,
        }
    }

    /// The draft to restore when the mode is cancelled (only an edit replaced the draft).
    pub fn restored_draft(&self) -> Option<&str> {
        match self {
            Mode::Edit { backup, .. } => Some(backup),
            Mode::Reply { .. } => None,
        }
    }
}

/// Apply an edit to the timeline by id. False when the message is gone: callers must not fall
/// back to "edit the last one", which is how a wrong-chat action looks.
pub fn apply_edit(rows: &mut [Msg], msg_id: &str, body: &str) -> bool {
    let body = body.trim();
    if body.is_empty() {
        return false;
    }
    let Some(msg) = rows.iter_mut().find(|m| m.id == msg_id) else {
        return false;
    };
    msg.body = body.to_string();
    msg.edited = true;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, body: &str) -> Msg {
        Msg::new(id, "Hugo", body, false, 0)
    }

    #[test]
    fn an_edit_updates_the_right_row_and_marks_it() {
        let mut rows = vec![msg("a", "one"), msg("b", "two")];
        assert!(apply_edit(&mut rows, "b", "  two, edited  "));
        assert_eq!(rows[1].body, "two, edited");
        assert!(rows[1].edited);
        assert_eq!(rows[0].body, "one");
        assert!(!rows[0].edited);
        assert!(!apply_edit(&mut rows, "missing", "x"));
        assert!(!apply_edit(&mut rows, "a", "   "));
    }

    #[test]
    fn cancel_restores_only_an_edits_backup() {
        let edit = Mode::edit(&msg("a", "one"), "my draft");
        assert_eq!(edit.restored_draft(), Some("my draft"));
        assert!(edit.is_edit());
        let reply = Mode::reply("Hugo", "hi", Some("a".into()));
        assert_eq!(reply.restored_draft(), None);
        assert_eq!(reply.reply_ref().and_then(|r| r.event_id), Some("a".into()));
    }
}
