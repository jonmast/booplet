//! Blurhash placeholders: tiny decoded gradients painted while a thumbnail or
//! full image is still loading. The decoded surface is at most 48×48, so a row
//! full of photos costs almost nothing.

/// Decode `hash` into a small ARGB32 surface, or `None` for bad input.
pub fn decode(hash: &str, w: u32, h: u32) -> Option<gtk::cairo::ImageSurface> {
    let w = w.clamp(4, 64);
    let h = h.clamp(4, 64);
    let pixels = blurhash::decode(hash, w, h, 1.0).ok()?;
    let mut data = vec![0u8; (w * h * 4) as usize];
    for i in 0..(w * h) as usize {
        let r = pixels[i * 4];
        let g = pixels[i * 4 + 1];
        let b = pixels[i * 4 + 2];
        let a = pixels[i * 4 + 3];
        // ARGB32 is native-endian premultiplied on little-endian Cairo.
        let p = ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32;
        data[i * 4..i * 4 + 4].copy_from_slice(&p.to_ne_bytes());
    }
    let stride = (w * 4) as usize;
    gtk::cairo::ImageSurface::create_for_data(
        data,
        gtk::cairo::Format::ARgb32,
        w as i32,
        h as i32,
        stride as i32,
    )
    .ok()
}

/// Draw a decoded blurhash filling a rounded rectangle (cover).
pub fn draw_cover(
    cr: &gtk::cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radius: f64,
    surface: &gtk::cairo::ImageSurface,
) {
    cr.save();
    crate::paint::round_rect(cr, x, y, w, h, radius);
    cr.clip();
    let sw = surface.width() as f64;
    let sh = surface.height() as f64;
    let scale = (w / sw).max(h / sh);
    let dw = sw * scale;
    let dh = sh * scale;
    cr.translate(x + (w - dw) / 2.0, y + (h - dh) / 2.0);
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(surface, 0.0, 0.0);
    let _ = cr.paint();
    cr.restore();
}
