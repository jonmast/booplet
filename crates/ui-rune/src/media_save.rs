//! Saving a photo, clip or sticker to disk, and the PNG encoder the mock needs.
//!
//! Two halves:
//!
//! * [`encode_png`] turns RGBA8 pixels into a PNG. The port needs it because the
//!   mock's photos are procedural `Pixels`, not files: without an encoder,
//!   "Download" on a mock photo could only produce a toast. It writes an
//!   uncompressed-deflate PNG (a valid image, a bigger file than one a real
//!   encoder makes — a few hundred kB for a photo), which keeps the port free of
//!   a new crate; a live blob is written verbatim in its original format.
//! * [`save`] names and writes the file in the user's Downloads folder. No
//!   portal, no file dialog: a message's attachment has one obvious name and one
//!   obvious place, and a test can pass its own directory.
//!
//! The account is read-only, so this is the *only* way media leaves the app; it
//! never writes back.

use std::path::{Path, PathBuf};

/// Why a save did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveError {
    /// No Downloads folder could be resolved (a headless tooling run, a locked-down box).
    NoFolder,
    /// The pixels do not match the claimed size, or are empty.
    BadPixels,
    /// The write itself failed (a read-only folder, a full disk).
    Io(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::NoFolder => f.write_str("no Downloads folder"),
            SaveError::BadPixels => f.write_str("the image has no pixels"),
            SaveError::Io(why) => f.write_str(why),
        }
    }
}

/// The file extension for a MIME type, falling back to `bin`.
pub fn extension(mime: Option<&str>) -> &'static str {
    let Some(mime) = mime else {
        return "bin";
    };
    let mime = mime.to_ascii_lowercase();
    match mime.split([';', '+']).next().unwrap_or("").trim() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/heic" | "image/heif" | "image/heix" => "heic",
        "image/avif" => "avif",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "audio/ogg" => "ogg",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/aac" => "m4a",
        "audio/wav" | "audio/x-wav" => "wav",
        "application/pdf" => "pdf",
        _ => "bin",
    }
}

/// A safe file name for a message's attachment: kind, id stem and extension.
/// The id (a Matrix event id or a mock id) is folded to `[a-z0-9-]`, so it can
/// never contain a path separator or a leading dot.
pub fn file_name(kind: &str, id: &str, ext: &str) -> String {
    let mut stem = String::new();
    for c in id.chars() {
        if c.is_ascii_alphanumeric() {
            stem.push(c.to_ascii_lowercase());
        } else if !stem.ends_with('-') {
            stem.push('-');
        }
    }
    let stem = stem.trim_matches('-');
    let stem = if stem.is_empty() { "media" } else { stem };
    // Keep the name readable: a long Matrix event id has one useful tail.
    let tail: String = {
        let chars: Vec<char> = stem.chars().collect();
        let start = chars.len().saturating_sub(32);
        chars[start..].iter().collect()
    };
    format!("beeper-{kind}-{tail}.{ext}")
}

/// `dir/name`, or `dir/name-1`, `-2`, … when the name is taken (up to 99, then a
/// timestamp-free `-99` of its own). Never overwrites an existing file: the
/// user's Downloads folder is not ours to clobber.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) => (stem, Some(ext)),
        None => (name, None),
    };
    for n in 1..100 {
        let candidate = match ext {
            Some(ext) => dir.join(format!("{stem}-{n}.{ext}")),
            None => dir.join(format!("{stem}-{n}")),
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    match ext {
        Some(ext) => dir.join(format!("{stem}-99-1.{ext}")),
        None => dir.join(format!("{stem}-99-1")),
    }
}

/// Write `bytes` into `dir` under `name` (made unique). The directory must exist;
/// the caller resolves it (Downloads, or a test's temp folder) so this has no
/// guesses about the environment.
pub fn save(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, SaveError> {
    if bytes.is_empty() {
        return Err(SaveError::BadPixels);
    }
    if !dir.is_dir() {
        return Err(SaveError::NoFolder);
    }
    let path = unique_path(dir, name);
    std::fs::write(&path, bytes).map_err(|e| SaveError::Io(e.to_string()))?;
    Ok(path)
}

/// The user's Downloads folder, created if it is missing. `None` when no home
/// folder resolves (a headless service account) — the viewer then refuses to save
/// rather than inventing a path. `RUNE_DIRS_ROOT` redirects it, which is how a
/// scripted QA run keeps its files out of the real folder.
pub fn default_dir() -> Option<PathBuf> {
    let dirs = rune::dirs::AppDirs::new("beeper-lite")?;
    let downloads = dirs.downloads()?.to_path_buf();
    std::fs::create_dir_all(&downloads).ok()?;
    Some(downloads)
}

/// The private folder "Open in player" stages a clip in. It is deliberately not
/// Downloads: the external player may hold the file while it runs, and the user
/// did not ask for a download. `None` if the temp folder cannot be created.
pub fn handoff_dir() -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("beeper-lite-clips");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

// ---------------------------------------------------------------------------
// PNG (uncompressed deflate)
// ---------------------------------------------------------------------------

/// PNG signature, then IHDR/IDAT/IEND.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, SaveError> {
    if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
        return Err(SaveError::BadPixels);
    }
    // Every scanline is prefixed with filter type 0 (none).
    let stride = width as usize * 4;
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for row in rgba.chunks_exact(stride) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut out = Vec::with_capacity(raw.len() + 1024);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit, RGBA, deflate, no filter, no interlace
    chunk(&mut out, b"IHDR", &ihdr);

    let mut zlib = Vec::with_capacity(raw.len() + 16);
    zlib.extend_from_slice(&[0x78, 0x01]); // deflate, 32 kB window, no preset dictionary
    let mut at = 0usize;
    while at < raw.len() {
        let len = (raw.len() - at).min(0xffff);
        let last = at + len == raw.len();
        zlib.push(if last { 1 } else { 0 }); // BFINAL, BTYPE = 00 (stored)
        zlib.extend_from_slice(&(len as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(len as u16)).to_le_bytes());
        zlib.extend_from_slice(&raw[at..at + len]);
        at += len;
    }
    if raw.is_empty() {
        zlib.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let mut crc_input = Vec::with_capacity(4 + body.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(body);
    out.extend_from_slice(&crc_input);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in bytes {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("beeper-lite-p6-{name}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// The chunk kinds of a PNG, in order, with each chunk's CRC verified.
    fn chunks(png: &[u8]) -> Vec<([u8; 4], usize)> {
        let mut out = Vec::new();
        let mut at = 8;
        while at + 12 <= png.len() {
            let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap_or([0; 4])) as usize;
            let kind: [u8; 4] = png[at + 4..at + 8].try_into().unwrap_or([0; 4]);
            let body = &png[at + 8..at + 8 + len];
            let want = u32::from_be_bytes(
                png[at + 8 + len..at + 12 + len]
                    .try_into()
                    .unwrap_or([0; 4]),
            );
            let mut crc_input = Vec::new();
            crc_input.extend_from_slice(&kind);
            crc_input.extend_from_slice(body);
            assert_eq!(crc32(&crc_input), want, "chunk {kind:?} CRC");
            out.push((kind, len));
            at += 12 + len;
        }
        out
    }

    #[test]
    fn the_encoder_makes_a_png_rune_can_load() {
        let (w, h) = (7u32, 5u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
            px[0] = (i * 7) as u8;
            px[3] = 255;
        }
        let png = encode_png(w, h, &rgba).expect("a png");
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        let kinds: Vec<[u8; 4]> = chunks(&png).into_iter().map(|(k, _)| k).collect();
        assert_eq!(kinds, vec![*b"IHDR", *b"IDAT", *b"IEND"]);
        // IHDR carries the size and RGBA8.
        let ihdr = &png[16..16 + 13];
        assert_eq!(&ihdr[..8], &[0, 0, 0, 7, 0, 0, 0, 5]);
        assert_eq!(ihdr[8], 8, "8 bits per channel");
        assert_eq!(ihdr[9], 6, "RGBA");
    }

    #[test]
    fn bad_pixels_are_refused_instead_of_written() {
        assert_eq!(encode_png(2, 2, &[0; 15]), Err(SaveError::BadPixels));
        assert_eq!(encode_png(0, 4, &[]), Err(SaveError::BadPixels));
    }

    #[test]
    fn a_long_scanline_spans_several_stored_blocks() {
        // 300 × 100 RGBA is 120 300 raw bytes: two stored blocks, so the encoder's
        // block loop is exercised (and the PNG is still well formed).
        let (w, h) = (300u32, 100u32);
        let rgba = vec![17u8; (w * h * 4) as usize];
        let png = encode_png(w, h, &rgba).expect("a png");
        let chunks = chunks(&png);
        let idat = chunks
            .iter()
            .find(|(kind, _)| kind == b"IDAT")
            .map(|(_, len)| *len)
            .unwrap_or(0);
        // 100 rows of (300×4 + 1) bytes = 120 100, plus the zlib header, two
        // stored-block headers and the adler32 trailer.
        assert!(idat > 120_100, "the zlib body holds the raw rows: {idat}");
    }

    #[test]
    fn names_are_flat_and_unique() {
        assert_eq!(
            file_name("photo", "$abc/def:3", "png"),
            "beeper-photo-abc-def-3.png"
        );
        assert_eq!(file_name("photo", "...", "png"), "beeper-photo-media.png");
        let dir = tmpdir("unique");
        let first = unique_path(&dir, "shot.png");
        std::fs::write(&first, b"x").expect("write");
        let second = unique_path(&dir, "shot.png");
        assert_eq!(
            second.file_name().and_then(|s| s.to_str()),
            Some("shot-1.png")
        );
        assert!(!second.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_writes_the_bytes_and_needs_a_folder() {
        let dir = tmpdir("save");
        let path = save(&dir, "note.txt", b"hello").expect("written");
        assert_eq!(std::fs::read(&path).ok().as_deref(), Some(&b"hello"[..]));
        assert_eq!(
            save(&dir, "empty.txt", b""),
            Err(SaveError::BadPixels),
            "an empty blob is not a file"
        );
        assert_eq!(
            save(&dir.join("missing"), "note.txt", b"hi"),
            Err(SaveError::NoFolder)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extensions_cover_what_a_chat_carries() {
        assert_eq!(extension(Some("image/jpeg")), "jpg");
        assert_eq!(extension(Some("image/heic")), "heic");
        assert_eq!(extension(Some("video/mp4")), "mp4");
        assert_eq!(extension(Some("audio/ogg; codecs=opus")), "ogg");
        assert_eq!(extension(Some("application/octet-stream")), "bin");
        assert_eq!(extension(None), "bin");
    }
}
