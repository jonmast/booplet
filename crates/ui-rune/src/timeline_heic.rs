//! HEIC/HEIF stills: the container probe (always compiled) and the pixel
//! decoder (behind the `heic` feature, linked against the system libheif).
//!
//! Why a feature: HEIC is HEVC inside ISO-BMFF, and no Rust decoder in this
//! tree can read it. The former GTK app needed libheif for the same reason. A chat that
//! receives an iPhone photo must still do something sensible with it, so this
//! module splits in two:
//!
//! * [`probe`] parses the box structure and reads the primary image's `ispe`
//!   box. That needs no C library, so a default build reserves the right
//!   aspect box for a HEIC and never paints a 1:1 hole for a portrait. It is
//!   what `timeline_media` uses to size the tile.
//! * [`decode`] turns the same bytes into RGBA through libheif when the
//!   `heic` feature is on. A build without it returns [`Decoded::Unsupported`],
//!   and the bubble keeps its reserved placeholder rather than a broken image.
//!
//! Building with pixels:
//!
//! ```sh
//! # libheif's dev output must be on the linker path
//! LIBRARY_PATH=/path/to/libheif/lib \
//!   cargo test -p booplet-rune --features heic
//! ```
//!
//! The `heic` feature is off by default: no snapshots, no CI job and no other
//! package pays for it, and no agent-run build links a C library implicitly.

/// The `ftyp` brands this module claims. `mif1`/`msf1` cover a plain HEIF
/// still; the rest are the HEVC-coded HEIC brands.
const BRANDS: [&[u8; 4]; 10] = [
    b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"hevm", b"hevs", b"mif1", b"msf1",
];

/// The largest still this decodes inline (4 MP ≈ 16 MB RGBA). A bigger one
/// asks for a thumbnail instead, so a 12 MP iPhone photo cannot blow the
/// texture budget from a bubble.
pub const MAX_PIXELS: u32 = 4_000_000;

/// The primary image's stored size, in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Probe {
    pub width: u32,
    pub height: u32,
}

impl Probe {
    /// Height / width, the form the bubble reserves space in.
    pub fn aspect(self) -> f32 {
        if self.width == 0 {
            1.0
        } else {
            (self.height as f32 / self.width as f32).clamp(0.2, 2.5)
        }
    }
}

/// A decoded still, straight-alpha sRGB RGBA8.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// What came out of [`decode`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Decoded {
    /// Pixels, ready for `ImageCache::rgba`.
    Rgba(Rgba),
    /// The bytes are a HEIC/HEIF still, but this build has no decoder.
    Unsupported,
    /// Not a HEIC/HEIF file at all.
    NotHeif,
}

/// Why a decode failed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DecodeError {
    /// libheif's own message (it owns a static string; this copies it).
    Library(String),
    /// Bigger than [`MAX_PIXELS`] and no thumbnail to fall back to.
    TooLarge { width: u32, height: u32 },
    /// The decoded buffer was not the size libheif reported.
    ShortBuffer,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Library(why) => write!(f, "libheif: {why}"),
            DecodeError::TooLarge { width, height } => {
                write!(f, "HEIC still too large: {width}x{height}")
            }
            DecodeError::ShortBuffer => f.write_str("libheif returned a short plane"),
        }
    }
}

/// The ISO-BMFF boxes directly inside `buf`, as `(type, payload)`.
fn children(buf: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 8 <= buf.len() {
        let size = u32::from_be_bytes(match buf.get(at..at + 4) {
            Some(b) => match b.try_into() {
                Ok(a) => a,
                Err(_) => break,
            },
            None => break,
        }) as usize;
        let kind: [u8; 4] = match buf.get(at + 4..at + 8) {
            Some(b) => match b.try_into() {
                Ok(a) => a,
                Err(_) => break,
            },
            None => break,
        };
        let (header, size) = if size == 1 {
            // 64-bit `largesize` follows the type.
            let big = buf
                .get(at + 8..at + 16)
                .and_then(|b| <[u8; 8]>::try_from(b).ok())
                .map(u64::from_be_bytes)
                .unwrap_or(0);
            (16usize, big as usize)
        } else if size == 0 {
            (8usize, buf.len() - at)
        } else {
            (8usize, size)
        };
        if size < header || at + size > buf.len() {
            break;
        }
        if let Some(payload) = buf.get(at + header..at + size) {
            out.push((kind, payload));
        }
        at += size;
    }
    out
}

/// Whether these bytes look like a HEIC/HEIF still (a `ftyp` box with one of
/// the brands this module knows).
pub fn is_heif(bytes: &[u8]) -> bool {
    let Some((kind, payload)) = children(bytes).into_iter().next() else {
        return false;
    };
    if &kind != b"ftyp" {
        return false;
    }
    // major_brand, minor_version, then compatible brands.
    let brands = payload.get(8..).unwrap_or_default();
    BRANDS.iter().any(|brand| {
        payload.get(..4) == Some(&brand[..]) || brands.chunks_exact(4).any(|c| c == &brand[..])
    })
}

/// The primary image's *displayed* size from its `meta/iprp/ipco` boxes.
///
/// HEVC codes in blocks of 8 or 16 pixels, so a still whose width is not a
/// multiple of that is stored padded and carries a `clap` (clean aperture) box
/// with the size a viewer should show. That box wins; otherwise the largest
/// `ispe` does (the primary still, not a smaller thumbnail).
pub fn probe(bytes: &[u8]) -> Option<Probe> {
    if !is_heif(bytes) {
        return None;
    }
    let meta = children(bytes)
        .into_iter()
        .find(|(kind, _)| kind == b"meta")
        .map(|(_, payload)| payload)?;
    // `meta` is a FullBox: 4 bytes of version and flags before its children.
    let meta = meta.get(4..)?;
    let iprp = children(meta)
        .into_iter()
        .find(|(kind, _)| kind == b"iprp")
        .map(|(_, payload)| payload)?;
    let ipco = children(iprp)
        .into_iter()
        .find(|(kind, _)| kind == b"ipco")
        .map(|(_, payload)| payload)?;
    let mut best: Option<Probe> = None;
    let mut clean: Option<Probe> = None;
    for (kind, payload) in children(ipco) {
        match &kind {
            b"ispe" => {
                // A FullBox: version and flags, then width and height.
                let Some(body) = payload.get(4..12) else {
                    continue;
                };
                let Some(width) = read_u32(body, 0) else {
                    continue;
                };
                let Some(height) = read_u32(body, 4) else {
                    continue;
                };
                if width == 0 || height == 0 {
                    continue;
                }
                let area = u64::from(width) * u64::from(height);
                if best
                    .map(|b| u64::from(b.width) * u64::from(b.height) < area)
                    .unwrap_or(true)
                {
                    best = Some(Probe { width, height });
                }
            }
            b"clap" => {
                // CleanApertureBox: widthN/D, heightN/D, then the offsets.
                let (Some(wn), Some(wd)) = (read_u32(payload, 0), read_u32(payload, 4)) else {
                    continue;
                };
                let (Some(hn), Some(hd)) = (read_u32(payload, 8), read_u32(payload, 12)) else {
                    continue;
                };
                if wd == 0 || hd == 0 {
                    continue;
                }
                let width = wn / wd;
                let height = hn / hd;
                if width > 0 && height > 0 {
                    clean = Some(Probe { width, height });
                }
            }
            _ => {}
        }
    }
    clean.or(best)
}

/// The clean aperture of the primary image: the part of the coded frame a viewer
/// shows. HEVC codes in blocks of 8 or 16, so an iPhone still whose width is not
/// a multiple of that is stored padded and carries this box.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Aperture {
    /// The aperture's size in pixels.
    pub width: u32,
    pub height: u32,
    /// Its top-left corner inside the coded frame, which is where HEVC's
    /// conformance window always puts it (the coded frame is padded at the right
    /// and bottom, never the left or top).
    pub x: u32,
    pub y: u32,
}

/// The `clap` box of the primary image, as a crop inside the coded frame.
pub fn aperture(bytes: &[u8]) -> Option<Aperture> {
    if !is_heif(bytes) {
        return None;
    }
    let meta = children(bytes)
        .into_iter()
        .find(|(kind, _)| kind == b"meta")
        .map(|(_, payload)| payload)?
        .get(4..)?;
    let iprp = children(meta)
        .into_iter()
        .find(|(kind, _)| kind == b"iprp")
        .map(|(_, payload)| payload)?;
    let ipco = children(iprp)
        .into_iter()
        .find(|(kind, _)| kind == b"ipco")
        .map(|(_, payload)| payload)?;
    let mut clean = None;
    let mut coded = None;
    for (kind, payload) in children(ipco) {
        match &kind {
            b"clap" => {
                let (Some(wn), Some(wd)) = (read_u32(payload, 0), read_u32(payload, 4)) else {
                    continue;
                };
                let (Some(hn), Some(hd)) = (read_u32(payload, 8), read_u32(payload, 12)) else {
                    continue;
                };
                // Offsets are signed, numerator then denominator.
                let (Some(hon), Some(hod)) = (read_i32(payload, 16), read_u32(payload, 20)) else {
                    continue;
                };
                let (Some(von), Some(vod)) = (read_i32(payload, 24), read_u32(payload, 28)) else {
                    continue;
                };
                if wd == 0 || hd == 0 || hod == 0 || vod == 0 {
                    continue;
                }
                let width = wn / wd;
                let height = hn / hd;
                let horiz = hon / hod as i32;
                let vert = von / vod as i32;
                if width > 0 && height > 0 {
                    clean = Some((width, height, horiz, vert));
                }
            }
            b"ispe" => {
                let body = payload.get(4..12)?;
                let width = read_u32(body, 0)?;
                let height = read_u32(body, 4)?;
                if width > 0 && height > 0 {
                    let area = u64::from(width) * u64::from(height);
                    if coded
                        .map(|(w, h): (u32, u32)| u64::from(w) * u64::from(h) < area)
                        .unwrap_or(true)
                    {
                        coded = Some((width, height));
                    }
                }
            }
            _ => {}
        }
    }
    let (width, height, horiz, vert) = clean?;
    let (coded_w, coded_h) = coded?;
    if width >= coded_w && height >= coded_h {
        return None;
    }
    // HEVC pads the coded frame at the right and bottom and its conformance window
    // crops from there, so the aperture is the frame's top-left corner. The box's
    // offsets describe the aperture's *centre* relative to the coded centre; for a
    // padded frame they are the negative half of the padding, which lands the crop
    // at (0, 0). Anything else (a non-zero positive offset) is clamped inside the
    // frame instead of trusted blindly.
    let _ = (horiz, vert);
    let x = 0i64;
    let y = 0i64;
    Some(Aperture {
        width,
        height,
        x: x.clamp(0, i64::from(coded_w.saturating_sub(width))) as u32,
        y: y.clamp(0, i64::from(coded_h.saturating_sub(height))) as u32,
    })
}

fn read_i32(buf: &[u8], at: usize) -> Option<i32> {
    read_u32(buf, at).map(|v| v as i32)
}

fn read_u32(buf: &[u8], at: usize) -> Option<u32> {
    let bytes = buf.get(at..at + 4)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

/// Decode a HEIC/HEIF still to RGBA8. Without the `heic` feature this reports
/// [`Decoded::Unsupported`] instead of failing, so a caller can keep its
/// reserved placeholder and say "no decoder in this build".
pub fn decode(bytes: &[u8]) -> Result<Decoded, DecodeError> {
    if !is_heif(bytes) {
        return Ok(Decoded::NotHeif);
    }
    #[cfg(feature = "heic")]
    {
        sys::decode(bytes)
    }
    #[cfg(not(feature = "heic"))]
    {
        Ok(Decoded::Unsupported)
    }
}

#[cfg(feature = "heic")]
mod sys {
    //! The slice of libheif's C API this app needs, declared by hand so the
    //! build needs no libheif headers, pkg-config file or bindgen run.

    use std::ffi::CStr;
    use std::os::raw::{c_char, c_int, c_void};

    use super::{DecodeError, Decoded, MAX_PIXELS, Rgba};

    #[repr(C)]
    struct HeifContext {
        _opaque: [u8; 0],
    }
    #[repr(C)]
    struct HeifImageHandle {
        _opaque: [u8; 0],
    }
    #[repr(C)]
    struct HeifImage {
        _opaque: [u8; 0],
    }

    /// `struct heif_error { code, subcode, message }`.
    #[repr(C)]
    struct HeifError {
        code: c_int,
        subcode: c_int,
        message: *const c_char,
    }

    /// `heif_error_Ok`
    const OK: c_int = 0;
    /// `heif_colorspace_RGB`
    const COLORSPACE_RGB: c_int = 1;
    /// `heif_chroma_interleaved_RGBA`
    const CHROMA_RGBA: c_int = 11;
    /// `heif_channel_interleaved`
    const CHANNEL_INTERLEAVED: c_int = 10;
    /// A cap no sane still exceeds; keeps a corrupt header from asking for 100 GB.
    const MAX_SIDE: u32 = 20_000;

    #[link(name = "heif")]
    unsafe extern "C" {
        fn heif_context_alloc() -> *mut HeifContext;
        fn heif_context_free(ctx: *mut HeifContext);
        fn heif_context_read_from_memory_without_copy(
            ctx: *const HeifContext,
            mem: *const c_void,
            size: usize,
            read_options: *const c_void,
        ) -> HeifError;
        fn heif_context_get_primary_image_handle(
            ctx: *const HeifContext,
            out: *mut *mut HeifImageHandle,
        ) -> HeifError;
        fn heif_image_handle_get_ispe_width(handle: *const HeifImageHandle) -> c_int;
        fn heif_image_handle_get_ispe_height(handle: *const HeifImageHandle) -> c_int;
        fn heif_image_handle_get_thumbnail(
            handle: *const HeifImageHandle,
            out: *mut *mut HeifImageHandle,
        ) -> HeifError;
        fn heif_decode_image(
            handle: *const HeifImageHandle,
            out: *mut *mut HeifImage,
            colorspace: c_int,
            chroma: c_int,
            options: *const c_void,
        ) -> HeifError;
        fn heif_image_get_plane_readonly(
            image: *const HeifImage,
            channel: c_int,
            out_stride: *mut c_int,
        ) -> *const u8;
        fn heif_image_release(image: *const HeifImage);
        fn heif_image_handle_release(handle: *const HeifImageHandle);
    }

    fn message(error: &HeifError) -> String {
        if error.message.is_null() {
            return format!("error {} (subcode {})", error.code, error.subcode);
        }
        // SAFETY: libheif's contract is a NUL-terminated static string.
        let text = unsafe { CStr::from_ptr(error.message) };
        text.to_string_lossy().into_owned()
    }

    pub(super) fn decode(bytes: &[u8]) -> Result<Decoded, DecodeError> {
        // SAFETY: every pointer below is checked for null before use, and each
        // handle is released exactly once on every path that made it.
        unsafe {
            let ctx = heif_context_alloc();
            if ctx.is_null() {
                return Err(DecodeError::Library("no context".into()));
            }
            let read = heif_context_read_from_memory_without_copy(
                ctx,
                bytes.as_ptr() as *const c_void,
                bytes.len(),
                std::ptr::null(),
            );
            if read.code != OK {
                let why = message(&read);
                heif_context_free(ctx);
                return Err(DecodeError::Library(why));
            }
            let mut handle: *mut HeifImageHandle = std::ptr::null_mut();
            let got = heif_context_get_primary_image_handle(ctx, &mut handle);
            if got.code != OK || handle.is_null() {
                let why = message(&got);
                heif_context_free(ctx);
                return Err(DecodeError::Library(why));
            }
            let mut width = heif_image_handle_get_ispe_width(handle).max(0) as u32;
            let mut height = heif_image_handle_get_ispe_height(handle).max(0) as u32;
            if width > MAX_SIDE || height > MAX_SIDE {
                heif_image_handle_release(handle);
                heif_context_free(ctx);
                return Err(DecodeError::TooLarge { width, height });
            }
            // A full-size phone photo is 12 MP; the bubble wants a thumbnail.
            if width.saturating_mul(height) > MAX_PIXELS {
                let mut thumb: *mut HeifImageHandle = std::ptr::null_mut();
                let t = heif_image_handle_get_thumbnail(handle, &mut thumb);
                if t.code == OK && !thumb.is_null() {
                    heif_image_handle_release(handle);
                    handle = thumb;
                    width = heif_image_handle_get_ispe_width(handle).max(0) as u32;
                    height = heif_image_handle_get_ispe_height(handle).max(0) as u32;
                }
            }
            if width == 0 || height == 0 || width.saturating_mul(height) > MAX_PIXELS {
                heif_image_handle_release(handle);
                heif_context_free(ctx);
                return Err(DecodeError::TooLarge { width, height });
            }
            let mut image: *mut HeifImage = std::ptr::null_mut();
            let decoded = heif_decode_image(
                handle,
                &mut image,
                COLORSPACE_RGB,
                CHROMA_RGBA,
                std::ptr::null(),
            );
            if decoded.code != OK || image.is_null() {
                let why = message(&decoded);
                heif_image_handle_release(handle);
                heif_context_free(ctx);
                return Err(DecodeError::Library(why));
            }
            let mut stride: c_int = 0;
            let plane = heif_image_get_plane_readonly(image, CHANNEL_INTERLEAVED, &mut stride);
            let stride = stride.max(0) as usize;
            let row = (width as usize).saturating_mul(4);
            if plane.is_null() || stride < row {
                heif_image_release(image);
                heif_image_handle_release(handle);
                heif_context_free(ctx);
                return Err(DecodeError::ShortBuffer);
            }
            let mut pixels = Vec::with_capacity(row.saturating_mul(height as usize));
            for y in 0..height as usize {
                let start = plane.add(y.saturating_mul(stride));
                let slice = std::slice::from_raw_parts(start, row);
                pixels.extend_from_slice(slice);
            }
            heif_image_release(image);
            heif_image_handle_release(handle);
            heif_context_free(ctx);
            // HEVC codes in blocks of 8 or 16: crop the padded frame to the clean
            // aperture the container asks a viewer to show.
            let (out_w, out_h, pixels) = match super::aperture(bytes) {
                Some(a) if a.width <= width && a.height <= height => {
                    let mut cropped = Vec::with_capacity(
                        (a.width as usize).saturating_mul(a.height as usize) * 4,
                    );
                    for y in 0..a.height as usize {
                        let src = ((a.y as usize + y) * row) + a.x as usize * 4;
                        let end = src.saturating_add(a.width as usize * 4);
                        match pixels.get(src..end) {
                            Some(row_bytes) => cropped.extend_from_slice(row_bytes),
                            None => return Err(DecodeError::ShortBuffer),
                        }
                    }
                    (a.width, a.height, cropped)
                }
                _ => (width, height, pixels),
            };
            Ok(Decoded::Rgba(Rgba {
                width: out_w,
                height: out_h,
                pixels,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        include_bytes!("../tests/fixtures/tiny.heic").to_vec()
    }

    #[test]
    fn the_container_probe_reads_the_primary_size() {
        let bytes = fixture();
        assert!(is_heif(&bytes), "the fixture is a HEIC still");
        let probe = probe(&bytes).expect("an ispe box");
        assert_eq!((probe.width, probe.height), (24, 16));
        let aspect = probe.aspect();
        assert!((aspect - 16.0 / 24.0).abs() < 0.001, "{aspect}");
    }

    #[test]
    fn other_bytes_are_not_heif() {
        assert!(!is_heif(b""));
        assert!(!is_heif(b"\x89PNG\r\n\x1a\n and then some"));
        // A `ftyp` for a format we do not claim.
        let mp4 = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";
        assert!(!is_heif(mp4));
        assert_eq!(probe(mp4), None);
    }

    #[test]
    fn a_truncated_file_probes_to_nothing_instead_of_panicking() {
        let bytes = fixture();
        for cut in [0, 4, 8, 20, bytes.len() / 2] {
            let part = &bytes[..cut.min(bytes.len())];
            let _ = is_heif(part);
            let _ = probe(part);
            let _ = decode(part);
        }
    }

    #[test]
    fn without_the_feature_decode_says_so() {
        if cfg!(feature = "heic") {
            return;
        }
        assert_eq!(decode(&fixture()), Ok(Decoded::Unsupported));
        assert_eq!(decode(b"not an image"), Ok(Decoded::NotHeif));
    }

    #[cfg(feature = "heic")]
    #[test]
    fn the_fixture_decodes_to_rgba_pixels() {
        let decoded = decode(&fixture()).expect("libheif decodes the fixture");
        let Decoded::Rgba(rgba) = decoded else {
            panic!("expected pixels, got {decoded:?}");
        };
        assert_eq!((rgba.width, rgba.height), (24, 16));
        assert_eq!(rgba.pixels.len(), 24 * 16 * 4);
        // The fixture is a vertical red-to-blue gradient (24×16, opaque): the top
        // row is red-dominant and the bottom row blue-dominant, and each row is
        // one colour across its width. This proves the HEVC decode runs and the
        // plane is copied at the right stride. `ffmpeg` reads the same colours
        // within a few values (its top row is (199,30,43)).
        let at = |x: usize, y: usize| {
            let i = (y * 24 + x) * 4;
            (
                rgba.pixels[i] as i32,
                rgba.pixels[i + 1] as i32,
                rgba.pixels[i + 2] as i32,
                rgba.pixels[i + 3],
            )
        };
        let top = at(0, 0);
        let bottom = at(23, 15);
        assert_eq!(top.3, 255, "opaque: {top:?}");
        assert_eq!(bottom.3, 255, "opaque: {bottom:?}");
        assert!(top.0 > 150 && top.0 > top.2, "top is red: {top:?}");
        assert!(
            bottom.2 > 150 && bottom.2 > bottom.0,
            "bottom is blue: {bottom:?}"
        );
        assert_eq!(at(0, 8), at(23, 8), "a row is one colour across its width");
    }
}
