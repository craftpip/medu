//! Output latency the sound card callback isn't told about.
//!
//! On macOS, cpal reckons a buffer plays one buffer after its callback; the device adds its
//! own latency and safety offset, and its stream's latency, which for Bluetooth headphones or
//! AirPlay is a large part of the whole. CoreAudio reports them; they are read again now and
//! then, so switching to other headphones is followed. Elsewhere the backend's own estimate
//! (ALSA's delay, which includes PipeWire's and PulseAudio's latency) already covers it.

use std::time::Duration;

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;

    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectGetPropertyData(object: u32, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32, data: *mut c_void) -> i32;
    }

    const fn code(s: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*s)
    }
    const SYSTEM: u32 = 1;
    const DEFAULT_OUTPUT: u32 = code(b"dOut");
    const GLOBAL: u32 = code(b"glob");
    const OUTPUT: u32 = code(b"outp");
    const LATENCY: u32 = code(b"ltnc");
    const SAFETY_OFFSET: u32 = code(b"saft");
    const STREAMS: u32 = code(b"stm#");
    const SAMPLE_RATE: u32 = code(b"nsrt");

    fn get<T: Default + Copy>(object: u32, selector: u32, scope: u32) -> Option<T> {
        let address = Address { selector, scope, element: 0 };
        let mut value = T::default();
        let mut size = std::mem::size_of::<T>() as u32;
        let status = unsafe { AudioObjectGetPropertyData(object, &address, 0, std::ptr::null(), &mut size, &mut value as *mut T as *mut c_void) };
        (status == 0).then_some(value)
    }

    /// The default output device's latency, safety offset and first stream's latency, in frames,
    /// and its sample rate.
    pub fn frames() -> Option<(u32, f64)> {
        let device: u32 = get(SYSTEM, DEFAULT_OUTPUT, GLOBAL)?;
        let latency: u32 = get(device, LATENCY, OUTPUT).unwrap_or(0);
        let safety: u32 = get(device, SAFETY_OFFSET, OUTPUT).unwrap_or(0);
        // The first output stream (the list's first entry is enough here).
        let stream: u32 = get(device, STREAMS, OUTPUT).unwrap_or(0);
        let stream_latency: u32 = if stream != 0 { get(stream, LATENCY, GLOBAL).unwrap_or(0) } else { 0 };
        let rate: f64 = get(device, SAMPLE_RATE, GLOBAL)?;
        Some((latency + safety + stream_latency, rate))
    }
}

/// Latency after the callback's own estimate, for the device playing now.
pub fn extra_output_latency() -> Duration {
    #[cfg(target_os = "macos")]
    {
        if let Some((frames, rate)) = mac::frames() {
            return frames_to_duration(frames, rate);
        }
    }
    Duration::ZERO
}

/// `frames` at `rate` Hz, held to a sane range (nothing reports more than a second).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn frames_to_duration(frames: u32, rate: f64) -> Duration {
    if !(rate > 0.0) {
        return Duration::ZERO;
    }
    Duration::from_secs_f64((frames as f64 / rate).min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_become_time() {
        assert_eq!(frames_to_duration(4800, 48_000.0), Duration::from_millis(100));
        assert_eq!(frames_to_duration(4800, 0.0), Duration::ZERO);
        assert_eq!(frames_to_duration(u32::MAX, 44_100.0), Duration::from_secs(1));
        if cfg!(not(target_os = "macos")) {
            assert_eq!(extra_output_latency(), Duration::ZERO, "only macOS adds any");
        }
    }
}
