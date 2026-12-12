//! Playback engine: one thread decodes, resamples and equalises audio into a
//! ring buffer that the sound card callback drains. Because the next track is
//! decoded into the same buffer the moment the current one ends, transitions
//! are gapless.

pub mod crossfade;
pub mod dsp;
pub mod latency;
pub mod noise;
pub mod over;
pub mod stream;
pub mod tap;
#[cfg(target_os = "linux")]
pub(crate) mod realtime;

use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use dsp::{Converter, EqSettings, Equalizer};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_MP3, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

/// Seeks to at least this far in (seconds) go by the file's size where the format allows.
const COARSE_FROM: f64 = 600.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    File(PathBuf),
    Http { url: String, auth: String, cache: PathBuf },
}

impl Source {
    /// The same file, wherever it is coming from.
    fn same(&self, other: &Source) -> bool {
        match (self, other) {
            (Source::File(a), Source::File(b)) => a == b,
            (Source::Http { url: a, cache: x, .. }, Source::Http { url: b, cache: y, .. }) => a == b && x == y,
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TrackReq {
    pub token: u64,
    pub source: Source,
    /// Linear gain (volume normalisation); 1.0 = untouched.
    pub gain: f32,
    /// Track length in seconds (0 if unknown); used to judge how much to buffer.
    pub duration: f64,
    /// As the following track: how it comes in over the end of the one before (None: right
    /// after it, gaplessly).
    pub crossfade: Option<crossfade::Crossfade>,
}

enum Cmd {
    Play { req: TrackReq, start: f64, paused: bool },
    SetNext(Option<TrackReq>),
    Seek(f64),
    Stop,
    /// Nothing to do; just wakes the decode thread (e.g. after un-pausing).
    Wake,
}

#[derive(Clone, Debug)]
pub enum Event {
    /// The track with this token became audible.
    Started { token: u64 },
    Position { token: u64, secs: f64 },
    /// Playback is waiting for the network (true) or has caught up again (false).
    Buffering { token: u64, on: bool },
    /// Playback ran off the end of the queue.
    Ended,
    Error { token: u64, message: String },
}

/// State shared with the sound card callback.
struct Out {
    volume: AtomicU32,
    paused: AtomicBool,
    /// Output is held back while the download catches up.
    hold: AtomicBool,
    flush: AtomicBool,
    broken: AtomicBool,
    /// Frames taken out of the ring buffer since start.
    consumed: AtomicU64,
    /// The tuner's static, and how far the music is turned up under it.
    tuner: noise::Levels,
    /// The sound card's sample rate (0 until one is open).
    rate: AtomicU32,
    /// What is played over the music (`over.rs`). The callback only ever tries the lock.
    over: Mutex<Option<over::Voice>>,
    /// What is playing, for the show's moving pictures (`tap.rs`).
    tap: tap::Tap,
    /// Which tracks the callback's frames belong to (the decode thread keeps it up to date).
    playing: Mutex<Playing>,
}

/// Which track each frame the callback takes belongs to, and where in it: for pictures that
/// know the song ahead (Orbits' song path). Frames are counted as `Out::consumed` counts them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playing {
    /// The track heard now, then any decoded ahead (gapless or crossfading in), in order.
    pub parts: Vec<Part>,
    /// The track queued after them, not yet opened.
    pub next: Option<Source>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub token: u64,
    pub source: Source,
    /// Frame `start_frame` is `base` seconds into the track.
    pub base: f64,
    pub start_frame: u64,
}

impl Playing {
    /// The part frame `frame` belongs to, its time in that track, and the part after it.
    pub fn at(&self, frame: f64, rate: u32) -> Option<(&Part, f64, Option<&Part>)> {
        let i = self.parts.iter().rposition(|p| p.start_frame as f64 <= frame).or(if self.parts.is_empty() { None } else { Some(0) })?;
        let p = &self.parts[i];
        Some((p, p.base + (frame - p.start_frame as f64) / rate.max(1) as f64, self.parts.get(i + 1)))
    }
}

pub struct Engine {
    tx: Sender<Cmd>,
    interrupt: Arc<AtomicBool>,
    out: Arc<Out>,
    eq: Arc<Mutex<EqSettings>>,
    eq_gen: Arc<AtomicU64>,
    /// The thread feeding what is played over the music, told to stop through this.
    over_cancel: Mutex<Option<Arc<AtomicBool>>>,
    over_gen: AtomicU64,
}

impl Engine {
    pub fn new(on_event: impl Fn(Event) + Send + 'static) -> Engine {
        let (tx, rx) = channel();
        let interrupt = Arc::new(AtomicBool::new(false));
        let out = Arc::new(Out {
            volume: AtomicU32::new(1.0f32.to_bits()),
            paused: AtomicBool::new(false),
            hold: AtomicBool::new(false),
            flush: AtomicBool::new(false),
            broken: AtomicBool::new(false),
            consumed: AtomicU64::new(0),
            tuner: Default::default(),
            rate: AtomicU32::new(0),
            over: Mutex::new(None),
            tap: tap::Tap::default(),
            playing: Mutex::new(Playing::default()),
        });
        let eq = Arc::new(Mutex::new(EqSettings::default()));
        let eq_gen = Arc::new(AtomicU64::new(1));
        let worker = Worker {
            rx,
            interrupt: interrupt.clone(),
            out: out.clone(),
            eq: eq.clone(),
            eq_gen: eq_gen.clone(),
            on_event: Box::new(on_event),
        };
        std::thread::Builder::new()
            .name("medu-audio".into())
            .spawn(move || {
                // Decodes ahead in bursts, so the top normal priority, not real-time.
                #[cfg(target_os = "linux")]
                realtime::promote_current("decoder", false);
                worker.run()
            })
            .expect("audio thread");
        Engine { tx, interrupt, out, eq, eq_gen, over_cancel: Mutex::new(None), over_gen: AtomicU64::new(0) }
    }

    fn urgent(&self, cmd: Cmd) {
        // Wake the decode thread if it is blocked waiting on the network.
        self.interrupt.store(true, Ordering::SeqCst);
        let _ = self.tx.send(cmd);
    }

    pub fn play(&self, req: TrackReq, start: f64, paused: bool) {
        if paused {
            self.over_stop();
        }
        self.urgent(Cmd::Play { req, start, paused });
    }
    pub fn set_next(&self, req: Option<TrackReq>) {
        let _ = self.tx.send(Cmd::SetNext(req));
    }
    pub fn seek(&self, secs: f64) {
        self.urgent(Cmd::Seek(secs));
    }
    pub fn stop(&self) {
        // Nothing is played over silence.
        self.over_stop();
        self.urgent(Cmd::Stop);
    }
    pub fn set_paused(&self, paused: bool) {
        if paused {
            self.over_stop();
        }
        self.out.paused.store(paused, Ordering::SeqCst);
        let _ = self.tx.send(Cmd::Wake);
    }
    pub fn set_volume(&self, v: f32) {
        // Perceptual (cubic) volume curve.
        let v = v.clamp(0.0, 1.0);
        self.out.volume.store((v * v * v).to_bits(), Ordering::Relaxed);
    }
    pub fn set_eq(&self, s: EqSettings) {
        *self.eq.lock().unwrap() = s;
        self.eq_gen.fetch_add(1, Ordering::SeqCst);
    }
    /// Where the tuner's needle is along the band, 0 to 1: the static changes with it.
    pub fn set_needle(&self, place: f32) {
        self.out.tuner.set_place(place);
    }
    /// FM static (the tuner between stations), 0 to 1; it plays with or without a track.
    pub fn set_static(&self, level: f32) {
        if self.out.tuner.set_hiss(level) <= 0.0 && level > 0.0 {
            // The sound card may be asleep, or never opened.
            let _ = self.tx.send(Cmd::Wake);
        }
    }
    /// How far the music is turned up under the static: 1 is untouched.
    pub fn set_music_level(&self, level: f32) {
        self.out.tuner.set_music(level);
    }
    /// The static and music levels the sound card callback is applying right now.
    pub fn tuner_levels(&self) -> (f32, f32) {
        self.out.tuner.now()
    }
    /// The music as it is played (no volume): `tap.rs`. Written only while switched on.
    /// Which tracks are playing and decoded ahead, and where (see `Playing`).
    pub fn playing(&self) -> Playing {
        self.out.playing.lock().unwrap().clone()
    }

    pub fn tap(&self) -> &tap::Tap {
        &self.out.tap
    }

    /// The sound card's sample rate (0 until one is open).
    pub fn output_rate(&self) -> u32 {
        self.out.rate.load(Ordering::Acquire)
    }

    /// Play `req` over the music, as a second voice, in step with it (`over.rs`). Whatever
    /// was played over it before gives way. The music, the queue and the engine's events are
    /// not touched.
    pub fn over_play(&self, req: over::OverReq) {
        self.over_stop();
        let cancel = Arc::new(AtomicBool::new(false));
        *self.over_cancel.lock().unwrap() = Some(cancel.clone());
        let gen = self.over_gen.fetch_add(1, Ordering::SeqCst) + 1;
        over::spawn(req, self.out.clone(), self.eq.clone(), self.eq_gen.clone(), cancel, gen);
        // The sound card may be asleep.
        let _ = self.tx.send(Cmd::Wake);
    }
    /// Stop what is played over the music (a short fade); the music comes back to its level.
    pub fn over_stop(&self) {
        if let Some(c) = self.over_cancel.lock().unwrap().take() {
            c.store(true, Ordering::SeqCst);
        }
        over::stop(&self.out);
    }
}

// ---------------------------------------------------------------- output

struct Callback {
    cons: rtrb::Consumer<f32>,
    out: Arc<Out>,
    /// Playback envelope, independent of the user's volume setting.
    gain: f32,
    step: f32,
    volume_gain: f32,
    volume_step: f32,
    last_l: f32,
    last_r: f32,
    underrun_fade: f32,
    music: noise::Ramp,
    hiss: noise::Static,
    rate: u32,
    /// The music's level under what is played over it, and that voice itself.
    over: over::Mixer,
    /// When the next buffer's first frame will be heard (from the device's timestamps).
    heard_at: Option<std::time::Instant>,
    /// The device buffer asked for, in frames (0: the backend's default, size unknown).
    device_buffer: u32,
}

impl Callback {
    /// Fill `data` (interleaved, `ch` channels) from the stereo ring buffer.
    fn fill<T: cpal::SizedSample + cpal::FromSample<f32>>(&mut self, data: &mut [T], ch: usize) {
        if self.out.flush.load(Ordering::Acquire) {
            let n = self.cons.slots() / 2;
            for _ in 0..n * 2 {
                let _ = self.cons.pop();
            }
            self.out.consumed.fetch_add(n as u64, Ordering::AcqRel);
            self.gain = 0.0;
            self.underrun_fade = 0.0;
            self.out.flush.store(false, Ordering::Release);
        }
        let paused = self.out.paused.load(Ordering::Relaxed) || self.out.hold.load(Ordering::Relaxed);
        let target = if paused { 0.0 } else { 1.0 };
        let volume = f32::from_bits(self.out.volume.load(Ordering::Relaxed));
        let (hiss, music) = (self.out.tuner.hiss(), self.out.tuner.music());
        if !self.hiss.silent(hiss) {
            // Once a buffer: the static follows the needle.
            let (place, moved) = self.out.tuner.needle();
            self.hiss.tune(place, moved);
        }
        let mut taken = 0u64;
        // Never waits: held for a moment by the thread that feeds it, it is let be this once.
        let mut voice = self.out.over.try_lock().ok();
        // The show's pictures: a store per frame into a fixed ring, only while they look.
        let tapping = self.out.tap.on();
        let mut tapped = if tapping { self.out.tap.start() } else { 0 };
        if tapping {
            // When this buffer's first frame will be heard, as the device says.
            self.out.tap.stamp(tapped, self.heard_at.take().unwrap_or_else(std::time::Instant::now), self.out.consumed.load(Ordering::Relaxed));
        }
        for frame in data.chunks_mut(ch) {
            let (mut l, mut r) = (0.0f32, 0.0f32);
            // Every frame goes in, silent or not, so a sample's place keeps to its time.
            let mut tap_sample = 0.0f32;
            let turned = self.music.next(music);
            // Multiplied in with everything else that sets the music's level: never instead of it.
            let (ducked, ol, or) = self.over.next(voice.as_deref_mut(), self.rate);
            let before = taken;
            // Keep draining while fading out so pausing does not click.
            let fading = paused && self.gain > 0.0005;
            if (!paused || fading) && self.cons.slots() >= 2 {
                l = self.cons.pop().unwrap_or(0.0);
                r = self.cons.pop().unwrap_or(0.0);
                taken += 1;
                if self.gain < target {
                    self.gain = (self.gain + self.step).min(target);
                } else if self.gain > target {
                    self.gain = (self.gain - self.step).max(target);
                }
                if self.volume_gain < volume {
                    self.volume_gain = (self.volume_gain + self.volume_step).min(volume);
                } else if self.volume_gain > volume {
                    self.volume_gain = (self.volume_gain - self.volume_step).max(volume);
                }
                tap_sample = (l + r) * 0.5 * self.gain;
                l *= self.gain * self.volume_gain * turned * ducked;
                r *= self.gain * self.volume_gain * turned * ducked;
                self.last_l = l;
                self.last_r = r;
                self.underrun_fade = 1.0;
            } else if paused && !fading {
                self.underrun_fade = 0.0;
                self.gain = 0.0;
            } else if self.underrun_fade > 0.0 {
                // Fade the last output frame to silence if decoding falls behind,
                // then fade fresh audio in when it becomes available again.
                l = self.last_l * self.underrun_fade;
                r = self.last_r * self.underrun_fade;
                self.underrun_fade = (self.underrun_fade - self.volume_step).max(0.0);
                self.gain = 0.0;
            } else if paused {
                self.underrun_fade = 0.0;
                self.gain = 0.0;
            }
            let quiet = self.hiss.silent(hiss);
            let over = ol != 0.0 || or != 0.0;
            if (!quiet || over) && taken == before {
                // No music moved the volume along this frame.
                if self.volume_gain < volume {
                    self.volume_gain = (self.volume_gain + self.volume_step).min(volume);
                } else if self.volume_gain > volume {
                    self.volume_gain = (self.volume_gain - self.volume_step).max(volume);
                }
            }
            // What the studio plays over the station: at the listener's volume, not ducked.
            if over {
                l = (l + ol * self.volume_gain * turned).clamp(-1.0, 1.0);
                r = (r + or * self.volume_gain * turned).clamp(-1.0, 1.0);
            }
            // The tuner's static goes on top; one test when there is none.
            if !quiet {
                let (nl, nr) = self.hiss.next(hiss);
                // The static has one loudness of its own: it does not rise with the volume,
                // so it never gets loud. Only a volume at (or all but at) nothing silences it.
                let audible = (self.volume_gain * 25.0).min(1.0);
                l = (l + nl * audible).clamp(-1.0, 1.0);
                r = (r + nr * audible).clamp(-1.0, 1.0);
            }
            if tapping {
                self.out.tap.put(tapped, tap_sample);
                tapped = tapped.wrapping_add(1);
            }
            if ch == 1 {
                frame[0] = T::from_sample((l + r) * 0.5);
            } else {
                frame[0] = T::from_sample(l);
                frame[1] = T::from_sample(r);
                for s in frame.iter_mut().skip(2) {
                    *s = T::from_sample(0.0f32);
                }
            }
        }
        if tapping {
            self.out.tap.done(tapped);
        }
        self.over.after(voice.as_deref_mut(), data.len() / ch.max(1));
        drop(voice);
        if taken > 0 {
            self.out.consumed.fetch_add(taken, Ordering::AcqRel);
        }
        self.out.tuner.report(self.hiss.level(), self.music.now());
    }
}

impl Callback {
    fn new(cons: rtrb::Consumer<f32>, out: Arc<Out>, rate: u32) -> Self {
        Self {
            cons, out, gain: 0.0, step: 1.0 / (0.12 * rate as f32),
            volume_gain: 1.0, volume_step: 1.0 / (0.02 * rate as f32),
            last_l: 0.0, last_r: 0.0, underrun_fade: 0.0,
            music: noise::Ramp::new(1.0, rate), hiss: noise::Static::new(rate),
            rate, over: over::Mixer::new(rate), heard_at: None, device_buffer: 0,
        }
    }
}

struct Output {
    stream: Option<cpal::Stream>,
    /// The stream is stopped while nothing plays, so the sound card can sleep.
    suspended: bool,
    prod: rtrb::Producer<f32>,
    rate: u32,
}

fn build_output(out: &Arc<Out>) -> Result<Output> {
    if cfg!(test) || std::env::var_os("MEDU_NULL_AUDIO").is_some() {
        // Test mode: a thread stands in for the sound card.
        let rate = 48_000u32;
        out.rate.store(rate, Ordering::Release);
        let (prod, cons) = rtrb::RingBuffer::<f32>::new(rate as usize * 4);
        let mut cb = Callback::new(cons, out.clone(), rate);
        std::thread::spawn(move || {
            let mut buf = vec![0f32; 960];
            loop {
                cb.fill(&mut buf, 2);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        return Ok(Output { stream: None, suspended: false, prod, rate });
    }
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or_else(|| anyhow!("No audio output device found"))?;
    let supported = device.default_output_config()?;
    let rate = supported.sample_rate().0;
    let ch = supported.channels() as usize;
    let mut config: cpal::StreamConfig = supported.config();
    // Two seconds of stereo audio gives the decoder room to absorb CPU stalls.
    let (prod, cons) = rtrb::RingBuffer::<f32>::new(rate as usize * 4);
    let mut cb = Callback::new(cons, out.clone(), rate);
    // The device's own buffer is what a stalled callback thread drains; the default
    // (~100 ms) is too short to ride out a saturated CPU, so ask for 200 ms.
    let wanted = output_buffer_frames(rate, supported.buffer_size());
    if let Some(frames) = wanted {
        config.buffer_size = cpal::BufferSize::Fixed(frames);
        cb.device_buffer = frames;
    }
    let stream = match open_stream(&device, &config, supported.sample_format(), ch, cb, out) {
        Ok(stream) => stream,
        Err((error, mut cb)) if wanted.is_some() => {
            eprintln!("audio: {error}; retrying with the default buffer size");
            cb.device_buffer = 0;
            config.buffer_size = cpal::BufferSize::Default;
            open_stream(&device, &config, supported.sample_format(), ch, cb, out).map_err(|(e, _)| e)?
        }
        Err((error, _)) => return Err(error),
    };
    stream.play()?;
    out.rate.store(rate, Ordering::Release);
    Ok(Output { stream: Some(stream), suspended: false, prod, rate })
}

const OUTPUT_BUFFER_SECS: f64 = 0.2;

fn output_buffer_frames(rate: u32, supported: &cpal::SupportedBufferSize) -> Option<u32> {
    let frames = (rate as f64 * OUTPUT_BUFFER_SECS) as u32;
    match *supported {
        cpal::SupportedBufferSize::Range { min, max } => Some(frames.clamp(min, max)),
        cpal::SupportedBufferSize::Unknown => Some(frames),
    }
}

/// Build the output stream; on failure hand the callback back so the caller can retry.
fn open_stream(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    format: cpal::SampleFormat,
    ch: usize,
    cb: Callback,
    out: &Arc<Out>,
) -> std::result::Result<cpal::Stream, (anyhow::Error, Callback)> {
    // Shared so a failed build can return the callback (and its ring buffer) intact.
    let shared = Arc::new(std::sync::Mutex::new(Some(cb)));
    #[cfg(target_os = "linux")]
    let rt = realtime::Promoter::default();
    macro_rules! build {
        ($t:ty) => {{
            let shared = shared.clone();
            let mut cb: Option<Callback> = None;
            #[cfg(target_os = "linux")]
            let rt = rt.clone();
            let o = out.clone();
            device.build_output_stream(
                config,
                move |d: &mut [$t], info: &cpal::OutputCallbackInfo| {
                    #[cfg(target_os = "linux")]
                    rt.mark();
                    if cb.is_none() {
                        cb = shared.lock().unwrap().take();
                    }
                    if let Some(cb) = cb.as_mut() {
                        if cb.out.tap.on() {
                            // The device's own estimate of when this buffer plays (its buffer, and
                            // the latency the backend knows of); a clock read, nothing that waits.
                            let t = info.timestamp();
                            let told = t.playback.duration_since(&t.callback).unwrap_or_default();
                            let frames = (d.len() / ch.max(1)) as u32;
                            let lead = tap::callback_lead(told, cb.device_buffer, frames, cb.rate);
                            cb.heard_at = Some(std::time::Instant::now() + lead);
                        }
                        cb.fill(d, ch);
                    }
                },
                move |e| {
                    eprintln!("audio stream error: {e}");
                    o.broken.store(true, Ordering::SeqCst);
                },
                None,
            )
        }};
    }
    let built = match format {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::U16 => build!(u16),
        cpal::SampleFormat::I32 => build!(i32),
        f => {
            let cb = shared.lock().unwrap().take().expect("callback unused");
            return Err((anyhow!("Unsupported output sample format {f:?}"), cb));
        }
    };
    match built {
        Ok(stream) => {
            #[cfg(target_os = "linux")]
            rt.spawn();
            Ok(stream)
        }
        Err(error) => {
            let cb = shared.lock().unwrap().take().expect("a stream that failed to build never ran");
            Err((error.into(), cb))
        }
    }
}

// ---------------------------------------------------------------- decoding

struct Deck {
    token: u64,
    source: Source,
    /// Always there, but for the moment a seek by size takes it apart to read from elsewhere.
    format: Option<Box<dyn FormatReader>>,
    decoder: Box<dyn Decoder>,
    /// An MP3: it has no index, so a place deep inside is found by the file's size.
    mp3: bool,
    /// The file's size, when it was known on opening (a download learns it a moment later).
    bytes: Option<u64>,
    /// The reader was started again part way into the file: its own clock no longer
    /// counts from the song's start, so every later seek goes by size too.
    rebased: bool,
    track_id: u32,
    in_rate: u32,
    conv: Option<Converter>,
    gain: f32,
    sbuf: Option<SampleBuffer<f32>>,
    left: Vec<f32>,
    right: Vec<f32>,
    /// Download state when streaming; None for local files.
    progress: Option<stream::Progress>,
    duration: f64,
    /// False until enough has been buffered to start (a smaller amount than a re-buffer needs).
    started: bool,
    /// The file's own length in frames, when it says (more exact than `duration`).
    frames: Option<u64>,
    /// Where decoding started (seconds), and the frames made since, at the output's rate.
    base: f64,
    made: u64,
    out_rate: u32,
}

enum Step {
    More,
    Eof,
    Interrupted,
    Failed(String),
}

type Opened = (Box<dyn MediaSource>, Option<stream::Progress>);

fn open_source(src: &Source, interrupt: &Arc<AtomicBool>) -> Result<Opened> {
    Ok(match src {
        Source::File(p) => (Box::new(std::fs::File::open(p)?), None),
        Source::Http { url, auth, cache } => stream::open(url, auth, cache, interrupt.clone())?,
    })
}

fn open_deck(req: &TrackReq, opened: Opened, out_rate: u32) -> Result<Deck> {
    let (token, gain) = (req.token, req.gain);
    let (media, progress) = opened;
    let bytes = media.byte_len();
    let mss = MediaSourceStream::new(media, Default::default());
    let probed = symphonia::default::get_probe().format(
        &Hint::new(),
        mss,
        &FormatOptions { enable_gapless: true, ..Default::default() },
        &MetadataOptions::default(),
    )?;
    let format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| anyhow!("No audio track in file"))?;
    let decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    let track_id = track.id;
    let in_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let mp3 = track.codec_params.codec == CODEC_TYPE_MP3;
    let frames = track.codec_params.n_frames.filter(|n| *n > 0);
    Ok(Deck {
        token,
        source: req.source.clone(),
        format: Some(format),
        decoder,
        mp3,
        bytes,
        rebased: false,
        track_id,
        in_rate,
        conv: Converter::new(in_rate, out_rate),
        gain,
        sbuf: None,
        left: Vec::new(),
        right: Vec::new(),
        progress,
        duration: req.duration,
        started: false,
        frames,
        base: 0.0,
        made: 0,
        out_rate,
    })
}

impl Output {
    fn set_suspended(&mut self, suspended: bool) {
        if self.suspended == suspended {
            return;
        }
        if let Some(stream) = &self.stream {
            let ok = if suspended { stream.pause().is_ok() } else { stream.play().is_ok() };
            if !ok {
                return;
            }
        }
        self.suspended = suspended;
    }
}

impl Deck {
    /// Whether the download is too far behind to keep decoding.
    /// `buffering` raises the bar so playback resumes with a comfortable margin.
    fn starving(&self, buffering: bool) -> bool {
        let Some(p) = &self.progress else { return false };
        if p.finished() {
            return false;
        }
        let bytes_per_sec = match p.total() {
            Some(t) if self.duration > 1.0 => t as f64 / self.duration,
            _ => 40_000.0,
        };
        let need = if !buffering {
            16 * 1024
        } else if !self.started {
            (bytes_per_sec * 2.0).clamp(64.0 * 1024.0, 512.0 * 1024.0) as u64
        } else {
            (bytes_per_sec * 6.0).clamp(128.0 * 1024.0, 2048.0 * 1024.0) as u64
        };
        p.lead() < need
    }

    /// Decode one packet and append the processed stereo frames to `out`.
    fn step(&mut self, out: &mut Vec<f32>, eq: &mut Equalizer, interrupt: &AtomicBool) -> Step {
        let Some(format) = self.format.as_mut() else { return Step::Failed("the file could not be read from there".into()) };
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) => {
                if interrupt.load(Ordering::Relaxed) {
                    return Step::Interrupted;
                }
                if e.kind() == std::io::ErrorKind::UnexpectedEof {
                    return Step::Eof;
                }
                return Step::Failed(e.to_string());
            }
            Err(SymError::ResetRequired) => return Step::Eof,
            Err(e) => return Step::Failed(e.to_string()),
        };
        if packet.track_id() != self.track_id {
            return Step::More;
        }
        let decoded = match self.decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymError::DecodeError(_)) => return Step::More,
            Err(SymError::IoError(_)) if interrupt.load(Ordering::Relaxed) => return Step::Interrupted,
            Err(e) => return Step::Failed(e.to_string()),
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        if self.sbuf.as_ref().map(|b| b.capacity() < decoded.capacity() * channels).unwrap_or(true) {
            self.sbuf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        }
        let sbuf = self.sbuf.as_mut().unwrap();
        sbuf.copy_interleaved_ref(decoded);
        let samples = sbuf.samples();
        let start = out.len();
        match &mut self.conv {
            None => {
                if channels == 2 {
                    out.extend_from_slice(samples);
                } else {
                    for f in samples.chunks_exact(channels) {
                        out.push(f[0]);
                        out.push(if channels > 1 { f[1] } else { f[0] });
                    }
                }
            }
            Some(conv) => {
                self.left.clear();
                self.right.clear();
                for f in samples.chunks_exact(channels) {
                    self.left.push(f[0]);
                    self.right.push(if channels > 1 { f[1] } else { f[0] });
                }
                conv.push(&self.left, &self.right, out);
            }
        }
        eq.process(&mut out[start..], self.gain);
        self.made += ((out.len() - start) / 2) as u64;
        Step::More
    }

    fn finish(&mut self, out: &mut Vec<f32>, eq: &mut Equalizer) {
        if let Some(conv) = &mut self.conv {
            let start = out.len();
            conv.finish(out);
            eq.process(&mut out[start..], self.gain);
            self.made += ((out.len() - start) / 2) as u64;
        }
    }

    /// How far into the track decoding has got (seconds).
    fn position(&self) -> f64 {
        self.base + self.made as f64 / self.out_rate.max(1) as f64
    }

    /// The track's length (seconds): the file's own when it says, else what the server said.
    fn length(&self) -> f64 {
        self.frames.map(|n| n as f64 / self.in_rate.max(1) as f64).unwrap_or(self.duration)
    }

    /// Go to `secs` in an MP3 that says nothing of its own length (no index, no frame
    /// count: a plain constant-bitrate file), by the share of the file's bytes that `secs`
    /// is of the song's length. The reader starts afresh there and finds the next frame.
    /// False when this file can't be done that way.
    fn seek_by_size(&mut self, secs: f64) -> Result<bool, SymError> {
        let total = self.bytes.or_else(|| self.progress.as_ref().and_then(|p| p.total()));
        let (Some(total), true) = (total, self.mp3 && self.duration > 1.0) else { return Ok(false) };
        let Some(format) = self.format.take() else { return Ok(false) };
        let mut mss = format.into_inner();
        let at = ((secs / self.duration).clamp(0.0, 1.0) * total as f64) as u64;
        std::io::Seek::seek(&mut mss, std::io::SeekFrom::Start(at.min(total.saturating_sub(1))))?;
        let format = symphonia::default::formats::MpaReader::try_new(mss, &FormatOptions::default())?;
        if let Some(track) = format.tracks().first() {
            self.track_id = track.id;
        }
        self.format = Some(Box::new(format));
        self.rebased = true;
        Ok(true)
    }

    fn seek(&mut self, secs: f64, out_rate: u32) -> Result<(), SymError> {
        let track_id = self.track_id;
        let to = move || SeekTo::Time { time: Time::from(secs.max(0.0)), track_id: Some(track_id) };
        // Deep into a long file an exact seek reads everything before the place (an MP3 has
        // no index), which over the network means downloading it. A coarse one goes there by
        // the file's size, near enough for a point an hour in, and falls back when it can't.
        let deep = secs >= COARSE_FROM || self.rebased;
        let unreadable = || SymError::IoError(std::io::Error::new(std::io::ErrorKind::Other, "the file could not be read from there"));
        let mut done = false;
        if deep && !self.rebased {
            done = self.format.as_mut().ok_or_else(unreadable)?.seek(SeekMode::Coarse, to()).is_ok();
        }
        if !done && deep {
            done = self.seek_by_size(secs)?;
        }
        if !done {
            self.format.as_mut().ok_or_else(unreadable)?.seek(SeekMode::Accurate, to())?;
        }
        self.decoder.reset();
        self.conv = Converter::new(self.in_rate, out_rate);
        self.base = secs.max(0.0);
        self.made = 0;
        self.out_rate = out_rate;
        Ok(())
    }
}

/// The track going out under the one coming in, for the length of a crossfade.
struct Tail {
    deck: Deck,
    /// Its own equaliser, so its filters carry on from where they were.
    eq: Equalizer,
    /// Decoded and not yet mixed.
    buf: Vec<f32>,
    /// Frames of the overlap mixed so far, and in all.
    frame: u64,
    total: u64,
    shape: crossfade::Shape,
    secs: f64,
    rate: u32,
    ended: bool,
}

impl Tail {
    fn new(deck: Deck, eq: Equalizer, c: crossfade::Crossfade, rate: u32) -> Self {
        let total = (c.secs * rate as f64).round() as u64;
        Tail { deck, eq, buf: Vec::new(), frame: 0, total, shape: c.shape, secs: c.secs, rate, ended: false }
    }

    /// Mix it into the incoming track's frames `out[from..]`, each at its level for its moment
    /// in the overlap.
    fn mix(&mut self, out: &mut [f32], from: usize, interrupt: &AtomicBool) {
        let n = (out.len() - from) / 2;
        while self.buf.len() < n * 2 && !self.ended {
            match self.deck.step(&mut self.buf, &mut self.eq, interrupt) {
                Step::More => {}
                // A command is waiting; it ends the overlap anyway.
                Step::Interrupted => break,
                Step::Eof => {
                    self.deck.finish(&mut self.buf, &mut self.eq);
                    self.ended = true;
                }
                Step::Failed(_) => self.ended = true,
            }
        }
        for k in 0..n {
            let t = (self.frame + k as u64) as f64 / self.rate as f64;
            let (gone, coming) = crossfade::levels(self.shape, t, self.secs);
            let (l, r) = (self.buf.get(2 * k).copied().unwrap_or(0.0), self.buf.get(2 * k + 1).copied().unwrap_or(0.0));
            let at = from + 2 * k;
            out[at] = (out[at] * coming + l * gone).clamp(-1.0, 1.0);
            out[at + 1] = (out[at + 1] * coming + r * gone).clamp(-1.0, 1.0);
        }
        self.buf.drain(..(n * 2).min(self.buf.len()));
        self.frame += n as u64;
    }

    fn over(&self) -> bool {
        self.frame >= self.total
    }
}

/// Whether the following track's download has enough in hand to come in under a crossfade at
/// once, with no wait for the network (a file, or a download that has finished or got well
/// ahead).
fn ready(progress: Option<&stream::Progress>) -> bool {
    progress.map_or(true, |p| p.finished() || p.lead() >= 512 * 1024)
}

/// Which track the listener is hearing, and how to turn the callback's frame
/// counter into a position inside it.
struct Ctx {
    token: u64,
    source: Source,
    base: f64,
    start_frame: u64,
    /// The following track, which the engine went on to by itself (not one it was told to play).
    handed: bool,
}

struct Worker {
    rx: Receiver<Cmd>,
    interrupt: Arc<AtomicBool>,
    out: Arc<Out>,
    eq: Arc<Mutex<EqSettings>>,
    eq_gen: Arc<AtomicU64>,
    on_event: Box<dyn Fn(Event) + Send>,
}

impl Worker {
    fn run(self) {
        let mut output: Option<Output> = None;
        let mut deck: Option<Deck> = None;
        let mut next: Option<(TrackReq, Option<Opened>)> = None;
        // The track going out while `deck` crossfades in.
        let mut tail: Option<Tail> = None;
        let mut buffering = false;
        let mut audible: Option<Ctx> = None;
        // Tracks decoded ahead and not yet heard, in order: more than one when they are short.
        let mut upcoming: std::collections::VecDeque<Ctx> = std::collections::VecDeque::new();
        let mut pending: Vec<f32> = Vec::with_capacity(16384);
        let mut pending_off = 0usize;
        let mut pushed: u64 = 0;
        let mut draining = false;
        // The track before was read to its end (not given up on): the following one may start.
        let mut read_out = false;
        let mut eq = Equalizer::default();
        let mut eq_seen = 0u64;
        let mut last_pos = Instant::now();
        let mut stash: Option<Cmd> = None;
        let mut paused_since: Option<Instant> = None;
        let emit = |e: Event| (self.on_event)(e);

        loop {
            // ---- commands
            let idle = deck.is_none() && !draining && pending_off >= pending.len();
            let cmd = if stash.is_some() {
                stash.take()
            } else if idle {
                // Nothing to play: let go of the sound card after a moment, then sleep until told otherwise.
                let waiting = output.as_ref().map(|o| !o.suspended).unwrap_or(false);
                if waiting {
                    match self.rx.recv_timeout(Duration::from_secs(3)) {
                        Ok(c) => Some(c),
                        Err(RecvTimeoutError::Timeout) => {
                            // The tuner's static plays with no track: the sound card stays up for it.
                            if let Some(o) = output.as_mut().filter(|_| self.out.tuner.hiss() <= 0.0 && !over::sounding(&self.out)) {
                                o.set_suspended(true);
                            }
                            None
                        }
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                } else {
                    match self.rx.recv() {
                        Ok(c) => Some(c),
                        Err(_) => return,
                    }
                }
            } else {
                match self.rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                    Err(_) => return,
                }
            };
            let mut cmd = cmd;
            while let Some(c) = cmd.take() {
                self.interrupt.store(false, Ordering::SeqCst);
                // Flushing needs the sound card callback to be running.
                if let Some(o) = output.as_mut() {
                    o.set_suspended(false);
                }
                match c {
                    Cmd::Wake => {
                        // Static was asked for before anything has played.
                        if output.is_none() && self.out.tuner.hiss() > 0.0 {
                            match build_output(&self.out) {
                                Ok(o) => {
                                    output = Some(o);
                                    pushed = self.out.consumed.load(Ordering::Acquire);
                                    eq_seen = 0;
                                }
                                Err(e) => eprintln!("audio: no output for the tuner's static: {e}"),
                            }
                        }
                    }
                    Cmd::SetNext(req) => {
                        // Already gone on to (the track before it has been read to its end, and
                        // is still being heard): asked for again under a new token, as when the
                        // queue was only topped up. It keeps its place, and is announced under
                        // the new token, so the player knows it when it starts; it is not
                        // queued to play a second time after itself.
                        let again = match (req.as_ref(), upcoming.back_mut(), deck.as_mut()) {
                            (Some(r), Some(u), Some(d)) if u.handed && u.token == d.token && d.source.same(&r.source) => {
                                u.token = r.token;
                                d.token = r.token;
                                true
                            }
                            _ => false,
                        };
                        if again {
                            next = None;
                        } else {
                            // Its download starts once the current track is fully fetched (see
                            // below), so the two never compete for a slow connection. The same
                            // track again keeps what has been fetched of it, so it is still
                            // ready the moment it is due.
                            let kept = next.take().filter(|(old, _)| req.as_ref().is_some_and(|r| r.source.same(&old.source))).and_then(|(_, m)| m);
                            next = req.map(|r| (r, kept));
                        }
                    }
                    Cmd::Stop => {
                        read_out = false;
                        buffering = false;
                        self.out.hold.store(false, Ordering::SeqCst);
                        deck = None;
                        next = None;
                        tail = None;
                        audible = None;
                        upcoming.clear();
                        draining = false;
                        pending.clear();
                        pending_off = 0;
                        if output.is_some() {
                            self.flush(&mut pushed);
                        }
                    }
                    Cmd::Play { req, start, paused } => {
                        read_out = false;
                        buffering = false;
                        self.out.hold.store(false, Ordering::SeqCst);
                        deck = None;
                        next = None;
                        tail = None;
                        audible = None;
                        upcoming.clear();
                        draining = false;
                        pending.clear();
                        pending_off = 0;
                        if output.is_none() || self.out.broken.swap(false, Ordering::SeqCst) {
                            output = None;
                            match build_output(&self.out) {
                                Ok(o) => {
                                    output = Some(o);
                                    pushed = self.out.consumed.load(Ordering::Acquire);
                                    eq_seen = 0;
                                }
                                Err(e) => {
                                    emit(Event::Error { token: req.token, message: e.to_string() });
                                    continue;
                                }
                            }
                        }
                        self.out.paused.store(paused, Ordering::SeqCst);
                        self.flush(&mut pushed);
                        let rate = output.as_ref().unwrap().rate;
                        let opened = open_source(&req.source, &self.interrupt).and_then(|m| open_deck(&req, m, rate));
                        match opened {
                            Ok(mut d) => {
                                if start > 0.5 {
                                    let _ = d.seek(start, rate);
                                }
                                upcoming.push_back(Ctx {
                                    token: req.token,
                                    source: req.source.clone(),
                                    base: if start > 0.5 { start } else { 0.0 },
                                    start_frame: pushed,
                                    handed: false,
                                });
                                deck = Some(d);
                            }
                            Err(e) => {
                                if !self.interrupt.load(Ordering::SeqCst) {
                                    emit(Event::Error { token: req.token, message: e.to_string() });
                                }
                            }
                        }
                    }
                    Cmd::Seek(secs) => {
                        // A seek is a jump: whatever was going out under it is gone.
                        tail = None;
                        if let (Some(d), Some(o)) = (deck.as_mut(), output.as_ref()) {
                            pending.clear();
                            pending_off = 0;
                            self.flush(&mut pushed);
                            for u in upcoming.drain(..) {
                                emit(Event::Started { token: u.token });
                            }
                            // Seeking past what has been downloaded waits for the network.
                            if d.progress.as_ref().map(|p| !p.finished()).unwrap_or(false) {
                                buffering = true;
                                self.out.hold.store(true, Ordering::SeqCst);
                                emit(Event::Buffering { token: d.token, on: true });
                            }
                            match d.seek(secs, o.rate) {
                                Ok(()) => {
                                    audible = Some(Ctx { token: d.token, source: d.source.clone(), base: secs, start_frame: pushed, handed: false });
                                    emit(Event::Position { token: d.token, secs });
                                }
                                Err(e) => {
                                    if !self.interrupt.load(Ordering::SeqCst) {
                                        eprintln!("seek failed: {e}");
                                    }
                                    audible = Some(Ctx { token: d.token, source: d.source.clone(), base: secs, start_frame: pushed, handed: false });
                                }
                            }
                        }
                    }
                }
                cmd = self.rx.try_recv().ok();
            }

            let Some(o) = output.as_mut() else { continue };

            // ---- paused for a while: stop the stream; resume as soon as playback does
            let paused = self.out.paused.load(Ordering::Relaxed);
            if !paused || self.out.tuner.hiss() > 0.0 {
                paused_since = None;
                o.set_suspended(false);
            } else if paused_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(3) {
                o.set_suspended(true);
            }

            // ---- sound card went away: rebuild it on the fly
            if self.out.broken.swap(false, Ordering::SeqCst) {
                if let Ok(new) = build_output(&self.out) {
                    if let Some(d) = deck.as_mut() {
                        d.conv = Converter::new(d.in_rate, new.rate);
                    }
                    *o = new;
                    eq_seen = 0;
                }
                tail = None;
                pending.clear();
                pending_off = 0;
                let consumed = self.out.consumed.load(Ordering::Acquire);
                let now = audible.as_ref().map(|a| a.base + (consumed.saturating_sub(a.start_frame)) as f64 / o.rate as f64);
                pushed = consumed;
                if let (Some(a), Some(now)) = (audible.as_mut(), now) {
                    a.base = now;
                    a.start_frame = pushed;
                }
                continue;
            }

            // ---- equaliser settings changed
            let g = self.eq_gen.load(Ordering::Acquire);
            if g != eq_seen {
                eq_seen = g;
                eq.configure(&self.eq.lock().unwrap(), o.rate);
                if let Some(t) = tail.as_mut() {
                    t.eq.configure(&self.eq.lock().unwrap(), o.rate);
                }
            }

            let consumed = self.out.consumed.load(Ordering::Acquire);

            // ---- a gaplessly queued track has reached the speakers
            while upcoming.front().is_some_and(|u| consumed >= u.start_frame) {
                let u = upcoming.pop_front().unwrap();
                emit(Event::Started { token: u.token });
                audible = Some(u);
                last_pos = Instant::now() - Duration::from_secs(1);
            }

            // ---- move decoded audio into the ring buffer
            if pending_off < pending.len() {
                let free = o.prod.slots() & !1;
                let n = free.min(pending.len() - pending_off);
                for s in &pending[pending_off..pending_off + n] {
                    let _ = o.prod.push(*s);
                }
                pending_off += n;
                pushed += (n / 2) as u64;
                if pending_off >= pending.len() {
                    pending.clear();
                    pending_off = 0;
                }
            }

            // ---- fetch the next track once the current one no longer needs the connection
            if let Some((req, slot @ None)) = next.as_mut() {
                let current_done = deck.as_ref().map(|d| d.progress.as_ref().map(|p| p.finished()).unwrap_or(true)).unwrap_or(true);
                if current_done {
                    *slot = open_source(&req.source, &self.interrupt).ok();
                }
            }

            // ---- slow network: hold the output instead of stuttering, resume with a margin
            let mut starving = false;
            if let Some(d) = deck.as_mut() {
                starving = d.starving(buffering);
                let ring_low = pending.is_empty() && pushed.saturating_sub(consumed) < (o.rate / 8) as u64;
                // A track that has not started yet waits for its initial buffer first.
                let not_ready = !d.started && d.starving(true);
                if !buffering && ((starving && ring_low) || not_ready) {
                    buffering = true;
                    self.out.hold.store(true, Ordering::SeqCst);
                    emit(Event::Buffering { token: d.token, on: true });
                    starving = d.starving(true);
                } else if buffering && !starving {
                    buffering = false;
                    d.started = true;
                    self.out.hold.store(false, Ordering::SeqCst);
                    emit(Event::Buffering { token: d.token, on: false });
                } else if !buffering && !starving {
                    d.started = true;
                }
            } else if buffering {
                buffering = false;
                self.out.hold.store(false, Ordering::SeqCst);
            }

            // ---- the following track crossfades in: from here it is the one decoded (and,
            // once this moment is heard, the one playing), the one before going out under it
            if pending.is_empty() && tail.is_none() {
                let wanted = match (deck.as_ref(), next.as_ref()) {
                    (Some(d), Some((req, media))) => req.crossfade.map(|c| {
                        let begin = c.begin.unwrap_or(d.length() - c.secs);
                        (crossfade::due(d.position(), begin), media.as_ref().is_some_and(|(_, p)| ready(p.as_ref())))
                    }),
                    _ => None,
                };
                match wanted {
                    // Not ready in time: it follows the usual way, right after the end.
                    Some((crossfade::Due::Missed, was_ready)) => {
                        if let (Some(d), Some((req, _))) = (deck.as_ref(), next.as_mut()) {
                            eprintln!("MĒDU crossfade: missed at {:.2} s (the next track was {}); it follows at the end instead", d.position(), if was_ready { "ready" } else { "not loaded in time" });
                            req.crossfade = None;
                        }
                    }
                    Some((crossfade::Due::Now, true)) => {
                        let (req, media) = next.take().expect("checked above");
                        let c = req.crossfade.expect("checked above");
                        if let Some(d) = deck.as_ref() {
                            eprintln!("MĒDU crossfade: the next comes in at {:.2} s of {:.2} s, over {:.1} s ({:?})", d.position(), d.length(), c.secs, c.shape);
                        }
                        match open_deck(&req, media.expect("checked above"), o.rate) {
                            Ok(mut nd) => {
                                // What it needs is in hand (see `ready`): no wait before it sounds.
                                nd.started = true;
                                let mut fresh = Equalizer::default();
                                fresh.configure(&self.eq.lock().unwrap(), o.rate);
                                let going = std::mem::replace(&mut eq, fresh);
                                let old = deck.replace(nd).expect("checked above");
                                upcoming.push_back(Ctx { token: req.token, source: req.source.clone(), base: 0.0, start_frame: pushed, handed: true });
                                tail = Some(Tail::new(old, going, c, o.rate));
                                read_out = false;
                            }
                            Err(e) => emit(Event::Error { token: req.token, message: e.to_string() }),
                        }
                    }
                    _ => {}
                }
            }

            // ---- decode more when there is room
            // `blocked`: the ring buffer is full, so there is genuinely nothing to do for a while.
            let blocked = !pending.is_empty();
            let mut worked = false;
            if pending.is_empty() && !starving {
                if let Some(d) = deck.as_mut() {
                    worked = true;
                    match d.step(&mut pending, &mut eq, &self.interrupt) {
                        Step::More => {}
                        Step::Interrupted => {}
                        Step::Eof => {
                            // On to the following track, below.
                            d.finish(&mut pending, &mut eq);
                            deck = None;
                            draining = true;
                            read_out = true;
                        }
                        Step::Failed(message) => {
                            let token = d.token;
                            deck = None;
                            draining = true;
                            emit(Event::Error { token, message });
                        }
                    }
                    // Through a crossfade: the track going out is mixed in under it.
                    if let Some(t) = tail.as_mut() {
                        t.mix(&mut pending, 0, &self.interrupt);
                        if t.over() || deck.is_none() {
                            tail = None;
                        }
                    }
                }
            }

            // ---- the track before has been read to its end: the following one starts right
            // after its last sample. A short one (an ad, a host's few words) is read to its end
            // within a second or two of starting, sometimes before the player has said what
            // follows it: that is still in time while its last sound is being heard.
            if draining && read_out && deck.is_none() {
                if let Some((req, media)) = next.take() {
                    let media = match media {
                        Some(m) => Ok(m),
                        None => open_source(&req.source, &self.interrupt),
                    };
                    match media.and_then(|m| open_deck(&req, m, o.rate)) {
                        Ok(nd) => {
                            upcoming.push_back(Ctx {
                                token: req.token,
                                source: req.source.clone(),
                                base: 0.0,
                                start_frame: pushed + (pending.len() / 2) as u64,
                                handed: true,
                            });
                            deck = Some(nd);
                            draining = false;
                            read_out = false;
                        }
                        // Cut short by a command (a seek, say): tried again once it is done,
                        // instead of the music just stopping.
                        Err(_) if self.interrupt.load(Ordering::SeqCst) => next = Some((req, None)),
                        Err(e) => emit(Event::Error { token: req.token, message: e.to_string() }),
                    }
                }
            }

            // ---- the last track has fully played out
            if draining && deck.is_none() && pending.is_empty() && consumed >= pushed {
                draining = false;
                read_out = false;
                audible = None;
                emit(Event::Ended);
            }

            // ---- what the frames are, for the pictures (only when it changed)
            {
                let ctxs = || audible.iter().chain(upcoming.iter());
                let next_source = next.as_ref().map(|(r, _)| &r.source);
                let mut p = self.out.playing.lock().unwrap();
                let same = p.parts.len() == ctxs().count()
                    && p.parts.iter().zip(ctxs()).all(|(a, c)| a.token == c.token && a.base == c.base && a.start_frame == c.start_frame && a.source == c.source);
                if !same || p.next.as_ref() != next_source {
                    p.parts = ctxs().map(|c| Part { token: c.token, source: c.source.clone(), base: c.base, start_frame: c.start_frame }).collect();
                    p.next = next_source.cloned();
                }
            }

            // ---- position updates
            if let Some(a) = &audible {
                if last_pos.elapsed() >= Duration::from_millis(500) && !paused {
                    last_pos = Instant::now();
                    let secs = a.base + consumed.saturating_sub(a.start_frame) as f64 / o.rate as f64;
                    emit(Event::Position { token: a.token, secs });
                }
            }

            // ---- nothing to do right now: wait for the buffer to drain or a command
            // Never sleep right after decoding: the buffer must be filled faster than it drains.
            if blocked || !worked {
                // Wake periodically to refill the ring buffer and handle commands.
                let nap = if paused { 150 } else { 25 };
                match self.rx.recv_timeout(Duration::from_millis(nap)) {
                    Ok(c) => stash = Some(c),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }

    /// Throw away whatever is still queued for the sound card.
    fn flush(&self, pushed: &mut u64) {
        self.out.flush.store(true, Ordering::Release);
        let t = Instant::now();
        while self.out.flush.load(Ordering::Acquire) && t.elapsed() < Duration::from_millis(400) {
            std::thread::sleep(Duration::from_millis(1));
        }
        *pushed = (*pushed).max(self.out.consumed.load(Ordering::Acquire));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_heard_is_placed_in_its_track() {
        let part = |token, base, start_frame| Part { token, source: Source::File(format!("/{token}").into()), base, start_frame };
        // Track 1 from 30 s in (a seek, or a station's item), then track 2 decoded on after it.
        let p = Playing { parts: vec![part(1, 30.0, 1000), part(2, 0.0, 49_000)], next: None };
        let (a, t, after) = p.at(25_000.0, 48_000).unwrap();
        assert_eq!((a.token, t, after.map(|x| x.token)), (1, 30.5, Some(2)));
        let (a, t, after) = p.at(97_000.0, 48_000).unwrap();
        assert_eq!((a.token, t, after.is_none()), (2, 1.0, true));
        assert_eq!(Playing::default().at(5.0, 48_000), None);
    }

    #[test]
    fn pause_and_resume_fades_have_consistent_duration_at_different_volumes() {
        for volume in [0.125f32, 0.8] {
            let out = Arc::new(Out {
                volume: AtomicU32::new(volume.to_bits()),
                paused: AtomicBool::new(true),
                hold: AtomicBool::new(false),
                flush: AtomicBool::new(false),
                broken: AtomicBool::new(false),
                consumed: AtomicU64::new(0),
                tuner: Default::default(),
                rate: AtomicU32::new(0),
                over: Mutex::new(None),
                tap: tap::Tap::default(),
                playing: Mutex::new(Playing::default()),
            });
            let (mut producer, cons) = rtrb::RingBuffer::new(1024);
            for _ in 0..800 { producer.push(1.0).unwrap(); }
            // At 1 kHz, a 120 ms fade spans 120 stereo frames.
            let mut callback = Callback::new(cons, out.clone(), 1000);
            callback.gain = 1.0;
            callback.volume_gain = volume;
            let mut half = [0.0f32; 120];
            callback.fill(&mut half, 2);
            assert!((half[118] - volume * 0.5).abs() < 0.005);
            callback.fill(&mut half, 2);
            assert!(half[118].abs() < 0.005);
            let paused_at = out.consumed.load(Ordering::Acquire);
            callback.fill(&mut half, 2);
            assert!(half.iter().all(|sample| *sample == 0.0));
            assert_eq!(out.consumed.load(Ordering::Acquire), paused_at, "paused playback must not advance");
            out.paused.store(false, Ordering::Release);
            callback.fill(&mut half, 2);
            assert!((half[118] - volume * 0.5).abs() < 0.005);
            callback.fill(&mut half, 2);
            assert!((half[118] - volume).abs() < 0.005);
        }
    }

    /// Opens the real default output device: `cargo test -- --ignored real_output`.
    #[test]
    #[ignore]
    fn real_output_accepts_the_larger_buffer() {
        let out = Arc::new(Out {
            volume: AtomicU32::new(0f32.to_bits()),
            paused: AtomicBool::new(true),
            hold: AtomicBool::new(false),
            flush: AtomicBool::new(false),
            broken: AtomicBool::new(false),
            consumed: AtomicU64::new(0),
            tuner: Default::default(),
            rate: AtomicU32::new(0),
            over: Mutex::new(None),
            tap: tap::Tap::default(),
            playing: Mutex::new(Playing::default()),
        });
        let device = cpal::default_host().default_output_device().expect("an output device");
        let supported = device.default_output_config().unwrap();
        let frames = output_buffer_frames(supported.sample_rate().0, supported.buffer_size()).unwrap();
        let mut config: cpal::StreamConfig = supported.config();
        config.buffer_size = cpal::BufferSize::Fixed(frames);
        let (_prod, cons) = rtrb::RingBuffer::<f32>::new(1024);
        let cb = Callback::new(cons, out.clone(), supported.sample_rate().0);
        let stream = open_stream(&device, &config, supported.sample_format(), supported.channels() as usize, cb, &out)
            .map_err(|(e, _)| e)
            .expect("device must accept the requested buffer");
        stream.play().unwrap();
        let hold = std::env::var("MEDU_HOLD_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(0.3);
        std::thread::sleep(Duration::from_secs_f64(hold));
        assert!(!out.broken.load(Ordering::SeqCst));
        println!("buffer {frames} frames at {} Hz (supported {:?})", supported.sample_rate().0, supported.buffer_size());
    }

    #[test]
    fn underrun_fades_to_silence_and_new_audio_fades_in() {
        let out = Arc::new(Out {
            volume: AtomicU32::new(1.0f32.to_bits()),
            paused: AtomicBool::new(false),
            hold: AtomicBool::new(false),
            flush: AtomicBool::new(false),
            broken: AtomicBool::new(false),
            consumed: AtomicU64::new(0),
            tuner: Default::default(),
            rate: AtomicU32::new(0),
            over: Mutex::new(None),
            tap: tap::Tap::default(),
            playing: Mutex::new(Playing::default()),
        });
        let (mut producer, cons) = rtrb::RingBuffer::new(16);
        producer.push(1.0).unwrap();
        producer.push(-1.0).unwrap();
        let mut callback = Callback { cons, out: out.clone(), gain: 1.0, step: 0.25, volume_gain: 1.0, volume_step: 0.25, last_l: 0.0, last_r: 0.0, underrun_fade: 0.0, music: noise::Ramp::new(1.0, 1000), hiss: noise::Static::new(1000), rate: 1000, over: over::Mixer::new(1000), heard_at: None, device_buffer: 0 };
        let mut samples = [0.0f32; 12];
        callback.fill(&mut samples, 2);
        assert_eq!(samples, [1.0, -1.0, 1.0, -1.0, 0.75, -0.75, 0.5, -0.5, 0.25, -0.25, 0.0, 0.0]);
        assert_eq!(out.consumed.load(Ordering::Relaxed), 1);
        producer.push(1.0).unwrap();
        producer.push(-1.0).unwrap();
        let mut resumed = [0.0f32; 2];
        callback.fill(&mut resumed, 2);
        assert_eq!(resumed, [0.25, -0.25]);
        assert_eq!(out.consumed.load(Ordering::Relaxed), 2);
        out.flush.store(true, Ordering::Release);
        callback.fill(&mut resumed, 2);
        assert_eq!(resumed, [0.0, 0.0]);
    }

    /// A WAV file of `secs` seconds of a quiet tone, for the engine to play.
    fn tone(name: &str, secs: f64) -> PathBuf {
        let rate = 44_100u32;
        let frames = (secs * rate as f64) as u32;
        let mut bytes = Vec::with_capacity(44 + frames as usize * 4);
        let data = frames * 4;
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * 4).to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data.to_le_bytes());
        for n in 0..frames {
            let v = ((n as f32 * 0.05).sin() * 2000.0) as i16;
            bytes.extend_from_slice(&v.to_le_bytes());
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        let dir = std::env::temp_dir().join(format!("medu-engine-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn file(token: u64, path: &PathBuf, duration: f64) -> TrackReq {
        TrackReq { token, source: Source::File(path.clone()), gain: 1.0, duration, crossfade: None }
    }

    /// An engine (on a stand-in sound card) and what it says, but where tracks are.
    fn engine() -> (Engine, std::sync::mpsc::Receiver<Event>) {
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let engine = Engine::new(move |e| {
            if !matches!(e, Event::Position { .. }) {
                let _ = tx.lock().unwrap().send(e);
            }
        });
        (engine, rx)
    }

    /// What the engine says within `secs` seconds.
    fn heard(rx: &std::sync::mpsc::Receiver<Event>, secs: f64) -> Vec<String> {
        let until = Instant::now() + Duration::from_secs_f64(secs);
        let mut said = Vec::new();
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(Event::Buffering { .. }) => {}
                Ok(e) => said.push(format!("{e:?}")),
                Err(_) => break,
            }
        }
        said
    }

    #[test]
    fn a_short_item_goes_on_to_what_follows_though_that_was_named_late() {
        // A studio cut: a host's 3.2 s over the song, then the rest of the song. Being short,
        // the words are read to their end in about a second, before what follows is known.
        let (words, rest) = (tone("words.wav", 3.21), tone("rest.wav", 2.0));
        let (engine, rx) = engine();
        engine.play(file(1, &words, 3.3), 0.0, false);
        std::thread::sleep(Duration::from_millis(1800));
        engine.set_next(Some(file(2, &rest, 2.0)));
        let said = heard(&rx, 4.0);
        assert_eq!(said, ["Started { token: 1 }", "Started { token: 2 }", "Ended"], "the station went silent after the words");
    }

    /// When each track was said to start (seconds after `from`), within `secs`.
    fn starts(rx: &std::sync::mpsc::Receiver<Event>, from: Instant, secs: f64) -> Vec<(u64, f64)> {
        let until = from + Duration::from_secs_f64(secs);
        let mut said = Vec::new();
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(Event::Started { token }) => said.push((token, from.elapsed().as_secs_f64())),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        said
    }

    fn fading(token: u64, path: &PathBuf, duration: f64, secs: f64, begin: Option<f64>) -> TrackReq {
        TrackReq { crossfade: Some(crossfade::Crossfade { secs, shape: crossfade::Shape::Equal, begin }), ..file(token, path, duration) }
    }

    #[test]
    fn the_next_track_starts_a_crossfade_before_the_end() {
        let (a, b) = (tone("xa.wav", 3.0), tone("xb.wav", 2.0));
        let (engine, rx) = engine();
        let t = Instant::now();
        engine.play(file(1, &a, 3.0), 0.0, false);
        engine.set_next(Some(fading(2, &b, 2.0, 1.0, None)));
        let said = starts(&rx, t, 3.0);
        assert_eq!(said.iter().map(|s| s.0).collect::<Vec<_>>(), [1, 2], "{said:?}");
        // The file says it is 3 s long: the next one starts a second before that.
        assert!((said[1].1 - said[0].1 - 2.0).abs() < 0.3, "{said:?}");
    }

    #[test]
    fn a_stations_next_item_starts_when_the_slot_ends_with_the_tail_under_it() {
        // The item's file runs 1.5 s past its 2 s slot.
        let (a, b) = (tone("fa.wav", 3.5), tone("fb.wav", 2.0));
        let (engine, rx) = engine();
        let t = Instant::now();
        engine.play(file(1, &a, 3.5), 0.0, false);
        engine.set_next(Some(fading(2, &b, 2.0, 1.5, Some(2.0))));
        let said = starts(&rx, t, 3.0);
        assert_eq!(said.iter().map(|s| s.0).collect::<Vec<_>>(), [1, 2], "{said:?}");
        assert!((said[1].1 - said[0].1 - 2.0).abs() < 0.3, "{said:?}");
    }

    #[test]
    fn a_crossfade_asked_for_too_late_follows_gaplessly_instead() {
        let (a, b) = (tone("la.wav", 2.0), tone("lb.wav", 1.0));
        let (engine, rx) = engine();
        let t = Instant::now();
        engine.play(file(1, &a, 2.0), 0.0, false);
        // The ring buffer is filled well past the overlap's place (1 s) by then.
        let mut said = starts(&rx, t, 0.4);
        engine.set_next(Some(fading(2, &b, 1.0, 1.0, None)));
        said.extend(starts(&rx, t, 3.5));
        assert_eq!(said.iter().map(|s| s.0).collect::<Vec<_>>(), [1, 2], "{said:?}");
        // After the whole of the first, once, never twice.
        assert!((said[1].1 - said[0].1 - 2.0).abs() < 0.3, "{said:?}");
    }

    #[test]
    fn two_short_items_in_a_row_are_each_announced() {
        // A jingle and a host's few words after a song: both are read to their end before
        // the first of them is heard, and each must still say when it starts.
        let (song, jingle, words) = (tone("song3.wav", 1.0), tone("jingle3.wav", 0.8), tone("words3.wav", 1.0));
        let (engine, rx) = engine();
        engine.play(file(1, &song, 1.0), 0.0, false);
        engine.set_next(Some(file(2, &jingle, 0.8)));
        let said = heard(&rx, 0.3);
        assert_eq!(said, ["Started { token: 1 }"]);
        engine.set_next(Some(file(3, &words, 1.0)));
        let said = heard(&rx, 3.5);
        assert_eq!(said, ["Started { token: 2 }", "Started { token: 3 }", "Ended"]);
    }

    #[test]
    fn what_follows_asked_for_again_starts_under_its_new_token_and_plays_once() {
        // The queue is topped up while the words play: what follows them is asked for again,
        // under a new token, after the engine has already gone on to it.
        let (words, rest) = (tone("words2.wav", 3.21), tone("rest2.wav", 4.0));
        let (engine, rx) = engine();
        engine.play(file(1, &words, 3.3), 0.0, false);
        engine.set_next(Some(file(2, &rest, 4.0)));
        std::thread::sleep(Duration::from_millis(1800));
        engine.set_next(Some(file(3, &rest, 4.0)));
        let said = heard(&rx, 6.5);
        assert_eq!(said, ["Started { token: 1 }", "Started { token: 3 }", "Ended"]);
    }
}
