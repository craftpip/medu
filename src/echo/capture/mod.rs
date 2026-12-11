//! System-audio capture for the Echo sender.
//!
//! Linux uses PipeWire directly (the `pipewire` crate, see `pipewire.rs`); cpal's
//! ALSA backend can't reliably see monitor sources. macOS uses ScreenCaptureKit;
//! Windows reports [`Unsupported`], so the UI hides sending there.
//! Support is decided at runtime by [`supported`], not only at compile time.

#[cfg(all(target_os = "linux", feature = "pipewire"))]
mod pipewire;
#[cfg(target_os = "macos")]
mod macos;
/// The macOS helper's replies and what to tell the listener (tested everywhere).
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub mod mac_permission;

/// What to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Everything this computer plays: the default output's monitor (`stream.capture.sink`).
    All,
    /// Every app's output except MĒDU's own (music and overlay).
    ExceptMedu,
    /// One app's outputs, by its application name.
    App(String),
}

/// Why this computer can't stream its sound, as shown in Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsupported(pub &'static str);

pub const MACOS: &str = "Streaming this computer’s sound requires macOS 13 or later. You can still receive Echo from your other computers.";
pub const NO_PIPEWIRE: &str = "MĒDU Echo needs PipeWire to stream this computer's sound.";
pub const WINDOWS: &str = "Streaming this computer's sound isn't supported on Windows yet. You can still receive Echo from your other computers.";

/// Whether this computer can capture its own sound right now.
pub fn supported() -> Result<(), Unsupported> {
    #[cfg(target_os = "macos")]
    {
        return if macos::supported() { Ok(()) } else { Err(Unsupported(MACOS)) };
    }
    #[cfg(windows)]
    { Err(Unsupported(WINDOWS)) }
    #[cfg(target_os = "linux")]
    {
        #[cfg(feature = "pipewire")]
        if pipewire::running() { return Ok(()); }
        Err(Unsupported(NO_PIPEWIRE))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    { Err(Unsupported(NO_PIPEWIRE)) }
}

/// A running capture; dropping it stops capturing.
pub struct Capture {
    #[cfg(target_os = "macos")]
    _macos: macos::Capture,
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    _inner: pipewire::Capture,
}

/// Start capturing interleaved stereo s16 at 48 kHz into `ring`.
#[allow(unused_variables)]
pub fn start(source: &Source, ring: rtrb::Producer<i16>) -> anyhow::Result<Capture> {
    supported().map_err(|u| anyhow::anyhow!(u.0))?;
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    {
        Ok(Capture { _inner: pipewire::Capture::start(source.clone(), ring)? })
    }
    #[cfg(target_os = "macos")]
    {
        Ok(Capture { _macos: macos::Capture::start(source, ring)? })
    }
    #[cfg(not(any(target_os = "macos", all(target_os = "linux", feature = "pipewire"))))]
    {
        anyhow::bail!("unsupported")
    }
}

/// Apps playing sound right now (application names), for "One app".
pub fn apps() -> Vec<String> {
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    {
        pipewire::apps().unwrap_or_default()
    }
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    {
        Vec::new()
    }
}

#[cfg(all(test, target_os = "linux", feature = "pipewire"))]
mod tests {
    use super::*;

    /// Integration: play a quiet tone with `pw-play` into a private null sink and check
    /// the capture records it. Skipped when PipeWire or the tools aren't available.
    #[test]
    fn captures_a_tone_played_with_pw_play() {
        if supported().is_err() || std::process::Command::new("pw-play").arg("--version").output().is_err() {
            eprintln!("skipped: no PipeWire");
            return;
        }
        let Some(result) = pipewire_tests::tone_through_null_sink() else {
            eprintln!("skipped: couldn't set up a null sink");
            return;
        };
        let (frames, peak) = result;
        assert!(frames > 0 && peak > 500, "captured {frames} non-silent samples, peak {peak}");
    }

    mod pipewire_tests {
        use super::super::*;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        /// (non-silent samples captured, peak) from one app (`pw-play`) routed to a null sink.
        pub fn tone_through_null_sink() -> Option<(usize, i32)> {
            let dir = std::env::temp_dir().join(format!("medu-echo-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).ok()?;
            let wav = dir.join("tone.wav");
            write_tone(&wav, 0.8).ok()?;
            let sink = format!("medu_echo_test_{}", std::process::id());
            let module = Command::new("pactl").args(["load-module", "module-null-sink", &format!("sink_name={sink}"), "sink_properties=device.description=MEDU-Echo-test"]).output().ok()?;
            if !module.status.success() {
                return None;
            }
            let module = String::from_utf8_lossy(&module.stdout).trim().to_string();
            std::thread::sleep(Duration::from_millis(300));
            let (prod, mut cons) = rtrb::RingBuffer::<i16>::new(48_000 * 4);
            let app = "medu-echo-test-tone";
            let cap = start(&Source::App(app.into()), prod);
            let mut player = Command::new("pw-play")
                .args(["--target", &sink, "-P", &format!("application.name={app}"), "--volume", "0.5"])
                .arg(&wav)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
            let (mut frames, mut peak) = (0usize, 0i32);
            let until = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < until {
                while let Ok(s) = cons.pop() {
                    if (s as i32).abs() > 2 {
                        frames += 1;
                    }
                    peak = peak.max((s as i32).abs());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if let Some(p) = player.as_mut() {
                let _ = p.kill();
                let _ = p.wait();
            }
            drop(cap);
            let _ = Command::new("pactl").args(["unload-module", &module]).status();
            let _ = std::fs::remove_dir_all(&dir);
            Some((frames, peak))
        }

        fn write_tone(path: &std::path::Path, seconds: f32) -> std::io::Result<()> {
            let n = (48_000.0 * seconds) as u32;
            let mut b = Vec::new();
            b.extend_from_slice(b"RIFF");
            b.extend_from_slice(&(36 + n * 4).to_le_bytes());
            b.extend_from_slice(b"WAVEfmt ");
            b.extend_from_slice(&16u32.to_le_bytes());
            b.extend_from_slice(&1u16.to_le_bytes());
            b.extend_from_slice(&2u16.to_le_bytes());
            b.extend_from_slice(&48_000u32.to_le_bytes());
            b.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
            b.extend_from_slice(&4u16.to_le_bytes());
            b.extend_from_slice(&16u16.to_le_bytes());
            b.extend_from_slice(b"data");
            b.extend_from_slice(&(n * 4).to_le_bytes());
            for i in 0..n {
                let s = ((i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 8000.0) as i16;
                b.extend_from_slice(&s.to_le_bytes());
                b.extend_from_slice(&s.to_le_bytes());
            }
            std::fs::write(path, b)
        }
    }
}
