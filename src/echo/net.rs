//! MĒDU Echo wire format: packets, AES-128-GCM, replay protection, LAN candidates.
//!
//! The contract is "Wire protocol as implemented" in `medu-server/plans/echo.md`,
//! byte for byte the same as the Android receiver (`EchoProtocol.kt`) and the
//! reference sender `medu-server/tests/echo_send.py`:
//!
//! - all integers big-endian, PCM little-endian s16;
//! - plain header `u32 tag | u8 type | u8 flags | u16 0 | u32 seq`, used as the GCM AAD;
//! - nonce `tag (4) | type (1) | direction (1: 0 = sender, 1 = receiver) | 0 0 | seq (4)`;
//! - bodies: AUDIO/AUDIO_REPEAT `u32 timestamp | PCM` (silence: flags bit 0, timestamp only),
//!   PROBE the device ID, PING `u64 µs`, PONG `u64 echoed | u16 buffer ms | u16 output ms`, BYE empty.

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes128Gcm, KeyInit, Nonce, Tag};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

pub const PROBE: u8 = 1;
pub const AUDIO: u8 = 2;
pub const PING: u8 = 3;
pub const PONG: u8 = 4;
pub const BYE: u8 = 5;
pub const AUDIO_REPEAT: u8 = 6;

pub const HEADER: usize = 12;
pub const GCM_TAG: usize = 16;
pub const RATE: u32 = 48_000;
pub const FRAME_MS: u32 = 5;
/// Samples per channel in one 5 ms frame.
pub const FRAME: usize = (RATE * FRAME_MS / 1000) as usize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub kind: u8,
    pub flags: u8,
    pub seq: u32,
    pub body: Vec<u8>,
}

impl Packet {
    pub fn silence(&self) -> bool {
        matches!(self.kind, AUDIO | AUDIO_REPEAT) && self.flags & 1 != 0
    }
}

/// AES-128-GCM for one stream, from one side (`sender` true on the sending desktop).
pub struct Cipher {
    aead: Aes128Gcm,
    tag: u32,
    sender: bool,
    seq: u32,
}

impl Cipher {
    pub fn new(key: &[u8; 16], tag: u32, sender: bool) -> Self {
        Cipher { aead: Aes128Gcm::new(key.into()), tag, sender, seq: 0 }
    }

    fn nonce(&self, kind: u8, from_sender: bool, seq: u32) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[..4].copy_from_slice(&self.tag.to_be_bytes());
        n[4] = kind;
        n[5] = if from_sender { 0 } else { 1 };
        n[8..].copy_from_slice(&seq.to_be_bytes());
        n
    }

    /// A packet from this side with the next sequence number.
    pub fn seal(&mut self, kind: u8, body: &[u8], flags: u8) -> Vec<u8> {
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let mut out = Vec::with_capacity(HEADER + body.len() + GCM_TAG);
        out.extend_from_slice(&self.tag.to_be_bytes());
        out.push(kind);
        out.push(flags);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&seq.to_be_bytes());
        out.extend_from_slice(body);
        let nonce = self.nonce(kind, self.sender, seq);
        let (header, payload) = out.split_at_mut(HEADER);
        let tag = self.aead.encrypt_in_place_detached(Nonce::from_slice(&nonce), header, payload).expect("GCM encrypt");
        out.extend_from_slice(&tag);
        out
    }

    /// Decrypt a packet from the other side; `None` when it isn't ours, was tampered with or is malformed.
    pub fn open(&self, data: &[u8]) -> Option<Packet> {
        if data.len() < HEADER + GCM_TAG {
            return None;
        }
        let tag = u32::from_be_bytes(data[..4].try_into().ok()?);
        if tag != self.tag {
            return None;
        }
        let (kind, flags) = (data[4], data[5]);
        let seq = u32::from_be_bytes(data[8..12].try_into().ok()?);
        let nonce = self.nonce(kind, !self.sender, seq);
        let split = data.len() - GCM_TAG;
        let mut body = data[HEADER..split].to_vec();
        self.aead
            .decrypt_in_place_detached(Nonce::from_slice(&nonce), &data[..HEADER], &mut body, Tag::from_slice(&data[split..]))
            .ok()?;
        Some(Packet { kind, flags, seq, body })
    }
}

/// Drops replays: anything seen already, or more than 64 packets older than the newest, per type.
#[derive(Default)]
pub struct ReplayWindow {
    types: HashMap<u8, (u32, u64)>,
}

impl ReplayWindow {
    pub fn accept(&mut self, kind: u8, seq: u32) -> bool {
        let Some((top, seen)) = self.types.get_mut(&kind) else {
            self.types.insert(kind, (seq, 1));
            return true;
        };
        if seq > *top {
            let shift = seq - *top;
            *seen = if shift >= 64 { 1 } else { (*seen << shift) | 1 };
            *top = seq;
            return true;
        }
        let back = *top - seq;
        if back >= 64 {
            return false;
        }
        let bit = 1u64 << back;
        if *seen & bit != 0 {
            return false;
        }
        *seen |= bit;
        true
    }
}

/// Digital silence only (every sample within ±2 LSB). Never a noise gate.
pub fn is_silent(pcm: &[i16]) -> bool {
    pcm.iter().all(|s| (*s as i32).abs() <= 2)
}

/// The AUDIO body for one frame: `u32 timestamp | s16le PCM`, or the timestamp alone for silence.
/// Returns (body, flags).
pub fn audio_body(pcm: &[i16], timestamp: u32) -> (Vec<u8>, u8) {
    let mut body = Vec::with_capacity(4 + pcm.len() * 2);
    body.extend_from_slice(&timestamp.to_be_bytes());
    if is_silent(pcm) {
        return (body, 1);
    }
    for s in pcm {
        body.extend_from_slice(&s.to_le_bytes());
    }
    (body, 0)
}

/// Timestamp and interleaved samples of a PCM AUDIO body (empty for silence).
#[cfg(test)]
pub fn parse_audio(p: &Packet) -> Option<(u32, Vec<i16>)> {
    if p.body.len() < 4 {
        return None;
    }
    let ts = u32::from_be_bytes(p.body[..4].try_into().ok()?);
    if p.silence() {
        return Some((ts, Vec::new()));
    }
    let pcm = p.body[4..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    Some((ts, pcm))
}

pub fn ping_body(clock_us: u64) -> [u8; 8] {
    clock_us.to_be_bytes()
}

pub fn pong_body(ping: &[u8], buffer_ms: u32, output_ms: u32) -> [u8; 12] {
    let mut b = [0u8; 12];
    let n = ping.len().min(8);
    b[..n].copy_from_slice(&ping[..n]);
    b[8..10].copy_from_slice(&(buffer_ms.min(65535) as u16).to_be_bytes());
    b[10..12].copy_from_slice(&(output_ms.min(65535) as u16).to_be_bytes());
    b
}

/// (echoed clock µs, buffer ms, output ms).
pub fn parse_pong(body: &[u8]) -> Option<(u64, u16, u16)> {
    if body.len() < 12 {
        return None;
    }
    Some((
        u64::from_be_bytes(body[..8].try_into().ok()?),
        u16::from_be_bytes(body[8..10].try_into().ok()?),
        u16::from_be_bytes(body[10..12].try_into().ok()?),
    ))
}

/// The stream key: 32 hex characters, or base64 as Android also accepts.
pub fn decode_key(s: &str) -> Option<[u8; 16]> {
    let t = s.trim();
    if t.len() == 32 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        let mut k = [0u8; 16];
        for (i, k) in k.iter_mut().enumerate() {
            *k = u8::from_str_radix(&t[i * 2..i * 2 + 2], 16).ok()?;
        }
        return Some(k);
    }
    None
}

/// A monotonic microsecond clock for PING/PONG (only ever compared with itself).
pub fn clock_us() -> u64 {
    use std::sync::OnceLock;
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64 + 1
}

// ------------------------------------------------------------------ sockets and candidates

/// A UDP socket on any port, marked DSCP EF so Wi-Fi sends it in the voice queue.
pub fn bind_udp() -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    let _ = s.set_tos(0xB8);
    let _ = s.set_recv_buffer_size(256 * 1024);
    s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)).into())?;
    Ok(s.into())
}

fn virtual_interface(name: &str) -> bool {
    ["tun", "tap", "wg", "tailscale", "zt", "docker", "veth", "br-", "virbr", "vmnet", "vboxnet", "lo"]
        .iter()
        .any(|p| name.starts_with(p))
}

/// Usable as a candidate: not loopback, link-local, unspecified or multicast.
pub fn good_candidate(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !(v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast()),
        IpAddr::V6(_) => false,
    }
}

/// This machine's LAN IPv4 addresses, VPN and container interfaces last (only if nothing else).
pub fn local_addresses() -> Vec<Ipv4Addr> {
    let mut real = Vec::new();
    let mut virt = Vec::new();
    for (name, ip) in interfaces() {
        if !good_candidate(&IpAddr::V4(ip)) {
            continue;
        }
        if virtual_interface(&name) {
            virt.push(ip);
        } else {
            real.push(ip);
        }
    }
    if real.is_empty() {
        real = virt;
    }
    if real.is_empty() {
        // The address the default route uses.
        if let Ok(s) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
            if s.connect((Ipv4Addr::new(10, 255, 255, 255), 9)).is_ok() {
                if let Ok(SocketAddr::V4(a)) = s.local_addr() {
                    if good_candidate(&IpAddr::V4(*a.ip())) {
                        real.push(*a.ip());
                    }
                }
            }
        }
    }
    real.dedup();
    real
}

#[cfg(unix)]
fn interfaces() -> Vec<(String, Ipv4Addr)> {
    let mut out = Vec::new();
    // SAFETY: getifaddrs fills a linked list that freeifaddrs releases; we only read it in between.
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null() && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET && ifa.ifa_flags & libc::IFF_UP as u32 != 0 {
                let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                out.push((name, ip));
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(head);
    }
    out
}

#[cfg(not(unix))]
fn interfaces() -> Vec<(String, Ipv4Addr)> {
    Vec::new()
}

/// `[{ip, port}]` from an offer or answer, keeping only usable IPv4 addresses.
pub fn parse_candidates(v: &serde_json::Value) -> Vec<SocketAddr> {
    v.as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter_map(|c| {
            let ip: IpAddr = c["ip"].as_str()?.parse().ok()?;
            let port = u16::try_from(c["port"].as_u64()?).ok()?;
            (port != 0 && (good_candidate(&ip) || std::env::var_os("CADENZA_ECHO_LOOPBACK").is_some())).then_some(SocketAddr::new(ip, port))
        })
        .collect()
}

pub fn candidates_json(port: u16) -> serde_json::Value {
    let mut ips: Vec<String> = local_addresses().iter().map(|ip| ip.to_string()).collect();
    // Testing aid: lets two copies on one machine without a LAN address find each other.
    if ips.is_empty() || std::env::var_os("CADENZA_ECHO_LOOPBACK").is_some() {
        ips.push("127.0.0.1".into());
    }
    serde_json::Value::Array(ips.into_iter().map(|ip| serde_json::json!({ "ip": ip, "port": port })).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 16] = [7; 16];

    #[test]
    fn gcm_round_trip_between_sides() {
        let mut tx = Cipher::new(&KEY, 0xDEADBEEF, true);
        let mut rx = Cipher::new(&KEY, 0xDEADBEEF, false);
        let pcm: Vec<i16> = (0..FRAME * 2).map(|i| (i as i16) * 3).collect();
        let (body, flags) = audio_body(&pcm, 480);
        let pkt = tx.seal(AUDIO, &body, flags);
        assert_eq!(pkt.len(), HEADER + 4 + FRAME * 4 + GCM_TAG);
        assert!(pkt.len() < 1472, "never fragmented");
        let p = rx.open(&pkt).unwrap();
        assert_eq!((p.kind, p.flags, p.seq), (AUDIO, 0, 0));
        assert_eq!(parse_audio(&p).unwrap(), (480, pcm));
        // The receiver's packets use the other direction byte.
        let pong = rx.seal(PONG, &pong_body(&ping_body(42), 10, 7), 0);
        assert_eq!(parse_pong(&tx.open(&pong).unwrap().body), Some((42, 10, 7)));
        // A side can't open its own packets (different nonce direction).
        let own = tx.seal(PING, &[1], 0);
        assert!(tx.open(&own).is_none());
    }

    #[test]
    fn header_layout_matches_the_contract() {
        let mut tx = Cipher::new(&KEY, 0x01020304, true);
        tx.seal(PROBE, b"x", 0);
        let p = tx.seal(AUDIO_REPEAT, &[0, 0, 0, 0], 1);
        assert_eq!(&p[..12], &[1, 2, 3, 4, AUDIO_REPEAT, 1, 0, 0, 0, 0, 0, 1]);
    }

    #[test]
    fn tampering_and_wrong_tags_are_rejected() {
        let mut tx = Cipher::new(&KEY, 5, true);
        let rx = Cipher::new(&KEY, 5, false);
        let pkt = tx.seal(PING, &ping_body(1), 0);
        for i in [0, 4, 6, 11, 12, pkt.len() - 1] {
            let mut bad = pkt.clone();
            bad[i] ^= 1;
            assert!(rx.open(&bad).is_none(), "byte {i}");
        }
        assert!(Cipher::new(&KEY, 6, false).open(&pkt).is_none());
        assert!(Cipher::new(&[8; 16], 5, false).open(&pkt).is_none());
        assert!(rx.open(&pkt[..20]).is_none());
    }

    #[test]
    fn audio_and_repeat_never_share_a_nonce() {
        let tx = Cipher::new(&KEY, 9, true);
        let a = tx.nonce(AUDIO, true, 3);
        let r = tx.nonce(AUDIO_REPEAT, true, 3);
        let back = tx.nonce(AUDIO, false, 3);
        assert_ne!(a, r);
        assert_ne!(a, back);
        let mut tx = Cipher::new(&KEY, 9, true);
        let seqs: Vec<u32> = (0..4).map(|_| u32::from_be_bytes(tx.seal(AUDIO, &[0; 4], 1)[8..12].try_into().unwrap())).collect();
        assert_eq!(seqs, [0, 1, 2, 3]);
    }

    #[test]
    fn replay_window() {
        let mut w = ReplayWindow::default();
        assert!(w.accept(AUDIO, 10));
        assert!(!w.accept(AUDIO, 10));
        assert!(w.accept(AUDIO_REPEAT, 10), "per type");
        assert!(w.accept(AUDIO, 8));
        assert!(!w.accept(AUDIO, 8));
        assert!(w.accept(AUDIO, 100));
        assert!(!w.accept(AUDIO, 36), "more than 64 behind");
        assert!(w.accept(AUDIO, 37));
    }

    #[test]
    fn digital_silence_is_not_a_noise_gate() {
        assert!(is_silent(&[0, 1, -2, 2]));
        assert!(!is_silent(&[0, 3, 0]));
        // A sine at about -60 dBFS peaks around 33 LSB: that's quiet music, not silence.
        let quiet: Vec<i16> = (0..FRAME).map(|i| ((i as f32 / 10.0).sin() * 32.8) as i16).collect();
        assert!(!is_silent(&quiet));
        let (body, flags) = audio_body(&[1; FRAME * 2], 7);
        assert_eq!((body.len(), flags), (4, 1));
    }

    #[test]
    fn candidates_are_filtered() {
        let v = serde_json::json!([
            {"ip": "10.69.1.20", "port": 50123}, {"ip": "127.0.0.1", "port": 5}, {"ip": "169.254.1.1", "port": 5},
            {"ip": "fe80::1", "port": 5}, {"ip": "192.168.1.2", "port": 0}, {"ip": "nonsense", "port": 5}, {"ip": "192.168.1.3"}]);
        assert_eq!(parse_candidates(&v), vec!["10.69.1.20:50123".parse().unwrap()]);
        assert_eq!(decode_key("000102030405060708090a0b0c0d0e0f"), Some([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]));
        assert_eq!(decode_key("zz"), None);
        assert!(local_addresses().iter().all(|ip| !ip.is_loopback()));
    }
}
