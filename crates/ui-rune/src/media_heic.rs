//! HEIC/HEIF stills in the viewer.
//!
//! The container probe and the optional libheif decoder live in
//! [`crate::timeline_heic`]; this is the *consumer* the port was missing. A blob
//! that is a HEIF still is decoded here first (feature `heic`), and only then
//! handed to Rune's image cache as RGBA — Rune's decoder has no HEVC path, so
//! without this a HEIC looked like a corrupt JPEG.
//!
//! Without the feature the answer is [`Still::Unsupported`], and the lightbox
//! says so next to the reserved placeholder instead of pretending the file is
//! broken. Nothing here needs a display, a session or the network.

use crate::timeline_heic::{self, Decoded};

/// What a blob turned out to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Still {
    /// Decoded pixels, ready for `ImageCache::rgba`.
    Pixels {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    /// A HEIC/HEIF still, but this build has no decoder (`--features heic`).
    Unsupported,
    /// The decoder is compiled in and refused these bytes.
    Failed(String),
}

/// Inspect a blob: `None` when it is not a HEIF still at all (so the caller uses
/// its normal decode path), otherwise what this build could make of it.
pub fn still(bytes: &[u8]) -> Option<Still> {
    if !timeline_heic::is_heif(bytes) {
        return None;
    }
    match timeline_heic::decode(bytes) {
        Ok(Decoded::Rgba(rgba)) => Some(Still::Pixels {
            width: rgba.width,
            height: rgba.height,
            rgba: rgba.pixels,
        }),
        Ok(Decoded::Unsupported) => Some(Still::Unsupported),
        Ok(Decoded::NotHeif) => None,
        Err(why) => Some(Still::Failed(why.to_string())),
    }
}

/// The line the lightbox shows under a HEIC still, or `None` when the pixels are
/// there (a decoded picture needs no explanation).
pub fn note(still: &Still) -> Option<String> {
    match still {
        Still::Pixels { .. } => None,
        Still::Unsupported => {
            Some("HEIC still — this build has no decoder (run with --features heic)".to_string())
        }
        Still::Failed(why) => Some(format!("HEIC still could not be decoded: {why}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        include_bytes!("../tests/fixtures/tiny.heic").to_vec()
    }

    #[test]
    fn a_heif_blob_is_recognised_before_rune_sees_it() {
        assert!(matches!(still(&fixture()), Some(_)), "a HEIC is claimed");
        assert_eq!(still(b"\x89PNG\r\n\x1a\n...."), None, "a PNG is not");
        assert_eq!(still(b""), None);
    }

    #[test]
    fn without_the_feature_the_answer_is_honest() {
        if cfg!(feature = "heic") {
            return;
        }
        let still = still(&fixture()).expect("a heif still");
        assert_eq!(still, Still::Unsupported);
        let note = note(&still).unwrap_or_default();
        assert!(note.contains("HEIC"), "{note}");
        assert!(note.contains("heic"), "the note names the feature: {note}");
    }

    #[cfg(feature = "heic")]
    #[test]
    fn with_the_feature_the_fixture_becomes_pixels() {
        let still = still(&fixture()).expect("a heif still");
        let Still::Pixels {
            width,
            height,
            rgba,
        } = still
        else {
            panic!("expected pixels, got {still:?}");
        };
        assert_eq!((width, height), (24, 16));
        assert_eq!(rgba.len(), 24 * 16 * 4);
        assert_eq!(
            note(&Still::Pixels {
                width,
                height,
                rgba
            }),
            None
        );
    }
}
