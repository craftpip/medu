//! MĒDU Echo: stream this computer's sound to the user's other devices, live, mixed
//! over whatever they play; and play Echo from the user's other computers here.
//!
//! See `docs/ECHO-PLAN.md`; the wire contract is "Wire protocol as implemented" in
//! `medu-server/plans/echo.md`. This module holds the control socket
//! (`WS /backend/v1/echo/socket`), the UI glue and the per-stream state:
//!
//! - `net.rs`: packets, AES-128-GCM, replay window, UDP socket and candidates;
//! - `jitter.rs`: the adaptive jitter buffer;
//! - `overlay.rs`: the receiver's own low-latency cpal output;
//! - `rx.rs` / `tx.rs`: one received stream / the stream we send;
//! - `capture/`: system-audio capture (PipeWire on Linux).
//!
//! Everything here lives on the UI thread in a thread-local, so the rest of the app
//! only needs `echo::init` and a few hooks.

pub mod capture;
mod codec;
mod jitter;
mod net;
mod overlay;
mod rx;
mod tx;

use crate::app::{with_app, App};
use crate::jellyfin::Client;
use crate::{Echo, EchoLive, EchoReceiverRow, EchoTarget};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

/// Settings → MĒDU Echo, saved in the config.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EchoPrefs {
    pub mono: bool,
    /// 0 = Everything, 1 = Everything except MĒDU's music, 2 = Ask each time.
    pub source: i32,
    /// Send each frame twice (the AUDIO_REPEAT copy `tx::REPEAT_DELAY` later).
    pub repeat: bool,
    /// Sending quality (`codec::TIERS`): 0 = Lossless (PCM), 1 = High (Opus 256 kbit/s),
    /// 2 = Standard (Opus 160 kbit/s, 10 ms packets), 3 = Data saver (Opus 96 kbit/s, 20 ms).
    pub quality: i32,
    /// Play Echo from my other computers: 0 = Automatically, 1 = Ask first, 2 = Off.
    pub accept: i32,
    /// 0 = Lowest delay, 1 = Balanced, 2 = Smooth.
    pub delay: i32,
    pub volume: f32,
    /// Output device name; empty = the same as the music (the default output).
    pub output: String,
    /// Last targets; empty = all my devices.
    pub last_to: Vec<String>,
    /// Last "What to send": 0 = Everything, 1 = Everything except MĒDU's music, 2 = One app.
    pub last_what: i32,
    pub last_app: String,
}

impl Default for EchoPrefs {
    fn default() -> Self {
        EchoPrefs { mono: false, source: 0, repeat: true, quality: 0, accept: 0, delay: 1, volume: 1.0, output: String::new(), last_to: Vec::new(), last_what: 0, last_app: String::new() }
    }
}

/// `http://host` → `ws://host/backend/v1/<path>`.
pub fn ws_url(server: &str, path: &str) -> String {
    let base = server.trim_end_matches('/');
    let base = base.strip_prefix("https://").map(|r| format!("wss://{r}")).or_else(|| base.strip_prefix("http://").map(|r| format!("ws://{r}"))).unwrap_or_else(|| format!("ws://{base}"));
    format!("{base}/backend/v1/{path}")
}

fn accept_name(v: i32) -> &'static str {
    match v {
        1 => "ask",
        2 => "off",
        _ => "auto",
    }
}

/// A device the picker can send to.
#[derive(Clone, Debug)]
struct Target {
    id: String,
    name: String,
    off: bool,
}

struct Sending {
    sender: tx::Sender,
    names: Vec<String>,
    /// What is being sent, when it isn't everything ("cs2", "everything except MĒDU").
    what: Option<String>,
    /// "Lossless", "Opus 160 kbit/s", and why when it isn't what the setting asked for.
    quality: String,
    /// What was asked for, so a settings change can restart the same stream.
    to: Option<Vec<String>>,
    source: capture::Source,
    /// The receivers of the stream this one restarted (quality change): their rows stay,
    /// "reconnecting…", until each rejoins, so the popup doesn't empty and refill.
    carry: Vec<String>,
    _capture: capture::Capture,
}

#[derive(Default)]
struct Ctl {
    /// Identity of the client the control socket belongs to.
    control_key: String,
    control: Option<tokio::task::JoinHandle<()>>,
    out: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    up: Arc<AtomicBool>,
    receivers: Vec<rx::Receiver>,
    asking: Vec<rx::Offer>,
    sending: Option<Sending>,
    /// `echo.answer`/`echo.relay` that arrived while the POST was in flight.
    early: Vec<serde_json::Value>,
    starting: bool,
    #[cfg(target_os = "macos")]
    setup_done: bool,
    #[cfg(target_os = "macos")]
    setup_pending: Option<(Option<Vec<String>>, capture::Source)>,
    /// The listener went to System Settings from the setup panel during this run.
    #[cfg(target_os = "macos")]
    opened_settings: bool,
    targets: Vec<Target>,
    checked: Vec<String>,
    apps: Vec<String>,
    outputs: Vec<String>,
    timer: Option<slint::Timer>,
    /// A settings change is restarting the stream: the UI stays "streaming" meanwhile
    /// (rows as they were) instead of flashing the device list. Gives up after 10 s.
    restarting: Option<(Instant, Vec<String>)>,
    /// `up` as the last tick saw it, to notice the control socket coming back.
    was_up: bool,
}

thread_local! {
    static CTL: RefCell<Ctl> = RefCell::new(Ctl::default());
}

fn ctl<R>(f: impl FnOnce(&mut Ctl) -> R) -> R {
    CTL.with(|c| f(&mut c.borrow_mut()))
}

fn prefs(app: &App) -> EchoPrefs {
    app.cfg.borrow().echo.clone()
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(v)))
}

/// Wire the Echo UI and start watching for a MĒDU Server to connect to.
pub fn init(app: &Rc<App>) {
    let e = app.ui.global::<Echo>();
    match capture::supported() {
        Ok(()) => e.set_can_send(true),
        Err(u) => {
            e.set_can_send(false);
            e.set_unsupported_text(u.0.into());
        }
    }
    #[cfg(target_os = "macos")]
    {
        e.on_setup_continue(|| with_app(|app| {
            if ctl(|c| c.starting) { return; }
            let pending = ctl(|c| {
                c.setup_done = true;
                c.setup_pending.clone()
            });
            if let Some((to, source)) = pending { start_sending(app, to, source); }
        }));
        e.on_setup_cancel(|| with_app(|app| {
            ctl(|c| { c.setup_pending = None; c.setup_done = false; });
            app.ui.global::<Echo>().set_setup_visible(false);
        }));
        e.on_setup_settings(|| with_app(|app| {
            if !echo_ready(app) { return; }
            ctl(|c| c.opened_settings = true);
            if let Err(err) = std::process::Command::new("/usr/bin/open")
                .arg(capture::mac_permission::SETTINGS_URL).spawn() {
                app.toast(format!("Couldn't open System Settings: {err}"));
            }
        }));
        e.on_setup_reopen(|| with_app(reopen));
    }
    load_prefs(app);
    e.on_changed(|| with_app(save_prefs));
    e.on_open_picker(|| with_app(open_picker));
    e.on_toggle_target(|i| with_app(|app| toggle_target(app, i as usize)));
    e.on_all_devices(|| with_app(|app| {
        ctl(|c| c.checked.clear());
        show_targets(app);
    }));
    e.on_start(|| with_app(start_from_picker));
    e.on_stop(|| with_app(|app| stop_sending(app, true)));
    e.on_shortcut(|| with_app(|app| {
        if ctl(|c| c.sending.is_some()) {
            stop_sending(app, true);
        } else {
            let p = prefs(app);
            let to = (!p.last_to.is_empty()).then(|| p.last_to.clone());
            start_sending(app, to, source_for(&p, p.last_what));
        }
    }));
    e.on_leave(|s| with_app(|app| leave(app, &s)));
    e.on_listen(|s| with_app(|app| {
        let offer = ctl(|c| {
            let i = c.asking.iter().position(|o| o.stream == s.as_str())?;
            Some(c.asking.remove(i))
        });
        if let Some(o) = offer {
            join(app, o);
        }
        refresh(app);
    }));
    e.on_ignore(|s| with_app(|app| {
        ctl(|c| c.asking.retain(|o| o.stream != s.as_str()));
        refresh(app);
    }));
    e.on_set_volume(|s, v| ctl(|c| {
        if let Some(r) = c.receivers.iter().find(|r| r.offer.stream == s.as_str()) {
            r.out.set_gain(v);
        }
    }));
    e.on_toggle_mute(|s| with_app(|app| {
        ctl(|c| {
            if let Some(r) = c.receivers.iter_mut().find(|r| r.offer.stream == s.as_str()) {
                r.muted = !r.muted;
                r.out.muted.store(r.muted, Ordering::Relaxed);
            }
        });
        refresh(app);
    }));
    // Output devices for Settings, listed off the UI thread.
    app.task(|app| async move {
        let Some(names) = app.bg(async { tokio::task::spawn_blocking(overlay::device_names).await.unwrap_or_default() }).await else { return };
        ctl(|c| c.outputs = names);
        load_prefs(&app);
    });
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(250), || with_app(tick));
    ctl(|c| c.timer = Some(timer));
}

/// Leave and stop everything before the app exits.
pub fn shutdown(app: &Rc<App>) {
    let stream = ctl(|c| c.sending.as_ref().map(|s| s.sender.stream.clone()));
    if let (Some(stream), Some(cl)) = (stream, app.online()) {
        let _ = app.rt.block_on(async { tokio::time::timeout(Duration::from_secs(2), delete_stream(&cl, &stream)).await });
    }
    let (sending, receivers) = ctl(|c| {
        if let Some(t) = c.control.take() {
            t.abort();
        }
        (c.sending.take(), std::mem::take(&mut c.receivers))
    });
    drop(sending);
    for r in receivers {
        r.leave();
    }
}

fn load_prefs(app: &Rc<App>) {
    let p = prefs(app);
    let e = app.ui.global::<Echo>();
    e.set_mono(p.mono);
    e.set_default_source(p.source.clamp(0, 2));
    e.set_repeat(p.repeat);
    e.set_quality(p.quality.clamp(0, codec::TIERS.len() as i32 - 1));
    e.set_accept(p.accept.clamp(0, 2));
    e.set_delay(p.delay.clamp(0, 2));
    e.set_volume(p.volume.clamp(0.0, 1.0));
    let outputs = ctl(|c| c.outputs.clone());
    let mut names = vec![SharedString::from("Same as the music")];
    names.extend(outputs.iter().map(|n| SharedString::from(n.as_str())));
    e.set_output_names(model(names));
    e.set_output_index(outputs.iter().position(|n| *n == p.output).map(|i| i as i32 + 1).unwrap_or(0));
}

fn save_prefs(app: &Rc<App>) {
    let e = app.ui.global::<Echo>();
    let before = prefs(app);
    let outputs = ctl(|c| c.outputs.clone());
    let mut p = before.clone();
    p.mono = e.get_mono();
    p.source = e.get_default_source();
    p.repeat = e.get_repeat();
    p.quality = e.get_quality();
    p.accept = e.get_accept();
    p.delay = e.get_delay();
    p.volume = e.get_volume();
    p.output = usize::try_from(e.get_output_index() - 1).ok().and_then(|i| outputs.get(i).cloned()).unwrap_or_default();
    if p == before {
        return;
    }
    app.cfg.borrow_mut().echo = p.clone();
    app.save();
    if p.accept != before.accept {
        let hello = hello(&p);
        ctl(|c| c.out.as_ref().map(|o| o.send(hello)));
    }
    if (p.volume - before.volume).abs() > f32::EPSILON {
        ctl(|c| c.receivers.iter().for_each(|r| r.out.set_gain(p.volume)));
    }
    // Sending settings take effect on the next stream; restart a live one (a new offer, so
    // the receivers rejoin with the new format: a short gap of about half a second).
    let restart = p.mono != before.mono || p.repeat != before.repeat || p.quality != before.quality;
    if restart {
        restart_sending(app);
    }
}

fn hello(p: &EchoPrefs) -> String {
    serde_json::json!({
        "type": "hello", "udp": true, "codecs": ["pcm_s16le", "opus"], "rates": [net::RATE], "low_latency": true,
        "send": capture::supported().is_ok(), "accept": accept_name(p.accept),
    })
    .to_string()
}

fn client_key(c: &Client) -> String {
    format!("{}|{}|{}", c.session.server, c.session.device_id, c.session.token)
}

/// Every 250 ms: keep the control socket matching the session, drop ended streams, refresh the UI.
fn tick(app: &Rc<App>) {
    let medu = app.ui.global::<crate::Prefs>().get_medu_server();
    let client = app.online().filter(|_| medu);
    let key = client.as_ref().map(client_key).unwrap_or_default();
    #[cfg(target_os = "macos")]
    if key.is_empty() || key != ctl(|c| c.control_key.clone()) {
        app.ui.global::<Echo>().set_setup_visible(false);
        ctl(|c| { c.setup_pending = None; c.setup_done = false; });
    }
    if key != ctl(|c| c.control_key.clone()) {
        let old = ctl(|c| {
            c.control_key = key.clone();
            c.up.store(false, Ordering::Relaxed);
            c.out = None;
            c.asking.clear();
            (c.control.take(), c.sending.take(), std::mem::take(&mut c.receivers))
        });
        if let Some(t) = old.0 {
            t.abort();
        }
        drop(old.1);
        old.2.into_iter().for_each(rx::Receiver::leave);
        if let Some(c) = client {
            let (out, out_rx) = tokio::sync::mpsc::unbounded_channel();
            let up = Arc::new(AtomicBool::new(false));
            let task = app.rt.spawn(control(c, hello(&prefs(app)), out_rx, up.clone()));
            ctl(|x| {
                x.control = Some(task);
                x.out = Some(out);
                x.up = up;
            });
        }
    }
    // Streams that ended on their own (BYE, 2 s of silence, output gone).
    let ended: Vec<String> = ctl(|c| {
        let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut c.receivers).into_iter().partition(|r| r.state.ended.load(Ordering::Relaxed) || r.out.broken.load(Ordering::Relaxed));
        c.receivers = keep;
        gone.into_iter().map(|r| r.offer.from.clone()).collect()
    });
    for from in ended {
        app.toast(format!("Echo from {from} ended"));
    }
    // Receivers of our stream that left or stopped answering; with none left, stop.
    let left = ctl(|c| {
        let s = c.sending.as_ref()?;
        let mut st = s.sender.stats.lock().unwrap();
        let gone = std::mem::take(&mut st.gone);
        Some((gone, st.answered && st.receivers.is_empty()))
    });
    if let Some((gone, nobody)) = left {
        if nobody {
            stop_sending(app, true);
            app.toast(match gone.as_slice() {
                [one] => format!("Streaming stopped: {one} stopped listening"),
                _ => "Streaming stopped: no device is listening".to_string(),
            });
        } else {
            for name in gone {
                app.toast(format!("{name} stopped listening"));
            }
        }
    }
    // The control socket came back while streaming: the server ends a stream whose sender
    // was away for 5 s, and its echo.end was lost with the socket. Ask whether ours lives.
    let up = ctl(|c| c.up.load(Ordering::Relaxed));
    let back = ctl(|c| std::mem::replace(&mut c.was_up, up)) != up && up;
    if back {
        check_stream_alive(app);
    }
    refresh(app);
}

/// Stop showing "streaming" when the server no longer has our stream.
fn check_stream_alive(app: &Rc<App>) {
    let Some(stream) = ctl(|c| c.sending.as_ref().map(|s| s.sender.stream.clone())) else { return };
    let Some(cl) = app.online() else { return };
    app.task(|app| async move {
        let wanted = stream.clone();
        let alive = app
            .bg(async move {
                let r = cl.http().get(format!("{}/backend/v1/echo", cl.session.server)).header("Authorization", cl.auth()).timeout(Duration::from_secs(5)).send().await?;
                let v: serde_json::Value = r.error_for_status()?.json().await?;
                anyhow::Ok(v["streams"].as_array().is_some_and(|a| a.iter().any(|s| s["stream"] == wanted.as_str())))
            })
            .await;
        if let Some(Ok(false)) = alive {
            if ctl(|c| c.sending.as_ref().is_some_and(|s| s.sender.stream == stream)) {
                stop_sending(&app, false);
                app.toast("Streaming stopped: the connection to MĒDU Server was lost");
            }
        }
    });
}

fn refresh(app: &Rc<App>) {
    let e = app.ui.global::<Echo>();
    let up = ctl(|c| c.up.load(Ordering::Relaxed));
    e.set_available(up);
    #[cfg(target_os = "macos")]
    if !up && !ctl(|c| c.starting) {
        e.set_setup_visible(false);
        ctl(|c| c.setup_pending = None);
    }
    let mut live: Vec<EchoLive> = ctl(|c| {
        c.receivers
            .iter()
            .map(|r| {
                let connected = r.state.connected.load(Ordering::Relaxed);
                let relayed = r.state.relayed.load(Ordering::Relaxed) && r.state.udp_from.lock().unwrap().is_none();
                let mut status = match r.latency_ms() {
                    Some(ms) if connected => format!("{ms} ms"),
                    _ => "Connecting…".to_string(),
                };
                if relayed {
                    status.push_str(" · relayed · higher delay");
                }
                EchoLive {
                    stream: r.offer.stream.as_str().into(),
                    title: format!("Echo from {}", r.offer.from).into(),
                    status: status.into(),
                    level: if r.muted { 0.0 } else { r.out.level() },
                    volume: r.out.gain(),
                    muted: r.muted,
                    asking: false,
                    relayed,
                }
            })
            .collect()
    });
    live.extend(ctl(|c| {
        c.asking
            .iter()
            .map(|o| EchoLive {
                stream: o.stream.as_str().into(),
                title: format!("{} wants to play its sound here", o.from).into(),
                status: "MĒDU Echo".into(),
                asking: true,
                ..Default::default()
            })
            .collect::<Vec<_>>()
    }));
    let changed = e.get_live().row_count() != live.len() || e.get_live().iter().zip(live.iter()).any(|(a, b)| a != *b);
    if changed {
        e.set_live(model(live));
    }
    let sending = ctl(|c| {
        c.sending.as_ref().map(|s| {
            let st = s.sender.stats.lock().unwrap();
            let secs = s.sender.started.elapsed().as_secs();
            let mut rows: Vec<EchoReceiverRow> = st
                .receivers
                .iter()
                .map(|r| EchoReceiverRow {
                    name: r.name.as_str().into(),
                    status: if r.left {
                        "left".into()
                    } else if r.quiet {
                        "not responding · its connection dropped".into()
                    } else {
                        match (r.latency_ms, r.udp, r.relayed) {
                            (Some(ms), true, _) => format!("{ms:.0} ms"),
                            (Some(ms), false, true) => format!("{ms:.0} ms · relayed"),
                            (None, _, true) => "relayed".into(),
                            _ => "connecting…".into(),
                        }
                        .into()
                    },
                })
                .collect();
            // After a restart, the previous receivers keep their rows (in their order) until
            // they rejoin, so nothing in the popup jumps. Long enough for a rejoin, not forever.
            if !s.carry.is_empty() && secs < 8 {
                let mut held: Vec<EchoReceiverRow> = s
                    .carry
                    .iter()
                    .map(|name| rows.iter().find(|r| r.name.as_str() == name).cloned().unwrap_or(EchoReceiverRow { name: name.as_str().into(), status: "reconnecting…".into() }))
                    .collect();
                held.extend(rows.iter().filter(|r| !s.carry.iter().any(|n| n.as_str() == r.name.as_str())).cloned());
                rows = held;
            }
            let best = st.receivers.iter().filter(|r| !r.left && !r.quiet).filter_map(|r| r.latency_ms).fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.max(b))));
            // The names the receivers answered with, once they have.
            let answered: Vec<&str> = st.receivers.iter().filter(|r| !r.left && r.name.len() < 36).map(|r| r.name.as_str()).collect();
            let names = if !answered.is_empty() { answered.join(", ") } else if s.names.is_empty() { "your devices".to_string() } else { s.names.join(", ") };
            let quiet: Vec<&str> = st.receivers.iter().filter(|r| r.quiet).map(|r| r.name.as_str()).collect();
            let text = match &s.what {
                Some(what) => format!("Streaming {what} to {names}"),
                None => format!("Streaming system sound to {names}"),
            };
            // Second line: the quality first, so a narrow sidebar still shows it.
            let mut detail = s.quality.clone();
            if !quiet.is_empty() {
                // Say so first: the listener hears nothing until it reconnects.
                detail = format!("{} not responding · {}", quiet.join(", "), detail);
            }
            if !up {
                detail = format!("MĒDU Server unreachable · {detail}");
            }
            if let Some(ms) = best {
                detail.push_str(&format!(" · {ms:.0} ms"));
            }
            detail.push_str(&format!(" · {}:{:02}", secs / 60, secs % 60));
            (text, detail, st.level, rows)
        })
    });
    match sending {
        Some((text, detail, level, rows)) => {
            e.set_streaming(true);
            e.set_strip_text(text.into());
            e.set_strip_detail(detail.into());
            e.set_send_level(level);
            e.set_receivers(model(rows));
        }
        None => {
            let restarting = ctl(|c| {
                if c.restarting.as_ref().is_some_and(|(at, _)| at.elapsed() > Duration::from_secs(10)) {
                    c.restarting = None;
                }
                c.restarting.as_ref().map(|(_, names)| names.clone())
            });
            if let Some(names) = restarting {
                // Mid-restart: same rows, same layout; only the words change.
                e.set_streaming(true);
                e.set_strip_detail("Restarting with the new quality…".into());
                e.set_receivers(model(names.into_iter().map(|n| EchoReceiverRow { name: n.into(), status: "restarting…".into() }).collect()));
            } else if e.get_streaming() {
                e.set_streaming(false);
                e.set_receivers(model(Vec::new()));
            }
        }
    }
}

// ------------------------------------------------------------------ control socket

/// Keep `WS /backend/v1/echo/socket` open until aborted, reconnecting with backoff.
async fn control(c: Client, hello: String, mut out: tokio::sync::mpsc::UnboundedReceiver<String>, up: Arc<AtomicBool>) {
    // Short: a stream only survives 5 s without this socket, and the network usually comes back fast.
    const BACKOFF: [u64; 5] = [1, 2, 3, 5, 10];
    const DEAD_AFTER: Duration = Duration::from_secs(8);
    let mut hello = hello;
    let mut failures = 0usize;
    loop {
        let started = Instant::now();
        let result: anyhow::Result<()> = async {
            let mut req = ws_url(&c.session.server, "echo/socket").into_client_request()?;
            req.headers_mut().insert("Authorization", c.auth().parse()?);
            let (ws, _) = tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(req)).await??;
            let (mut tx, mut rx) = ws.split();
            tx.send(Message::text(hello.clone())).await?;
            up.store(true, Ordering::Relaxed);
            // Any message is a keep-alive; a sender's streams end after 5 s without one.
            let mut ping = tokio::time::interval(Duration::from_secs(2));
            // The server answers every ping: silence this long means the connection is dead
            // (Wi-Fi gone, laptop resumed), even though TCP hasn't noticed yet.
            let deadline = tokio::time::sleep(DEAD_AFTER);
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    _ = &mut deadline => anyhow::bail!("no answer from the server for {} s", DEAD_AFTER.as_secs()),
                    m = rx.next() => {
                        let Some(m) = m else { anyhow::bail!("closed") };
                        deadline.as_mut().reset(tokio::time::Instant::now() + DEAD_AFTER);
                        match m? {
                            Message::Text(t) => {
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
                                    let _ = slint::invoke_from_event_loop(move || with_app(|app| handle(app, v)));
                                }
                            }
                            Message::Ping(p) => tx.send(Message::Pong(p)).await?,
                            Message::Close(f) => anyhow::bail!("closed by the server {f:?}"),
                            _ => {}
                        }
                    }
                    m = out.recv() => {
                        let Some(m) = m else { return Ok(()) };
                        if m.contains("\"type\":\"hello\"") {
                            hello = m.clone();
                        }
                        tx.send(Message::text(m)).await?;
                    }
                    _ = ping.tick() => tx.send(Message::text(r#"{"type":"ping"}"#)).await?,
                }
            }
        }
        .await;
        up.store(false, Ordering::Relaxed);
        match result {
            Ok(()) => return,
            Err(e) => {
                if failures == 0 {
                    eprintln!("echo: control socket: {e:#}");
                }
            }
        }
        if started.elapsed() > Duration::from_secs(60) {
            failures = 0;
        }
        tokio::time::sleep(Duration::from_secs(BACKOFF[failures.min(BACKOFF.len() - 1)])).await;
        failures += 1;
    }
}

fn send_control(v: serde_json::Value) {
    ctl(|c| c.out.as_ref().map(|o| o.send(v.to_string())));
}

fn handle(app: &Rc<App>, m: serde_json::Value) {
    let stream = m["stream"].as_str().unwrap_or_default().to_string();
    match m["type"].as_str().unwrap_or_default() {
        "echo.offer" => {
            let Some(offer) = rx::Offer::parse(&m) else { return };
            if ctl(|c| c.receivers.iter().any(|r| r.offer.stream == offer.stream) || c.sending.as_ref().is_some_and(|s| s.sender.stream == offer.stream)) {
                return;
            }
            match prefs(app).accept {
                2 => {}
                1 => {
                    ctl(|c| {
                        c.asking.retain(|o| o.stream != offer.stream);
                        c.asking.push(offer);
                    });
                    refresh(app);
                }
                _ => join(app, offer),
            }
        }
        "echo.end" => {
            ctl(|c| c.asking.retain(|o| o.stream != stream));
            let gone = ctl(|c| {
                let i = c.receivers.iter().position(|r| r.offer.stream == stream)?;
                Some(c.receivers.remove(i))
            });
            if let Some(r) = gone {
                app.toast(format!("Echo from {} ended", r.offer.from));
                drop(r);
            }
            if ctl(|c| c.sending.as_ref().is_some_and(|s| s.sender.stream == stream)) {
                let reason = m["reason"].as_str().unwrap_or_default().to_string();
                stop_sending(app, false);
                if reason != "sender" {
                    app.toast(format!("Streaming stopped ({reason})"));
                }
            }
            refresh(app);
        }
        "echo.answer" | "echo.relay" => {
            let delivered = ctl(|c| match &c.sending {
                Some(s) if s.sender.stream == stream => {
                    let device = m["device"].as_str().unwrap_or_default().to_string();
                    if m["type"] == "echo.answer" {
                        let name = m["name"].as_str().unwrap_or(&device).to_string();
                        s.sender.send(tx::Cmd::Answer { device, name, candidates: net::parse_candidates(&m["candidates"]) });
                    } else {
                        s.sender.send(tx::Cmd::Relay { device, joined: m["state"] == "joined" });
                    }
                    true
                }
                _ => false,
            });
            if !delivered && ctl(|c| c.starting) {
                ctl(|c| c.early.push(m));
            }
        }
        "error" => eprintln!("echo: server says {m}"),
        _ => {}
    }
}

fn relay_only() -> bool {
    std::env::var_os("MEDU_ECHO_FORCE_RELAY").is_some()
}

fn join(app: &Rc<App>, offer: rx::Offer) {
    // The server allows two streams per user; so do we.
    if ctl(|c| c.receivers.len() >= 2) {
        return;
    }
    let Some(client) = app.online() else { return };
    let p = prefs(app);
    let settings = rx::Settings {
        delay: p.delay,
        volume: p.volume,
        device: (!p.output.is_empty()).then(|| p.output.clone()),
        device_id: client.session.device_id.clone(),
        relay_only: relay_only(),
    };
    let stream = offer.stream.clone();
    match rx::Receiver::start(offer, settings, client, app.rt.handle().clone()) {
        Ok(r) => {
            send_control(serde_json::json!({ "type": "echo.answer", "stream": stream, "candidates": net::candidates_json(r.port) }));
            ctl(|c| c.receivers.push(r));
            refresh(app);
        }
        Err(e) => {
            eprintln!("echo: couldn't join: {e:#}");
            app.toast("Couldn't play Echo here");
        }
    }
}

fn leave(app: &Rc<App>, stream: &str) {
    let r = ctl(|c| {
        let i = c.receivers.iter().position(|r| r.offer.stream == stream)?;
        Some(c.receivers.remove(i))
    });
    if let Some(r) = r {
        r.leave();
    }
    refresh(app);
}

// ------------------------------------------------------------------ sending

/// Echo sends what comes out of the main audio output, MĒDU's music included.
/// (Leaving apps out is still possible from test scripts: `echo-start:except|app=…`.)
fn source_for(_p: &EchoPrefs, _what: i32) -> capture::Source {
    capture::Source::All
}

/// The codecs each receiver of a new stream listed in its hello, from `GET /backend/v1/echo`:
/// the devices in `to` (`None` = all but this one) that don't have Echo turned off.
fn receiver_codecs(v: &serde_json::Value, own: &str, to: Option<&[String]>) -> Vec<Vec<String>> {
    v["devices"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter(|d| {
            let id = d["device"].as_str().unwrap_or_default();
            id != own && d["accept"] != "off" && to.is_none_or(|t| t.iter().any(|x| x == id))
        })
        .map(|d| d["codecs"].as_array().map(|c| c.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_else(|| vec!["pcm_s16le".to_string()]))
        .collect()
}

async fn delete_stream(c: &Client, stream: &str) -> anyhow::Result<()> {
    c.http().delete(format!("{}/backend/v1/echo/{stream}", c.session.server)).header("Authorization", c.auth()).timeout(Duration::from_secs(5)).send().await?;
    Ok(())
}

fn open_picker(app: &Rc<App>) {
    let e = app.ui.global::<Echo>();
    let p = prefs(app);
    ctl(|c| c.checked = p.last_to.clone());
    e.set_what(if p.source == 1 && p.last_what == 0 { 1 } else { p.last_what.clamp(0, 2) });
    e.set_loading(true);
    show_targets(app);
    let Some(c) = app.online() else { return };
    app.task(|app| async move {
        let own = c.session.device_id.clone();
        let fetched = app
            .bg(async move {
                let r = c.http().get(format!("{}/backend/v1/echo", c.session.server)).header("Authorization", c.auth()).timeout(Duration::from_secs(5)).send().await?;
                let v: serde_json::Value = r.error_for_status()?.json().await?;
                let apps = tokio::task::spawn_blocking(capture::apps).await.unwrap_or_default();
                anyhow::Ok((v, apps))
            })
            .await;
        let e = app.ui.global::<Echo>();
        e.set_loading(false);
        let Some(Ok((v, apps))) = fetched else { return };
        let targets: Vec<Target> = v["devices"]
            .as_array()
            .map(|a| a.as_slice())
            .unwrap_or(&[])
            .iter()
            .filter_map(|d| {
                let id = d["device"].as_str()?.to_string();
                (id != own).then(|| Target { name: d["name"].as_str().unwrap_or(&id).to_string(), off: d["accept"] == "off", id })
            })
            .collect();
        let last_app = prefs(&app).last_app;
        e.set_app_index(apps.iter().position(|a| *a == last_app).unwrap_or(0) as i32);
        e.set_apps(model(apps.iter().map(|a| SharedString::from(a.as_str())).collect()));
        ctl(|c| {
            c.targets = targets;
            c.apps = apps;
        });
        show_targets(&app);
    });
}

fn show_targets(app: &Rc<App>) {
    let rows = ctl(|c| {
        c.targets
            .iter()
            .map(|t| EchoTarget {
                id: t.id.as_str().into(),
                name: t.name.as_str().into(),
                status: if t.off { "Echo turned off".into() } else { "Online".into() },
                checked: !t.off && (c.checked.is_empty() || c.checked.contains(&t.id)),
                enabled: !t.off,
            })
            .collect::<Vec<_>>()
    });
    let e = app.ui.global::<Echo>();
    e.set_all_checked(ctl(|c| c.checked.is_empty()));
    e.set_targets(model(rows));
}

fn toggle_target(app: &Rc<App>, i: usize) {
    ctl(|c| {
        let Some(t) = c.targets.get(i).cloned() else { return };
        if c.checked.is_empty() {
            // From "all": everything but this one.
            c.checked = c.targets.iter().filter(|x| !x.off && x.id != t.id).map(|x| x.id.clone()).collect();
        } else if let Some(pos) = c.checked.iter().position(|x| *x == t.id) {
            c.checked.remove(pos);
        } else {
            c.checked.push(t.id.clone());
        }
        let all: Vec<&String> = c.targets.iter().filter(|x| !x.off).map(|x| &x.id).collect();
        if !all.is_empty() && all.iter().all(|id| c.checked.contains(id)) {
            c.checked.clear();
        }
    });
    show_targets(app);
}

fn start_from_picker(app: &Rc<App>) {
    let e = app.ui.global::<Echo>();
    let what = e.get_what();
    let (to, apps) = ctl(|c| (c.checked.clone(), c.apps.clone()));
    {
        let mut cfg = app.cfg.borrow_mut();
        cfg.echo.last_to = to.clone();
        cfg.echo.last_what = what;
        if what == 2 {
            if let Some(a) = apps.get(e.get_app_index().max(0) as usize) {
                cfg.echo.last_app = a.clone();
            }
        }
    }
    app.save();
    if what == 2 && apps.is_empty() {
        app.toast("No app is playing sound right now");
        return;
    }
    let p = prefs(app);
    start_sending(app, (!to.is_empty()).then_some(to), source_for(&p, what));
}

// Check the selected session as well as the socket: the UI may still show the
// previous server for up to one timer tick after switching accounts/servers.
fn echo_ready(app: &Rc<App>) -> bool {
    app.ui.global::<crate::Prefs>().get_medu_server()
        && app.online().is_some_and(|client| ctl(|c|
            c.up.load(Ordering::Relaxed) && c.control_key == client_key(&client)))
}

/// Quit and open MĒDU again, so macOS applies a permission just given (Screen & System
/// Audio Recording takes effect only in a new run).
#[cfg(target_os = "macos")]
fn reopen(app: &Rc<App>) {
    let Ok(exe) = std::env::current_exe() else { return };
    // The app bundle when there is one; else (a development build) the program itself.
    let (path, open) = match capture::mac_permission::bundle_of(&exe) {
        Some(bundle) => (bundle, "/usr/bin/open \"$1\""),
        None => (exe, "\"$1\" >/dev/null 2>&1 &"),
    };
    // Waits for this run to end first, so the new one is a fresh start.
    let script = format!("while kill -0 {} 2>/dev/null; do sleep 0.2; done; {open}", std::process::id());
    match std::process::Command::new("/bin/sh").arg("-c").arg(script).arg("medu-reopen").arg(&path).spawn() {
        Ok(_) => app.quit(),
        Err(err) => app.toast(format!("Couldn't reopen MĒDU: {err}. Quit and open it again.")),
    }
}

/// Start streaming this computer's sound to `to` (`None` = all my devices).
pub fn start_sending(app: &Rc<App>, to: Option<Vec<String>>, source: capture::Source) {
    if !echo_ready(app) {
        app.toast("Connect to a MĒDU Server with Echo before streaming");
        return;
    }
    if let Err(u) = capture::supported() {
        app.toast(u.0);
        return;
    }
    if ctl(|c| c.sending.is_some() || c.starting) {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        if !ctl(|c| c.setup_done) {
            ctl(|c| c.setup_pending = Some((to, source)));
            let e = app.ui.global::<Echo>();
            e.set_setup_retry(false);
            e.set_setup_restart(false);
            e.set_setup_message("Send this Mac’s sound to your other MĒDU devices. macOS needs your permission first.\n\n1. Choose Allow Audio Capture.\n2. Approve the macOS recording prompt.\n3. If permission is denied, open System Settings below, enable recording, then try again.".into());
            e.set_setup_visible(true);
            return;
        }
        let session_key = app.online().map(|c| client_key(&c)).unwrap_or_default();
        ctl(|c| c.starting = true);
        app.ui.global::<Echo>().set_setup_busy(true);
        app.task(|app| async move {
            let source2 = source.clone();
            let result = app.bg(async move {
                tokio::task::spawn_blocking(move || {
                    let (prod, cons) = rtrb::RingBuffer::<i16>::new(net::RATE as usize * 2);
                    capture::start(&source2, prod).map(|cap| (cap, cons))
                }).await
            }).await;
            ctl(|c| c.starting = false);
            let e = app.ui.global::<Echo>();
            e.set_setup_busy(false);
            if !echo_ready(&app) || app.online().map(|c| client_key(&c)).as_deref() != Some(&session_key) {
                // Switching away from this server cancels the pending stream.
                e.set_setup_visible(false);
                ctl(|c| { c.setup_pending = None; c.setup_done = false; });
                return;
            }
            match result {
                Some(Ok(Ok((cap, cons)))) => {
                    e.set_setup_visible(false);
                    ctl(|c| c.setup_pending = None);
                    start_captured(&app, to, source, cap, cons);
                }
                failure => {
                    match &failure {
                        Some(Ok(Err(err))) => eprintln!("echo: macOS capture: {err:#}"),
                        Some(Err(err)) => eprintln!("echo: capture worker: {err}"),
                        _ => eprintln!("echo: capture worker stopped"),
                    }
                    use capture::mac_permission::{advice, Action, Problem};
                    let problem = match &failure {
                        Some(Ok(Err(err))) => err.downcast_ref::<Problem>().cloned(),
                        _ => None,
                    }
                    .unwrap_or_else(|| Problem::Failed("The part of MĒDU that captures sound stopped before it started. Try again.".into()));
                    let advice = advice(&problem, ctl(|c| c.opened_settings));
                    ctl(|c| { c.setup_done = false; c.setup_pending = Some((to, source)); });
                    e.set_setup_visible(true);
                    e.set_setup_retry(true);
                    e.set_setup_restart(advice.action == Action::Restart);
                    e.set_setup_message(advice.message.into());
                    app.toast(advice.toast);
                }
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
        let (prod, cons) = rtrb::RingBuffer::<i16>::new(net::RATE as usize * 2);
        match capture::start(&source, prod) {
            Ok(cap) => start_captured(app, to, source, cap, cons),
            Err(e) => app.toast(format!("Couldn't capture this computer's sound: {e}")),
        }
    }
}

fn start_captured(app: &Rc<App>, to: Option<Vec<String>>, source: capture::Source,
    cap: capture::Capture, cons: rtrb::Consumer<i16>) {
    let Some(client) = app.online() else { return };
    let socket = match net::bind_udp() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("echo: UDP: {e}");
            return;
        }
    };
    let port = socket.local_addr().map(|a| a.port()).unwrap_or(0);
    let p = prefs(app);
    // Say what is captured when it isn't everything, so a one-app stream isn't mistaken for silence.
    let what = match &source {
        capture::Source::All => None,
        capture::Source::ExceptMedu => Some("everything except MĒDU".to_string()),
        capture::Source::App(name) => Some(name.clone()),
    };
    let names: Vec<String> = match &to {
        Some(ids) => ids.iter().map(|id| ctl(|c| c.targets.iter().find(|t| t.id == *id).map(|t| t.name.clone())).unwrap_or_else(|| id.clone())).collect(),
        None => Vec::new(),
    };
    let channels: u16 = if p.mono { 1 } else { 2 };
    let wanted = codec::tier(p.quality);
    let mut body = serde_json::json!({
        "to": to.as_ref().map(|v| serde_json::json!(v)).unwrap_or(serde_json::json!("all")),
        "kind": "system_audio",
        "candidates": net::candidates_json(port),
        "format": codec::Codec::Pcm.format(channels),
    });
    let own = client.session.device_id.clone();
    let to2 = to.clone();
    let (to_again, source_again) = (to.clone(), source.clone());
    ctl(|c| {
        c.starting = true;
        c.early.clear();
    });
    let cons = Arc::new(Mutex::new(Some((cons, socket, cap))));
    app.task(|app| async move {
        let c2 = client.clone();
        let result = app
            .bg(async move {
                // Opus only if every receiver can decode it (the codecs from their hello).
                let mut codec = wanted;
                let mut note = "";
                if wanted != codec::Codec::Pcm {
                    let r = c2.http().get(format!("{}/backend/v1/echo", c2.session.server)).header("Authorization", c2.auth()).timeout(Duration::from_secs(5)).send().await?;
                    let v: serde_json::Value = r.error_for_status()?.json().await?;
                    codec = codec::negotiate(wanted, &receiver_codecs(&v, &own, to2.as_deref()));
                    if codec == codec::Codec::Pcm {
                        note = " (a device can't play Opus)";
                    }
                }
                body["format"] = codec.format(channels);
                // The control socket's hello must land before the POST.
                for _ in 0..40 {
                    let r = c2.http().post(format!("{}/backend/v1/echo", c2.session.server)).header("Authorization", c2.auth()).json(&body).timeout(Duration::from_secs(5)).send().await?;
                    let status = r.status().as_u16();
                    let v: serde_json::Value = r.json().await.unwrap_or_default();
                    if status == 409 && v["error"] == "not_connected" {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                    // A server from before 10/20 ms Opus frames rejects them: use 5 ms frames.
                    if status == 422 && codec.frame_ms() != net::FRAME_MS {
                        eprintln!("echo: the server doesn't take {} ms frames; sending 5 ms", codec.frame_ms());
                        codec = codec.with_5ms();
                        body["format"] = codec.format(channels);
                        continue;
                    }
                    return anyhow::Ok((status, v, codec, note));
                }
                anyhow::bail!("not connected to MĒDU Echo")
            })
            .await;
        ctl(|c| c.starting = false);
        let Some((socket_cons, socket, cap)) = cons.lock().unwrap().take() else { return };
        let (status, v, codec, note) = match result {
            Some(Ok(x)) => x,
            Some(Err(e)) => {
                eprintln!("echo: {e:#}");
                app.toast("Couldn't start streaming");
                return;
            }
            None => return,
        };
        if status != 201 && status != 200 {
            let msg = match v["error"].as_str().unwrap_or_default() {
                "no_receivers" => "None of those devices can play Echo right now".to_string(),
                "too_many_streams" => "Two streams are already playing".to_string(),
                "unsupported_os" => "Streaming isn't supported on this computer".to_string(),
                other => format!("Couldn't start streaming ({status} {other})"),
            };
            app.toast(msg);
            return;
        }
        let (Some(stream), Some(key), Some(tag)) = (v["stream"].as_str(), v["key"].as_str().and_then(net::decode_key), v["tag"].as_u64()) else {
            app.toast("Couldn't start streaming");
            return;
        };
        let cfg = tx::Config {
            stream: stream.to_string(),
            key,
            tag: tag as u32,
            repeat: p.repeat,
            mono: p.mono,
            codec,
            device_id: client.session.device_id.clone(),
            relay_only: relay_only(),
        };
        let sender = match tx::Sender::start(cfg, socket, socket_cons, client, app.rt.handle().clone()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("echo: {e:#}");
                return;
            }
        };
        let names = if names.is_empty() {
            v["receivers"].as_array().map(|a| a.iter().filter_map(|d| d.as_str()).map(|id| ctl(|c| c.targets.iter().find(|t| t.id == id).map(|t| t.name.clone())).unwrap_or_else(|| id.to_string())).collect()).unwrap_or_default()
        } else {
            names
        };
        let offline: Vec<String> = v["offline"].as_array().map(|a| a.iter().filter_map(|d| d.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if !offline.is_empty() {
            app.toast(format!("{} offline", offline.len()));
        }
        let early = ctl(|c| {
            let carry = c.restarting.take().map(|(_, names)| names).unwrap_or_default();
            c.sending = Some(Sending { sender, names, what, quality: format!("{}{note}", codec.label(channels)), to: to_again, source: source_again, carry, _capture: cap });
            std::mem::take(&mut c.early)
        });
        for m in early {
            handle(&app, m);
        }
        refresh(&app);
    });
}

/// Stop the live stream and start it again to the same devices with the current settings,
/// once the server has ended the old one (a new offer: receivers rejoin in about half a second).
fn restart_sending(app: &Rc<App>) {
    let shown: Vec<String> = app.ui.global::<Echo>().get_receivers().iter().map(|r| r.name.to_string()).collect();
    let Some(s) = ctl(|c| c.sending.take()) else { return };
    ctl(|c| c.restarting = Some((Instant::now(), shown)));
    let (stream, to, source) = (s.sender.stream.clone(), s.to.clone(), s.source.clone());
    drop(s);
    refresh(app);
    let Some(c) = app.online() else { return };
    app.task(|app| async move {
        app.bg(async move {
            let _ = delete_stream(&c, &stream).await;
        })
        .await;
        start_sending(&app, to, source);
    });
}

pub fn stop_sending(app: &Rc<App>, tell_server: bool) {
    let Some(s) = ctl(|c| c.sending.take()) else { return };
    let stream = s.sender.stream.clone();
    drop(s);
    if tell_server {
        if let Some(c) = app.online() {
            app.rt.spawn(async move {
                let _ = delete_stream(&c, &stream).await;
            });
        }
    }
    refresh(app);
}

// ------------------------------------------------------------------ test script

/// `MEDU_SCRIPT` commands (see `run_script` in main.rs):
/// `echo-state`, `echo-start:all|except|app=NAME[@DEVICE+DEVICE]`, `echo-stop`, `echo-leave`, `echo-picker`,
/// `echo-quality:N`, `echo-popup`, `echo-settings`.
pub fn script(app: &Rc<App>, cmd: &str, arg: &str) {
    match cmd {
        "echo-setup-continue" => app.ui.global::<Echo>().invoke_setup_continue(),
        "echo-setup-cancel" => app.ui.global::<Echo>().invoke_setup_cancel(),
        "echo-setup-state" => {
            let e = app.ui.global::<Echo>();
            println!("ECHO_SETUP visible={} busy={} retry={}", e.get_setup_visible(), e.get_setup_busy(), e.get_setup_retry());
        }
        "echo-state" => {
            let (up, recv, send) = ctl(|c| {
                let recv: Vec<String> = c
                    .receivers
                    .iter()
                    .map(|r| {
                        let s = &r.state;
                        format!(
                            "{{from={:?} connected={} relayed={} udp={:?} latency={:?} depth={} output={} target={} frames={} sound={} played={} level={:.3}}}",
                            r.offer.from,
                            s.connected.load(Ordering::Relaxed),
                            s.relayed.load(Ordering::Relaxed),
                            s.udp_from.lock().unwrap(),
                            r.latency_ms(),
                            r.out.depth_ms.load(Ordering::Relaxed),
                            r.out.output_ms.load(Ordering::Relaxed),
                            r.out.target.load(Ordering::Relaxed),
                            s.frames.load(Ordering::Relaxed),
                            s.sound_frames.load(Ordering::Relaxed),
                            r.out.played.load(Ordering::Relaxed),
                            r.out.level(),
                        )
                    })
                    .collect();
                let send = c.sending.as_ref().map(|s| {
                    let st = s.sender.stats.lock().unwrap();
                    let rows: Vec<String> = st.receivers.iter().map(|r| format!("{}(udp={} relayed={} latency={:?} rtt={:?} left={} quiet={})", r.name, r.udp, r.relayed, r.latency_ms.map(|x| (x * 10.0).round() / 10.0), r.rtt_ms.map(|x| (x * 100.0).round() / 100.0), r.left, r.quiet)).collect();
                    format!("{{stream={} quality={:?} frames={} sound={} level={:.3} max_level={:.3} receivers={rows:?}}}", s.sender.stream, s.quality, st.frames, st.sound_frames, st.level, st.max_level)
                });
                (c.up.load(Ordering::Relaxed), recv, send)
            });
            println!("ECHO control={up} can_send={} recv={recv:?} send={send:?}", capture::supported().is_ok());
        }
        "echo-start" => {
            let (what, to) = arg.split_once('@').map(|(w, t)| (w, Some(t.split('+').map(str::to_string).collect()))).unwrap_or((arg, None));
            let source = match what {
                "except" => capture::Source::ExceptMedu,
                w if w.starts_with("app=") => capture::Source::App(w[4..].to_string()),
                _ => capture::Source::All,
            };
            start_sending(app, to, source);
        }
        "echo-stop" => stop_sending(app, true),
        "echo-leave" => {
            let streams: Vec<String> = ctl(|c| c.receivers.iter().map(|r| r.offer.stream.clone()).collect());
            for s in streams {
                leave(app, &s);
            }
        }
        "echo-picker" => open_picker(app),
        // `echo-quality:N` (0–3): the Quality setting, as if chosen in the UI.
        "echo-quality" => {
            app.ui.global::<Echo>().set_quality(arg.parse().unwrap_or(0));
            save_prefs(app);
        }
        // `echo-settings`: Settings, on its MĒDU Echo tab (for screenshots).
        "echo-settings" => {
            app.ui.global::<Echo>().set_settings_on_echo(true);
            app.navigate(crate::app::Route::Page(12));
        }
        // `echo-popup`: open the "Stream sound" popup (for screenshots).
        "echo-popup" => {
            let e = app.ui.global::<Echo>();
            e.set_popup_request(e.get_popup_request() + 1);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receiver_codecs_are_those_of_the_targets() {
        let v = serde_json::json!({"devices": [
            {"device": "me", "codecs": ["pcm_s16le"]},
            {"device": "phone", "codecs": ["pcm_s16le", "opus"], "accept": "auto"},
            {"device": "old", "accept": "auto"},
            {"device": "off", "codecs": ["pcm_s16le"], "accept": "off"},
        ]});
        let all = receiver_codecs(&v, "me", None);
        assert_eq!(all, vec![vec!["pcm_s16le".to_string(), "opus".to_string()], vec!["pcm_s16le".to_string()]]);
        assert_eq!(codec::negotiate(codec::tier(2), &all), codec::Codec::Pcm, "an old receiver: everyone gets PCM");
        let phone = receiver_codecs(&v, "me", Some(&["phone".to_string()]));
        assert_eq!(codec::negotiate(codec::tier(2), &phone), codec::tier(2));
    }

    #[test]
    fn hello_lists_opus() {
        let h: serde_json::Value = serde_json::from_str(&hello(&EchoPrefs::default())).unwrap();
        assert_eq!(h["codecs"], serde_json::json!(["pcm_s16le", "opus"]));
    }
}
