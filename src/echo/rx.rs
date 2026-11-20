//! The Echo receiver for one offered stream: UDP probes and packets (or the relay
//! when UDP can't connect within 1 s), decryption, replay checks, the lateness
//! tracker, and the overlay output. Mirrors the Android receiver (`Echo.kt`).

use super::codec;
use super::jitter::{self, Lateness, Pcm, SAMPLES};
use super::net::{self, Cipher, ReplayWindow, AUDIO, AUDIO_REPEAT, BYE, FRAME, PING, PONG, PROBE};
use super::overlay::{self, Incoming, Overlay};
use crate::jellyfin::Client;
use futures_util::{SinkExt, StreamExt};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

/// An `echo.offer` from the server.
#[derive(Clone, Debug)]
pub struct Offer {
    pub stream: String,
    pub key: [u8; 16],
    pub tag: u32,
    pub from: String,
    pub codec: String,
    pub channels: u16,
    pub rate: u32,
    pub frame_ms: u32,
    pub candidates: Vec<SocketAddr>,
}

impl Offer {
    pub fn parse(m: &serde_json::Value) -> Option<Offer> {
        let f = &m["format"];
        Some(Offer {
            stream: m["stream"].as_str()?.to_string(),
            key: net::decode_key(m["key"].as_str()?)?,
            tag: m["tag"].as_u64().or_else(|| m["tag"].as_str()?.parse().ok())? as u32,
            from: m["from_name"].as_str().or(m["from"].as_str()).unwrap_or("your computer").to_string(),
            codec: f["codec"].as_str().unwrap_or("pcm_s16le").to_string(),
            channels: f["channels"].as_u64().unwrap_or(2) as u16,
            rate: f["rate"].as_u64().unwrap_or(48_000) as u32,
            frame_ms: f["frame_ms"].as_u64().unwrap_or(5) as u32,
            candidates: net::parse_candidates(&m["candidates"]),
        })
    }
}

/// What the banner shows, updated by the network thread.
#[derive(Default)]
pub struct State {
    pub connected: AtomicBool,
    pub relayed: AtomicBool,
    pub ended: AtomicBool,
    /// Frames received carrying sound.
    pub sound_frames: AtomicU64,
    pub frames: AtomicU64,
    pub udp_from: Mutex<Option<SocketAddr>>,
}

pub struct Settings {
    pub delay: i32,
    pub volume: f32,
    pub device: Option<String>,
    pub device_id: String,
    /// Testing aid: ignore UDP and use the relay.
    pub relay_only: bool,
}

pub struct Receiver {
    pub offer: Offer,
    pub state: Arc<State>,
    pub out: Arc<overlay::Shared>,
    pub port: u16,
    stop: Arc<AtomicBool>,
    leave: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    relay_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    _overlay: Overlay,
    pub muted: bool,
}

impl Receiver {
    pub fn start(offer: Offer, settings: Settings, client: Client, rt: tokio::runtime::Handle) -> anyhow::Result<Self> {
        let ok = offer.rate == net::RATE
            && match offer.codec.as_str() {
                "pcm_s16le" => offer.frame_ms == net::FRAME_MS,
                "opus" => matches!(offer.frame_ms, 5 | 10 | 20),
                _ => false,
            };
        if !ok {
            anyhow::bail!("unsupported Echo format {} {} Hz {} ms", offer.codec, offer.rate, offer.frame_ms);
        }
        let decoder = if offer.codec == "opus" { Some(codec::Decoder::new(offer.channels)?) } else { None };
        let per_packet = offer.frame_ms / net::FRAME_MS;
        let socket = net::bind_udp()?;
        let port = socket.local_addr()?.port();
        let range = jitter::range_for(settings.delay, per_packet);
        let out = overlay::Shared::new(range.0, settings.volume);
        out.burst.store(per_packet, Ordering::Relaxed);
        // 64 frames (320 ms): far more than the jitter buffer can ever want.
        let (prod, cons) = rtrb::RingBuffer::<Incoming>::new(64);
        let overlay = Overlay::start(settings.device.clone(), out.clone(), cons)?;
        let state = Arc::new(State::default());
        let stop = Arc::new(AtomicBool::new(false));
        let leave = Arc::new(AtomicBool::new(false));
        let relay_task = Arc::new(Mutex::new(None));
        let mut net = Net {
            cipher: Cipher::new(&offer.key, offer.tag, false),
            replay: ReplayWindow::default(),
            // Kept in 5 ms frames whatever the packet size: each packet is split into them.
            lateness: Lateness::new(net::FRAME_MS, range),
            decoder,
            per_packet: per_packet as u64,
            offer: offer.clone(),
            socket,
            prod,
            out: out.clone(),
            state: state.clone(),
            stop: stop.clone(),
            leave: leave.clone(),
            client,
            rt,
            relay_task: relay_task.clone(),
            relay_out: None,
            relay_in: None,
            sender: None,
            settings,
            t0: Instant::now(),
            seen: [0; 256],
        };
        let thread = std::thread::Builder::new().name("echo-rx".into()).spawn(move || net.run())?;
        Ok(Receiver { offer, state, out, port, stop, leave, thread: Some(thread), relay_task, _overlay: overlay, muted: false })
    }

    /// Latency we can see from here: jitter buffer + output, in ms; `None` until audio arrives.
    pub fn latency_ms(&self) -> Option<u32> {
        self.state.connected.load(Ordering::Relaxed).then(|| self.out.depth_ms.load(Ordering::Relaxed) + self.out.output_ms.load(Ordering::Relaxed))
    }

    /// Leave on our own: BYE to the sender, then close.
    pub fn leave(mut self) {
        self.leave.store(true, Ordering::Relaxed);
        self.close();
    }

    fn close(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.relay_task.lock().unwrap().take() {
            t.abort();
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.close();
    }
}

struct Net {
    offer: Offer,
    cipher: Cipher,
    replay: ReplayWindow,
    lateness: Lateness,
    decoder: Option<codec::Decoder>,
    /// 5 ms frames in one packet.
    per_packet: u64,
    socket: UdpSocket,
    prod: rtrb::Producer<Incoming>,
    out: Arc<overlay::Shared>,
    state: Arc<State>,
    stop: Arc<AtomicBool>,
    leave: Arc<AtomicBool>,
    client: Client,
    rt: tokio::runtime::Handle,
    relay_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    relay_out: Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>,
    relay_in: Option<mpsc::Receiver<Vec<u8>>>,
    sender: Option<SocketAddr>,
    settings: Settings,
    t0: Instant,
    /// Packet index + 1 per slot, to tell the second copy of a packet.
    seen: [u64; 256],
}

impl Net {
    fn run(&mut self) {
        // Sleeps at most 2 ms per turn (the socket timeout), so it's safe as real-time.
        #[cfg(target_os = "linux")]
        crate::audio::realtime::promote_current("echo-rx", true);
        let _ = self.socket.set_read_timeout(Some(Duration::from_millis(2)));
        let probe = self.cipher.seal(PROBE, self.settings.device_id.as_bytes(), 0);
        let mut last_probe = self.t0 - Duration::from_secs(1);
        let mut last_packet: Option<Instant> = None;
        let mut buf = [0u8; 2048];
        while !self.stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            let since = now.duration_since(self.t0);
            // Probe every 20 ms for up to 1 s; both sides send first so firewalls let replies in.
            if self.sender.is_none() && !self.settings.relay_only && since < Duration::from_secs(1) && now.duration_since(last_probe) >= Duration::from_millis(20) {
                last_probe = now;
                for c in &self.offer.candidates {
                    let _ = self.socket.send_to(&probe, c);
                }
            }
            if self.sender.is_none() && self.relay_out.is_none() && since >= Duration::from_secs(1) {
                self.open_relay();
            }
            match self.socket.recv_from(&mut buf) {
                Ok((n, from)) if !self.settings.relay_only => {
                    let data = buf[..n].to_vec();
                    if self.packet(&data, Some(from)) {
                        last_packet = Some(Instant::now());
                    }
                }
                _ => {}
            }
            let relayed: Vec<Vec<u8>> = self.relay_in.as_ref().map(|r| r.try_iter().collect()).unwrap_or_default();
            for data in relayed {
                if self.packet(&data, None) {
                    last_packet = Some(Instant::now());
                }
            }
            // Ended by the sender's silence: 2 s without a packet.
            if last_packet.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
                self.state.ended.store(true, Ordering::Relaxed);
                break;
            }
            if self.state.ended.load(Ordering::Relaxed) {
                break;
            }
        }
        if self.leave.load(Ordering::Relaxed) {
            let bye = self.cipher.seal(BYE, &[], 0);
            for _ in 0..3 {
                self.send(&bye);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        self.out.ending.store(true, Ordering::Relaxed);
    }

    /// Handle one packet; true if it was ours.
    fn packet(&mut self, data: &[u8], from: Option<SocketAddr>) -> bool {
        let Some(p) = self.cipher.open(data) else { return false };
        if !self.replay.accept(p.kind, p.seq) {
            return true;
        }
        if let (Some(from), None) = (from, self.sender) {
            self.sender = Some(from);
            *self.state.udp_from.lock().unwrap() = Some(from);
        }
        if from.is_none() {
            self.state.relayed.store(true, Ordering::Relaxed);
        }
        match p.kind {
            // The sender's probe got through: answer it, so its side of the path is up too
            // (it may have no candidate for us that works, e.g. behind NAT or on loopback).
            PROBE => {
                if let Some(addr) = from {
                    let probe = self.cipher.seal(PROBE, self.settings.device_id.as_bytes(), 0);
                    let _ = self.socket.send_to(&probe, addr);
                }
            }
            AUDIO | AUDIO_REPEAT => {
                self.state.connected.store(true, Ordering::Relaxed);
                let Some((ts, payload)) = audio_payload(&p) else { return true };
                let per = self.per_packet;
                let packet = ts as u64 / (FRAME as u64 * per);
                // Only the first copy to arrive counts; the other is a duplicate.
                let slot = &mut self.seen[(packet % 256) as usize];
                if *slot == packet + 1 {
                    return true;
                }
                *slot = packet + 1;
                let arrival = self.t0.elapsed().as_secs_f64() * 1000.0;
                let samples: Vec<i16> = if p.silence() {
                    Vec::new()
                } else {
                    match &mut self.decoder {
                        Some(d) => match d.decode(payload) {
                            Ok(s) => s.to_vec(),
                            Err(_) => return true,
                        },
                        None => payload.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect(),
                    }
                };
                let ch = self.offer.channels.max(1) as usize;
                for k in 0..per {
                    let mut pcm: Pcm = [0; SAMPLES];
                    let part = samples.get(k as usize * FRAME * ch..).unwrap_or(&[]);
                    if ch == 1 {
                        for (i, s) in part.iter().take(FRAME).enumerate() {
                            pcm[i * 2] = *s;
                            pcm[i * 2 + 1] = *s;
                        }
                    } else {
                        let n = part.len().min(SAMPLES);
                        pcm[..n].copy_from_slice(&part[..n]);
                    }
                    let index = packet * per + k;
                    let target = self.lateness.push(index, arrival, p.kind == AUDIO_REPEAT);
                    self.out.target.store(target, Ordering::Relaxed);
                    let _ = self.prod.push(Incoming { index, pcm });
                }
                self.state.frames.fetch_add(1, Ordering::Relaxed);
                if !p.silence() && !net::is_silent(&samples) {
                    self.state.sound_frames.fetch_add(1, Ordering::Relaxed);
                }
            }
            PING => {
                let buffer = self.out.depth_ms.load(Ordering::Relaxed);
                let output = self.out.output_ms.load(Ordering::Relaxed);
                let pong = self.cipher.seal(PONG, &net::pong_body(&p.body, buffer, output), 0);
                match from {
                    Some(addr) => {
                        let _ = self.socket.send_to(&pong, addr);
                    }
                    None => self.send(&pong),
                }
            }
            BYE => self.state.ended.store(true, Ordering::Relaxed),
            _ => {}
        }
        true
    }

    fn send(&self, packet: &[u8]) {
        match (self.sender, &self.relay_out) {
            (Some(addr), _) => {
                let _ = self.socket.send_to(packet, addr);
            }
            (None, Some(out)) => {
                let _ = out.send(packet.to_vec());
            }
            _ => {}
        }
    }

    fn open_relay(&mut self) {
        eprintln!("echo: no UDP path to {}; using the relay", self.offer.from);
        let (out_tx, out_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let (in_tx, in_rx) = mpsc::channel();
        self.relay_out = Some(out_tx);
        self.relay_in = Some(in_rx);
        self.state.relayed.store(true, Ordering::Relaxed);
        let url = super::ws_url(&self.client.session.server, &format!("echo/{}/listen", self.offer.stream));
        let auth = self.client.auth();
        let task = self.rt.spawn(async move {
            if let Err(e) = relay_listen(url, auth, out_rx, in_tx).await {
                eprintln!("echo: relay: {e:#}");
            }
        });
        *self.relay_task.lock().unwrap() = Some(task);
    }
}

async fn relay_listen(url: String, auth: String, mut out: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>, inc: mpsc::Sender<Vec<u8>>) -> anyhow::Result<()> {
    let mut req = url.into_client_request()?;
    req.headers_mut().insert("Authorization", auth.parse()?);
    let (ws, _) = tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(req)).await??;
    let (mut tx, mut rx) = ws.split();
    loop {
        tokio::select! {
            f = out.recv() => {
                let Some(f) = f else { break };
                tx.send(Message::binary(f)).await?;
            }
            m = rx.next() => {
                let Some(m) = m else { break };
                match m? {
                    Message::Binary(b) => {
                        let _ = inc.send(b.to_vec());
                    }
                    Message::Ping(p) => tx.send(Message::Pong(p)).await?,
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

/// Timestamp and the raw payload (PCM bytes or one Opus packet) of an AUDIO body.
fn audio_payload(p: &net::Packet) -> Option<(u32, &[u8])> {
    let ts = u32::from_be_bytes(p.body.get(..4)?.try_into().ok()?);
    Some((ts, &p.body[4..]))
}
