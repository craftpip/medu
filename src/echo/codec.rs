//! Echo's quality tiers and the Opus codec (settings: "Quality").
//!
//! Lossless sends 5 ms frames of PCM (about 3 Mbit/s with the repeat copies). The Opus
//! tiers trade a little sound quality for far less data and, for the lower tiers, fewer
//! and larger packets: on phone Wi-Fi the packet rate, not the bit rate, is what causes
//! bursty delivery. Opus runs in RESTRICTED_LOWDELAY (CELT only), about 2.5 ms of
//! look-ahead on top of the frame.

use super::net::{FRAME_MS, RATE};
#[cfg(test)]
use super::net::FRAME;

/// One quality tier as the sender uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Pcm,
    Opus { bitrate: u32, frame_ms: u32 },
}

/// The tiers, in the order of the setting (`EchoPrefs.quality`).
pub const TIERS: [Codec; 4] = [
    Codec::Pcm,
    Codec::Opus { bitrate: 256_000, frame_ms: 5 },
    Codec::Opus { bitrate: 160_000, frame_ms: 10 },
    Codec::Opus { bitrate: 96_000, frame_ms: 20 },
];

pub fn tier(quality: i32) -> Codec {
    TIERS[quality.clamp(0, TIERS.len() as i32 - 1) as usize]
}

impl Codec {
    pub fn frame_ms(self) -> u32 {
        match self {
            Codec::Pcm => FRAME_MS,
            Codec::Opus { frame_ms, .. } => frame_ms,
        }
    }

    /// Samples per channel in one packet.
    pub fn frame_samples(self) -> usize {
        (RATE * self.frame_ms() / 1000) as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Codec::Pcm => "pcm_s16le",
            Codec::Opus { .. } => "opus",
        }
    }

    /// The offer's `format`.
    pub fn format(self, channels: u16) -> serde_json::Value {
        let mut f = serde_json::json!({ "codec": self.name(), "rate": RATE, "channels": channels, "frame_ms": self.frame_ms() });
        if let Codec::Opus { bitrate, .. } = self {
            f["bitrate"] = bitrate.into();
        }
        f
    }

    /// For the streaming line: "Lossless", "Opus 160 kbit/s".
    pub fn label(self, channels: u16) -> String {
        match self {
            Codec::Pcm => "Lossless".to_string(),
            Codec::Opus { bitrate, .. } => {
                // Mono gets the same quality at about half the rate.
                let b = if channels == 1 { bitrate / 2 } else { bitrate };
                format!("Opus {} kbit/s", b / 1000)
            }
        }
    }

    /// With frames of 5 ms only (servers that predate larger Opus frames).
    pub fn with_5ms(self) -> Codec {
        match self {
            Codec::Opus { bitrate, .. } => Codec::Opus { bitrate, frame_ms: FRAME_MS },
            c => c,
        }
    }
}

/// What to send to these receivers: the chosen tier when every one of them listed
/// `opus` in its hello, else Lossless (every receiver decodes PCM).
pub fn negotiate(wanted: Codec, receivers: &[Vec<String>]) -> Codec {
    match wanted {
        Codec::Opus { .. } if receivers.iter().all(|c| c.iter().any(|x| x == "opus")) => wanted,
        _ => Codec::Pcm,
    }
}

fn channels(n: u16) -> opus::Channels {
    if n == 1 {
        opus::Channels::Mono
    } else {
        opus::Channels::Stereo
    }
}

pub struct Encoder {
    enc: opus::Encoder,
    out: Vec<u8>,
}

impl Encoder {
    pub fn new(bitrate: u32, ch: u16) -> anyhow::Result<Self> {
        let mut enc = opus::Encoder::new(RATE, channels(ch), opus::Application::LowDelay)?;
        let b = if ch == 1 { bitrate / 2 } else { bitrate };
        enc.set_bitrate(opus::Bitrate::Bits(b as i32))?;
        enc.set_complexity(5)?;
        Ok(Encoder { enc, out: vec![0; 1500] })
    }

    /// One packet from interleaved samples of exactly one frame.
    pub fn encode(&mut self, pcm: &[i16]) -> anyhow::Result<&[u8]> {
        // At most 1275 bytes per 20 ms frame: well under the 1500 byte MTU.
        let n = self.enc.encode(pcm, &mut self.out)?;
        Ok(&self.out[..n])
    }
}

pub struct Decoder {
    dec: opus::Decoder,
    channels: usize,
    buf: Vec<i16>,
}

impl Decoder {
    pub fn new(ch: u16) -> anyhow::Result<Self> {
        Ok(Decoder { dec: opus::Decoder::new(RATE, channels(ch))?, channels: ch as usize, buf: vec![0; 120 * 48 * 2] })
    }

    /// Interleaved samples (in the stream's channel count) of one packet.
    pub fn decode(&mut self, packet: &[u8]) -> anyhow::Result<&[i16]> {
        let n = self.dec.decode(packet, &mut self.buf, false)?;
        Ok(&self.buf[..n * self.channels])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(samples: usize, ch: usize, amp: f64) -> Vec<i16> {
        (0..samples).flat_map(|i| std::iter::repeat_n((amp * 32767.0 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / RATE as f64).sin()) as i16, ch)).collect()
    }

    #[test]
    fn opus_round_trip_keeps_the_level_for_every_tier() {
        for (i, codec) in TIERS.iter().enumerate().skip(1) {
            let Codec::Opus { bitrate, frame_ms } = *codec else { unreachable!() };
            for ch in [2u16, 1] {
                let n = codec.frame_samples();
                let mut enc = Encoder::new(bitrate, ch).unwrap();
                let mut dec = Decoder::new(ch).unwrap();
                let pcm = tone(n * 50, ch as usize, 0.5);
                let mut out = Vec::new();
                let mut bytes = 0;
                for f in pcm.chunks(n * ch as usize) {
                    let p = enc.encode(f).unwrap().to_vec();
                    bytes += p.len();
                    out.extend_from_slice(dec.decode(&p).unwrap());
                }
                assert_eq!(out.len(), pcm.len(), "tier {i}: whole frames back");
                // Skip the codec's start-up, then compare peaks.
                let peak = out[out.len() / 2..].iter().map(|s| (*s as i32).abs()).max().unwrap() as f64 / 32768.0;
                assert!((peak - 0.5).abs() < 0.06, "tier {i} ch {ch}: peak {peak}");
                let kbps = bytes as f64 * 8.0 / (50.0 * frame_ms as f64);
                let want = if ch == 1 { bitrate / 2 } else { bitrate } as f64 / 1000.0;
                assert!(kbps < want * 1.15, "tier {i} ch {ch}: {kbps:.0} kbit/s, want ≤ {want}");
            }
        }
    }

    #[test]
    fn negotiation_falls_back_to_pcm_unless_every_receiver_has_opus() {
        let both = vec!["pcm_s16le".to_string(), "opus".to_string()];
        let pcm = vec!["pcm_s16le".to_string()];
        let std = tier(2);
        assert_eq!(negotiate(std, &[both.clone(), both.clone()]), std);
        assert_eq!(negotiate(std, &[both.clone(), pcm.clone()]), Codec::Pcm);
        assert_eq!(negotiate(std, &[vec![]]), Codec::Pcm);
        assert_eq!(negotiate(Codec::Pcm, &[both]), Codec::Pcm);
        assert_eq!(negotiate(std, &[]), std);
    }

    #[test]
    fn formats_and_labels() {
        assert_eq!(tier(0).format(2), serde_json::json!({"codec": "pcm_s16le", "rate": 48000, "channels": 2, "frame_ms": 5}));
        assert_eq!(tier(2).format(1), serde_json::json!({"codec": "opus", "rate": 48000, "channels": 1, "frame_ms": 10, "bitrate": 160000}));
        assert_eq!(tier(3).frame_samples(), 4 * FRAME);
        assert_eq!(tier(3).with_5ms().frame_ms(), 5);
        assert_eq!(tier(9), tier(3));
        assert_eq!(tier(1).label(2), "Opus 256 kbit/s");
        assert_eq!(tier(0).label(2), "Lossless");
    }
}
