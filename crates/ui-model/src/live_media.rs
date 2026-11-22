//! Fetching timeline media and avatars through matrix-sdk's media cache.
//!
//! Converged from the retired GTK app's `MediaSpec::fetch` / `fetch_full`, so a
//! request matches what that client fetched for the same event. It is
//! read-only: `get_media_content` downloads and decrypts; there is no upload or
//! send path here.
//!
//! The *returned bytes are still encoded* (JPEG, PNG, WebP, GIF, HEIC). Rune's
//! `ImageCache::load` decodes and builds mips on a worker thread, so this crate
//! does not re-encode (the GTK app had to re-encode to PNG because its GDK
//! loader had no JPEG module on the target host — a toolkit problem, not a data
//! problem).

use anyhow::{Context, Result};
use matrix_sdk::Client;
use matrix_sdk::ruma::events::room::{EncryptedFile, MediaSource};
use matrix_sdk::ruma::{OwnedMxcUri, UInt};
use matrix_sdk_base::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};

use crate::model::{EncryptedFile as EncryptedFileJson, MediaSpec, MediaThumb};

/// What to ask the homeserver for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fetch {
    /// A server-side thumbnail at a display size (smaller, cached server-side).
    Thumbnail,
    /// A small strip/thumbnail texture: if the thumbnail endpoint refuses it,
    /// this is a failure, never a full-file fallback. A lightbox strip cell can
    /// keep its blurhash; downloading a dozen originals for a row of 112 px
    /// thumbs would be exactly the RSS/network cost the media budget exists to
    /// stop. (The viewer's own full-size request is separate and falls back only
    /// as the timeline does.)
    ThumbnailOnly,
    /// The original file (decrypted), for playback and download.
    File,
}

impl Fetch {
    /// Whether a failed thumbnail may fall back to the original file. Only the
    /// timeline's bubble request does: it paints a picture the reader is looking
    /// at. A strip thumb has the blurhash, and `File` is the original already.
    pub fn allows_full_fallback(self, spec: &MediaSpec) -> bool {
        self == Fetch::Thumbnail && may_fall_back(spec)
    }
}

/// `JPEG`/`PNG`/`GIF`/`WEBP`/`HEIC`/`AVIF`/`other` from the first bytes, for
/// logs. A container we do not name here is also one Rune may not decode, so
/// the trace says *what* arrived (a gzipped Lottie, a ZIP, JSON) instead of
/// calling every unreadable sticker "other".
pub fn sniff_image(bytes: &[u8]) -> &'static str {
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => "jpeg",
        [0x89, b'P', b'N', b'G', ..] => "png",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "webp",
        // ISO-BMFF: the major brand at 8..12 tells HEIF from AVIF from MP4.
        [
            0,
            0,
            0,
            _,
            b'f',
            b't',
            b'y',
            b'p',
            b'a',
            b'v',
            b'i',
            b'f',
            ..,
        ] => "avif",
        [0, 0, 0, _, b'f', b't', b'y', b'p', b'h', b'e', b'i', ..] => "heif",
        [
            0,
            0,
            0,
            _,
            b'f',
            b't',
            b'y',
            b'p',
            b'm',
            b'i',
            b'f',
            b'1',
            ..,
        ] => "heif",
        [0, 0, 0, _, b'f', b't', b'y', b'p', ..] => "mp4",
        [0x1F, 0x8B, ..] => "gzip",
        [b'P', b'K', 0x03, 0x04, ..] => "zip",
        [b'<', ..] | [b' ', b'<', ..] => "svg",
        [b'{', ..] | [b'[', ..] => "json",
        [] => "empty",
        _ => "other",
    }
}

/// Pixel size to request for `px` display points: avatars are square crops;
/// attachments keep their aspect ratio.
pub fn thumbnail_size(px: u32, aspect: f32, avatar: bool) -> (u32, u32) {
    let width = px.clamp(16, 4096);
    let height = if avatar {
        width
    } else {
        ((width as f32 * aspect.clamp(0.2, 2.5)) as u32).clamp(16, 4096)
    };
    (width, height)
}

/// Above this many bytes, a failed thumbnail request does not fall back to the
/// original file. A bridged iPhone HEIC once cost 87 MB per bubble because the
/// thumbnail endpoint refused it: the labelled placeholder is the better answer
/// for a file that large.
pub const MAX_FULL_FALLBACK_BYTES: u64 = 12 * 1024 * 1024;

/// Whether a failed thumbnail may fall back to the original file: a timeline
/// attachment whose known size is within [`MAX_FULL_FALLBACK_BYTES`]. An avatar
/// has no fallback (the initials are the right placeholder) and an oversized
/// file keeps its placeholder instead of downloading tens of megabytes.
pub fn may_fall_back(spec: &MediaSpec) -> bool {
    !spec.avatar
        && spec
            .size
            .is_none_or(|bytes| bytes <= MAX_FULL_FALLBACK_BYTES)
}

fn source(mxc: &str, encrypted: Option<&EncryptedFileJson>) -> Result<MediaSource> {
    match encrypted {
        Some(file) => {
            let parsed = serde_json::from_value::<EncryptedFile>(file.json.clone())
                .context("parsing encrypted media")?;
            Ok(MediaSource::Encrypted(Box::new(parsed)))
        }
        None => Ok(MediaSource::Plain(OwnedMxcUri::from(mxc.to_owned()))),
    }
}

/// Fetch a spec at `px` display points. On a thumbnail failure the original
/// file is fetched instead: some Beeper/hungryserv endpoints refuse thumbnail
/// requests for images without a stored thumbnail.
pub async fn fetch(client: &Client, spec: &MediaSpec, px: u32, mode: Fetch) -> Result<Vec<u8>> {
    let media_source = source(&spec.mxc, spec.encrypted.as_ref())?;
    match mode {
        Fetch::File => {
            let params = MediaRequestParameters {
                source: media_source,
                format: MediaFormat::File,
            };
            client
                .media()
                .get_media_content(&params, true)
                .await
                .context("fetching media file")
        }
        Fetch::Thumbnail | Fetch::ThumbnailOnly => {
            let (width, height) = thumbnail_size(px, spec.aspect, spec.avatar);
            let method = if spec.avatar {
                matrix_sdk::ruma::api::client::media::get_content_thumbnail::v3::Method::Crop
            } else {
                matrix_sdk::ruma::api::client::media::get_content_thumbnail::v3::Method::Scale
            };
            let settings =
                MediaThumbnailSettings::with_method(method, UInt::from(width), UInt::from(height));
            let params = MediaRequestParameters {
                source: media_source,
                format: MediaFormat::Thumbnail(settings),
            };
            match client.media().get_media_content(&params, true).await {
                Ok(bytes) => Ok(bytes),
                Err(first) if mode.allows_full_fallback(spec) => {
                    tracing::debug!(%first, "media thumbnail failed; fetching the original");
                    let full = MediaRequestParameters {
                        source: source(&spec.mxc, spec.encrypted.as_ref())?,
                        format: MediaFormat::File,
                    };
                    client
                        .media()
                        .get_media_content(&full, true)
                        .await
                        .context("fetching media (full file after thumbnail failure)")
                }
                Err(first) => Err(first).context("fetching media thumbnail"),
            }
        }
    }
}

/// Fetch the smaller stored copy (`info.thumbnail_url` / `thumbnail_file`), if
/// the event has one. Used for the first paint before the full image is needed.
pub async fn fetch_stored_thumbnail(
    client: &Client,
    thumb: &MediaThumb,
    px: u32,
) -> Result<Vec<u8>> {
    let (width, height) = thumbnail_size(px, thumb.aspect(), false);
    let params = MediaRequestParameters {
        source: source(&thumb.mxc, thumb.encrypted.as_ref())?,
        format: MediaFormat::Thumbnail(MediaThumbnailSettings::with_method(
            matrix_sdk::ruma::api::client::media::get_content_thumbnail::v3::Method::Scale,
            UInt::from(width),
            UInt::from(height),
        )),
    };
    client
        .media()
        .get_media_content(&params, true)
        .await
        .context("fetching the stored media thumbnail")
}

impl MediaThumb {
    /// Height / width, or a 4:3 fallback when the event omitted the size.
    pub fn aspect(&self) -> f32 {
        if self.width > 0 && self.height > 0 {
            (self.height as f32 / self.width as f32).clamp(0.2, 2.5)
        } else {
            0.75
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_requests_respect_aspect_and_avatar_crops() {
        assert_eq!(thumbnail_size(360, 4.0 / 3.0, false), (360, 480));
        assert_eq!(thumbnail_size(32, 0.1, true), (32, 32));
        assert_eq!(thumbnail_size(0, 0.75, false), (16, 16));
        // A hostile event cannot ask for an outsized height: the aspect is
        // clamped before the multiply.
        assert_eq!(thumbnail_size(10_000, 0.01, false), (4096, 819));
    }

    #[test]
    fn an_oversized_original_is_not_downloaded_after_a_thumbnail_failure() {
        let mut spec = MediaSpec::avatar("mxc://beeper.com/a");
        spec.avatar = false;
        spec.size = Some(87 * 1024 * 1024);
        assert!(!may_fall_back(&spec), "an 87 MB HEIC keeps its placeholder");
        assert!(!Fetch::Thumbnail.allows_full_fallback(&spec));
        assert!(!Fetch::ThumbnailOnly.allows_full_fallback(&spec));
        assert!(!Fetch::File.allows_full_fallback(&spec));
        spec.size = Some(400 * 1024);
        assert!(may_fall_back(&spec), "a normal photo falls back");
        assert!(
            Fetch::Thumbnail.allows_full_fallback(&spec),
            "the timeline bubble still falls back"
        );
        assert!(
            !Fetch::ThumbnailOnly.allows_full_fallback(&spec),
            "a filmstrip thumb never downloads the original"
        );
        spec.size = None;
        assert!(may_fall_back(&spec), "an unknown size still tries once");
        spec.avatar = true;
        spec.size = Some(1024);
        assert!(!may_fall_back(&spec), "avatars never fetch the full file");
    }

    #[test]
    fn an_encrypted_avatar_builds_an_encrypted_media_source() {
        // The verbatim `avatar_file` shape Beeper sends (`EncryptedFileInfo`:
        // an `EncryptedFile` plus its own `url`) must deserialise into the SDK's
        // `EncryptedFile`, or an avatar would fetch as ciphertext.
        let avatar = crate::model::Avatar::encrypted(
            "mxc://beeper.com/avatar",
            serde_json::json!({
                "url": "mxc://beeper.com/avatar",
                "key": {
                    "kty": "oct",
                    "key_ops": ["encrypt", "decrypt"],
                    "alg": "A256CTR",
                    "k": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                    "ext": true
                },
                "iv": "AAAAAAAAAAAAAAAAAAAAAA==",
                "hashes": { "sha256": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=" },
                "v": "v2"
            }),
        );
        let spec = avatar.spec();
        let media = source(&spec.mxc, spec.encrypted.as_ref()).expect("media source");
        assert!(
            matches!(media, MediaSource::Encrypted(_)),
            "an avatar_file is fetched with its key, not as a plain mxc"
        );
    }

    #[test]
    fn image_signatures_are_recognised() {
        assert_eq!(sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]), "jpeg");
        assert_eq!(sniff_image(b"\x89PNG\r\n\x1a\n"), "png");
        assert_eq!(sniff_image(b"GIF89a"), "gif");
        assert_eq!(
            sniff_image(&[b'R', b'I', b'F', b'F', 0, 0, 0, 0, b'W', b'E', b'B', b'P']),
            "webp"
        );
        assert_eq!(
            sniff_image(b"\0\0\0\x18ftypheic\0\0\0\0mif1"),
            "heif",
            "a HEIC still"
        );
        assert_eq!(
            sniff_image(b"\0\0\0\x18ftypavif\0\0\0\0mif1"),
            "avif",
            "an AVIF still (Rune needs the avif feature for its pixels)"
        );
        assert_eq!(sniff_image(b"\0\0\0\x18ftypmp42"), "mp4");
        assert_eq!(sniff_image(&[0x1F, 0x8B, 0x08]), "gzip");
        assert_eq!(sniff_image(b"PK\x03\x04"), "zip");
        assert_eq!(sniff_image(b"{\"v\":\"5.5.7\"}"), "json");
        assert_eq!(sniff_image(b"<svg xmlns"), "svg");
        assert_eq!(sniff_image(&[]), "empty");
        assert_eq!(sniff_image(&[1, 2, 3]), "other");
    }
}
