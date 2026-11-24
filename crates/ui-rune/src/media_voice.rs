//! Voice notes: the transport state and the waveform bubble.
//!
//! A voice note is a small player: play/pause, a seekable waveform, and the
//! position. The state machine ([`VoicePlay`]) is driven by the frame clock
//! instead of a wall clock, so a test advances it by stepping frames and nothing
//! sleeps. While a note plays, `poll` asks for a frame every 16 ms; when it ends
//! (or is paused, or the chat switches) it asks for nothing, which is what keeps
//! a resting window at zero frames.
//!
//! **Audible playback.** The transport is the clock; [`crate::media_audio`] is
//! the sound. A press decodes the note (mock: the embedded Ogg/Opus fixture;
//! live: an on-demand `Fetch::File` request) and starts it through the audio
//! seam, which is a fake in every test and headless scene. Pause freezes the
//! position and releases the UI frames; a chat switch stops and closes the one
//! stream. macOS stays silent (Rune's `Player` owns video there and this batch
//! does not link CoreAudio); Linux plays through cpal/ALSA.

use booplet_ui_model::model::Msg;
use rune::{Color, El, TextStyle, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{VoicePlayKey, VoiceTimeKey, VoiceWaveKey};
use crate::theme::Skin;
use crate::tooltip::Tip;

/// Bars in a voice note's waveform.
pub const BARS: usize = 25;
/// One bar's width and the gap after it, in points.
pub const BAR_W: f32 = 2.0;
pub const BAR_GAP: f32 = 2.0;
/// The waveform's own width: the drag-to-seek target, so the math is exact.
pub const WAVE_W: f32 = BARS as f32 * (BAR_W + BAR_GAP) - BAR_GAP;

/// The playing voice note (at most one) and its position.
#[derive(Clone, Debug, Default)]
pub struct VoicePlay {
    /// The message id, `None` when nothing has been played.
    pub id: Option<String>,
    pub duration_ms: u64,
    /// Milliseconds played before the current run started.
    played_ms: f64,
    /// The frame clock at which the current run started; `None` while paused.
    started: Option<f64>,
    /// A play request that has not seen a frame yet (the update has no clock).
    pending: bool,
    /// A pause that landed between frames: the run's elapsed time is folded in
    /// on the next frame, when the clock is available.
    paused_at_next_tick: bool,
    /// The run reached its end; pressing play starts it again from the top.
    pub ended: bool,
}

impl VoicePlay {
    pub fn is_playing(&self) -> bool {
        (self.started.is_some() || self.pending) && !self.paused_at_next_tick
    }

    /// Whether `id` is the note this transport belongs to.
    pub fn is_current(&self, id: &str) -> bool {
        self.id.as_deref() == Some(id)
    }

    /// Play/pause a note. The same note toggles; a different one starts at 0:00.
    pub fn toggle(&mut self, id: &str, duration_ms: u64) {
        if self.is_current(id) && self.is_playing() {
            self.pause();
            return;
        }
        if !self.is_current(id) || self.ended {
            self.id = Some(id.to_string());
            self.duration_ms = duration_ms.max(1);
            self.played_ms = 0.0;
            self.ended = false;
        }
        self.started = None;
        self.pending = true;
    }

    /// Play a note from the top, whether or not it was already selected. Used
    /// when its bytes arrive after the press: the transport starts with the
    /// sound, not before it.
    pub fn begin(&mut self, id: &str, duration_ms: u64) {
        if self.is_current(id) && self.is_playing() {
            return;
        }
        self.id = Some(id.to_string());
        self.duration_ms = duration_ms.max(1);
        self.played_ms = 0.0;
        self.ended = false;
        self.paused_at_next_tick = false;
        self.started = None;
        self.pending = true;
    }

    pub fn pause(&mut self) {
        // Without a clock here the run's elapsed time is folded in by `tick`;
        // marking it paused at `played_ms` would lose up to one frame, which is
        // invisible in a waveform. `tick` freezes it exactly on the next frame.
        self.pending = false;
        if self.started.is_some() {
            self.paused_at_next_tick = true;
        }
    }

    /// Seeking keeps the play/pause state and clamps to the note.
    pub fn seek(&mut self, fraction: f32) {
        let fraction = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.played_ms = f64::from(fraction) * self.duration_ms as f64;
        self.ended = self.played_ms >= self.duration_ms as f64;
        if self.started.is_some() && !self.pending {
            // Restart the run from the new position on the next frame.
            self.started = None;
            self.pending = true;
            self.ended = false;
        }
    }

    pub fn stop(&mut self) {
        self.id = None;
        self.played_ms = 0.0;
        self.started = None;
        self.pending = false;
        self.ended = false;
        self.paused_at_next_tick = false;
    }

    /// Position in milliseconds at `now` (the frame clock).
    pub fn position_ms(&self, now: f64) -> f64 {
        let running = self
            .started
            .map(|start| (now - start).max(0.0) * 1000.0)
            .unwrap_or(0.0);
        (self.played_ms + running).clamp(0.0, self.duration_ms.max(1) as f64)
    }

    /// `0.0..=1.0` at `now`.
    pub fn progress(&self, now: f64) -> f32 {
        (self.position_ms(now) / self.duration_ms.max(1) as f64) as f32
    }

    /// Advance one frame. Returns true while the transport is moving (the
    /// waveform's played portion changes), and asks for the next frame only
    /// while the note plays: at rest it leaves the window with no timer.
    pub fn tick(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        if self.pending {
            self.pending = false;
            self.started = Some(now);
        }
        if self.paused_at_next_tick {
            self.paused_at_next_tick = false;
            if let Some(start) = self.started.take() {
                self.played_ms = (self.played_ms + (now - start).max(0.0) * 1000.0)
                    .clamp(0.0, self.duration_ms.max(1) as f64);
            }
            return true;
        }
        if self.started.is_some() {
            if self.progress(now) >= 1.0 {
                self.played_ms = self.duration_ms.max(1) as f64;
                self.started = None;
                self.ended = true;
                return true;
            }
            tx.wake_after(std::time::Duration::from_millis(16));
            return true;
        }
        false
    }
}

impl VoicePlay {
    /// The pause between frames is only visible for one frame; this is for the
    /// transport's own reach test.
    #[allow(dead_code)]
    fn pausing(&self) -> bool {
        self.paused_at_next_tick
    }
}

/// The bubble's transport row.
pub fn bubble(s: &AppState, msg: &Msg, sk: &Skin, mine: bool) -> El {
    let fg = if mine { Color::WHITE } else { sk.text };
    let dim = if mine {
        Color::WHITE.alpha(0.72)
    } else {
        sk.dim
    };
    let played = if mine { Color::WHITE } else { sk.accent };
    let rest = if mine {
        Color::WHITE.alpha(0.34)
    } else {
        sk.faint
    };
    let duration = msg
        .media_spec
        .as_ref()
        .and_then(|spec| spec.duration_ms)
        .unwrap_or(12_000)
        .max(1);
    let now = s.clock();
    let current = s.voice.is_current(&msg.id);
    let playing = current && s.voice.is_playing();
    let progress = if current { s.voice.progress(now) } else { 0.0 };
    let position = if current {
        s.voice.position_ms(now)
    } else {
        0.0
    };
    let amps = crate::timeline_media::waveform(crate::util::hash64(&msg.id), BARS);
    let played_bars = (progress * BARS as f32).round() as usize;

    let play_id = msg.id.clone();
    let button = el()
        .key(VoicePlayKey::new(&msg.id).as_str())
        .size(26.0, 26.0)
        .radius(13.0)
        .fill(if mine {
            Color::WHITE.alpha(0.28)
        } else {
            sk.accent.alpha(0.18)
        })
        .center()
        .press_scale(0.9)
        .focusable(false)
        .tip(if playing {
            "Pause voice message"
        } else {
            "Play voice message"
        })
        .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
            s.update(
                AppMsg::Media(crate::media_viewer::MediaMsg::VoiceToggle(play_id.clone())),
                tx,
            )
        })
        .child(
            text(if playing { "❚❚" } else { "▶" })
                .font(TextStyle::new(if playing { 9.0 } else { 10.0 }, 600.0))
                .color(fg)
                .a11y_hidden(),
        );

    let wave_id = msg.id.clone();
    let step_id = msg.id.clone();
    let limit_id = msg.id.clone();
    let wave = row()
        .key(VoiceWaveKey::new(&msg.id).as_str())
        .w(WAVE_W)
        .h(24.0)
        .items_center()
        .gap(BAR_GAP)
        .label("Voice message position")
        .on_step(move |s: &mut AppState, delta: i32, tx: &mut rune::Tx| {
            // NSSlider semantics: one arrow is one bar, Page Up/Down ten bars.
            // A seek on a note that is not current starts it there, exactly as a
            // press on the waveform does (the one `VoiceSeek` handler).
            let start = if s.voice.is_current(&step_id) {
                s.voice.progress(s.clock())
            } else {
                0.0
            };
            let fraction = (start + delta as f32 / BARS as f32).clamp(0.0, 1.0);
            s.update(
                AppMsg::Media(crate::media_viewer::MediaMsg::VoiceSeek {
                    id: step_id.clone(),
                    fraction,
                }),
                tx,
            );
        })
        .on_step_limit(move |s: &mut AppState, max: bool, tx: &mut rune::Tx| {
            s.update(
                AppMsg::Media(crate::media_viewer::MediaMsg::VoiceSeek {
                    id: limit_id.clone(),
                    fraction: if max { 1.0 } else { 0.0 },
                }),
                tx,
            );
        })
        .on_drag(
            move |s: &mut AppState, d: &mut rune::Drag, tx: &mut rune::Tx| {
                if d.w <= 0.0 {
                    return;
                }
                // A press or a drag on the waveform seeks: the played portion follows
                // the pointer, as it does in Beeper.
                s.update(
                    AppMsg::Media(crate::media_viewer::MediaMsg::VoiceSeek {
                        id: wave_id.clone(),
                        fraction: (d.x / d.w).clamp(0.0, 1.0),
                    }),
                    tx,
                );
            },
        )
        .children(amps.into_iter().enumerate().map(|(k, a)| {
            let height = (4.0 + a * 18.0).round();
            let fill = if current && k < played_bars {
                played
            } else {
                rest
            };
            el().w(BAR_W).h(height).radius(1.0).fill(fill)
        }));

    let label = if current && (playing || position > 0.0) {
        format!(
            "{} / {}",
            crate::timeline_media::duration_label(Some(position as u64)),
            crate::timeline_media::duration_label(Some(duration))
        )
    } else {
        crate::timeline_media::duration_label(Some(duration))
    };

    row()
        .w_full()
        .h(34.0)
        .items_center()
        .gap(7.0)
        .child(button)
        .child(wave)
        .child(
            text(label)
                .key(VoiceTimeKey::new(&msg.id).as_str())
                .font(TextStyle::new(10.5, 500.0).features("'tnum' 1"))
                .color(dim),
        )
}

/// A stacked variant for the lightbox's transport strip (unused for now, kept
/// because the video panel shares the same shape).
#[allow(dead_code)]
pub fn column(items: impl IntoIterator<Item = El>) -> El {
    col().gap(4.0).children(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Tx;

    fn note() -> VoicePlay {
        let mut voice = VoicePlay::default();
        voice.toggle("voice-1", 4_000);
        voice
    }

    #[test]
    fn a_note_plays_to_its_end_and_then_rests() {
        let mut voice = note();
        let mut tx = Tx::default();
        assert!(voice.tick(0.0, &mut tx), "the first tick starts the run");
        assert!(voice.is_playing());
        // Two seconds in.
        assert!(voice.tick(2.0, &mut tx));
        assert!(
            (voice.progress(2.0) - 0.5).abs() < 0.02,
            "{}",
            voice.progress(2.0)
        );
        // Past the end: the run stops and no further frame is asked for.
        assert!(voice.tick(4.5, &mut tx));
        assert!(!voice.is_playing());
        assert!(voice.ended);
        assert!((voice.progress(9.9) - 1.0).abs() < 0.001);
        let mut tx = Tx::default();
        assert!(!voice.tick(5.0, &mut tx), "an ended note is at rest");
    }

    #[test]
    fn pausing_freezes_the_position_and_stops_asking_for_frames() {
        let mut voice = note();
        let mut tx = Tx::default();
        voice.tick(0.0, &mut tx);
        voice.tick(1.0, &mut tx);
        voice.pause();
        assert!(voice.tick(1.02, &mut tx), "the pause lands on this frame");
        assert!(!voice.is_playing());
        let frozen = voice.position_ms(30.0);
        assert!((frozen - 1_000.0).abs() < 40.0, "{frozen}");
        let mut tx = Tx::default();
        assert!(!voice.tick(31.0, &mut tx), "a paused note rests");
    }

    #[test]
    fn a_different_note_starts_from_the_top() {
        let mut voice = note();
        let mut tx = Tx::default();
        voice.tick(0.0, &mut tx);
        voice.tick(2.0, &mut tx);
        voice.toggle("voice-2", 10_000);
        assert!(voice.is_current("voice-2"));
        assert_eq!(voice.position_ms(2.0), 0.0);
        voice.tick(2.0, &mut tx);
        assert!(voice.progress(3.0) > 0.05);
    }

    #[test]
    fn seeking_clamps_and_keeps_playing() {
        let mut voice = note();
        let mut tx = Tx::default();
        voice.tick(0.0, &mut tx);
        voice.tick(1.0, &mut tx);
        voice.seek(0.75);
        assert!((voice.position_ms(1.0) - 3_000.0).abs() < 40.0);
        voice.seek(2.0);
        assert!((voice.progress(1.0) - 1.0).abs() < 0.001);
        voice.seek(-1.0);
        assert_eq!(voice.position_ms(1.0), 0.0);
    }
}
