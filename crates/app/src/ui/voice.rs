//! Single-active voice-note player.
//!
//! A `playbin` pipeline is created when a note starts, driven by a 150 ms
//! position tick, and torn down (`NULL` + drop) when it stops or another note
//! starts. Only one pipeline exists at a time, so memory stays flat while
//! scrolling through a chat full of voice messages.

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Stdio};
use std::rc::Rc;
use std::sync::mpsc::Receiver;

#[derive(Clone, Copy, Debug, Default)]
pub struct Playback {
    pub playing: bool,
    pub position: f32,
    pub elapsed_ms: u64,
}

struct Active {
    key: String,
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    duration_ms: u64,
    position_ms: u64,
    paused: bool,
    ticks: u32,
    callback: Rc<dyn Fn(Playback)>,
}

pub struct VoicePlayer {
    active: RefCell<Option<Active>>,
    ticking: Cell<bool>,
    listeners: RefCell<Vec<(u64, String, Rc<dyn Fn(Playback)>)>>,
    next_listener: Cell<u64>,
}

impl Default for VoicePlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl VoicePlayer {
    pub fn new() -> Self {
        Self {
            active: RefCell::new(None),
            ticking: Cell::new(false),
            listeners: RefCell::new(Vec::new()),
            next_listener: Cell::new(1),
        }
    }

    /// Key of the note that currently owns the player.
    pub fn key(&self) -> Option<String> {
        self.active.borrow().as_ref().map(|a| a.key.clone())
    }

    pub fn is_playing(&self, key: &str) -> bool {
        self.active
            .borrow()
            .as_ref()
            .is_some_and(|a| a.key == key && !a.paused)
    }

    /// Subscribe to progress for `key`. Rows register on bind and unregister on
    /// unbind, so a note that starts while the row is already on screen still
    /// updates its pause glyph and waveform.
    pub fn listen(&self, key: &str, cb: Rc<dyn Fn(Playback)>) -> u64 {
        let id = self.next_listener.get();
        self.next_listener.set(id + 1);
        self.listeners.borrow_mut().push((id, key.to_owned(), cb));
        id
    }

    pub fn unlisten(&self, id: u64) {
        self.listeners.borrow_mut().retain(|(i, _, _)| *i != id);
    }

    fn notify(&self, pb: Playback) {
        let key = self.key();
        if let Some(key) = key {
            let callbacks: Vec<Rc<dyn Fn(Playback)>> = self
                .listeners
                .borrow()
                .iter()
                .filter(|(_, k, _)| *k == key)
                .map(|(_, _, cb)| cb.clone())
                .collect();
            for cb in callbacks {
                cb(pb);
            }
        }
    }

    /// `(fraction, elapsed_ms)` for the active note, if `key` owns the player.
    pub fn progress(&self, key: &str) -> Option<(f32, u64)> {
        let active = self.active.borrow();
        let active = active.as_ref().filter(|a| a.key == key)?;
        let fraction = if active.duration_ms > 0 {
            (active.position_ms as f32 / active.duration_ms as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Some((fraction, active.position_ms))
    }

    /// Play/pause `key`. Playback runs in a short-lived helper process (the
    /// same binary with `--voice-player`): GStreamer is lazily loaded there,
    /// and when the note stops the process exits so its plugin/audio buffers
    /// return to the OS instead of inflating the client's RSS.
    pub fn toggle(
        self: &Rc<Self>,
        key: String,
        path: PathBuf,
        duration_ms: Option<u64>,
        callback: Rc<dyn Fn(Playback)>,
    ) {
        if let Some(active) = self.active.borrow_mut().as_mut()
            && active.key == key
        {
            active.paused = !active.paused;
            let _ = writeln!(
                active.stdin,
                "{}",
                if active.paused { "pause" } else { "play" }
            );
            let _ = active.stdin.flush();
            let playback = Playback {
                playing: !active.paused,
                position: if active.duration_ms > 0 {
                    active.position_ms as f32 / active.duration_ms as f32
                } else {
                    0.0
                },
                elapsed_ms: active.position_ms,
            };
            (active.callback)(playback);
            return;
        }

        self.stop();

        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let child = std::process::Command::new(exe)
            .arg("--voice-player")
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else {
            return;
        };
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            return;
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            return;
        };
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
            {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });

        *self.active.borrow_mut() = Some(Active {
            key,
            child,
            stdin,
            lines,
            duration_ms: duration_ms.unwrap_or(0),
            position_ms: 0,
            paused: false,
            ticks: 0,
            callback,
        });
        if let Some(active) = self.active.borrow().as_ref() {
            (active.callback)(Playback {
                playing: true,
                position: 0.0,
                elapsed_ms: 0,
            });
        }
        self.ensure_ticker();
    }

    pub fn seek(&self, fraction: f32) {
        let mut guard = self.active.borrow_mut();
        let Some(active) = guard.as_mut() else {
            return;
        };
        let target = (fraction.clamp(0.0, 0.999) as f64 * active.duration_ms as f64) as u64;
        let _ = writeln!(active.stdin, "seek {target}");
        let _ = active.stdin.flush();
        active.position_ms = target;
        let playback = Playback {
            playing: !active.paused,
            position: if active.duration_ms > 0 {
                target as f32 / active.duration_ms as f32
            } else {
                0.0
            },
            elapsed_ms: target,
        };
        (active.callback)(playback);
    }

    pub fn stop(&self) {
        let Some(mut active) = self.active.borrow_mut().take() else {
            return;
        };
        let _ = writeln!(active.stdin, "stop");
        let _ = active.stdin.flush();
        let _ = active.child.kill();
        let _ = active.child.wait();
        (active.callback)(Playback::default());
    }

    fn ensure_ticker(self: &Rc<Self>) {
        if self.ticking.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(150), move || {
            let Some(player) = weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };
            if player.active.borrow().is_none() {
                player.ticking.set(false);
                return gtk::glib::ControlFlow::Break;
            }
            if player.tick() {
                gtk::glib::ControlFlow::Continue
            } else {
                player.ticking.set(false);
                gtk::glib::ControlFlow::Break
            }
        });
    }

    /// One position tick; returns false when playback ended and was released.
    fn tick(&self) -> bool {
        let mut ended = false;
        {
            let mut guard = self.active.borrow_mut();
            let Some(active) = guard.as_mut() else {
                return false;
            };
            active.ticks += 1;
            while let Ok(line) = active.lines.try_recv() {
                if line == "end" {
                    ended = true;
                    continue;
                }
                let mut parts = line.split_whitespace();
                if parts.next() == Some("pos") {
                    if let Some(ms) = parts.next().and_then(|v| v.parse::<u64>().ok()) {
                        active.position_ms = ms;
                    }
                    if let Some(dur) = parts.next().and_then(|v| v.parse::<u64>().ok())
                        && dur > 0
                    {
                        active.duration_ms = dur;
                    }
                }
            }
            if active.child.try_wait().ok().flatten().is_some() {
                ended = true;
            }
            let playing = !active.paused;
            let position = if active.duration_ms > 0 {
                (active.position_ms as f32 / active.duration_ms as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (active.callback)(Playback {
                playing,
                position,
                elapsed_ms: active.position_ms,
            });
        }
        self.notify(Playback {
            playing: self.active.borrow().as_ref().is_some_and(|a| !a.paused),
            position: self
                .active
                .borrow()
                .as_ref()
                .map(|a| {
                    if a.duration_ms > 0 {
                        (a.position_ms as f32 / a.duration_ms as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                })
                .unwrap_or(0.0),
            elapsed_ms: self
                .active
                .borrow()
                .as_ref()
                .map(|a| a.position_ms)
                .unwrap_or(0),
        });
        if ended {
            self.stop();
            return false;
        }
        true
    }
}

/// Start playback once the (possibly downloading) file is available. Used by
/// voice rows so a live note can be tapped before its bytes arrive.
pub fn play_when_ready(
    state: &Rc<crate::state::AppState>,
    media_id: &str,
    duration_ms: Option<u64>,
    callback: Rc<dyn Fn(Playback)>,
) {
    let key = media_id.to_owned();
    if let Some(path) = state.media_file(media_id) {
        state
            .voice
            .toggle(media_id.to_owned(), path, duration_ms, callback);
        return;
    }
    let state = state.clone();
    let id = media_id.to_owned();
    let attempts = Rc::new(Cell::new(0u32));
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(300), move || {
        if let Some(path) = state.media_file(&id) {
            state
                .voice
                .toggle(id.clone(), path, duration_ms, callback.clone());
            return gtk::glib::ControlFlow::Break;
        }
        let n = attempts.get() + 1;
        attempts.set(n);
        if n > 100 {
            state.flash_toast("This voice message could not be loaded");
            return gtk::glib::ControlFlow::Break;
        }
        gtk::glib::ControlFlow::Continue
    });
    let _ = key;
}
