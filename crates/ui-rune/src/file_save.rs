//! Saving an attachment's original from the keyboard (booplet-x0u.2/x0u.3),
//! streamed to disk so a very large file never sits in memory (booplet-nhu).
//!
//! A file card draws no picture, so the timeline's media planner never fetches
//! its blob (see `docs/qa/rune-live-media.md` §6: voice notes and file cards
//! downloaded whole blobs to draw nothing). Save asks for the original on
//! demand with a `save:<id>` key and streams it into a temporary file in the
//! Downloads folder; when the backend says the last byte is there, the file is
//! renamed into place through [`crate::media_save`] and the outcome is toasted.
//
//! The pointer card's download control, the message menu's **Save file** /
//! **Save voice message** items, **Ctrl+Shift+O** on a selected file and
//! **Ctrl+Shift+S** on a selected file or voice note all call [`save`], so the
//! paths cannot drift. A mock row has no bytes to fetch: it says what the card
//! has always said.
//!
//! One save at a time: pressing Save again while a file is downloading cancels
//! it (and removes the partial file), and starting a second attachment's save
//! cancels the first. A save survives a chat switch — it is the user's
//! download, not the view's.
//!
//! A save does not survive the process. Its state is memory-only, so a restart
//! shows no stale "Saving…" line, and the hidden part file it left behind is
//! swept on the next launch after an hour (`media_save::sweep_on_start`,
//! booplet-i9a); see that function for why a resumed download is not attempted.

use booplet_ui_model::SaveMediaRequest;
use booplet_ui_model::model::{Media, Msg};

use crate::app::AppState;
use crate::media_save;
use crate::timeline_media::size_label;

/// A file save waiting for its original's bytes.
pub struct Pending {
    /// The `save:<id>` key the backend answers about.
    pub key: String,
    /// The attachment's own name, or the id-based fallback, shown in toasts and
    /// used as the final file name.
    pub name: String,
    /// Where Save writes, resolved when the request starts.
    pub dir: std::path::PathBuf,
    /// The temporary file the backend streams into, inside [`Self::dir`]. It is
    /// renamed to the final (unique) name on finish and removed on failure or
    /// cancellation.
    pub part: std::path::PathBuf,
    /// Bytes written so far, for the card's and the toast's progress line.
    pub received: u64,
    /// The size the event advertised, when it did.
    pub total: Option<u64>,
}

impl Pending {
    /// The progress as a percentage, capped at 99 until the save finishes.
    pub fn percent(&self) -> Option<u32> {
        let total = self.total.filter(|total| *total > 0)?;
        let pct = self.received.saturating_mul(100) / total;
        Some(u32::try_from(pct.min(99)).unwrap_or(99))
    }

    /// "42%" or "3.2 MB of 12.0 MB".
    pub fn progress_label(&self) -> String {
        match (self.percent(), self.total) {
            (Some(pct), Some(total)) => format!("{pct}% of {}", size_label(total)),
            _ => size_label(self.received),
        }
    }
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
/// Stream it to a part file, or say why this row has nothing to fetch. The
/// pointer card, the message menu and the keyboard all call this one handler.
///
/// A second press while the same attachment downloads cancels it; a press on a
/// different attachment replaces the save in flight.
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
    if let Some(previous) = s.pending_save.take() {
        // One download at a time: the same attachment's second press is a
        // cancel, and a different one retires the old partial file.
        s.backend.cancel_save(&previous.key);
        let _ = std::fs::remove_file(&previous.part);
        if previous.key == key {
            s.toast(format!("Save cancelled — {}", previous.name));
            return;
        }
    }
    let part = media_save::partial_path(&dir, &name);
    s.pending_save = Some(Pending {
        key: key.clone(),
        name: name.clone(),
        dir,
        part: part.clone(),
        received: 0,
        total: spec.size.filter(|bytes| *bytes > 0),
    });
    s.toast_progress(format!("Saving {name}… 0%"));
    s.backend
        .request_save_media(SaveMediaRequest { key, spec, part });
}

/// The original arrived (a backend that answers a save with a blob instead of
/// streaming it). True when it was this save's, so the caller stops before the
/// image path sees a non-picture blob.
pub fn loaded(s: &mut AppState, key: &str, bytes: &[u8]) -> bool {
    let Some(pending) = s.pending_save.take_if(|p| p.key == key) else {
        return false;
    };
    match media_save::save(&pending.dir, &pending.name, bytes) {
        Ok(path) => s.toast(format!("Saved {}", shown(&path, &pending.name))),
        Err(why) => s.toast(format!("Could not save {}: {why}", pending.name)),
    }
    true
}

/// One progress report for the streamed save. A report for a save that was
/// cancelled or replaced is ignored.
pub fn progress(s: &mut AppState, key: &str, received: u64, total: Option<u64>) {
    let Some(pending) = s.pending_save.as_mut().filter(|p| p.key == key) else {
        return;
    };
    pending.received = received;
    pending.total = total.or(pending.total);
    let text = format!("Saving {}… {}", pending.name, pending.progress_label());
    s.toast_progress(text);
}

/// The streamed save finished: rename its part file into Downloads. True when
/// it was this save's.
pub fn finished(s: &mut AppState, key: &str) -> bool {
    let Some(pending) = s.pending_save.take_if(|p| p.key == key) else {
        return false;
    };
    match media_save::adopt(&pending.part, &pending.dir, &pending.name) {
        Ok(path) => s.toast(format!("Saved {}", shown(&path, &pending.name))),
        Err(why) => s.toast(format!("Could not save {}: {why}", pending.name)),
    }
    true
}

/// The original's fetch failed. True when it was this save's; the part file is
/// already gone (the backend removes it), and this makes sure of it.
pub fn failed(s: &mut AppState, key: &str) -> bool {
    failed_why(s, key, "the download failed")
}

/// [`failed`] with the backend's own reason.
pub fn failed_why(s: &mut AppState, key: &str, why: &str) -> bool {
    let Some(pending) = s.pending_save.take_if(|p| p.key == key) else {
        return false;
    };
    let _ = std::fs::remove_file(&pending.part);
    s.toast(format!("Could not save {}: {why}", pending.name));
    true
}

/// The name the toast says: the unique final name when one was written, else
/// the attachment's own name.
fn shown(path: &std::path::Path, fallback: &str) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| fallback.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{Pending, failed_why, finished, local_name, progress, save};
    use crate::app::AppState;
    use booplet_ui_model::backend::{Backend, SaveMediaRequest};
    use booplet_ui_model::model::{Chat, Media, MediaSpec, Msg};
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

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

    #[test]
    fn progress_is_a_capped_percentage_or_the_bytes_so_far() {
        let pending = |received, total| Pending {
            key: "save:$1".into(),
            name: "a.pdf".into(),
            dir: PathBuf::from("/tmp"),
            part: PathBuf::from("/tmp/a.pdf.part"),
            received,
            total,
        };
        assert_eq!(pending(42, Some(100)).progress_label(), "42% of 100 B");
        assert_eq!(
            pending(100, Some(100)).percent(),
            Some(99),
            "a finished byte count is not shown as 100% before the rename"
        );
        assert_eq!(pending(1536, None).progress_label(), "2 KB");
        assert_eq!(
            pending(0, Some(0)).percent(),
            None,
            "a zero size has no percent"
        );
    }

    /// A live-looking backend that only records the save requests: the
    /// streaming itself is `ui-model`'s (tested against the mock homeserver).
    #[derive(Default)]
    struct Saver {
        requests: RefCell<Vec<SaveMediaRequest>>,
        cancelled: RefCell<Vec<String>>,
    }

    impl Backend for Saver {
        fn label(&self) -> &str {
            "save-test"
        }
        fn is_live(&self) -> bool {
            true
        }
        fn chats(&self) -> Vec<Chat> {
            Vec::new()
        }
        fn open_chat(&self, _chat_id: &str) -> Vec<Msg> {
            Vec::new()
        }
        fn request_save_media(&self, request: SaveMediaRequest) {
            self.requests.borrow_mut().push(request);
        }
        fn cancel_save(&self, key: &str) {
            self.cancelled.borrow_mut().push(key.to_owned());
        }
    }

    fn tmpdir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("booplet-nhu-save-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn state(dir: &Path) -> (AppState, Rc<Saver>) {
        let saver = Rc::new(Saver::default());
        let backend: Rc<dyn Backend> = saver.clone();
        let mut state = AppState::with_backend_for_test(backend, None);
        state.media_save_dir = Some(dir.to_path_buf());
        let mut msg = Msg::new("$file", "Maya", "flat-12-lease.pdf", false, 0);
        msg.media = Media::File;
        msg.media_spec = Some(MediaSpec {
            mxc: "mxc://example.org/lease".into(),
            encrypted: None,
            kind: Media::File,
            aspect: 0.75,
            width: 0,
            height: 0,
            duration_ms: None,
            blurhash: None,
            mimetype: Some("application/pdf".into()),
            size: Some(8),
            avatar: false,
            thumbnail: None,
        });
        state.timeline = vec![msg];
        (state, saver)
    }

    fn last_toast(state: &AppState) -> String {
        state
            .toasts
            .last()
            .map(|t| t.text.clone())
            .unwrap_or_default()
    }

    #[test]
    fn a_streamed_save_ends_as_a_unique_file_in_downloads() {
        let dir = tmpdir("round-trip");
        let (mut state, saver) = state(&dir);
        save(&mut state, "$file");
        let request = saver.requests.borrow().last().cloned().expect("a request");
        let pending = state.pending_save.as_ref().expect("a pending save");
        assert_eq!(
            pending.part, request.part,
            "the backend writes the part file"
        );
        assert!(
            pending.part.starts_with(&dir),
            "the part file is in Downloads"
        );
        assert!(
            pending
                .part
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.')),
            "a part file is hidden: {:?}",
            pending.part
        );
        assert!(last_toast(&state).starts_with("Saving flat-12-lease.pdf"));

        std::fs::write(&request.part, b"pdf bytes").expect("the download");
        progress(&mut state, &request.key, 4, Some(8));
        assert!(
            last_toast(&state).contains("50%"),
            "the toast follows the progress: {}",
            last_toast(&state)
        );
        assert!(finished(&mut state, &request.key));
        let saved = dir.join("flat-12-lease.pdf");
        assert_eq!(
            std::fs::read(&saved).ok().as_deref(),
            Some(&b"pdf bytes"[..])
        );
        assert!(
            !request.part.exists(),
            "the part file was renamed, not copied"
        );
        assert!(last_toast(&state).starts_with("Saved flat-12-lease.pdf"));
        assert!(state.pending_save.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_taken_during_the_download_gets_the_next_number() {
        let dir = tmpdir("collision");
        let (mut state, saver) = state(&dir);
        save(&mut state, "$file");
        let request = saver.requests.borrow().last().cloned().expect("a request");
        std::fs::write(&request.part, b"pdf bytes").expect("the download");
        // Somebody (another download, the user) created the name meanwhile.
        std::fs::write(dir.join("flat-12-lease.pdf"), b"theirs").expect("existing file");
        assert!(finished(&mut state, &request.key));
        assert_eq!(
            std::fs::read(dir.join("flat-12-lease.pdf")).ok().as_deref(),
            Some(&b"theirs"[..])
        );
        assert_eq!(
            std::fs::read(dir.join("flat-12-lease-1.pdf"))
                .ok()
                .as_deref(),
            Some(&b"pdf bytes"[..]),
            "the new file is numbered, the existing one untouched"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_press_cancels_the_save_and_removes_the_part_file() {
        let dir = tmpdir("cancel");
        let (mut state, saver) = state(&dir);
        save(&mut state, "$file");
        let request = saver.requests.borrow().last().cloned().expect("a request");
        std::fs::write(&request.part, b"partial").expect("a partial download");
        save(&mut state, "$file");
        assert_eq!(
            saver.cancelled.borrow().as_slice(),
            std::slice::from_ref(&request.key),
            "the backend is told to stop"
        );
        assert!(!request.part.exists(), "the partial file is gone");
        assert!(state.pending_save.is_none());
        assert!(last_toast(&state).contains("Save cancelled"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_save_removes_the_part_file_and_says_why() {
        let dir = tmpdir("failed");
        let (mut state, saver) = state(&dir);
        save(&mut state, "$file");
        let request = saver.requests.borrow().last().cloned().expect("a request");
        std::fs::write(&request.part, b"partial").expect("a partial download");
        assert!(failed_why(
            &mut state,
            &request.key,
            "the server answered 500"
        ));
        assert!(!request.part.exists());
        assert!(state.pending_save.is_none());
        assert_eq!(
            last_toast(&state),
            "Could not save flat-12-lease.pdf: the server answered 500"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_report_for_another_save_is_ignored() {
        let dir = tmpdir("other-key");
        let (mut state, saver) = state(&dir);
        save(&mut state, "$file");
        let request = saver.requests.borrow().last().cloned().expect("a request");
        progress(&mut state, "save:$other", 3, Some(8));
        assert!(!finished(&mut state, "save:$other"));
        assert!(!failed_why(&mut state, "save:$other", "no"));
        let pending = state.pending_save.as_ref().expect("still pending");
        assert_eq!(pending.received, 0, "a foreign key cannot move this save");
        assert!(
            !state
                .toasts
                .iter()
                .any(|t| t.text.starts_with("Could not save"))
        );
        let _ = std::fs::remove_file(&request.part);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
