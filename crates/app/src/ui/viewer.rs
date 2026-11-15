//! Image/video viewer window: fit/zoom, gallery filmstrip, Esc to close.
//!
//! Full-size textures are requested lazily, kept only while this window is
//! open, and removed from the shared media cache by [`Viewer::close`] so RSS
//! returns near baseline. Video uses `GtkVideo`/GStreamer and is released as
//! soon as the page changes or the window closes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gtk::prelude::*;

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::model::GalleryItem;
use crate::paint::{self, Glyph};
use crate::state::AppState;
use crate::ui::blur;

pub struct Viewer {
    state: Rc<AppState>,
    window: gtk::Window,
    items: Vec<GalleryItem>,
    index: Cell<usize>,
    /// Shared with the draw closure (`Cell<f64>` is `Copy`: cloning it used to
    /// snapshot the value, so zoom only ever changed the label).
    zoom: Rc<Cell<f64>>,
    pan: Rc<Cell<(f64, f64)>>,
    current_key: RefCell<Option<String>>,
    current_aspect: Cell<f32>,
    drag_from: Cell<Option<(f64, f64)>>,
    area: gtk::DrawingArea,
    stack: gtk::Stack,
    video_area: gtk::DrawingArea,
    video_session: RefCell<Option<VideoSession>>,
    video_gen: Cell<u64>,
    preparing: gtk::Label,
    title: gtk::Label,
    zoom_label: gtk::Label,
    thumbs: gtk::Box,
    blur_cache: RefCell<Option<(usize, Rc<gtk::cairo::ImageSurface>)>>,
    used_keys: RefCell<Vec<String>>,
}

pub fn open(state: &Rc<AppState>, items: Vec<GalleryItem>, start: usize) {
    Viewer::open_window(state, items, start);
}

impl Viewer {
    fn open_window(state: &Rc<AppState>, items: Vec<GalleryItem>, start: usize) {
        if items.is_empty() {
            return;
        }
        // One viewer at a time. Drop the borrow before `close` (which clears
        // the same RefCell).
        let previous = state.viewer.borrow().clone();
        if let Some(previous) = previous {
            previous.close();
        }

        let items_len = items.len();
        let window = gtk::Window::builder()
            .title("Media")
            .default_width(1060)
            .default_height(760)
            .build();
        if let Some(parent) = &*state.window.borrow() {
            window.set_transient_for(Some(parent));
        }
        window.add_css_class("bp-viewer");

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        header.add_css_class("bp-viewer-head");
        let close = paint::icon_button(Glyph::Close, 16, "Close  ·  Esc");
        close.add_css_class("bp-viewer-close");
        let title = gtk::Label::new(None);
        title.add_css_class("bp-viewer-title");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let zoom_out = paint::icon_button(Glyph::Minus, 16, "Zoom out");
        let zoom_label = gtk::Label::new(Some("Fit"));
        zoom_label.add_css_class("bp-zoomlabel");
        let zoom_in = paint::icon_button(Glyph::Plus, 16, "Zoom in");
        header.append(&close);
        header.append(&title);
        header.append(&zoom_out);
        header.append(&zoom_label);
        header.append(&zoom_in);

        let area = gtk::DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_draw_func(|_, _, _, _| {});

        // Video frames are decoded by GStreamer into an appsink and painted on
        // a DrawingArea. A photo-only viewing session never initialises
        // GStreamer at all.
        let video_area = gtk::DrawingArea::new();
        video_area.set_hexpand(true);
        video_area.set_vexpand(true);
        video_area.set_draw_func(|_a, cr, w, h| {
            cr.set_source_rgb(0.03, 0.03, 0.05);
            let _ = cr.paint();
            let _ = (w, h);
        });
        let preparing = gtk::Label::new(Some("Preparing video…"));
        preparing.add_css_class("bp-viewer-hint");
        preparing.set_visible(false);
        let video_page = gtk::Overlay::new();
        video_page.set_child(Some(&video_area));
        video_page.add_overlay(&preparing);
        video_page.set_hexpand(true);
        video_page.set_vexpand(true);
        preparing.set_halign(gtk::Align::Center);
        preparing.set_valign(gtk::Align::Center);

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_transition_duration(120);
        stack.add_named(&area, Some("image"));
        stack.add_named(&video_page, Some("video"));
        stack.set_vexpand(true);

        let thumbs_wrap = gtk::ScrolledWindow::new();
        thumbs_wrap.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        thumbs_wrap.set_propagate_natural_height(true);
        thumbs_wrap.set_has_frame(false);
        thumbs_wrap.add_css_class("bp-filmstrip-wrap");
        let thumbs = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        thumbs.add_css_class("bp-filmstrip");
        thumbs_wrap.set_child(Some(&thumbs));

        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&header);
        body.append(&stack);
        body.append(&thumbs_wrap);
        window.set_child(Some(&body));

        let viewer = Rc::new(Viewer {
            state: state.clone(),
            window: window.clone(),
            items,
            index: Cell::new(start.min(items_len.saturating_sub(1))),
            zoom: Rc::new(Cell::new(1.0)),
            pan: Rc::new(Cell::new((0.0, 0.0))),
            current_key: RefCell::new(None),
            current_aspect: Cell::new(0.72),
            drag_from: Cell::new(None),
            area: area.clone(),
            stack: stack.clone(),
            video_area: video_area.clone(),
            video_session: RefCell::new(None),
            video_gen: Cell::new(0),
            preparing: preparing.clone(),
            title: title.clone(),
            zoom_label: zoom_label.clone(),
            thumbs: thumbs.clone(),
            blur_cache: RefCell::new(None),
            used_keys: RefCell::new(Vec::new()),
        });
        *state.viewer.borrow_mut() = Some(viewer.clone());

        viewer.render_current();
        viewer.rebuild_thumbs();

        // ---- wiring (all handlers hold weak references: no window cycle) ----
        {
            let weak = Rc::downgrade(&viewer);
            close.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.close();
                }
            });
        }
        {
            let weak = Rc::downgrade(&viewer);
            zoom_in.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.set_zoom((v.zoom.get() * 1.3).min(6.0));
                }
            });
        }
        {
            let weak = Rc::downgrade(&viewer);
            zoom_out.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.set_zoom((v.zoom.get() / 1.3).max(0.5));
                }
            });
        }

        // wheel zoom + drag pan + double-click fit/2×.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        {
            let weak = Rc::downgrade(&viewer);
            scroll.connect_scroll(move |_, _, dy| {
                if let Some(v) = weak.upgrade() {
                    let factor = if dy < 0.0 { 1.12 } else { 1.0 / 1.12 };
                    v.set_zoom((v.zoom.get() * factor).clamp(0.5, 6.0));
                    return gtk::glib::Propagation::Stop;
                }
                gtk::glib::Propagation::Proceed
            });
        }
        area.add_controller(scroll);

        let drag = gtk::GestureDrag::new();
        {
            let weak = Rc::downgrade(&viewer);
            drag.connect_drag_begin(move |_, x, y| {
                if let Some(v) = weak.upgrade() {
                    v.drag_from.set(Some((x, y)));
                }
            });
        }
        {
            let weak = Rc::downgrade(&viewer);
            drag.connect_drag_update(move |_, dx, dy| {
                if let Some(v) = weak.upgrade()
                    && let Some((x0, y0)) = v.drag_from.get()
                {
                    let (px, py) = v.pan.get();
                    // Drag distance is relative to the start position; the pan
                    // itself is stored incrementally.
                    let _ = (x0, y0);
                    v.pan.set((px + dx, py + dy));
                    v.area.queue_draw();
                }
            });
        }
        let click = gtk::GestureClick::new();
        {
            let weak = Rc::downgrade(&viewer);
            click.connect_released(move |_, n, _, _| {
                if n == 2
                    && let Some(v) = weak.upgrade()
                {
                    v.toggle_fit_actual();
                }
            });
        }
        area.add_controller(click);

        // Keyboard: Esc closes, +/- zoom, arrows move in a gallery.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let weak = Rc::downgrade(&viewer);
            keys.connect_key_pressed(move |_, key, _, _| {
                use gtk::gdk::Key;
                let Some(v) = weak.upgrade() else {
                    return gtk::glib::Propagation::Proceed;
                };
                match key {
                    Key::Escape => {
                        v.close();
                        gtk::glib::Propagation::Stop
                    }
                    Key::plus | Key::equal => {
                        v.set_zoom((v.zoom.get() * 1.25).min(6.0));
                        gtk::glib::Propagation::Stop
                    }
                    Key::minus => {
                        v.set_zoom((v.zoom.get() / 1.25).max(0.5));
                        gtk::glib::Propagation::Stop
                    }
                    Key::Left | Key::Up => {
                        v.step(-1);
                        gtk::glib::Propagation::Stop
                    }
                    Key::Right | Key::Down => {
                        v.step(1);
                        gtk::glib::Propagation::Stop
                    }
                    _ => gtk::glib::Propagation::Proceed,
                }
            });
        }
        window.add_controller(keys);

        {
            let weak = Rc::downgrade(&viewer);
            window.connect_close_request(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.release();
                }
                gtk::glib::Propagation::Proceed
            });
        }

        // Transient windows do not always take keyboard focus on present()
        // under a tiling compositor; without focus Esc/zoom are dead until the
        // user clicks inside (QA media P1-1). Modal + a present/grab_focus on
        // the next frames covers both the compositor and the GTK paths.
        window.set_modal(true);
        window.set_can_focus(true);
        window.present();
        window.present_with_time(gtk::gdk::CURRENT_TIME);
        window.grab_focus();
        {
            let window2 = window.clone();
            window.connect_map(move |_| {
                window2.set_can_focus(true);
                window2.grab_focus();
                let window3 = window2.clone();
                gtk::glib::timeout_add_local_once(
                    std::time::Duration::from_millis(60),
                    move || {
                        window3.present();
                        window3.grab_focus();
                    },
                );
            });
        }
    }

    fn set_zoom(&self, zoom: f64) {
        self.zoom.set(zoom);
        if zoom <= 1.01 {
            self.pan.set((0.0, 0.0));
            self.zoom_label.set_label("Fit");
        } else {
            self.zoom_label
                .set_label(&format!("{:.0}%", (zoom * 100.0).round()));
        }
        self.area.queue_draw();
    }

    /// Double-click: Fit ↔ 100 % (actual pixels). Falls back to 2× for the
    /// synthetic mock tiles, which have no intrinsic size.
    fn toggle_fit_actual(&self) {
        if self.zoom.get() > 1.01 {
            self.set_zoom(1.0);
            return;
        }
        let aspect = self.current_aspect.get() as f64;
        let (w, h) = (self.area.width() as f64, self.area.height() as f64);
        let fit = fit_size(w, h, aspect as f32);
        let key = self.current_key.borrow().clone();
        let textures = self.state.media_textures.clone();
        let natural = key
            .as_ref()
            .and_then(|k| textures.borrow_mut().get(k).map(|t| t.width() as f64))
            .filter(|w| *w > 0.0 && fit.0 > 0.0);
        let zoom = match natural {
            Some(natural) if fit.0 > 0.0 => (natural / fit.0).clamp(0.25, 8.0),
            _ => 2.0,
        };
        self.set_zoom(zoom);
    }

    fn step(self: &Rc<Self>, delta: isize) {
        if self.items.len() < 2 {
            return;
        }
        let n = self.items.len() as isize;
        let next = (self.index.get() as isize + delta).rem_euclid(n) as usize;
        self.show(next);
    }

    fn show(self: &Rc<Self>, index: usize) {
        if index >= self.items.len() || index == self.index.get() {
            return;
        }
        self.index.set(index);
        self.zoom.set(1.0);
        self.pan.set((0.0, 0.0));
        self.zoom_label.set_label("Fit");
        self.blur_cache.borrow_mut().take();
        // Release the previous video pipeline before loading the next item.
        self.stop_video();
        self.render_current();
        self.rebuild_thumbs();
    }

    fn render_current(self: &Rc<Self>) {
        let Some(item) = self.items.get(self.index.get()).cloned() else {
            return;
        };
        self.title.set_label(&format!(
            "{}  ·  {} of {}",
            if item.video { "Video" } else { "Photo" },
            self.index.get() + 1,
            self.items.len()
        ));
        if item.video {
            self.stack.set_visible_child_name("video");
            self.area.set_draw_func(|_, _, _, _| {});
            self.load_video(&item);
        } else {
            self.stack.set_visible_child_name("image");
            self.load_image(item);
        }
    }

    fn load_image(&self, item: GalleryItem) {
        let state = self.state.clone();
        let textures = state.media_textures.clone();
        let key = item.media_id.as_ref().map(|id| {
            let key = format!("media:{id}@2200");
            self.used_keys.borrow_mut().push(key.clone());
            state.ensure_media(id, 1100);
            key
        });
        // Decode the placeholder once (small; also the fallback for mock media).
        let placeholder = item
            .blurhash
            .as_deref()
            .and_then(|h| blur::decode(h, 48, 32))
            .map(Rc::new);
        *self.blur_cache.borrow_mut() = placeholder.clone().map(|p| (self.index.get(), p));
        let aspect = item.aspect;
        let seed = item.seed;
        *self.current_key.borrow_mut() = key.clone();
        self.current_aspect.set(aspect);
        // Share the Rc: cloning the `Cell` itself would freeze the value the
        // closure draws with (the old zoom bug).
        let zoom = self.zoom.clone();
        let pan = self.pan.clone();
        self.area.set_draw_func(move |_a, cr, w, h| {
            let (wf, hf) = (w as f64, h as f64);
            cr.set_source_rgb(0.05, 0.05, 0.07);
            let _ = cr.paint();
            let (iw, ih) = if let Some(key) = &key {
                if let Some(texture) = textures.borrow_mut().get(key) {
                    (texture.width() as f64, texture.height() as f64)
                } else {
                    fit_size(wf, hf, aspect)
                }
            } else {
                fit_size(wf, hf, aspect)
            };
            let z = zoom.get();
            let dw = iw * z;
            let dh = ih * z;
            let (px, py) = if z <= 1.01 { (0.0, 0.0) } else { pan.get() };
            let x = (wf - dw) / 2.0 + px;
            let y = (hf - dh) / 2.0 + py;
            if let Some(key) = &key
                && let Some(texture) = textures.borrow_mut().get(key)
            {
                cr.save();
                cr.rectangle(0.0, 0.0, wf, hf);
                cr.clip();
                cr.translate(x, y);
                cr.scale(dw / texture.width() as f64, dh / texture.height() as f64);
                let _ = cr.set_source_surface(texture, 0.0, 0.0);
                let _ = cr.paint();
                cr.restore();
                return;
            }
            if let Some(p) = &placeholder {
                blur::draw_cover(cr, x, y, dw, dh, 10.0, p);
                // Keep the synthetic mock card recognisable as a photo.
                let c = crate::util::avatar_color(crate::util::color_index(seed));
                cr.save();
                let g = gtk::cairo::LinearGradient::new(x, y, x + dw, y + dh);
                g.add_color_stop_rgba(0.0, c.0, c.1, c.2, 0.28);
                g.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.35);
                let _ = cr.set_source(&g);
                cr.rectangle(x, y, dw, dh);
                let _ = cr.fill();
                cr.restore();
                return;
            }
            // No blurhash / texture: a soft gradient as the mock "photo".
            let c = crate::util::avatar_color(crate::util::color_index(seed));
            cr.save();
            paint::round_rect(cr, x, y, dw, dh, 10.0);
            cr.clip();
            paint::set_source(cr, c, 0.85);
            cr.rectangle(x, y, dw, dh);
            let _ = cr.fill();
            let g = gtk::cairo::LinearGradient::new(x, y + dh, x + dw, y);
            g.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.28);
            g.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.26);
            let _ = cr.set_source(&g);
            cr.rectangle(x, y, dw, dh);
            let _ = cr.fill();
            cr.restore();
            cr.save();
            cr.translate(x + dw / 2.0 - 18.0, y + dh / 2.0 - 18.0);
            paint::glyph(cr, Glyph::Photo, 36.0, (1.0, 1.0, 1.0), 0.95);
            cr.restore();
        });
        self.area.queue_draw();
    }

    fn stop_video(&self) {
        self.video_gen.set(self.video_gen.get() + 1);
        if let Some(session) = self.video_session.borrow_mut().take() {
            let _ = session.pipeline.set_state(gst::State::Null);
            drop(session.pipeline);
        }
        self.video_area.set_draw_func(|_a, cr, w, h| {
            cr.set_source_rgb(0.03, 0.03, 0.05);
            let _ = cr.paint();
            let _ = (w, h);
        });
        self.video_area.queue_draw();
    }

    fn load_video(self: &Rc<Self>, item: &GalleryItem) {
        let Some(media_id) = item.media_id.clone() else {
            self.preparing
                .set_label("This video cannot be played here.");
            self.preparing.set_visible(true);
            return;
        };
        let state = self.state.clone();
        let preparing = self.preparing.clone();
        preparing.set_label("Preparing video…");
        preparing.set_visible(true);
        let index = self.index.get();
        let attempts = Rc::new(Cell::new(0u32));
        let weak = Rc::downgrade(self);
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            let Some(viewer) = weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };
            if state.viewer.borrow().is_none() || viewer.index.get() != index {
                return gtk::glib::ControlFlow::Break;
            }
            if let Some(path) = state.media_file(&media_id) {
                preparing.set_visible(false);
                viewer.start_video(&path);
                return gtk::glib::ControlFlow::Break;
            }
            let n = attempts.get() + 1;
            attempts.set(n);
            if n > 80 {
                preparing.set_label("Video could not be loaded.");
                return gtk::glib::ControlFlow::Break;
            }
            gtk::glib::ControlFlow::Continue
        });
    }

    fn start_video(self: &Rc<Self>, path: &std::path::Path) {
        self.stop_video();
        if gst::init().is_err() {
            self.preparing.set_label("Video needs GStreamer plugins.");
            self.preparing.set_visible(true);
            return;
        }
        let Ok(pipeline) = gst::ElementFactory::make("playbin").build() else {
            return;
        };
        pipeline.set_property("uri", format!("file://{}", path.to_string_lossy()));
        if let Ok(fakesink) = gst::ElementFactory::make("fakesink").build() {
            pipeline.set_property("audio-sink", &fakesink);
        }
        let Ok(sink) = gst::ElementFactory::make("appsink")
            .property("max-buffers", 2u32)
            .property("drop", true)
            .property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    .field("format", "BGRA")
                    .build(),
            )
            .build()
        else {
            return;
        };
        let sink = sink
            .dynamic_cast::<gstreamer_app::AppSink>()
            .expect("appsink");
        pipeline.set_property("video-sink", &sink);

        let frame: Arc<Mutex<Option<(u32, u32, Vec<u8>)>>> = Arc::new(Mutex::new(None));
        let frame_sink = frame.clone();
        sink.set_callbacks(
            gstreamer_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let Ok(sample) = sink.pull_sample() else {
                        return Ok(gst::FlowSuccess::Ok);
                    };
                    let (Some(caps), Some(buffer)) = (sample.caps(), sample.buffer()) else {
                        return Ok(gst::FlowSuccess::Ok);
                    };
                    let Some(structure) = caps.structure(0) else {
                        return Ok(gst::FlowSuccess::Ok);
                    };
                    let Ok(w) = structure.get::<i32>("width") else {
                        return Ok(gst::FlowSuccess::Ok);
                    };
                    let Ok(h) = structure.get::<i32>("height") else {
                        return Ok(gst::FlowSuccess::Ok);
                    };
                    let Ok(map) = buffer.map_readable() else {
                        return Ok(gst::FlowSuccess::Ok);
                    };
                    if let Ok(mut slot) = frame_sink.lock() {
                        *slot = Some((w.max(1) as u32, h.max(1) as u32, map.as_slice().to_vec()));
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        if pipeline.set_state(gst::State::Playing).is_err() {
            let _ = pipeline.set_state(gst::State::Null);
            return;
        }
        *self.video_session.borrow_mut() = Some(VideoSession { pipeline });

        // Paint the latest decoded frame at ~30 fps on the GTK thread.
        let generation = self.video_gen.get();
        let weak = Rc::downgrade(self);
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(33), move || {
            let Some(viewer) = weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };
            if viewer.video_gen.get() != generation {
                return gtk::glib::ControlFlow::Break;
            }
            let next = frame.lock().ok().and_then(|mut f| f.take());
            if let Some((w, h, data)) = next {
                let stride = (w * 4) as i32;
                if let Ok(surface) = gtk::cairo::ImageSurface::create_for_data(
                    data,
                    gtk::cairo::Format::ARgb32,
                    w as i32,
                    h as i32,
                    stride,
                ) {
                    let surface = Rc::new(surface);
                    let area = viewer.video_area.clone();
                    let surf = surface.clone();
                    area.set_draw_func(move |_a, cr, aw, ah| {
                        cr.set_source_rgb(0.03, 0.03, 0.05);
                        let _ = cr.paint();
                        let (aw, ah) = (aw as f64, ah as f64);
                        let (sw, sh) = (surf.width() as f64, surf.height() as f64);
                        let scale = (aw / sw).min(ah / sh);
                        let dw = sw * scale;
                        let dh = sh * scale;
                        cr.translate((aw - dw) / 2.0, (ah - dh) / 2.0);
                        cr.scale(scale, scale);
                        let _ = cr.set_source_surface(&*surf, 0.0, 0.0);
                        let _ = cr.paint();
                    });
                    area.queue_draw();
                }
            }
            gtk::glib::ControlFlow::Continue
        });
    }

    fn rebuild_thumbs(self: &Rc<Self>) {
        while let Some(child) = self.thumbs.first_child() {
            self.thumbs.remove(&child);
        }
        if self.items.len() < 2 {
            return;
        }
        for (i, item) in self.items.iter().cloned().enumerate() {
            let btn = gtk::Button::new();
            btn.add_css_class("bp-thumb");
            if i == self.index.get() {
                btn.add_css_class("active");
            }
            let area = gtk::DrawingArea::new();
            area.set_content_width(54);
            area.set_content_height(38);
            let video = item.video;
            let seed = item.seed;
            let placeholder = item
                .blurhash
                .as_deref()
                .and_then(|h| blur::decode(h, 32, 24))
                .map(Rc::new);
            area.set_draw_func(move |_a, cr, w, h| {
                let (wf, hf) = (w as f64, h as f64);
                paint::round_rect(cr, 0.0, 0.0, wf, hf, 7.0);
                cr.clip();
                let c = crate::util::avatar_color(crate::util::color_index(seed));
                if let Some(p) = &placeholder {
                    blur::draw_cover(cr, 0.0, 0.0, wf, hf, 7.0, p);
                } else {
                    paint::set_source(cr, c, 0.9);
                    cr.rectangle(0.0, 0.0, wf, hf);
                    let _ = cr.fill();
                }
                if video {
                    cr.translate(wf / 2.0 - 9.0, hf / 2.0 - 9.0);
                    paint::glyph(cr, Glyph::Play, 18.0, (1.0, 1.0, 1.0), 0.95);
                }
            });
            btn.set_child(Some(&area));
            let weak = Rc::downgrade(self);
            btn.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.show(i);
                }
            });
            self.thumbs.append(&btn);
        }
    }

    pub fn close(&self) {
        self.release();
        *self.state.viewer.borrow_mut() = None;
        self.window.destroy();
    }

    fn release(&self) {
        self.stop_video();
        self.blur_cache.borrow_mut().take();
        let mut cache = self.state.media_textures.borrow_mut();
        for key in self.used_keys.borrow().iter() {
            cache.remove(key);
        }
        self.used_keys.borrow_mut().clear();
    }
}

struct VideoSession {
    pipeline: gst::Element,
}

fn fit_size(w: f64, h: f64, aspect: f32) -> (f64, f64) {
    let mut iw = w * 0.92;
    let mut ih = iw * aspect as f64;
    if ih > h * 0.92 {
        ih = h * 0.92;
        iw = ih / aspect as f64;
    }
    (iw, ih)
}
