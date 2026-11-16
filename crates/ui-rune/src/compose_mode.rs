//! Composer-side reply and edit mode, staged attachments and the length budget.
//!
//! P2 owns the timeline gestures that *start* a reply or an edit (swipe, context menu, ↑ on an
//! empty composer); this is the composer half, against the mock: what the bar above the input
//! says, what Escape puts back, and how Submit applies an edit instead of sending. The state is
//! one `Option<Mode>` on `AppState`, so the bar cannot disagree with the draft.
//!
//! Attachments are staged here: a picked/dropped/pasted file with its real name and size, and
//! sent by `submit` as one media row plus the composer's caption. The picker itself is the
//! [`crate::attachment`] seam — tests and headless scenes get fixtures, never a portal.
//!
//! Live is read-only: `AppState::submit` refuses an edit or an attachment when `can_compose()`
//! is false, exactly as `send` refuses a message. An edit is a local write to the mock timeline
//! (`edited` is already part of `Msg`), never a matrix-sdk call. On a `live-send` build the
//! upload path is `ui-model`'s `live_send::send_attachment`, reached through
//! `ui-rune::send_live`; a default build has no upload call site at all.

use std::path::PathBuf;
use std::sync::Arc;

use beeper_lite_ui_model::model::{Media, Msg, ReplyRef};

use crate::attachment::{PickedFile, is_image_path, is_voice_path};

/// Matrix's `m.room.message` body budget, in characters. The composer refuses longer text and
/// shows the count before that; Rune's editor has no max length of its own.
pub const MAX_CHARS: usize = 65_536;
/// The draft length at which the counter appears (a long message, not every message).
pub const COUNT_AT: usize = 700;

/// Characters in `text`, not bytes: an emoji is one character and four bytes.
pub fn count(text: &str) -> usize {
    text.chars().count()
}

/// What a staged attachment is, in mock terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachKind {
    Photo,
    File,
    Voice,
}

impl AttachKind {
    pub const ALL: [AttachKind; 3] = [AttachKind::Photo, AttachKind::File, AttachKind::Voice];

    pub fn label(self) -> &'static str {
        match self {
            AttachKind::Photo => "Photo",
            AttachKind::File => "File",
            AttachKind::Voice => "Voice note",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            AttachKind::Photo => "an image from the picker",
            AttachKind::File => "any file, with its size",
            AttachKind::Voice => "an audio file",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            AttachKind::Photo => "🖼",
            AttachKind::File => "📄",
            AttachKind::Voice => "🎙",
        }
    }

    /// The kind a picker request is for.
    pub fn pick_kind(self) -> crate::attachment::PickKind {
        match self {
            AttachKind::Photo => crate::attachment::PickKind::Photo,
            AttachKind::File => crate::attachment::PickKind::File,
            AttachKind::Voice => crate::attachment::PickKind::Voice,
        }
    }

    /// What an arbitrary dropped or pasted path is: an image, an audio file, or a file.
    pub fn for_path(path: &std::path::Path) -> AttachKind {
        if is_image_path(path) {
            AttachKind::Photo
        } else if is_voice_path(path) {
            AttachKind::Voice
        } else {
            AttachKind::File
        }
    }

    pub fn media(self) -> Media {
        match self {
            AttachKind::Photo => Media::Image,
            AttachKind::File => Media::File,
            AttachKind::Voice => Media::Voice,
        }
    }
}

/// An attachment waiting to be sent with the next Submit.
///
/// The bytes are read at send time, not at stage time, so a huge picked file
/// costs nothing until the user actually sends it (and the size gate has
/// already refused the truly over-budget ones). A pasted image has no path: its
/// PNG bytes travel in `bytes`.
#[derive(Clone, Debug)]
pub struct Staged {
    pub kind: AttachKind,
    pub name: String,
    pub size: u64,
    /// The picked/dropped file. `None` for a clipboard image.
    pub path: Option<PathBuf>,
    /// A pasted PNG, exactly as the clipboard gave it.
    pub bytes: Option<Arc<[u8]>>,
    /// Index into `AppState::photos` for the mock scene preview; `None` once a
    /// real thumbnail is available or when the file is not an image.
    pub photo: Option<usize>,
    /// A decoded thumbnail for a real image (the app's image cache creates it
    /// where a window waker exists). Tests without a waker fall back to the
    /// glyph and still prove the row.
    pub preview: Option<rune::Image>,
}

impl Staged {
    /// A staged file from the picker, a drop or a clipboard file.
    pub fn from_picked(file: &PickedFile, kind: AttachKind) -> Staged {
        Staged {
            kind,
            name: file.name.clone(),
            size: file.size,
            path: Some(file.path.clone()),
            bytes: None,
            photo: None,
            preview: None,
        }
    }

    /// A staged clipboard image; `name` is the PNG's display name.
    pub fn from_pasted(name: impl Into<String>, bytes: Arc<[u8]>) -> Staged {
        Staged {
            kind: AttachKind::Photo,
            name: name.into(),
            size: bytes.len() as u64,
            path: None,
            bytes: Some(bytes),
            photo: None,
            preview: None,
        }
    }

    /// The file's bytes for the upload path. A missing file is an error the UI
    /// turns into a toast; bytes read here never touch the network.
    pub fn read(&self) -> std::io::Result<Vec<u8>> {
        match (&self.path, &self.bytes) {
            (_, Some(bytes)) => Ok(bytes.to_vec()),
            (Some(path), None) => std::fs::read(path),
            (None, None) => Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "the attachment has neither a path nor bytes",
            )),
        }
    }

    /// What the row says under the name: kind and size.
    pub fn detail(&self) -> String {
        format!(
            "{} · {}",
            self.kind.label(),
            crate::attachment::format_size(self.size)
        )
    }

    /// The MIME type the upload carries.
    pub fn mime(&self) -> &'static str {
        if self.bytes.is_some() && self.kind == AttachKind::Photo {
            "image/png"
        } else {
            crate::attachment::mime_for(&self.name)
        }
    }
}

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
