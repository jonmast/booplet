//! File picking, behind a seam so a test can never reach a desktop portal.
//!
//! The QA incident that shaped this module: a headless run constructed the real
//! file dialog, D-Bus-activated `xdg-desktop-portal` through the inherited
//! `XDG_RUNTIME_DIR`/`WAYLAND_DISPLAY`, and a window popped up on the
//! developer's desktop — repeatedly. Nothing in a test may do that again.
//!
//! So the app holds a [`picker::FilePicker`] trait object:
//!
//! * [`picker::SystemPicker`] is the real one: `zenity --file-selection` (or
//!   `kdialog`), a plain subprocess with no new crate dependency and no
//!   `ashpd`/portal activation of our own. It exists only in the binary's
//!   constructor, and it *panics* if it is ever built or run under the test
//!   harness (`cfg!(test)`, or [`picker::note_test_harness`]).
//! * [`picker::FakePicker`] returns queued fixture paths. Every test, fixture
//!   and headless scene gets it, so staging is deterministic and local.
//!
//! The picker only ever produces a [`PickedFile`]: a path, its display name and
//! its size. Reading the bytes and the size-budget check are the app's job.

pub mod picker;

pub use picker::{FakePicker, FilePicker, PickKind, PickedFile, SystemPicker};

use std::path::Path;

/// The kind of file a picker is asked for, which decides its filters.
pub use picker::PickKind as Kind;

/// The largest upload the mock server advertises when a backend does not say.
///
/// A real Matrix homeserver reports `m.upload.size` in `GET /media/config`; the
/// live adapter fetches it before uploading. The mock and the UI's staging gate
/// use this same default, so "too large" is decided before a byte leaves.
pub const DEFAULT_MAX_UPLOAD: u64 = beeper_lite_ui_model::backend::DEFAULT_MAX_UPLOAD;

/// A human size for the staged row: bytes, then kB/MB with one decimal.
pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    let n = bytes as f64;
    if n < KB {
        format!("{bytes} B")
    } else if n < MB {
        format!("{:.1} kB", n / KB)
    } else {
        format!("{:.1} MB", n / MB)
    }
}

/// The file extension, lowercased, without the dot.
pub fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
}

/// Whether a path looks like an image the picker staged as a photo.
pub fn is_image_path(path: &Path) -> bool {
    matches!(
        extension(path).as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "heic" | "heif" | "avif")
    )
}

/// Whether a path is an audio file the picker staged as a voice note.
pub fn is_voice_path(path: &Path) -> bool {
    matches!(
        extension(path).as_deref(),
        Some("ogg" | "oga" | "opus" | "mp3" | "m4a" | "aac" | "wav" | "flac" | "webm")
    )
}

/// A MIME type for an upload, from the file name where it is known.
pub fn mime_for(name: &str) -> &'static str {
    match extension(Path::new(name)).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("heic") => "image/heic",
        Some("heif") => "image/heif",
        Some("avif") => "image/avif",
        Some("ogg" | "oga" | "opus") => "audio/ogg",
        Some("mp3") => "audio/mpeg",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("webm") => "audio/webm",
        Some("pdf") => "application/pdf",
        Some("txt") => "text/plain",
        Some("md") => "text/markdown",
        Some("json") => "application/json",
        Some("zip") => "application/zip",
        Some("mp4") => "video/mp4",
        Some("mov") => "video/quicktime",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn sizes_read_as_a_person_would_say_them() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(999), "999 B");
        assert_eq!(format_size(1536), "1.5 kB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn a_kind_comes_from_the_extension() {
        assert!(is_image_path(&PathBuf::from("roof.HEIC")));
        assert!(!is_image_path(&PathBuf::from("notes.pdf")));
        assert!(is_voice_path(&PathBuf::from("memo.ogg")));
        assert_eq!(mime_for("photo.webp"), "image/webp");
        assert_eq!(mime_for("notes.pdf"), "application/pdf");
        assert_eq!(mime_for("mystery"), "application/octet-stream");
    }
}
