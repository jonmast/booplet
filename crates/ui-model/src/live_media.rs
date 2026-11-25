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

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use matrix_sdk::Client;
use matrix_sdk::ruma::events::room::{EncryptedFile, MediaSource};
use matrix_sdk::ruma::{OwnedMxcUri, UInt};
use matrix_sdk_base::crypto::{AttachmentDecryptor, MediaEncryptionInfo};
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

// ---------------------------------------------------------------------------
// Streamed originals (booplet-nhu)
// ---------------------------------------------------------------------------
//
// matrix-sdk 0.19.1 has no streaming download: `Media::get_media_content`
// (`matrix-sdk-0.19.1/src/media.rs`) and the `MediaFetcher` trait behind it
// return `Vec<u8>`, and `Media::get_media_file` calls `get_media_content` first,
// so it buffers the same way. A file attachment can be hundreds of megabytes,
// and the live RSS budget is 250 MB, so Save streams instead:
//
// 1. one plain HTTP GET through the SDK's own `reqwest::Client` (so proxy,
//    TLS and auth configuration are the app's), read with `Response::chunk()`;
// 2. an encrypted attachment's ciphertext goes to a second part file, and
//    `matrix_sdk::crypto::AttachmentDecryptor` — a `std::io::Read` wrapper —
//    decrypts it file-to-file in bounded chunks, verifying the SHA-256 the
//    event carries as it reaches the end.
//
// Memory cost is one [`SAVE_CHUNK`] buffer plus the network client's own small
// read buffer, whatever the file's size.

/// The buffer a streamed save reads and writes at a time. Also the decrypt
/// chunk, so the peak RSS of a save does not depend on the file.
pub const SAVE_CHUNK: usize = 64 * 1024;

/// How much has to arrive before another progress event is worth sending.
/// Downloads report a few times a second; a 10 MB file is not spam.
const SAVE_REPORT_EVERY: u64 = 256 * 1024;

/// A save longer than this is treated as a dead connection. It is a *total*
/// timeout: matrix-sdk's own client carries a 30 s default, which no large file
/// survives, and the SDK's media fetch overrides it with "no timeout". An hour
/// is generous for a phone-side bridge and still ends a hung socket.
const SAVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Delete the part files of a streamed save unless it finished. It is a `Drop`
/// guard so an aborted task (cancel, app quit) removes its partial download
/// too, not only an error path that runs.
struct Cleanup {
    paths: Vec<PathBuf>,
    armed: bool,
}

impl Cleanup {
    fn new(paths: Vec<PathBuf>) -> Cleanup {
        Cleanup { paths, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if self.armed {
            for path in &self.paths {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Where an encrypted original's ciphertext is written: next to the plaintext
/// part file, so one save is one directory entry at a time.
fn cipher_path(part: &Path) -> PathBuf {
    let mut name = part.as_os_str().to_os_string();
    name.push(".enc");
    PathBuf::from(name)
}

/// The media endpoint for `mxc`. `authenticated` picks the spec's v1
/// authenticated route; the v3 route is the pre-v1.11 fallback the SDK also
/// uses. The homeserver may live under a path prefix, so the segments are
/// appended rather than replacing the path.
fn media_url(client: &Client, mxc: &str, authenticated: bool) -> Result<String> {
    let uri = OwnedMxcUri::from(mxc.to_owned());
    let server = uri
        .server_name()
        .map_err(|_| anyhow::anyhow!("not an mxc uri: {mxc}"))?;
    let id = uri
        .media_id()
        .map_err(|_| anyhow::anyhow!("not an mxc uri: {mxc}"))?;
    let mut url = client.homeserver();
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| anyhow::anyhow!("the homeserver URL cannot take a path"))?;
        segments.pop_if_empty();
        if authenticated {
            segments.extend(["_matrix", "client", "v1", "media", "download"]);
        } else {
            segments.extend(["_matrix", "media", "v3", "download"]);
        }
        segments.push(server.as_str()).push(id);
    }
    Ok(url.to_string())
}

/// Stream one original into `part`, decrypting it when the event says it is an
/// encrypted attachment. Returns the bytes written to `part` (the plaintext
/// length). `progress` is called with the bytes received and the total when it
/// is known (throttled to [`SAVE_REPORT_EVERY`]).
///
/// On failure the part files are removed before the error is returned; the
/// caller only has to stop at the error.
pub async fn stream_original(
    client: &Client,
    spec: &MediaSpec,
    part: &Path,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<u64> {
    let encrypted = spec
        .encrypted
        .as_ref()
        .map(|file| {
            serde_json::from_value::<EncryptedFile>(file.json.clone())
                .context("parsing encrypted media")
        })
        .transpose()?;
    let mxc = encrypted
        .as_ref()
        .map_or(spec.mxc.as_str(), |file| file.url.as_str())
        .to_owned();
    let cipher = cipher_path(part);
    let plain = part.to_path_buf();
    // The plaintext part exists only after decryption, so the guard removes
    // both names: on a plain download only `plain` was ever created.
    let mut cleanup = Cleanup::new(if encrypted.is_some() {
        vec![cipher, plain.clone()]
    } else {
        vec![plain.clone()]
    });

    let total = spec.size.filter(|bytes| *bytes > 0);
    let dest = if encrypted.is_some() {
        cipher_path(part)
    } else {
        plain.clone()
    };
    let mut last_report = 0u64;
    let received = download_to(client, &mxc, &dest, total, &mut |received, total| {
        if received.saturating_sub(last_report) >= SAVE_REPORT_EVERY {
            last_report = received;
            progress(received, total);
        }
    })
    .await?;

    if let Some(file) = encrypted {
        let cipher = cipher_path(part);
        let from = cipher.clone();
        let out = plain.clone();
        tokio::task::spawn_blocking(move || decrypt_into(&from, &out, file))
            .await
            .context("the decryption task failed")??;
        let _ = std::fs::remove_file(&cipher);
    }
    cleanup.disarm();
    Ok(received)
}

/// Download `mxc` into `dest`, reporting progress as chunks land.
async fn download_to(
    client: &Client,
    mxc: &str,
    dest: &Path,
    total: Option<u64>,
    progress: &mut impl FnMut(u64, Option<u64>),
) -> Result<u64> {
    let token = client
        .access_token()
        .context("a media download needs a signed-in client")?;
    let http = client.http_client();
    let mut response = send_get(http, &media_url(client, mxc, true)?, Some(&token)).await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        // A homeserver from before authenticated media: the SDK falls back the
        // same way when `/versions` says v1 is missing.
        response = send_get(http, &media_url(client, mxc, false)?, None).await?;
    }
    let status = response.status();
    if !status.is_success() {
        anyhow::bail!("the server answered {status}");
    }
    write_response(response, dest, total, progress).await
}

/// Write a response body to `dest` as it arrives, never accumulating it. Each
/// network chunk is written and reported before the next is read, so the peak
/// buffer is the client's own read buffer rather than the file's size.
async fn write_response(
    mut response: reqwest::Response,
    dest: &Path,
    total: Option<u64>,
    progress: &mut impl FnMut(u64, Option<u64>),
) -> Result<u64> {
    let total = response.content_length().or(total);
    if let Some(total) = total {
        progress(0, Some(total));
    }
    let mut file = tokio::fs::File::create(dest)
        .await
        .with_context(|| format!("creating {}", dest.display()))?;
    let mut received = 0u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .context("reading the media response")?
    {
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
            .await
            .context("writing the download")?;
        // Hand the chunk to the OS before reporting it: the progress line then
        // describes bytes that exist on disk, and a killed app leaves a part
        // file whose size matches what it last said.
        tokio::io::AsyncWriteExt::flush(&mut file)
            .await
            .context("flushing the download")?;
        received += chunk.len() as u64;
        progress(received, total);
    }
    tokio::io::AsyncWriteExt::flush(&mut file)
        .await
        .context("flushing the download")?;
    tokio::io::AsyncWriteExt::shutdown(&mut file)
        .await
        .context("closing the download")?;
    Ok(received)
}

/// One GET with the app's own HTTP client and a download-sized timeout.
async fn send_get(
    http: &reqwest::Client,
    url: &str,
    token: Option<&str>,
) -> Result<reqwest::Response> {
    let mut request = http.get(url).timeout(SAVE_TIMEOUT);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    request.send().await.context("starting the media download")
}

/// Decrypt `cipher` into `out` in [`SAVE_CHUNK`] pieces. The decryptor verifies
/// the event's SHA-256 as it reaches the end, so a corrupted download is an
/// error, not a file that opens as garbage.
fn decrypt_into(cipher: &Path, out: &Path, file: EncryptedFile) -> Result<()> {
    use std::io::{BufReader, Read, Write};

    let info: MediaEncryptionInfo = file.into();
    let input = std::fs::File::open(cipher).context("opening the ciphertext")?;
    let mut input = BufReader::new(input);
    let mut decryptor = AttachmentDecryptor::new(&mut input, info)
        .map_err(|e| anyhow::anyhow!("the attachment key is unusable: {e}"))?;
    let output = std::fs::File::create(out).context("creating the decrypted file")?;
    let mut output = std::io::BufWriter::new(output);
    let mut buf = vec![0u8; SAVE_CHUNK];
    loop {
        let read = decryptor
            .read(&mut buf)
            .context("decrypting the attachment")?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buf[..read])
            .context("writing the decrypted file")?;
    }
    output.flush().context("flushing the decrypted file")?;
    output
        .get_ref()
        .sync_all()
        .context("syncing the decrypted file")?;
    Ok(())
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

    /// booplet-nhu: a save must never hold the file in memory. A local server
    /// sends 8 MiB in 64 KiB pieces; every progress report has to describe
    /// bytes that are already on disk, which is only true when each chunk is
    /// written before the next is read.
    #[tokio::test]
    async fn a_large_download_is_written_chunk_by_chunk() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        const CHUNK: usize = 64 * 1024;
        const CHUNKS: usize = 128;
        let total = (CHUNK * CHUNKS) as u64;
        let dir = std::env::temp_dir().join(format!("booplet-nhu-stream-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let dest = dir.join("large.bin.part");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("loopback listener");
        let addr = listener.local_addr().expect("listener address");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("one connection");
            let mut head = [0u8; 2048];
            let _ = socket.read(&mut head).await;
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\n\
                         Content-Type: application/octet-stream\r\n\
                         Connection: close\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await
                .expect("response head");
            let block = vec![0x5a_u8; CHUNK];
            for _ in 0..CHUNKS {
                socket.write_all(&block).await.expect("a chunk");
                socket.flush().await.expect("flush");
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        });

        let response = reqwest::Client::new()
            .get(format!("http://{addr}/file"))
            .send()
            .await
            .expect("a response");
        let mut reports = Vec::new();
        let written = write_response(response, &dest, Some(total), &mut |received, total| {
            let on_disk = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
            reports.push((received, total, on_disk));
        })
        .await
        .expect("the body is written");
        server.await.expect("the server task finishes");

        assert_eq!(written, total);
        assert_eq!(std::fs::metadata(&dest).map(|m| m.len()).ok(), Some(total));
        assert!(
            reports.len() > 1,
            "progress arrives while the body is still arriving: {} reports",
            reports.len()
        );
        assert_eq!(reports.first().map(|r| r.1), Some(Some(total)));
        for (i, (received, _, on_disk)) in reports.iter().enumerate() {
            assert_eq!(
                received, on_disk,
                "report {i} says {received} bytes but {on_disk} are on disk"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
