//! Local media assets for the mock backend and audio-file staging for the live
//! media cache.
//!
//! Voice notes must be real playable files for GStreamer, so the mock
//! synthesises a short tone once per process; the viewer's video path similarly
//! asks GStreamer for a tiny VP8/WebM test clip. Everything lives under
//! `/tmp/opencode/beeper-lite` and is regenerated only when missing.

use std::path::PathBuf;

use gstreamer as gst;
use gstreamer::prelude::*;

pub fn cache_dir() -> PathBuf {
    let dir = PathBuf::from("/tmp/opencode/beeper-lite");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Write decoded audio (live backend: matrix-sdk already decrypted it) to a
/// predictable file so GStreamer can play it.
pub fn stage_audio(key: &str, bytes: &[u8]) -> Option<PathBuf> {
    let name = format!("audio-{:016x}.bin", crate::util::hash64(key));
    let path = cache_dir().join(name);
    if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) == bytes.len() as u64 {
        return Some(path);
    }
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

/// Stage a full video file (live backend).
pub fn stage_video(key: &str, bytes: &[u8]) -> Option<PathBuf> {
    let name = format!("video-{:016x}.webm", crate::util::hash64(key));
    let path = cache_dir().join(name);
    if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) == bytes.len() as u64 {
        return Some(path);
    }
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

/// A 4-second 440 Hz tone, generated on first use.
pub fn mock_voice_file() -> Option<PathBuf> {
    let path = cache_dir().join("mock-voice.wav");
    if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 44 {
        return Some(path);
    }
    let rate = 22_050u32;
    let seconds = 12u32;
    let samples = rate * seconds;
    let mut pcm = Vec::with_capacity((samples * 2) as usize);
    for i in 0..samples {
        let t = i as f32 / rate as f32;
        // Gentle two-note pattern with a fade in/out so the waveform reads.
        let freq = if (i / (rate / 2)) % 2 == 0 {
            440.0
        } else {
            554.37
        };
        let fade = (i as f32 / 900.0).min(1.0) * ((samples - i) as f32 / 1400.0).min(1.0);
        let envelope = 0.22 * fade;
        let sample = (t * freq * std::f32::consts::TAU).sin() * envelope;
        pcm.extend_from_slice(&((sample * i16::MAX as f32) as i16).to_le_bytes());
    }
    let mut wav = Vec::with_capacity(44 + pcm.len());
    let data_len = pcm.len() as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&pcm);
    std::fs::write(&path, wav).ok()?;
    Some(path)
}

/// Voice playback helper process (`beeper-lite --voice-player <file>`).
///
/// Runs `playbin` in a short-lived child so the client process never pays for
/// GStreamer's plugin registry, audio backends and buffers. Position is printed
/// as `pos <ms> <duration_ms>`; stdin accepts `pause`, `play`, `seek <ms>` and
/// `stop`.
pub fn voice_player_main(path: &str) -> i32 {
    if gst::init().is_err() {
        return 2;
    }
    let Ok(playbin) = gst::ElementFactory::make("playbin").build() else {
        return 3;
    };
    let uri = format!("file://{}", std::path::Path::new(path).to_string_lossy());
    playbin.set_property("uri", &uri);
    if std::env::var("BEEPER_AUDIO_SINK").as_deref() == Ok("fakesink")
        && let Ok(sink) = gst::ElementFactory::make("fakesink")
            .property("sync", true)
            .build()
    {
        playbin.set_property("audio-sink", &sink);
    }
    if playbin.set_state(gst::State::Playing).is_err() {
        return 4;
    }

    let pipeline = std::sync::Arc::new(playbin);
    {
        let pipeline = pipeline.clone();
        std::thread::spawn(move || {
            use std::io::BufRead;
            let stdin = std::io::stdin();
            for line in stdin.lock().lines().map_while(Result::ok) {
                let mut parts = line.split_whitespace();
                match parts.next() {
                    Some("pause") => {
                        let _ = pipeline.set_state(gst::State::Paused);
                    }
                    Some("play") => {
                        let _ = pipeline.set_state(gst::State::Playing);
                    }
                    Some("stop") => {
                        let _ = pipeline.set_state(gst::State::Null);
                        std::process::exit(0);
                    }
                    Some("seek") => {
                        if let Some(ms) = parts.next().and_then(|v| v.parse::<u64>().ok()) {
                            let _ = pipeline.seek_simple(
                                gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT,
                                gst::ClockTime::from_mseconds(ms),
                            );
                        }
                    }
                    _ => {}
                }
            }
            // Parent closed stdin (app quit): stop and go away.
            let _ = pipeline.set_state(gst::State::Null);
            std::process::exit(0);
        });
    }

    use std::io::Write;
    let mut silent_ticks = 0;
    loop {
        let pos = pipeline
            .query_position::<gst::ClockTime>()
            .map(|p| p.mseconds())
            .unwrap_or(0);
        let dur = pipeline
            .query_duration::<gst::ClockTime>()
            .map(|d| d.mseconds())
            .unwrap_or(0);
        let mut out = std::io::stdout();
        let _ = writeln!(out, "pos {pos} {dur}");
        let _ = out.flush();
        if pipeline.query_position::<gst::ClockTime>().is_none() {
            silent_ticks += 1;
            if silent_ticks > 6 {
                break;
            }
        } else {
            silent_ticks = 0;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = pipeline.set_state(gst::State::Null);
    let mut out = std::io::stdout();
    let _ = writeln!(out, "end");
    let _ = out.flush();
    0
}

/// A 3-second 640×360 VP8/WebM test clip, generated once with GStreamer.
pub fn mock_video_file() -> Option<PathBuf> {
    let path = cache_dir().join("mock-video.webm");
    if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 1024 {
        return Some(path);
    }
    gst::init().ok()?;
    let pipeline = gst::Pipeline::new();
    let src = gst::ElementFactory::make("videotestsrc")
        .property("num-buffers", 90i32)
        .build()
        .ok()?;
    let caps = gst::ElementFactory::make("capsfilter")
        .property(
            "caps",
            gst::Caps::builder("video/x-raw")
                .field("width", 640i32)
                .field("height", 360i32)
                .field("framerate", gst::Fraction::new(30, 1))
                .build(),
        )
        .build()
        .ok()?;
    let enc = gst::ElementFactory::make("vp8enc")
        .property("deadline", 1_000_000i64)
        .build()
        .ok()?;
    let mux = gst::ElementFactory::make("webmmux").build().ok()?;
    let sink = gst::ElementFactory::make("filesink")
        .property("location", path.to_string_lossy().to_string())
        .build()
        .ok()?;
    pipeline.add_many([&src, &caps, &enc, &mux, &sink]).ok()?;
    gst::Element::link_many([&src, &caps, &enc, &mux, &sink]).ok()?;
    pipeline.set_state(gst::State::Playing).ok()?;
    if let Some(bus) = pipeline.bus() {
        let _ = bus.timed_pop_filtered(
            gst::ClockTime::from_seconds(15),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        );
    }
    let _ = pipeline.set_state(gst::State::Null);
    drop(pipeline);
    if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 1024 {
        Some(path)
    } else {
        None
    }
}
