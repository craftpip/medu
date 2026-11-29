//! The Echo sender: capture ring → frames (5 ms PCM, or Opus in 5/10/20 ms packets,
//! see `codec.rs`) → encrypted UDP to each receiver (plus the AUDIO_REPEAT copy
//! [`REPEAT_DELAY`] later), or the server relay for receivers that couldn't be reached. Mirrors `medu-server/tests/echo_send.py`.
//!
//! The network work runs on its own thread with a blocking UDP socket (not tokio),
//! so scheduler jitter can't delay packets. Only the relay WebSocket is on tokio.

use super::codec::{self, Codec};
use super::net::{self, Cipher, AUDIO, AUDIO_REPEAT, BYE, PING, PONG, PROBE};
use crate::jellyfin::Client;
use futures_util::{SinkExt, StreamExt};
use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

/// How long after a frame its AUDIO_REPEAT copy goes out. Wi-Fi loses packets in bursts of
/// a few ms to tens of ms; a copy 2.5 ms later was lost together with the original (measured:
/// ~7 % of frames lost on a phone even with repeats). 30 ms apart, one burst rarely takes both.
/// The receivers' jitter buffers grow to cover this delay only when a repeat actually rescues
/// a frame (see `jitter::Lateness`), so a clean network keeps its low delay.
pub const REPEAT_DELAY: Duration = Duration::from_millis(30);

pub enum Cmd {
    Answer { device: String, name: String, candidates: Vec<SocketAddr> },
    Relay { device: String, joined: bool },
    Stop,
}

/// A receiver that has answered nothing for this long shows as not responding.
const QUIET: Duration = Duration::from_secs(3);
/// ...and after this long it is gone (its app was closed, its phone lost the network, or its
/// BYE was lost): its row goes, and when no receiver is left the stream stops.
const GONE: Duration = Duration::from_secs(15);

/// One receiver as the UI shows it.
#[derive(Clone, Debug, Default)]
pub struct ReceiverStat {
    pub name: String,
    pub udp: bool,
    pub relayed: bool,
    pub latency_ms: Option<f64>,
    pub rtt_ms: Option<f64>,
    pub left: bool,
    /// Answered before but nothing for a few seconds: its phone slept or lost the network.
    pub quiet: bool,
}

#[derive(Default)]
pub struct Stats {
    pub receivers: Vec<ReceiverStat>,
    /// Frames sent that carried sound.
    pub sound_frames: u64,
    pub frames: u64,
    pub level: f32,
    /// The highest peak sent since the stream started, 0–1 (for scripts/echo-e2e.sh).
    pub max_level: f32,
    /// Receivers that left or went quiet for good, not yet told to the UI.
    pub gone: Vec<String>,
    /// A receiver answered at some point (so an empty list means everyone left).
    pub answered: bool,
}

struct Rx {
    stat: ReceiverStat,
    candidates: Vec<SocketAddr>,
    addr: Option<SocketAddr>,
    /// When anything last came back from it (pongs every 500 ms while it listens).
    heard: Option<Instant>,
    /// When it answered the offer (or first showed up).
    since: Instant,
}

pub struct Config {
    pub stream: String,
    pub key: [u8; 16],
    pub tag: u32,
    pub repeat: bool,
    pub mono: bool,
    /// Negotiated already: Opus only when every receiver listed it.
    pub codec: Codec,
    pub device_id: String,
    /// Testing aid: never use UDP, only the relay (like `echo_send.py --relay`).
    pub relay_only: bool,
}

pub struct Sender {
    cmd: mpsc::Sender<Cmd>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub stats: Arc<Mutex<Stats>>,
    pub stream: String,
    relay_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    pub started: Instant,
}

impl Sender {
    pub fn start(cfg: Config, socket: UdpSocket, capture: rtrb::Consumer<i16>, client: Client, rt: tokio::runtime::Handle) -> anyhow::Result<Self> {
        let (cmd, cmd_rx) = mpsc::channel();
        let stats = Arc::new(Mutex::new(Stats::default()));
        let relay_task = Arc::new(Mutex::new(None));
        let stream = cfg.stream.clone();
        let encoder = match cfg.codec {
            Codec::Opus { bitrate, .. } => Some(codec::Encoder::new(bitrate, if cfg.mono { 1 } else { 2 })?),
            Codec::Pcm => None,
        };
        let samples = cfg.codec.frame_samples() * 2;
        let mut net = Net {
            encoder,
            samples,
            cipher: Cipher::new(&cfg.key, cfg.tag, true),
            cfg,
            socket,
            capture,
            receivers: HashMap::new(),
            by_addr: HashMap::new(),
            relay_listeners: Default::default(),
            relay_out: None,
            relay_in: None,
            client,
            rt,
            relay_task: relay_task.clone(),
            stats: stats.clone(),
            repeats: VecDeque::new(),
            frame: Vec::with_capacity(samples),
            n: 0,
            sound: 0,
            peak: 0,
            relay_up: Arc::new(AtomicBool::new(false)),
        };
        let thread = std::thread::Builder::new().name("echo-tx".into()).spawn(move || net.run(cmd_rx))?;
        Ok(Sender { cmd, thread: Some(thread), stats, stream, relay_task, started: Instant::now() })
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.cmd.send(c);
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.relay_task.lock().unwrap().take() {
            t.abort();
        }
    }
}

struct Net {
    cfg: Config,
    encoder: Option<codec::Encoder>,
    /// Interleaved stereo samples per packet from the capture ring.
    samples: usize,
    cipher: Cipher,
    socket: UdpSocket,
    capture: rtrb::Consumer<i16>,
    receivers: HashMap<String, Rx>,
    by_addr: HashMap<SocketAddr, String>,
    relay_listeners: std::collections::HashSet<String>,
    relay_out: Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>,
    relay_in: Option<mpsc::Receiver<(String, Vec<u8>)>>,
    client: Client,
    rt: tokio::runtime::Handle,
    relay_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    stats: Arc<Mutex<Stats>>,
    repeats: VecDeque<(Instant, Vec<u8>)>,
    frame: Vec<i16>,
    /// Packets sent so far: the timestamp is n × samples per channel in a packet.
    n: u64,
    sound: u64,
    peak: i32,
    relay_up: Arc<AtomicBool>,
}

impl Net {
    fn run(&mut self, cmds: mpsc::Receiver<Cmd>) {
        // Sleeps at most 1 ms per turn (the socket timeout), so it's safe as real-time.
        #[cfg(target_os = "linux")]
        crate::audio::realtime::promote_current("echo-tx", true);
        let _ = self.socket.set_read_timeout(Some(Duration::from_millis(1)));
        let t0 = Instant::now();
        let (mut last_probe, mut last_ping, mut last_stats) = (t0 - Duration::from_secs(1), t0, t0);
        let mut last_data = t0;
        let mut buf = [0u8; 2048];
        loop {
            loop {
                match cmds.try_recv() {
                    Ok(Cmd::Stop) | Err(mpsc::TryRecvError::Disconnected) => return self.bye(),
                    Ok(Cmd::Answer { device, name, candidates }) => {
                        let r = self.receiver(&device);
                        r.stat.name = name;
                        r.candidates = candidates;
                        if r.stat.left {
                            // It left and joined again (a new socket): start over.
                            r.stat = ReceiverStat { name: r.stat.name.clone(), ..Default::default() };
                            r.addr = None;
                            r.heard = None;
                        }
                        r.since = Instant::now();
                    }
                    Ok(Cmd::Relay { device, joined }) => {
                        self.receiver(&device).stat.relayed = joined;
                        if joined {
                            self.relay_listeners.insert(device);
                            self.open_relay();
                        } else {
                            self.relay_listeners.remove(&device);
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            match self.socket.recv_from(&mut buf) {
                Ok((n, from)) => {
                    let data = buf[..n].to_vec();
                    self.datagram(&data, from);
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => {}
            }
            let relayed: Vec<(String, Vec<u8>)> = self.relay_in.as_ref().map(|r| r.try_iter().collect()).unwrap_or_default();
            for (device, data) in relayed {
                if let Some(p) = self.cipher.open(&data) {
                    self.reply(&device, p.kind, &p.body);
                }
            }
            let now = Instant::now();
            // Capture paused (nothing playing, device switch): keep timestamps on the wall clock.
            if self.capture.slots() >= self.samples && now.duration_since(last_data) > Duration::from_millis(100) {
                let expected = (now.duration_since(t0).as_micros() / (self.cfg.codec.frame_ms() as u128 * 1000)) as u64;
                self.n = self.n.max(expected);
            }
            while self.capture.slots() >= self.samples {
                last_data = now;
                self.frame.clear();
                if let Ok(chunk) = self.capture.read_chunk(self.samples) {
                    let (a, b) = chunk.as_slices();
                    self.frame.extend_from_slice(a);
                    self.frame.extend_from_slice(b);
                    chunk.commit_all();
                }
                self.send_frame(now);
            }
            while self.repeats.front().is_some_and(|(at, _)| *at <= now) {
                let (_, p) = self.repeats.pop_front().unwrap();
                self.udp_all(&p);
            }
            if now.duration_since(last_probe) >= Duration::from_millis(20) {
                last_probe = now;
                self.probe();
            }
            if now.duration_since(last_ping) >= Duration::from_millis(500) {
                last_ping = now;
                let p = self.cipher.seal(PING, &net::ping_body(net::clock_us()), 0);
                self.udp_all(&p);
                self.relay(&p);
            }
            if now.duration_since(last_stats) >= Duration::from_millis(200) {
                last_stats = now;
                let gone = self.drop_gone(now);
                let mut s = self.stats.lock().unwrap();
                s.gone.extend(gone);
                s.answered |= !self.receivers.is_empty();
                s.receivers = self
                    .receivers
                    .values()
                    .map(|r| ReceiverStat { quiet: !r.stat.left && r.heard.is_some_and(|h| now.duration_since(h) > QUIET), ..r.stat.clone() })
                    .collect();
                s.receivers.sort_by(|a, b| a.name.cmp(&b.name));
                s.frames = self.n;
                s.sound_frames = self.sound;
                s.level = self.peak as f32 / 32768.0;
                s.max_level = s.max_level.max(s.level);
                self.peak = 0;
            }
        }
    }

    /// Forget receivers that said BYE, or that nothing has come back from for [`GONE`]
    /// (counted from when they answered, for one that never connected). Returns their names.
    fn drop_gone(&mut self, now: Instant) -> Vec<String> {
        let gone: Vec<String> = self
            .receivers
            .iter()
            .filter(|(_, r)| r.stat.left || now.duration_since(r.heard.unwrap_or(r.since)) > GONE)
            .map(|(d, _)| d.clone())
            .collect();
        gone.iter()
            .filter_map(|d| {
                let r = self.receivers.remove(d)?;
                self.by_addr.retain(|_, x| x != d);
                self.relay_listeners.remove(d);
                eprintln!("echo: {} {}", r.stat.name, if r.stat.left { "left" } else { "stopped answering" });
                Some(r.stat.name)
            })
            .collect()
    }

    fn receiver(&mut self, device: &str) -> &mut Rx {
        self.receivers.entry(device.to_string()).or_insert_with(|| Rx {
            stat: ReceiverStat { name: device.to_string(), ..Default::default() },
            candidates: Vec::new(),
            addr: None,
            heard: None,
            since: Instant::now(),
        })
    }

    fn send_frame(&mut self, now: Instant) {
        let pcm: Vec<i16> = if self.cfg.mono { self.frame.chunks_exact(2).map(|s| ((s[0] as i32 + s[1] as i32) / 2) as i16).collect() } else { self.frame.clone() };
        let peak = pcm.iter().map(|s| (*s as i32).abs()).max().unwrap_or(0);
        self.peak = self.peak.max(peak);
        let ts = (self.n * self.cfg.codec.frame_samples() as u64) as u32;
        let (body, flags) = match &mut self.encoder {
            // Opus frames are always encoded, silence too (a few bytes), so the receiver's
            // decoder never misses a frame the encoder's prediction relies on.
            Some(enc) => match enc.encode(&pcm) {
                Ok(bytes) => {
                    let mut body = Vec::with_capacity(4 + bytes.len());
                    body.extend_from_slice(&ts.to_be_bytes());
                    body.extend_from_slice(bytes);
                    (body, 0)
                }
                Err(e) => {
                    eprintln!("echo: opus: {e}");
                    net::audio_body(&[], ts)
                }
            },
            None => net::audio_body(&pcm, ts),
        };
        if flags == 0 {
            self.sound += 1;
        }
        let packet = self.cipher.seal(AUDIO, &body, flags);
        self.udp_all(&packet);
        self.relay(&packet);
        if self.cfg.repeat && self.receivers.values().any(|r| r.addr.is_some()) {
            // The copy travels REPEAT_DELAY later in its own packet, to survive bursts of loss.
            let repeat = self.cipher.seal(AUDIO_REPEAT, &body, flags);
            self.repeats.push_back((now + REPEAT_DELAY, repeat));
        }
        self.n += 1;
    }

    fn udp_all(&self, packet: &[u8]) {
        for r in self.receivers.values() {
            if let (Some(addr), false) = (r.addr, r.stat.left) {
                let _ = self.socket.send_to(packet, addr);
            }
        }
    }

    /// Broadcast to every relay listener (n = 0); TCP doesn't lose packets, so no repeats.
    fn relay(&self, packet: &[u8]) {
        if self.relay_listeners.is_empty() {
            return;
        }
        if let Some(out) = &self.relay_out {
            let mut f = Vec::with_capacity(packet.len() + 2);
            f.extend_from_slice(&[0, 0]);
            f.extend_from_slice(packet);
            let _ = out.send(f);
        }
    }

    fn probe(&mut self) {
        if self.cfg.relay_only {
            return;
        }
        let p = self.cipher.seal(PROBE, self.cfg.device_id.as_bytes(), 0);
        for r in self.receivers.values() {
            if r.addr.is_none() && !r.stat.left {
                for c in &r.candidates {
                    let _ = self.socket.send_to(&p, c);
                }
            }
        }
    }

    fn datagram(&mut self, data: &[u8], from: SocketAddr) {
        let Some(p) = self.cipher.open(data) else { return };
        let mut device = self.by_addr.get(&from).cloned();
        if p.kind == PROBE {
            let d = String::from_utf8_lossy(&p.body).into_owned();
            self.by_addr.insert(from, d.clone());
            device = Some(d);
        }
        let Some(device) = device else { return };
        if self.cfg.relay_only {
            return;
        }
        let r = self.receiver(&device);
        if r.addr.is_none() {
            r.addr = Some(from);
            r.stat.udp = true;
            eprintln!("echo: UDP path up: {} at {from}", r.stat.name);
        }
        self.reply(&device, p.kind, &p.body);
    }

    fn reply(&mut self, device: &str, kind: u8, body: &[u8]) {
        let Some(r) = self.receivers.get_mut(device) else { return };
        r.heard = Some(Instant::now());
        match kind {
            PONG => {
                if let Some((clock, buffer, output)) = net::parse_pong(body) {
                    let rtt = net::clock_us().saturating_sub(clock) as f64 / 1000.0;
                    r.stat.rtt_ms = Some(rtt);
                    r.stat.latency_ms = Some(rtt / 2.0 + buffer as f64 + output as f64);
                }
            }
            BYE => {
                r.stat.left = true;
                r.addr = None;
            }
            _ => {}
        }
    }

    fn open_relay(&mut self) {
        if self.relay_out.is_some() {
            return;
        }
        let (out_tx, out_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let (in_tx, in_rx) = mpsc::channel();
        self.relay_out = Some(out_tx);
        self.relay_in = Some(in_rx);
        let url = super::ws_url(&self.client.session.server, &format!("echo/{}/send", self.cfg.stream));
        let auth = self.client.auth();
        let up = self.relay_up.clone();
        let task = self.rt.spawn(async move {
            if let Err(e) = relay_send(url, auth, out_rx, in_tx, up).await {
                eprintln!("echo: relay: {e:#}");
            }
        });
        *self.relay_task.lock().unwrap() = Some(task);
    }

    fn bye(&mut self) {
        let p = self.cipher.seal(BYE, &[], 0);
        for _ in 0..3 {
            self.udp_all(&p);
            self.relay(&p);
        }
    }
}

async fn relay_send(url: String, auth: String, mut out: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>, inc: mpsc::Sender<(String, Vec<u8>)>, up: Arc<AtomicBool>) -> anyhow::Result<()> {
    let mut req = url.into_client_request()?;
    req.headers_mut().insert("Authorization", auth.parse()?);
    let (ws, _) = tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(req)).await??;
    let (mut tx, mut rx) = ws.split();
    up.store(true, Ordering::Relaxed);
    loop {
        tokio::select! {
            f = out.recv() => {
                let Some(f) = f else { break };
                tx.send(Message::binary(f)).await?;
            }
            m = rx.next() => {
                let Some(m) = m else { break };
                match m? {
                    Message::Binary(b) if b.len() >= 2 => {
                        let n = u16::from_be_bytes([b[0], b[1]]) as usize;
                        if b.len() >= 2 + n {
                            let device = String::from_utf8_lossy(&b[2..2 + n]).into_owned();
                            let _ = inc.send((device, b[2 + n..].to_vec()));
                        }
                    }
                    Message::Ping(p) => tx.send(Message::Pong(p)).await?,
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        }
    }
    let _ = tx.send(Message::Close(None)).await;
    Ok(())
}
