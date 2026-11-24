//! Saving an attachment's original from the keyboard (booplet-x0u.2/x0u.3).
//!
//! A file card draws no picture, so the timeline's media planner never fetches
//! its blob (see `docs/qa/rune-live-media.md` §6: voice notes and file cards
//! downloaded whole blobs to draw nothing). Save asks for the original on
//! demand with a `save:<id>` key, writes it through [`crate::media_save`] and
//! toasts the outcome.
//!
//! The pointer card's download control, the message menu's **Save file** /
//! **Save voice message** items, **Ctrl+Shift+O** on a selected file and
//! **Ctrl+Shift+S** on a selected file or voice note all call [`save`], so the
//! paths cannot drift. A mock row has no bytes to fetch: it says what the card
//! has always said. A live row asks the backend once; the bytes arrive as
//! `AppMsg::MediaLoaded` and are written then.

use booplet_ui_model::backend::MediaRequest;
use booplet_ui_model::model::{Media, Msg};

use crate::app::AppState;
use crate::media_save;

/// A file save waiting for its original's bytes.
pub struct Pending {
    /// The `save:<id>` key the backend will answer with.
    pub key: String,
    /// The attachment's own name, or the id-based fallback, shown in toasts and
    /// used as the target file name.
    pub name: String,
    /// Where Save writes, resolved when the request starts.
    pub dir: std::path::PathBuf,
}

/// The key a save's bytes arrive under.
pub fn key(id: &str) -> String {
    format!("save:{id}")
}

/// The local file name for an attachment: the sender's own name when it is a
/// plain file name, else the id-based fallback. The extension comes from the
/// MIME type, so a name without one still opens with its own application. A
/// voice note has no sender-supplied name, so it gets the `voice` kind.
pub fn local_name(msg: &Msg, ext: &str) -> String {
    let raw = msg.body.trim();
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.');
    if cleaned.is_empty() {
        let kind = if msg.media == Media::Voice {
            "voice"
        } else {
            "file"
        };
        return media_save::file_name(kind, &msg.id, ext);
    }
    if cleaned.contains('.') {
        cleaned.to_string()
    } else {
        format!("{cleaned}.{ext}")
    }
}

/// Save the attachment `id`'s original: a file card, or a voice note's audio.
/// Ask the backend for its original, or say why this row has nothing to fetch.
/// The pointer card, the message menu and the keyboard all call this one
/// handler.
pub fn save(s: &mut AppState, id: &str) {
    let Some(msg) = s.timeline.iter().find(|m| m.id == id) else {
        return;
    };
    if !matches!(msg.media, Media::File | Media::Voice) {
        s.toast("No file on this message".into());
        return;
    }
    let ext = media_save::extension(
        msg.media_spec
            .as_ref()
            .and_then(|spec| spec.mimetype.as_deref()),
    );
    let name = local_name(msg, ext);
    // The mock has no blob and a row without an mxc has nothing to ask for: the
    // card has always said so, and the keyboard path says the same sentence.
    let Some(spec) = msg
        .media_spec
        .clone()
        .filter(|spec| !spec.mxc.is_empty() && s.backend.is_live())
    else {
        s.toast(format!("Downloads land with the media package — {name}"));
        return;
    };
    let Some(dir) = s.media_save_dir.clone() else {
        s.toast("Saving is off in this build".into());
        return;
    };
    let key = key(id);
    if s.pending_save.as_ref().is_some_and(|p| p.key == key) {
        // One request per attachment: a second press while it is in flight
        // would only duplicate the download.
        return;
    }
    s.pending_save = Some(Pending {
        key: key.clone(),
        name,
        dir,
    });
    s.backend.request_media(MediaRequest { key, spec, px: 1 });
}

/// The original arrived. True when it was this save's, so the caller stops
/// before the image path sees a non-picture blob.
pub fn loaded(s: &mut AppState, key: &str, bytes: &[u8]) -> bool {
    let Some(pending) = s.pending_save.take_if(|p| p.key == key) else {
        return false;
    };
    match media_save::save(&pending.dir, &pending.name, bytes) {
        Ok(path) => {
            let shown = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| pending.name.clone());
            s.toast(format!("Saved {shown}"));
        }
        Err(why) => s.toast(format!("Could not save {}: {why}", pending.name)),
    }
    true
}

/// The original's fetch failed. True when it was this save's.
pub fn failed(s: &mut AppState, key: &str) -> bool {
    let Some(pending) = s.pending_save.take_if(|p| p.key == key) else {
        return false;
    };
    s.toast(format!(
        "Could not save {}: the download failed",
        pending.name
    ));
    true
}

#[cfg(test)]
mod tests {
    use super::local_name;
    use booplet_ui_model::model::{Media, Msg};

    #[test]
    fn a_plain_attachment_name_is_kept_and_paths_are_neutralised() {
        let mut msg = Msg::new("$f1", "Maya", "flat-12-lease.pdf", false, 0);
        assert_eq!(local_name(&msg, "pdf"), "flat-12-lease.pdf");
        msg.body = "notes".into();
        assert_eq!(local_name(&msg, "txt"), "notes.txt");
        msg.body = "../../etc/passwd".into();
        assert_eq!(local_name(&msg, "bin"), "_.._etc_passwd");
        msg.body = "   ".into();
        assert_eq!(local_name(&msg, "pdf"), "booplet-file-f1.pdf");
        msg.media = Media::Voice;
        msg.body = String::new();
        assert_eq!(local_name(&msg, "ogg"), "booplet-voice-f1.ogg");
    }
}
