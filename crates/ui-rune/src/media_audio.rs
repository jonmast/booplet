//! Voice-note audio (Batch C): a pure-Rust decoder, an output-sink seam, and
//! the one clip that is playing.
//!
//! ## Why this stack
//!
//! * **Decode:** `symphonia` reads the containers and codecs a bridge sends
//!   (Ogg/Vorbis, MP3, AAC-in-MP4, WAV, FLAC, Matroska) and `opuscule` decodes
//!   Opus, which symphonia does not implement. Both are pure Rust: no GStreamer,
//!   no libav, no `pkg-config` for decoding, and they are already in the
//!   workspace lock through Rune's optional macOS `ogg-audio` feature. Rune's
//!   `video/foreign.rs` uses the same pair for AVPlayer on macOS.
//! * **Output:** `cpal` on Linux only, through its ALSA host (which on a
//!   PipeWire desktop is PipeWire's ALSA plugin). It is a thin FFI layer over
//!   the system's libasound; the devshell gains `alsa-lib` for the build. The
//!   dependency is target-gated, so the aarch64-apple-darwin cross-check never
//!   builds `alsa-sys`; macOS keeps Rune's `Player` for video and stays silent
//!   for voice notes, exactly as before this batch.
//!
//! A 12 s mono note decodes to ~1.2 MB of PCM and a release note costs one
//! decode of the same fixture for the mock. GTK spawned a GStreamer helper
//! process per note; this path streams in-process from an in-memory clip.
//!
//! ## The seam
//!
//! Tests and headless QA never open an output device. [`AudioEngine::default`]
//! installs [`FakeSink`], which records every open/play/pause/seek/close and the
//! transport position the frame clock pushes into it. The real sink
//! (`cpal`, Linux) is built lazily on the first play, and its constructor
//! panics under the test harness or a `--snap`/`--trace`/`--script` run — the
//! same second line of defence as `attachment::picker::SystemPicker`.
//!
//! ## What the transport owns
//!
//! [`crate::media_voice::VoicePlay`] remains the clock: it asks for frames only
//! while playing and freezes on pause, which is what keeps a resting window at
//! zero frames. The engine mirrors its open/play/pause/seek/stop calls into the
//! sink and pushes the current position in on every playing frame, so a drift in
//! the audio callback is corrected without the waveform ever reading a second
//! clock.

use std::sync::Arc;
use std::sync::Mutex;

use beeper_lite_ui_model::model::MediaSpec;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{
    CODEC_TYPE_AAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP3, CODEC_TYPE_OPUS, CODEC_TYPE_PCM_S16LE,
    CODEC_TYPE_VORBIS, DecoderOptions,
};
use symphonia::core::errors::Error;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// The mock's voice note. It is the same fixture the tests decode, embedded so
/// the binary's mock inbox is audible without a source tree or a backend.
pub const MOCK_VOICE: &[u8] = include_bytes!("../tests/fixtures/voice-opus.ogg");

/// The longest clip decoded into memory. A 30-minute stereo note is ~340 MB of
/// PCM, well past a voice note; refusing is better than an OOM.
pub const MAX_SECONDS: u64 = 30 * 60;

/// The refusal a too-long note sees, whether it came from the container's
/// declared length or from decoding one sample past the limit.
const TOO_LONG: &str = "That voice note is too long to play here";

/// Interleaved 16-bit PCM at the source's own rate.
#[derive(Clone, Debug)]
pub struct Clip {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
}

impl Clip {
    /// Frames (one sample per channel).
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1) as usize
    }

    pub fn duration_ms(&self) -> u64 {
        let frames = self.frames() as u64;
        frames.saturating_mul(1000) / self.rate.max(1) as u64
    }

    /// One sample by frame and channel, duplicated for mono sources.
    pub fn sample(&self, frame: usize, channel: usize) -> i16 {
        let channels = self.channels.max(1) as usize;
        let channel = channel.min(channels - 1);
        self.samples
            .get(frame * channels + channel)
            .copied()
            .unwrap_or(0)
    }
}

/// Decode an encoded note (Ogg/Opus, Ogg/Vorbis, MP3, AAC-in-MP4, WAV, FLAC or
/// Matroska) into interleaved PCM. Returns a sentence fit for a toast on
/// anything this build cannot read.
pub fn decode(bytes: &[u8]) -> Result<Clip, String> {
    if bytes.is_empty() {
        return Err("The voice note is empty".into());
    }
    let stream = MediaSourceStream::new(
        Box::new(std::io::Cursor::new(bytes.to_vec())),
        Default::default(),
    );
    let options = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let mut format = symphonia::default::get_probe()
        .format(&Hint::new(), stream, &options, &MetadataOptions::default())
        .map_err(|e| format!("This audio format is not supported: {e}"))?
        .format;
    let Some(track) = format.tracks().iter().find(|track| {
        matches!(
            track.codec_params.codec,
            CODEC_TYPE_OPUS
                | CODEC_TYPE_VORBIS
                | CODEC_TYPE_MP3
                | CODEC_TYPE_AAC
                | CODEC_TYPE_FLAC
                | CODEC_TYPE_PCM_S16LE
        )
    }) else {
        return Err("No audio track this build can decode".into());
    };
    let (id, params) = (track.id, track.codec_params.clone());
    // The cheap refusal: a container that declares its length (WAV/RIFF, FLAC,
    // Ogg Opus, MP4) answers "too long" from the header, before a sample is
    // decoded. A 31-minute bridged note is then a few kB of reads, not ~173 MiB
    // of PCM.
    refuse_from_metadata(&params)?;
    let mut decoder = if params.codec == CODEC_TYPE_OPUS {
        Decoder::Opus(Box::new(OpusDecoder::new(
            params.extra_data.as_deref().unwrap_or_default(),
        )?))
    } else {
        Decoder::Symphonia {
            decoder: symphonia::default::get_codecs()
                .make(&params, &DecoderOptions::default())
                .map_err(|e| format!("No decoder for this audio: {e}"))?,
            buffer: None,
        }
    };
    let mut out = Clip {
        rate: params.sample_rate.unwrap_or(48_000).max(1),
        channels: 0,
        samples: Vec::new(),
    };
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(Error::ResetRequired) => break,
            Err(e) => return Err(format!("This voice note stopped decoding: {e}")),
        };
        if packet.track_id() != id {
            continue;
        }
        match &mut decoder {
            Decoder::Symphonia { decoder, buffer } => match decoder.decode(&packet) {
                Ok(audio) => {
                    let spec = *audio.spec();
                    out.rate = spec.rate.max(1);
                    out.channels = spec.channels.count() as u16;
                    let buffer = buffer
                        .get_or_insert_with(|| SampleBuffer::new(audio.capacity() as u64, spec));
                    if buffer.capacity() < audio.capacity() * spec.channels.count() {
                        *buffer = SampleBuffer::new(audio.capacity() as u64, spec);
                    }
                    buffer.copy_interleaved_ref(audio);
                    out.samples.extend_from_slice(buffer.samples());
                    too_long(&out)?;
                }
                // One damaged packet is skipped, as a player would.
                Err(Error::DecodeError(_)) => {}
                Err(e) => return Err(format!("This voice note stopped decoding: {e}")),
            },
            Decoder::Opus(opus) => {
                out.rate = 48_000;
                out.channels = opus.channels as u16;
                let pcm = opus.decode(&packet.data)?;
                out.samples.extend_from_slice(pcm);
                too_long(&out)?;
            }
        }
    }
    if out.channels == 0 || out.samples.is_empty() {
        return Err("No audio decoded".into());
    }
    // Ogg Opus ends at its last granule position, which counts the pre-skip
    // (RFC 7845 §4). Drop the padding so the reported duration is the clip's.
    if let (Decoder::Opus(opus), Some(end), true) = (&decoder, params.n_frames, bytes.starts_with(b"OggS"))
    {
        let keep = end
            .saturating_sub(opus.pre_skip as u64)
            .saturating_mul(opus.channels as u64);
        if keep > 0 && (keep as usize) < out.samples.len() {
            out.samples.truncate(keep as usize);
        }
    }
    Ok(out)
}

/// Refuse a note whose *container* says it is longer than [`MAX_SECONDS`],
/// before the decoder allocates anything. Containers without a frame count
/// (some Matroska/streamed files) fall through to the decode-time backstop,
/// [`too_long`].
fn refuse_from_metadata(params: &symphonia::core::codecs::CodecParameters) -> Result<(), String> {
    let (Some(frames), Some(rate)) = (params.n_frames, params.sample_rate) else {
        return Ok(());
    };
    if frames / u64::from(rate.max(1)) > MAX_SECONDS {
        return Err(TOO_LONG.into());
    }
    Ok(())
}

/// The decode-time backstop: one sample past the limit and the note is refused,
/// so a container that declares no length cannot grow the buffer without bound
/// (it still costs up to the limit of real PCM before the refusal).
fn too_long(clip: &Clip) -> Result<(), String> {
    let frames = clip.frames() as u64;
    if frames / clip.rate.max(1) as u64 > MAX_SECONDS {
        return Err(TOO_LONG.into());
    }
    Ok(())
}

enum Decoder {
    Symphonia {
        decoder: Box<dyn symphonia::core::codecs::Decoder>,
        buffer: Option<SampleBuffer<i16>>,
    },
    Opus(Box<OpusDecoder>),
}

/// Opus, from the `OpusHead` identification header (RFC 7845 §5.1), decoded by
/// `opuscule` — symphonia has no Opus decoder.
struct OpusDecoder {
    decoder: opuscule::Decoder,
    channels: usize,
    pre_skip: usize,
    /// Decoded frames still to drop for the pre-skip.
    skip: usize,
    gain: f32,
    buffer: Vec<f32>,
    out: Vec<i16>,
}

impl OpusDecoder {
    fn new(head: &[u8]) -> Result<Self, String> {
        if head.len() < 19 || &head[..8] != b"OpusHead" {
            return Err("That Opus note has no OpusHead header".into());
        }
        let channels = head[9] as usize;
        if head[18] != 0 || !(1..=2).contains(&channels) {
            return Err(format!(
                "Opus with {channels} channels is not supported (mono and stereo are)"
            ));
        }
        let pre_skip = u16::from_le_bytes([head[10], head[11]]) as usize;
        let gain_db = i16::from_le_bytes([head[16], head[17]]) as f32 / 256.0;
        let layout = if channels == 1 {
            opuscule::Channels::Mono
        } else {
            opuscule::Channels::Stereo
        };
        let decoder = opuscule::Decoder::new(opuscule::SampleRate::Hz48000, layout);
        // 120 ms is the longest packet.
        let buffer = vec![0.0; 5760 * channels];
        Ok(Self {
            decoder,
            channels,
            pre_skip,
            skip: pre_skip,
            gain: 10f32.powf(gain_db / 20.0),
            buffer,
            out: Vec::new(),
        })
    }

    fn decode(&mut self, packet: &[u8]) -> Result<&[i16], String> {
        self.out.clear();
        let frames = match self.decoder.decode(Some(packet), &mut self.buffer, false) {
            Ok(frames) => frames,
            // A damaged packet is skipped, as a player would.
            Err(opuscule::Error::InvalidPacket) => return Ok(&self.out),
            Err(e) => return Err(format!("Opus: {e}")),
        };
        let start = self.skip.min(frames);
        self.skip -= start;
        let gain = self.gain;
        let samples = &self.buffer[start * self.channels..frames * self.channels];
        self.out.extend(
            samples
                .iter()
                .map(|s| ((s * gain).clamp(-1.0, 1.0) * 32767.0) as i16),
        );
        Ok(&self.out)
    }
}

// ---------------------------------------------------------------------------
// The sink seam
// ---------------------------------------------------------------------------

/// Where a decoded clip goes. One implementation opens the output device; the
/// other records what a test wants to know. Nothing in `AppState` can tell them
/// apart.
pub trait AudioSink {
    /// A short name for traces and tests.
    fn label(&self) -> &'static str;

    /// Take a clip, at `at_ms`, paused. Replaces any previous clip.
    fn open(&mut self, id: &str, clip: Arc<Clip>, at_ms: u64) -> Result<(), String>;
    fn play(&mut self);
    fn pause(&mut self);
    fn seek(&mut self, ms: u64);
    /// The sink's own clock, in milliseconds from the start of the clip.
    fn position_ms(&self) -> u64;
    /// The frame clock's idea of the position. A real sink corrects a large
    /// drift; the fake records it so a test can see the transport moving.
    fn set_position(&mut self, _ms: u64) {}
    fn is_open(&self) -> bool;
    fn close(&mut self);
}

/// What a fake sink saw. Shared with the test that installed it.
#[derive(Debug, Default)]
pub struct FakeLog {
    /// `(message id, decoded duration ms, start ms)` per open.
    pub opened: Vec<(String, u64, u64)>,
    pub plays: u32,
    pub pauses: u32,
    pub seeks: Vec<u64>,
    pub closes: u32,
    /// The last position the transport pushed in (`AudioEngine::tick`).
    pub position_ms: u64,
    pub open: bool,
}

/// The test/headless sink. Opens nothing; records everything.
pub struct FakeSink {
    log: Arc<Mutex<FakeLog>>,
    clip: Option<Arc<Clip>>,
    at: u64,
    playing: bool,
}

impl FakeSink {
    pub fn new(log: Arc<Mutex<FakeLog>>) -> FakeSink {
        FakeSink {
            log,
            clip: None,
            at: 0,
            playing: false,
        }
    }
}

impl AudioSink for FakeSink {
    fn label(&self) -> &'static str {
        "fake sink"
    }

    fn open(&mut self, id: &str, clip: Arc<Clip>, at_ms: u64) -> Result<(), String> {
        self.at = at_ms;
        self.playing = false;
        let duration = clip.duration_ms();
        self.clip = Some(clip);
        if let Ok(mut log) = self.log.lock() {
            log.opened.push((id.to_string(), duration, at_ms));
            log.open = true;
        }
        Ok(())
    }

    fn play(&mut self) {
        self.playing = true;
        if let Ok(mut log) = self.log.lock() {
            log.plays = log.plays.saturating_add(1);
        }
    }

    fn pause(&mut self) {
        self.playing = false;
        if let Ok(mut log) = self.log.lock() {
            log.pauses = log.pauses.saturating_add(1);
        }
    }

    fn seek(&mut self, ms: u64) {
        self.at = ms;
        if let Ok(mut log) = self.log.lock() {
            log.seeks.push(ms);
            log.position_ms = ms;
        }
    }

    fn position_ms(&self) -> u64 {
        self.at
    }

    fn set_position(&mut self, ms: u64) {
        if self.playing {
            self.at = ms;
            if let Ok(mut log) = self.log.lock() {
                log.position_ms = ms;
            }
        }
    }

    fn is_open(&self) -> bool {
        self.clip.is_some()
    }

    fn close(&mut self) {
        self.clip = None;
        self.playing = false;
        if let Ok(mut log) = self.log.lock() {
            log.closes = log.closes.saturating_add(1);
            log.open = false;
        }
    }
}

/// The guard the real sink shares with the picker seam: a test (or a headless
/// scene) that somehow got one must fail before it can touch a device.
#[cfg(target_os = "linux")]
#[allow(clippy::panic)] // The one permitted panic: a seam guard, like the picker's.
fn refuse_in_tests() {
    if crate::attachment::picker::tests_active() || crate::settings::tooling_run() {
        // The one permitted panic outside a test body: it is a test-setup bug,
        // not a runtime state, and it must fire before ALSA is opened.
        panic!(
            "the real audio sink must never be opened in tests or headless runs; \
             AudioEngine::default() installs media_audio::FakeSink"
        );
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    /// Position in source frames, Q16.16, so a fractional resampling step keeps
    /// its fraction across callbacks without a lock.
    const ONE: u64 = 1 << 16;

    struct Shared {
        pos: AtomicU64,
        ended: AtomicBool,
    }

    /// cpal through ALSA. Built on the first play, never at startup.
    pub struct CpalSink {
        stream: Option<cpal::Stream>,
        shared: Arc<Shared>,
        rate: u32,
        frames: u64,
        open: bool,
    }

    impl CpalSink {
        pub fn new() -> CpalSink {
            refuse_in_tests();
            CpalSink {
                stream: None,
                shared: Arc::new(Shared {
                    pos: AtomicU64::new(0),
                    ended: AtomicBool::new(false),
                }),
                rate: 48_000,
                frames: 0,
                open: false,
            }
        }

        fn build(&mut self, clip: Arc<Clip>, at_ms: u64) -> Result<(), String> {
            refuse_in_tests();
            let host = cpal::default_host();
            let device = host
                .default_output_device()
                .ok_or_else(|| "No audio output device".to_string())?;
            let supported = device
                .default_output_config()
                .map_err(|e| format!("No audio output format: {e}"))?;
            let format = supported.sample_format();
            let config: cpal::StreamConfig = supported.into();
            let out_channels = config.channels.max(1) as usize;
            let rate = config.sample_rate.max(1);
            self.rate = clip.rate.max(1);
            self.frames = clip.frames() as u64;
            let start = (u128::from(at_ms) * u128::from(self.rate) / 1000) as u64;
            self.shared = Arc::new(Shared {
                pos: AtomicU64::new(start << 16),
                ended: AtomicBool::new(false),
            });
            let shared = Arc::clone(&self.shared);
            let step = self.rate as f64 / rate as f64;
            let step_q = (step * ONE as f64).round() as u64;
            let stream = match format {
                cpal::SampleFormat::F32 => build_stream::<f32>(
                    &device,
                    &config,
                    shared,
                    clip,
                    out_channels,
                    step_q,
                ),
                cpal::SampleFormat::I16 => build_stream::<i16>(
                    &device,
                    &config,
                    shared,
                    clip,
                    out_channels,
                    step_q,
                ),
                cpal::SampleFormat::U16 => build_stream::<u16>(
                    &device,
                    &config,
                    shared,
                    clip,
                    out_channels,
                    step_q,
                ),
                cpal::SampleFormat::I32 => build_stream::<i32>(
                    &device,
                    &config,
                    shared,
                    clip,
                    out_channels,
                    step_q,
                ),
                other => Err(format!("Unsupported audio sample format {other}")),
            }?;
            self.stream = Some(stream);
            self.open = true;
            Ok(())
        }
    }

    fn build_stream<T>(
        device: &cpal::Device,
        config: &cpal::StreamConfig,
        shared: Arc<Shared>,
        clip: Arc<Clip>,
        out_channels: usize,
        step_q: u64,
    ) -> Result<cpal::Stream, String>
    where
        T: cpal::SizedSample + cpal::FromSample<f32>,
    {
        let src_channels = clip.channels.max(1) as usize;
        let frames = clip.frames() as u64;
        let err = |e: cpal::Error| eprintln!("audio: output stream error: {e}");
        device
            .build_output_stream(
                config.clone(),
                move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                    let mut pos = shared.pos.load(Ordering::Relaxed);
                    for frame in out.chunks_mut(out_channels) {
                        let index = if shared.ended.load(Ordering::Relaxed) {
                            frames
                        } else {
                            pos >> 16
                        };
                        if index >= frames {
                            for sample in frame {
                                *sample = T::from_sample(0.0);
                            }
                            continue;
                        }
                        for (channel, sample) in frame.iter_mut().enumerate() {
                            let value = clip.sample(index as usize, channel.min(src_channels - 1));
                            *sample = T::from_sample(f32::from(value) / 32768.0);
                        }
                        pos = pos.saturating_add(step_q);
                    }
                    if (pos >> 16) >= frames {
                        shared.ended.store(true, Ordering::Relaxed);
                    }
                    shared.pos.store(pos, Ordering::Relaxed);
                },
                err,
                None,
            )
            .map_err(|e| format!("Could not open the audio output: {e}"))
    }

    impl AudioSink for CpalSink {
        fn label(&self) -> &'static str {
            "cpal (ALSA)"
        }

        fn open(&mut self, _id: &str, clip: Arc<Clip>, at_ms: u64) -> Result<(), String> {
            self.close();
            self.build(clip, at_ms)
        }

        fn play(&mut self) {
            if let Some(stream) = &self.stream {
                let _ = stream.play();
            }
        }

        fn pause(&mut self) {
            if let Some(stream) = &self.stream {
                let _ = stream.pause();
            }
        }

        fn seek(&mut self, ms: u64) {
            let frame = (u128::from(ms) * u128::from(self.rate.max(1)) / 1000) as u64;
            self.shared.pos.store(frame.min(self.frames) << 16, Ordering::Relaxed);
            self.shared.ended.store(false, Ordering::Relaxed);
        }

        fn position_ms(&self) -> u64 {
            let frame = self.shared.pos.load(Ordering::Relaxed) >> 16;
            (u128::from(frame) * 1000 / u128::from(self.rate.max(1))) as u64
        }

        fn set_position(&mut self, ms: u64) {
            let drift = ms.abs_diff(self.position_ms());
            // The callback is the authority; only a lost/garbled stream needs
            // the frame clock's estimate to put it back on the note.
            if drift > 400 {
                self.seek(ms);
            }
        }

        fn is_open(&self) -> bool {
            self.open
        }

        fn close(&mut self) {
            self.stream = None;
            self.open = false;
        }
    }
}

// ---------------------------------------------------------------------------
// The engine
// ---------------------------------------------------------------------------

/// The one playing voice note: a decoded clip, a lazy sink and the key of a
/// fetch that is in flight.
pub struct AudioEngine {
    sink: Option<Box<dyn AudioSink>>,
    factory: Option<Box<dyn Fn() -> Box<dyn AudioSink>>>,
    /// The fake sink's log, when this engine is the test/headless one.
    fake: Option<Arc<Mutex<FakeLog>>>,
    clip: Option<(String, Arc<Clip>)>,
    /// The note the sink currently holds (for pause/resume without reopening).
    current: Option<String>,
    /// `(message id, media key)` for a live note waiting on its bytes.
    pending: Option<(String, String)>,
    pub last_error: Option<String>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        let log = Arc::new(Mutex::new(FakeLog::default()));
        AudioEngine {
            sink: Some(Box::new(FakeSink::new(Arc::clone(&log)))),
            factory: None,
            fake: Some(log),
            clip: None,
            current: None,
            pending: None,
            last_error: None,
        }
    }
}

impl AudioEngine {
    /// The test/headless engine: a fake sink and nothing else.
    pub fn fake() -> AudioEngine {
        AudioEngine::default()
    }

    /// The binary's engine: opens a real sink on the first play. On a platform
    /// without one (macOS, where Rune's `Player` owns video and this batch adds
    /// no CoreAudio link) it stays the fake sink and reports the gap once.
    pub fn system() -> AudioEngine {
        #[cfg(target_os = "linux")]
        {
            AudioEngine {
                sink: None,
                factory: Some(Box::new(|| Box::new(system::CpalSink::new()))),
                fake: None,
                clip: None,
                current: None,
                pending: None,
                last_error: None,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let mut engine = AudioEngine::default();
            engine.last_error = Some("Voice notes are silent in this macOS build".into());
            engine
        }
    }

    /// The fake sink's log, for tests and traces. `None` for the real engine.
    pub fn fake_log(&self) -> Option<Arc<Mutex<FakeLog>>> {
        self.fake.as_ref().map(Arc::clone)
    }

    pub fn is_real(&self) -> bool {
        self.sink
            .as_ref()
            .map(|sink| sink.label() == "cpal (ALSA)")
            .unwrap_or(self.factory.is_some())
    }

    /// The decoded clip for `id`, when it has arrived.
    pub fn has_clip(&self, id: &str) -> bool {
        self.clip.as_ref().is_some_and(|(clip_id, _)| clip_id == id)
    }

    pub fn duration_ms(&self, id: &str) -> Option<u64> {
        self.clip
            .as_ref()
            .filter(|(clip_id, _)| clip_id == id)
            .map(|(_, clip)| clip.duration_ms())
    }

    /// A live note needs its bytes: remember the key the backend will answer
    /// with. `None` when the clip is already decoded or a fetch is in flight.
    pub fn want(&mut self, id: &str, spec: &MediaSpec) -> Option<String> {
        if self.has_clip(id) || spec.mxc.is_empty() {
            return None;
        }
        let key = format!("audio:{}", spec.cache_key(1));
        if self.pending.as_ref().is_some_and(|(_, k)| k == &key) {
            return None;
        }
        self.pending = Some((id.to_string(), key.clone()));
        Some(key)
    }

    /// The key a pending fetch will arrive under, for `MediaFailed`.
    pub fn pending_key(&self) -> Option<&str> {
        self.pending.as_ref().map(|(_, key)| key.as_str())
    }

    /// A fetch failed. True when it was the note this engine was waiting for;
    /// the caller toasts [`Self::last_error`].
    pub fn failed(&mut self, key: &str) -> bool {
        let ours = self
            .pending
            .as_ref()
            .is_some_and(|(_, pending)| pending == key);
        if ours {
            self.pending = None;
            self.last_error = Some("Could not load that voice note".into());
        }
        ours
    }

    /// A fetched note arrived. `Some(id)` means it was ours (decoded or with a
    /// decode error in [`Self::last_error`]); `None` leaves the bytes to the
    /// image path.
    pub fn loaded(&mut self, key: &str, bytes: &[u8]) -> Option<String> {
        let (id, _) = self
            .pending
            .as_ref()
            .filter(|(_, pending)| pending == key)?
            .clone();
        self.pending = None;
        match decode(bytes) {
            Ok(clip) => {
                self.clip = Some((id.clone(), Arc::new(clip)));
            }
            Err(why) => self.last_error = Some(why),
        }
        Some(id)
    }

    /// The mock's note: the embedded fixture, decoded once per process. Mock
    /// rows carry no bytes and the mock backend fetches nothing, so this is what
    /// makes the demo audible.
    pub fn load_mock(&mut self, id: &str) -> Result<u64, String> {
        if let Some(duration) = self.duration_ms(id) {
            return Ok(duration);
        }
        static MOCK: std::sync::OnceLock<Result<Arc<Clip>, String>> = std::sync::OnceLock::new();
        let clip = MOCK.get_or_init(|| decode(MOCK_VOICE).map(Arc::new));
        match clip {
            Ok(clip) => {
                let duration = clip.duration_ms();
                self.clip = Some((id.to_string(), Arc::clone(clip)));
                Ok(duration)
            }
            Err(why) => {
                self.last_error = Some(why.clone());
                Err(why.clone())
            }
        }
    }

    /// The fetched note arrived and is for `id`: the decoded duration, or the
    /// decode error.
    pub fn finish(&mut self, id: &str) -> Result<u64, String> {
        self.duration_ms(id).ok_or_else(|| {
            self.last_error
                .clone()
                .unwrap_or_else(|| "Could not read that voice note".into())
        })
    }

    fn ensure_sink(&mut self) -> Result<(), String> {
        if self.sink.is_none() && let Some(factory) = &self.factory {
            self.sink = Some(factory());
        }
        if self.sink.is_none() {
            return Err("This build has no audio output".into());
        }
        Ok(())
    }

    /// Start (or move to) `id` at `at_ms`. One stream at a time: opening a new
    /// clip closes the old one first.
    pub fn start(&mut self, id: &str, at_ms: u64) -> Result<(), String> {
        self.ensure_sink()?;
        let clip = self
            .clip
            .as_ref()
            .filter(|(clip_id, _)| clip_id == id)
            .map(|(_, clip)| Arc::clone(clip))
            .ok_or_else(|| "The voice note's bytes have not arrived".to_string())?;
        self.last_error = None;
        match self.sink.as_mut() {
            Some(sink) => {
                if self.current.as_deref() == Some(id) && sink.is_open() {
                    // Resume without rebuilding the device stream: pause/resume
                    // through one ALSA stream is what keeps it from clicking.
                    sink.seek(at_ms);
                } else {
                    sink.open(id, clip, at_ms)?;
                }
                sink.play();
                self.current = Some(id.to_string());
                Ok(())
            }
            None => Err("This build has no audio output".into()),
        }
    }

    pub fn pause(&mut self) {
        if let Some(sink) = self.sink.as_mut() {
            sink.pause();
        }
    }

    pub fn seek(&mut self, ms: u64) {
        if let Some(sink) = self.sink.as_mut() {
            sink.seek(ms);
        }
    }

    /// Push the frame clock's position into the sink (real: drift correction;
    /// fake: the position a test asserts).
    pub fn tick(&mut self, ms: u64) {
        if let Some(sink) = self.sink.as_mut() {
            sink.set_position(ms);
        }
    }

    pub fn position_ms(&self) -> u64 {
        self.sink.as_ref().map(|sink| sink.position_ms()).unwrap_or(0)
    }

    pub fn is_open(&self) -> bool {
        self.sink.as_ref().is_some_and(|sink| sink.is_open())
    }

    /// Stop the sound but keep the decoded clip, so pressing play on an ended
    /// note replays it without another download or decode.
    pub fn end(&mut self) {
        if let Some(sink) = self.sink.as_mut() {
            sink.close();
        }
        self.current = None;
    }

    /// Stop and release the clip. Called on a chat switch and close; `poll`
    /// never keeps a silent stream around.
    pub fn stop(&mut self) {
        if let Some(sink) = self.sink.as_mut() {
            sink.close();
        }
        self.clip = None;
        self.current = None;
        self.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
        )
        .unwrap_or_default()
    }

    fn rms(clip: &Clip) -> f64 {
        let mid = &clip.samples[clip.samples.len() / 4..clip.samples.len() * 3 / 4];
        (mid.iter().map(|&s| (f64::from(s) / 32768.0).powi(2)).sum::<f64>()
            / mid.len().max(1) as f64)
            .sqrt()
    }

    #[test]
    fn decodes_ogg_opus_mp3_aac_flac_and_wav_with_their_durations() {
        for (name, rate, seconds) in [
            ("voice-opus.ogg", 48_000, 12.4),
            ("voice-note.mp3", 44_100, 1.0),
            ("voice-note.m4a", 44_100, 1.0),
            ("voice-note.flac", 44_100, 1.0),
            ("voice-note.wav", 44_100, 1.0),
        ] {
            let clip = decode(&fixture(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(clip.rate, rate, "{name}");
            assert_eq!(clip.channels, 1, "{name}");
            let duration = clip.duration_ms() as f64 / 1000.0;
            assert!((duration - seconds).abs() < 0.08, "{name}: {duration}");
            assert!((0.03..0.9).contains(&rms(&clip)), "{name}: rms {}", rms(&clip));
        }
    }

    /// A 44-byte RIFF/WAVE header whose `data` chunk claims `seconds` of
    /// 8 kHz mono s16, with a tiny payload: the container's own frame count is
    /// the whole truth until something decodes.
    fn wav_header_only(seconds: u32) -> Vec<u8> {
        let data_len = seconds * 8_000 * 2;
        let mut out = Vec::with_capacity(44 + 64);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&8_000u32.to_le_bytes()); // rate
        out.extend_from_slice(&(8_000u32 * 2).to_le_bytes()); // byte rate
        out.extend_from_slice(&2u16.to_le_bytes()); // block align
        out.extend_from_slice(&16u16.to_le_bytes()); // bits
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(&[0u8; 64]); // far less than the header claims
        out
    }

    #[test]
    fn a_long_note_is_refused_from_the_container_before_it_decodes() {
        // 31 minutes declared, 64 bytes present: a decode would run out of
        // stream; the metadata check answers first (and allocates nothing).
        let bytes = wav_header_only(31 * 60);
        let err = decode(&bytes).expect_err("a 31-minute note is refused");
        assert_eq!(err, TOO_LONG, "the cheap header check answered");
    }

    #[test]
    fn the_container_frame_count_decides_before_the_decoder_runs() {
        let mut params = symphonia::core::codecs::CodecParameters::default();
        params.sample_rate = Some(48_000);
        params.n_frames = Some(30 * 60 * 48_000);
        assert_eq!(refuse_from_metadata(&params), Ok(()), "exactly 30 minutes");
        params.n_frames = Some(30 * 60 * 48_000 + 48_000);
        assert_eq!(refuse_from_metadata(&params), Err(TOO_LONG.into()));
        // A container with no frame count is the backstop's job, not a refusal.
        params.n_frames = None;
        assert_eq!(refuse_from_metadata(&params), Ok(()));
    }

    #[test]
    fn the_sample_count_backstop_refuses_one_sample_past_the_limit() {
        // No allocation worth speaking of: rate 1 means MAX_SECONDS + 1 samples.
        let clip = Clip {
            rate: 1,
            channels: 1,
            samples: vec![0; MAX_SECONDS as usize + 1],
        };
        assert_eq!(too_long(&clip), Err(TOO_LONG.into()));
        let at_limit = Clip {
            rate: 1,
            channels: 1,
            samples: vec![0; MAX_SECONDS as usize],
        };
        assert_eq!(too_long(&at_limit), Ok(()));
    }

    #[test]
    fn nonsense_bytes_are_a_sentence_not_a_crash() {
        for bytes in [b"not audio".as_slice(), b"OggS but not really", b""] {
            assert!(decode(bytes).is_err());
        }
    }

    #[test]
    fn the_fake_sink_records_open_play_pause_seek_and_close() {
        let mut engine = AudioEngine::fake();
        let log = engine.fake_log().expect("fake log");
        engine.load_mock("voice-1").expect("the fixture decodes");
        engine.start("voice-1", 0).expect("the fake opens");
        engine.tick(250);
        engine.pause();
        engine.seek(1_500);
        engine.stop();
        let seen = log.lock().expect("log");
        assert_eq!(seen.opened.len(), 1);
        assert_eq!(seen.opened[0].0, "voice-1");
        assert!((seen.opened[0].1 as i64 - 12_400).abs() < 80);
        assert_eq!(seen.plays, 1);
        assert_eq!(seen.pauses, 1);
        assert_eq!(seen.seeks, vec![1_500]);
        assert_eq!(seen.closes, 1);
        assert!(!seen.open);
        assert_eq!(seen.position_ms, 1_500, "the seek is the last position");
    }

    #[test]
    fn a_second_note_replaces_the_first_stream() {
        let mut engine = AudioEngine::fake();
        let log = engine.fake_log().expect("fake log");
        engine.load_mock("first").expect("decode");
        engine.start("first", 0).expect("open");
        engine.load_mock("second").expect("decode");
        engine.start("second", 3_000).expect("open");
        let seen = log.lock().expect("log");
        assert_eq!(seen.opened.len(), 2, "one open per note");
        assert_eq!(seen.opened[1].2, 3_000, "seeked open");
        assert_eq!(seen.closes, 0, "the sink is reused, not closed");
    }

    #[test]
    fn ending_keeps_the_clip_for_replay_and_stop_releases_it() {
        let mut engine = AudioEngine::fake();
        let log = engine.fake_log().expect("fake log");
        engine.load_mock("note").expect("decode");
        engine.start("note", 0).expect("open");
        engine.end();
        assert!(!engine.is_open(), "the stream is gone");
        assert!(engine.has_clip("note"), "the decoded note is kept");
        engine.start("note", 0).expect("replay");
        assert_eq!(log.lock().expect("log").opened.len(), 2);
        engine.stop();
        assert!(!engine.has_clip("note"), "a chat switch releases it");
    }

    #[test]
    fn the_embedded_mock_note_is_the_opus_fixture() {
        assert!(MOCK_VOICE.starts_with(b"OggS"));
        let clip = decode(MOCK_VOICE).expect("the embedded note decodes");
        assert!((clip.duration_ms() as i64 - 12_400).abs() < 80);
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[should_panic(expected = "the real audio sink must never be opened")]
    fn the_real_sink_refuses_the_test_harness() {
        crate::attachment::picker::note_test_harness();
        let _ = super::system::CpalSink::new();
    }
}
