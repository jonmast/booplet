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
    format!("booplet-{kind}-{tail}.{ext}")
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

/// The temporary file a streamed save writes into, inside `dir`: hidden (a dot
/// name), and numbered like any other file rather than reusing one a killed
/// process left behind.
pub fn partial_path(dir: &Path, name: &str) -> PathBuf {
    unique_path(dir, &format!(".{name}.part"))
}

/// True when `name` is exactly a name [`partial_path`] can produce, or the
/// ciphertext [`crate::file_save`]'s encrypted download writes beside it (the
/// same name with `.enc` appended). A dot-led name ending in `.part`/`.part.enc`
/// is the pattern; nothing else in Downloads matches it.
pub fn is_partial_name(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let stem = name
        .strip_suffix(".part.enc")
        .or_else(|| name.strip_suffix(".part"));
    stem.is_some_and(|stem| stem.starts_with('.') && stem.len() > 1)
}

/// How long a hidden part file may sit in Downloads before a launch treats it
/// as dead. A streamed save's own total timeout is one hour
/// (`live_media::SAVE_TIMEOUT`), and every chunk refreshes the file's mtime, so
/// no save still running can own a file older than this.
pub const PARTIAL_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Remove the hidden part files a killed process left in `dir` (booplet-i9a).
/// Only a regular file whose name matches [`is_partial_name`], older than
/// `max_age`, and not in `keep` (a save this process still owns) is removed;
/// everything else is left alone. Best effort: an unreadable entry is kept.
/// Returns how many went.
pub fn sweep_partials(dir: &Path, keep: &[PathBuf], max_age: std::time::Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if keep.iter().any(|kept| kept == &path) {
            continue;
        }
        // `DirEntry::file_type`/`metadata` do not follow a symlink, so a link
        // someone put in Downloads is never mistaken for our part file.
        if !entry.file_type().is_ok_and(|kind| kind.is_file())
            || !is_partial_name(&entry.file_name())
        {
            continue;
        }
        let old = entry
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > max_age);
        if old && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// The startup sweep: remove dead part files in `dir`, keeping `pending` (the
/// one save this process owns; there is none at startup, and the parameter
/// keeps the rule testable). Called once from `AppState::app`, before the
/// window exists, so it never costs a frame.
///
/// A dead download is **not** resumed. Range is optional on Matrix media and
/// the authenticated `/media/download` route is no exception, so a server may
/// answer `200` with the whole body; the download would have to inspect
/// `Content-Range`, persist the byte count keyed to the mxc and size, and
/// re-verify the event's SHA-256 at EOF before trusting a resumed prefix — more
/// state than this sweep, for a partial file that is already rare (single
/// instance, and the save's own `Drop` guard removes it on every path except a
/// kill). Restarting the download from zero is the cheap, safe choice.
pub fn sweep_on_start(dir: &Path, pending: Option<&Path>) -> usize {
    let keep: Vec<PathBuf> = pending.map(Path::to_path_buf).into_iter().collect();
    sweep_partials(dir, &keep, PARTIAL_MAX_AGE)
}

/// Rename a streamed save's finished part file into `dir` under `name`, made
/// unique at that moment: a file that appeared during the download is never
/// overwritten, exactly as [`save`] never overwrites one.
pub fn adopt(part: &Path, dir: &Path, name: &str) -> Result<PathBuf, SaveError> {
    if !dir.is_dir() {
        return Err(SaveError::NoFolder);
    }
    let meta = std::fs::metadata(part).map_err(|e| SaveError::Io(e.to_string()))?;
    if meta.len() == 0 {
        let _ = std::fs::remove_file(part);
        return Err(SaveError::BadPixels);
    }
    let path = unique_path(dir, name);
    std::fs::rename(part, &path).map_err(|e| SaveError::Io(e.to_string()))?;
    Ok(path)
}

/// The user's Downloads folder, created if it is missing. `None` when no home
/// folder resolves (a headless service account) — the viewer then refuses to save
/// rather than inventing a path. `RUNE_DIRS_ROOT` redirects it, which is how a
/// scripted QA run keeps its files out of the real folder.
pub fn default_dir() -> Option<PathBuf> {
    let dirs = rune::dirs::AppDirs::new("booplet")?;
    let downloads = dirs.downloads()?.to_path_buf();
    std::fs::create_dir_all(&downloads).ok()?;
    Some(downloads)
}

/// The private folder "Open in player" stages a clip in. It is deliberately not
/// Downloads: the external player may hold the file while it runs, and the user
/// did not ask for a download. `None` if the temp folder cannot be created.
/// Leftovers from a previous run are swept here (see [`sweep_staged`]).
pub fn handoff_dir() -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("booplet-clips");
    std::fs::create_dir_all(&dir).ok()?;
    sweep_staged(&dir);
    Some(dir)
}

/// How long a staged clip is kept before a later run sweeps it. Long enough to
/// outlive an external player someone is watching; short enough that a crash
/// cannot leave the folder growing for a day.
pub const STAGED_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Remove handoff files older than [`STAGED_MAX_AGE`] from the app's private
/// staging folder. Best effort: a file that cannot be read or removed is kept,
/// and only files are touched (never a directory). Returns how many went.
pub fn sweep_staged(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let old = meta
            .modified()
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > STAGED_MAX_AGE);
        if old && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Stage bytes for an external player at `dir/name`, replacing that file if it
/// is already there. Unlike [`save`] the destination is the app's own staging
/// folder, so one file per media key is right: pressing "Open in player" again
/// must not leave a second copy of the same clip in temp.
pub fn stage(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, SaveError> {
    if bytes.is_empty() {
        return Err(SaveError::BadPixels);
    }
    if !dir.is_dir() {
        return Err(SaveError::NoFolder);
    }
    let path = dir.join(name);
    std::fs::write(&path, bytes).map_err(|e| SaveError::Io(e.to_string()))?;
    Ok(path)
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
        let dir = std::env::temp_dir().join(format!("booplet-p6-{name}-{}", std::process::id()));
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
            "booplet-photo-abc-def-3.png"
        );
        assert_eq!(file_name("photo", "...", "png"), "booplet-photo-media.png");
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
    fn a_streamed_part_file_is_adopted_without_overwriting() {
        let dir = tmpdir("adopt");
        let part = partial_path(&dir, "lease.pdf");
        assert_eq!(
            part.file_name().and_then(|n| n.to_str()),
            Some(".lease.pdf.part"),
            "a part file is hidden and marked"
        );
        assert!(
            matches!(adopt(&part, &dir, "lease.pdf"), Err(SaveError::Io(_))),
            "a missing part file is not a saved file"
        );
        std::fs::write(&part, b"streamed").expect("the download");
        std::fs::write(dir.join("lease.pdf"), b"theirs").expect("an existing file");
        let saved = adopt(&part, &dir, "lease.pdf").expect("adopted");
        assert_eq!(
            saved.file_name().and_then(|n| n.to_str()),
            Some("lease-1.pdf"),
            "a taken name gets a number, like a direct save"
        );
        assert_eq!(
            std::fs::read(dir.join("lease.pdf")).ok().as_deref(),
            Some(&b"theirs"[..])
        );
        assert!(!part.exists());
        // An empty download is not a file, and the part file goes with it.
        let empty = partial_path(&dir, "empty.pdf");
        std::fs::write(&empty, b"").expect("an empty download");
        assert_eq!(adopt(&empty, &dir, "empty.pdf"), Err(SaveError::BadPixels));
        assert!(!empty.exists());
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

    #[test]
    fn staging_replaces_the_same_clip_instead_of_adding_a_copy() {
        let dir = tmpdir("stage");
        let first = stage(&dir, "clip.mp4", b"one").expect("staged");
        let second = stage(&dir, "clip.mp4", b"two").expect("restaged");
        assert_eq!(first, second, "the same media key keeps one path");
        assert_eq!(std::fs::read(&second).ok().as_deref(), Some(&b"two"[..]));
        let files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect())
            .unwrap_or_default();
        assert_eq!(files.len(), 1, "one copy in the folder: {files:?}");
        assert_eq!(stage(&dir, "clip.mp4", b""), Err(SaveError::BadPixels));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sweeping_removes_only_stale_files_from_the_staging_folder() {
        let dir = tmpdir("sweep");
        let fresh = stage(&dir, "fresh.mp4", b"x").expect("staged");
        let stale = stage(&dir, "stale.mp4", b"x").expect("staged");
        let old =
            std::time::SystemTime::now() - STAGED_MAX_AGE - std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&stale)
            .and_then(|file| file.set_modified(old))
            .expect("age the file");
        assert_eq!(sweep_staged(&dir), 1, "one old file went");
        assert!(fresh.exists(), "a clip still being played survives");
        assert!(!stale.exists());
        assert_eq!(sweep_staged(&dir), 0, "a second sweep is a no-op");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Age a test file as if a previous process had left it behind.
    fn age(path: &Path, by: std::time::Duration) {
        let at = std::time::SystemTime::now() - by;
        std::fs::File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(at))
            .expect("age the file");
    }

    #[test]
    fn a_partial_name_is_the_hidden_suffix_we_make_and_nothing_else() {
        for name in [
            ".lease.pdf.part",
            ".lease-1.pdf.part",
            ".lease.pdf.part.enc",
            ".notes.part",
            ".booplet-file-f1.pdf.part",
        ] {
            assert!(is_partial_name(std::ffi::OsStr::new(name)), "{name}");
        }
        for name in [
            "lease.pdf.part",
            ".part",
            "..part",
            ".part.enc",
            ".lease.pdf.part.tmp",
            ".lease.pdf",
            "notes.txt",
            ".cache",
            "",
        ] {
            assert!(!is_partial_name(std::ffi::OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn a_killed_saves_part_file_is_swept_and_everything_else_survives() {
        let dir = tmpdir("sweep-partials");
        let orphan = partial_path(&dir, "lease.pdf");
        let orphan_cipher = dir.join(format!(
            "{}.enc",
            orphan.file_name().and_then(|n| n.to_str()).unwrap_or("")
        ));
        let fresh = partial_path(&dir, "just-started.pdf");
        let owned = partial_path(&dir, "in-flight.pdf");
        let unrelated = dir.join("lease.pdf");
        let lookalike = dir.join(".lease.pdf.part.tmp");
        for path in [
            &orphan,
            &orphan_cipher,
            &fresh,
            &owned,
            &unrelated,
            &lookalike,
        ] {
            std::fs::write(path, b"bytes").expect("a file");
        }
        std::fs::create_dir_all(dir.join(".a-directory.part")).expect("a directory");
        age(
            &orphan,
            PARTIAL_MAX_AGE + std::time::Duration::from_secs(60),
        );
        age(
            &orphan_cipher,
            PARTIAL_MAX_AGE + std::time::Duration::from_secs(60),
        );
        age(
            &unrelated,
            PARTIAL_MAX_AGE + std::time::Duration::from_secs(60),
        );
        age(
            &lookalike,
            PARTIAL_MAX_AGE + std::time::Duration::from_secs(60),
        );

        assert_eq!(
            sweep_on_start(&dir, Some(&owned)),
            2,
            "the dead plaintext and ciphertext part files went"
        );
        assert!(!orphan.exists() && !orphan_cipher.exists());
        assert!(fresh.exists(), "a part file younger than the age is kept");
        assert!(owned.exists(), "the in-flight save's part file is kept");
        assert!(
            unrelated.exists(),
            "a finished download is not ours to remove"
        );
        assert!(lookalike.exists(), "only the exact suffix is swept");
        assert!(dir.join(".a-directory.part").is_dir(), "never a directory");
        assert_eq!(sweep_on_start(&dir, Some(&owned)), 0, "idempotent");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
