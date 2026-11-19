//! Receiver output: a second cpal output stream, separate from the music, so the
//! system mixer plays Echo over whatever MĒDU (or anything else) is playing.
//!
//! The stream asks for a 5 ms buffer (240 frames at 48 kHz); the music stream keeps
//! its large buffer. The callback drains decoded frames from an `rtrb` ring into
//! the [`Playout`] jitter buffer; it never locks or allocates. Other device rates
//! are resampled linearly (as on Android), at no added delay.

use super::jitter::{Pcm, Playout, Popped, SAMPLES};
use super::net::{FRAME, RATE};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// One decoded 5 ms frame from the network thread.
pub struct Incoming {
    pub index: u64,
    pub pcm: Pcm,
}

/// State shared by the network thread, the callback and the UI (atomics only).
pub struct Shared {
    /// Jitter-buffer target in frames, set by the network thread.
    pub target: AtomicU32,
    /// 5 ms frames per packet (1 for PCM; 2 or 4 for 10/20 ms Opus): they arrive together.
    pub burst: AtomicU32,
    /// f32 bits.
    pub gain: AtomicU32,
    pub muted: AtomicBool,
    /// Fade out, then the output thread closes the stream.
    pub ending: AtomicBool,
    faded: AtomicBool,
    /// Peak 0–1 of the last frame (f32 bits), for the meter.
    pub level: AtomicU32,
    pub depth_ms: AtomicU32,
    pub output_ms: AtomicU32,
    /// Frames played that carried sound (not silence or concealment).
    pub played: AtomicU64,
    pub broken: AtomicBool,
}

impl Shared {
    pub fn new(target: u32, gain: f32) -> Arc<Self> {
        Arc::new(Shared {
            target: AtomicU32::new(target),
            burst: AtomicU32::new(1),
            gain: AtomicU32::new(gain.to_bits()),
            muted: AtomicBool::new(false),
            ending: AtomicBool::new(false),
            faded: AtomicBool::new(false),
            level: AtomicU32::new(0),
            depth_ms: AtomicU32::new(0),
            output_ms: AtomicU32::new(0),
            played: AtomicU64::new(0),
            broken: AtomicBool::new(false),
        })
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    pub fn set_gain(&self, g: f32) {
        self.gain.store(g.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain.load(Ordering::Relaxed))
    }
}

struct Render {
    cons: rtrb::Consumer<Incoming>,
    playout: Playout,
    cur: Pcm,
    /// Position in `cur`, in input frames.
    pos: f64,
    step: f64,
    prev: [f32; 2],
    gain_now: f32,
    shared: Arc<Shared>,
}

impl Render {
    fn next_frame(&mut self) {
        while let Ok(inc) = self.cons.pop() {
            self.playout.push(inc.index, &inc.pcm);
        }
        let target = self.shared.target.load(Ordering::Relaxed) as usize;
        self.playout.burst = self.shared.burst.load(Ordering::Relaxed) as usize;
        let popped = self.playout.pop(target, &mut self.cur);
        let peak = self.cur.iter().map(|s| (*s as i32).unsigned_abs()).max().unwrap_or(0);
        self.shared.level.store((peak as f32 / 32768.0).to_bits(), Ordering::Relaxed);
        self.shared.depth_ms.store(self.playout.depth() as u32 * 5, Ordering::Relaxed);
        if popped == Popped::Frame && peak > 2 {
            self.shared.played.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn fill<T: cpal::SizedSample + cpal::FromSample<f32>>(&mut self, data: &mut [T], ch: usize) {
        let ending = self.shared.ending.load(Ordering::Relaxed);
        let want = if ending || self.shared.muted.load(Ordering::Relaxed) { 0.0 } else { self.shared.gain() };
        for frame in data.chunks_mut(ch) {
            if self.pos >= FRAME as f64 {
                self.pos -= FRAME as f64;
                self.prev = [self.cur[SAMPLES - 2] as f32, self.cur[SAMPLES - 1] as f32];
                self.next_frame();
            }
            let i = self.pos as usize;
            let f = (self.pos - i as f64) as f32;
            // One sample of delay, so interpolation never needs the next frame.
            let (a, b) = if i == 0 { (self.prev, [self.cur[0] as f32, self.cur[1] as f32]) } else { ([self.cur[i * 2 - 2] as f32, self.cur[i * 2 - 1] as f32], [self.cur[i * 2] as f32, self.cur[i * 2 + 1] as f32]) };
            self.pos += self.step;
            // About a 5 ms ramp for volume changes, mute and the closing fade.
            self.gain_now += (want - self.gain_now) * (1.0 / 240.0);
            let g = self.gain_now / 32768.0;
            let l = (a[0] + (b[0] - a[0]) * f) * g;
            let r = (a[1] + (b[1] - a[1]) * f) * g;
            match ch {
                1 => frame[0] = T::from_sample((l + r) * 0.5),
                _ => {
                    frame[0] = T::from_sample(l);
                    frame[1] = T::from_sample(r);
                    for x in &mut frame[2..] {
                        *x = T::from_sample(0.0);
                    }
                }
            }
        }
        if ending && self.gain_now < 1e-3 {
            self.shared.faded.store(true, Ordering::Relaxed);
        }
    }
}

/// The output stream lives on its own thread (cpal streams aren't `Send` everywhere).
pub struct Overlay {
    thread: Option<std::thread::JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl Overlay {
    /// Open the overlay on `device` (by name; `None` = the default output).
    pub fn start(device: Option<String>, shared: Arc<Shared>, cons: rtrb::Consumer<Incoming>) -> anyhow::Result<Self> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let sh = shared.clone();
        let thread = std::thread::Builder::new().name("echo-out".into()).spawn(move || {
            let stream = match open(device.as_deref(), sh.clone(), cons) {
                Ok(s) => {
                    let _ = ready_tx.send(Ok(()));
                    s
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            let start_end = loop {
                std::thread::sleep(Duration::from_millis(10));
                if sh.ending.load(Ordering::Relaxed) {
                    break std::time::Instant::now();
                }
            };
            while !sh.faded.load(Ordering::Relaxed) && start_end.elapsed() < Duration::from_millis(60) {
                std::thread::sleep(Duration::from_millis(2));
            }
            drop(stream);
        })?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Overlay { thread: Some(thread), shared }),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                shared.ending.store(true, Ordering::Relaxed);
                Err(anyhow::anyhow!("the audio output did not open"))
            }
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.shared.ending.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            // Fades out over ~5 ms; don't block the caller for long.
            std::thread::spawn(move || {
                let _ = t.join();
            });
        }
    }
}

/// Output device names, for Settings.
pub fn device_names() -> Vec<String> {
    let host = cpal::default_host();
    host.output_devices().map(|d| d.filter_map(|d| d.name().ok()).collect()).unwrap_or_default()
}

fn open(name: Option<&str>, shared: Arc<Shared>, cons: rtrb::Consumer<Incoming>) -> anyhow::Result<cpal::Stream> {
    let host = cpal::default_host();
    let device = name
        .and_then(|n| host.output_devices().ok()?.find(|d| d.name().map(|x| x == n).unwrap_or(false)))
        .or_else(|| host.default_output_device())
        .ok_or_else(|| anyhow::anyhow!("No audio output device found"))?;
    let default = device.default_output_config()?;
    // 48 kHz when the device can do it, so nothing is resampled.
    let at48 = device.supported_output_configs().ok().and_then(|mut c| {
        c.find(|r| r.sample_format() == default.sample_format() && r.channels() >= 2 && r.min_sample_rate().0 <= RATE && r.max_sample_rate().0 >= RATE)
            .map(|r| r.with_sample_rate(cpal::SampleRate(RATE)))
    });
    let supported = at48.unwrap_or(default);
    let rate = supported.sample_rate().0;
    let ch = supported.channels() as usize;
    let mut config: cpal::StreamConfig = supported.config();
    let frames = (FRAME as u64 * rate as u64 / RATE as u64) as u32;
    config.buffer_size = match *supported.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } => cpal::BufferSize::Fixed(frames.clamp(min, max)),
        cpal::SupportedBufferSize::Unknown => cpal::BufferSize::Fixed(frames),
    };
    let render = Render {
        cons,
        playout: Playout::new(),
        cur: [0; SAMPLES],
        pos: FRAME as f64,
        step: RATE as f64 / rate as f64,
        prev: [0.0; 2],
        gain_now: 0.0,
        shared: shared.clone(),
    };
    // Handed to the callback on its first call, so a failed build can retry with it.
    let slot = Arc::new(std::sync::Mutex::new(Some(render)));
    let stream = match build(&device, &config, supported.sample_format(), ch, rate, slot.clone(), &shared) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("echo: {e}; retrying with the default buffer size");
            config.buffer_size = cpal::BufferSize::Default;
            build(&device, &config, supported.sample_format(), ch, rate, slot, &shared)?
        }
    };
    stream.play()?;
    Ok(stream)
}

fn build(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    format: cpal::SampleFormat,
    ch: usize,
    rate: u32,
    slot: Arc<std::sync::Mutex<Option<Render>>>,
    shared: &Arc<Shared>,
) -> anyhow::Result<cpal::Stream> {
    #[cfg(target_os = "linux")]
    let rt = crate::audio::realtime::Promoter::default();
    macro_rules! build {
        ($t:ty) => {{
            let slot = slot.clone();
            let mut render: Option<Render> = None;
            let out = shared.clone();
            #[cfg(target_os = "linux")]
            let rt = rt.clone();
            let err = shared.clone();
            device.build_output_stream(
                config,
                move |d: &mut [$t], info: &cpal::OutputCallbackInfo| {
                    #[cfg(target_os = "linux")]
                    rt.mark();
                    if render.is_none() {
                        // Only until the first successful take: never blocks.
                        render = slot.try_lock().ok().and_then(|mut s| s.take());
                    }
                    // What the API reports; ALSA often reports nothing, so at least the buffer we fill.
                    let ts = info.timestamp();
                    let reported = ts.playback.duration_since(&ts.callback).map(|l| l.as_micros() as u64).unwrap_or(0);
                    let buffer = (d.len() / ch.max(1)) as u64 * 1_000_000 / rate as u64;
                    out.output_ms.store((reported.max(buffer) / 1000) as u32, Ordering::Relaxed);
                    match render.as_mut() {
                        Some(r) => r.fill(d, ch),
                        None => d.fill(<$t as cpal::Sample>::EQUILIBRIUM),
                    }
                },
                move |e| {
                    eprintln!("echo: output stream error: {e}");
                    err.broken.store(true, Ordering::Relaxed);
                },
                None,
            )?
        }};
    }
    let stream = match format {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::I32 => build!(i32),
        cpal::SampleFormat::U16 => build!(u16),
        f => anyhow::bail!("Unsupported output sample format {f:?}"),
    };
    #[cfg(target_os = "linux")]
    rt.spawn();
    Ok(stream)
}
