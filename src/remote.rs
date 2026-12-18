//! MĒDU Party, receiving side: let the user's other devices control this player.
//!
//! Jellyfin pushes remote-control commands over its `/socket` WebSocket. A session
//! only counts as controllable while that socket is open, so it stays open for as
//! long as we are online and the setting allows it. Commands are parsed here on the
//! tokio runtime and run on the UI thread, where the player lives.

use crate::app::{with_app, App};
use crate::jellyfin::Client;
use futures_util::{SinkExt, StreamExt};
use std::rc::Rc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayMode {
    Now,
    Next,
    Last,
    InstantMix,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RemoteCommand {
    Play { ids: Vec<String>, start_index: usize, start_position: f64, mode: PlayMode },
    PlayPause,
    Pause,
    Unpause,
    Next,
    Previous,
    Seek(f64),
    Stop,
    /// 0–100.
    SetVolume(u8),
    VolumeUp,
    VolumeDown,
    Mute,
    Unmute,
    ToggleMute,
    /// 0 = off, 1 = all, 2 = one
    SetRepeat(i32),
    SetShuffle(bool),
    Message(String),
}

#[derive(Debug, PartialEq)]
pub enum Incoming {
    /// The server wants a keep-alive at least this often (seconds).
    KeepAlive(u64),
    Command(RemoteCommand),
    Ignore,
}

const TICKS: f64 = 10_000_000.0;

fn ticks(v: &serde_json::Value) -> f64 {
    v.as_f64().map(|t| (t / TICKS).max(0.0)).unwrap_or(0.0)
}

/// One socket message from Jellyfin, as something the player understands.
pub fn parse(text: &str) -> Incoming {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return Incoming::Ignore };
    let data = &v["Data"];
    let cmd = match v["MessageType"].as_str().unwrap_or_default() {
        "ForceKeepAlive" => return Incoming::KeepAlive(data.as_u64().unwrap_or(60).max(2)),
        "Play" => {
            let ids: Vec<String> = data["ItemIds"].as_array().map(|a| a.iter().filter_map(|i| i.as_str().map(str::to_string)).collect()).unwrap_or_default();
            if ids.is_empty() {
                return Incoming::Ignore;
            }
            let mode = match data["PlayCommand"].as_str().unwrap_or("PlayNow") {
                "PlayNow" => PlayMode::Now,
                "PlayNext" => PlayMode::Next,
                "PlayLast" => PlayMode::Last,
                "PlayInstantMix" | "PlayShuffle" => PlayMode::InstantMix,
                _ => return Incoming::Ignore,
            };
            let start_index = data["StartIndex"].as_u64().unwrap_or(0) as usize;
            RemoteCommand::Play { start_index: start_index.min(ids.len() - 1), ids, start_position: ticks(&data["StartPositionTicks"]), mode }
        }
        "Playstate" => match data["Command"].as_str().unwrap_or_default() {
            "PlayPause" => RemoteCommand::PlayPause,
            "Pause" => RemoteCommand::Pause,
            "Unpause" => RemoteCommand::Unpause,
            "NextTrack" => RemoteCommand::Next,
            "PreviousTrack" => RemoteCommand::Previous,
            "Seek" => RemoteCommand::Seek(ticks(&data["SeekPositionTicks"])),
            "Stop" => RemoteCommand::Stop,
            _ => return Incoming::Ignore,
        },
        "GeneralCommand" => {
            let args = &data["Arguments"];
            match data["Name"].as_str().unwrap_or_default() {
                "SetVolume" => {
                    let v = args["Volume"].as_str().and_then(|s| s.trim().parse::<f64>().ok()).or_else(|| args["Volume"].as_f64());
                    match v {
                        Some(v) => RemoteCommand::SetVolume(v.clamp(0.0, 100.0).round() as u8),
                        None => return Incoming::Ignore,
                    }
                }
                "VolumeUp" => RemoteCommand::VolumeUp,
                "VolumeDown" => RemoteCommand::VolumeDown,
                "Mute" => RemoteCommand::Mute,
                "Unmute" => RemoteCommand::Unmute,
                "ToggleMute" => RemoteCommand::ToggleMute,
                "SetRepeatMode" => RemoteCommand::SetRepeat(match args["RepeatMode"].as_str().unwrap_or_default() {
                    "RepeatAll" => 1,
                    "RepeatOne" => 2,
                    _ => 0,
                }),
                "SetShuffleQueue" => RemoteCommand::SetShuffle(args["ShuffleMode"].as_str() == Some("Shuffle")),
                "DisplayMessage" => {
                    let text = args["Text"].as_str().or(args["Header"].as_str()).unwrap_or_default().trim().to_string();
                    if text.is_empty() {
                        return Incoming::Ignore;
                    }
                    RemoteCommand::Message(text)
                }
                _ => return Incoming::Ignore,
            }
        }
        _ => return Incoming::Ignore,
    };
    Incoming::Command(cmd)
}

/// `http://host/x` → `ws://host/x/socket`.
fn socket_url(server: &str) -> String {
    let base = server.trim_end_matches('/');
    let base = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        format!("ws://{base}")
    };
    format!("{base}/socket")
}

const BACKOFF: [u64; 5] = [1, 2, 5, 15, 30];

/// How long the socket may stay silent, sending a KeepAlive every `every`, before it counts as dead.
fn silence_limit(every: Duration) -> Duration {
    every * 2 + Duration::from_secs(10)
}

/// Keep the socket open until the task is aborted.
async fn keep_open(c: Client) {
    let mut failures = 0usize;
    loop {
        let started = std::time::Instant::now();
        if let Err(e) = session(&c).await {
            eprintln!("remote control: {e:#}");
        }
        // A connection that lasted a while starts the backoff over.
        if started.elapsed() > Duration::from_secs(60) {
            failures = 0;
        }
        tokio::time::sleep(Duration::from_secs(BACKOFF[failures.min(BACKOFF.len() - 1)])).await;
        failures += 1;
    }
}

async fn session(c: &Client) -> anyhow::Result<()> {
    let mut req = socket_url(&c.session.server).into_client_request()?;
    req.headers_mut().insert("Authorization", c.auth().parse()?);
    let (ws, _) = tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(req)).await??;
    // Capabilities after the socket is up: Jellyfin ties them to the live session.
    c.post_capabilities(true).await?;
    let (mut tx, mut rx) = ws.split();
    let mut every = Duration::from_secs(30);
    let mut keepalive = tokio::time::interval(every);
    keepalive.tick().await;
    // Jellyfin answers every KeepAlive. Silence for longer than two of them means the connection
    // died without closing (sleep, a network change): until it is opened again this computer
    // can't be played to, and the other devices see it as gone.
    let mut heard = tokio::time::Instant::now();
    loop {
        let deadline = heard + silence_limit(every);
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => anyhow::bail!("no answer from the server for {:?}", silence_limit(every)),
            msg = rx.next() => {
                let Some(msg) = msg else { anyhow::bail!("socket closed") };
                heard = tokio::time::Instant::now();
                let text = match msg? {
                    Message::Text(t) => t.to_string(),
                    Message::Ping(p) => {
                        tx.send(Message::Pong(p)).await?;
                        continue;
                    }
                    Message::Close(_) => anyhow::bail!("socket closed by the server"),
                    _ => continue,
                };
                match parse(&text) {
                    Incoming::KeepAlive(secs) => {
                        let want = Duration::from_secs((secs / 2).max(1));
                        if want != every {
                            every = want;
                            keepalive = tokio::time::interval(every);
                        }
                        tx.send(Message::text(r#"{"MessageType":"KeepAlive"}"#)).await?;
                    }
                    Incoming::Command(cmd) => {
                        let _ = slint::invoke_from_event_loop(move || with_app(|app| handle(app, cmd)));
                    }
                    Incoming::Ignore => {}
                }
            }
            _ = keepalive.tick() => {
                tx.send(Message::text(r#"{"MessageType":"KeepAlive"}"#)).await?;
            }
        }
    }
}

impl App {
    /// Open (or reopen) the remote-control socket, or tell the server we can't be controlled.
    pub fn remote_start(self: &Rc<Self>) {
        self.remote_stop();
        let Some(c) = self.online() else { return };
        if !self.cfg.borrow().remote_control {
            self.rt.spawn(async move {
                let _ = c.post_capabilities(false).await;
            });
            return;
        }
        *self.remote_task.borrow_mut() = Some(self.rt.spawn(keep_open(c)));
    }

    pub fn remote_stop(&self) {
        if let Some(t) = self.remote_task.borrow_mut().take() {
            t.abort();
        }
    }
}

/// Run a command from another device. It is meant for this computer's own player,
/// even while this computer controls some other device.
pub fn handle(app: &Rc<App>, cmd: RemoteCommand) {
    if std::env::var_os("MEDU_REMOTE_LOG").is_some() {
        let short = match &cmd {
            RemoteCommand::Play { ids, start_index, start_position, mode } => format!("Play {mode:?} {} ids from {start_index} at {start_position:.1}s", ids.len()),
            c => format!("{c:?}"),
        };
        eprintln!("REMOTE {short}");
    }
    let sent_music = matches!(cmd, RemoteCommand::Play { mode: PlayMode::Now, .. });
    if sent_music && app.party_moving.borrow().as_deref() == Some("") {
        app.party_move_landed.set(true);
    }
    if sent_music && app.party_skip_move.take().is_some_and(|until| until > std::time::Instant::now()) {
        eprintln!("MĒDU Party: the music moved here gave way to what was played here meanwhile");
        return;
    }
    if sent_music {
        // Still waiting for the device the music was sent to: it never answered, and the server
        // sends the music back here.
        if let (Some(id), Some(t)) = (app.party_sent_to.take(), app.target.borrow().as_ref()) {
            if t.id == id {
                app.toast(format!("{} didn't answer. The music stays here", t.name));
            }
        }
        app.party_coming_here.set(false);
        let shown = app.remote_view.borrow().now.clone();
        *app.party_incoming.borrow_mut() = Some(shown);
        // Music sent here plays here: stop controlling the other device.
        app.release_target();
    }
    let target = app.target.borrow_mut().take();
    run(app, cmd);
    if app.target.borrow().is_none() {
        *app.target.borrow_mut() = target;
    }
}

fn run(app: &Rc<App>, cmd: RemoteCommand) {
    match cmd {
        RemoteCommand::Play { ids, start_index, start_position, mode } => {
            let Some(c) = app.online() else { return };
            let picks = app.party_picks.get();
            app.task(|app| async move {
                let wanted = ids[start_index].clone();
                let first = ids[0].clone();
                let loaded = app.bg(async move { c.tracks_by_ids(&ids).await }).await;
                let incoming = matches!(mode, PlayMode::Now) && app.party_incoming.borrow_mut().take().is_some();
                if incoming && app.party_picks.get() != picks {
                    // Another device was picked while it loaded: the music went on there.
                    eprintln!("MĒDU Party: music sent here gave way to a device picked meanwhile");
                    return;
                }
                let Some(Ok(tracks)) = loaded else {
                    app.toast("Could not load the music another device sent");
                    return;
                };
                if tracks.is_empty() {
                    return;
                }
                match mode {
                    PlayMode::Now => {
                        let index = tracks.iter().position(|t| t.id.eq_ignore_ascii_case(&wanted)).unwrap_or(0);
                        app.play_exact(tracks, index, start_position);
                    }
                    PlayMode::Next => app.queue_insert_next(tracks),
                    PlayMode::Last => app.queue_append(tracks),
                    PlayMode::InstantMix => {
                        let t = tracks.into_iter().find(|t| t.id.eq_ignore_ascii_case(&first));
                        if let Some(t) = t {
                            crate::start_mix(&app, t.id.clone(), None, t.title.clone());
                        }
                    }
                }
            });
        }
        RemoteCommand::PlayPause => app.toggle(),
        RemoteCommand::Pause => {
            app.set_playing(false);
        }
        RemoteCommand::Unpause => {
            // A station being tried again is already wanted on: toggling would stop that.
            if !app.arriving_here(Some(true)) && !app.q.borrow().playing && !app.fm_waiting() {
                app.toggle();
            }
        }
        RemoteCommand::Next => app.next(),
        RemoteCommand::Previous => app.previous(),
        RemoteCommand::Seek(s) => app.seek(s),
        RemoteCommand::Stop => {
            // A station stopped from elsewhere (it moved to another device) is left whole.
            app.stop_fm();
            app.stop_playback();
        }
        RemoteCommand::SetVolume(v) => app.set_volume_remote(v as f32 / 100.0),
        RemoteCommand::VolumeUp => app.set_volume_remote(app.cfg.borrow().volume + 0.05),
        RemoteCommand::VolumeDown => app.set_volume_remote(app.cfg.borrow().volume - 0.05),
        RemoteCommand::Mute => app.set_muted(true),
        RemoteCommand::Unmute => app.set_muted(false),
        RemoteCommand::ToggleMute => app.set_muted(app.muted_volume.get().is_none()),
        RemoteCommand::SetRepeat(r) => app.set_repeat(r),
        RemoteCommand::SetShuffle(on) => {
            if app.q.borrow().shuffle != on {
                app.toggle_shuffle();
            }
        }
        RemoteCommand::Message(text) => app.toast(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_socket_counts_as_dead_after_two_missed_keepalives() {
        assert_eq!(silence_limit(Duration::from_secs(30)), Duration::from_secs(70));
        assert_eq!(silence_limit(Duration::from_secs(1)), Duration::from_secs(12));
    }

    fn cmd(json: &str) -> RemoteCommand {
        match parse(json) {
            Incoming::Command(c) => c,
            other => panic!("{json} → {other:?}"),
        }
    }

    #[test]
    fn parses_play_requests() {
        assert_eq!(
            cmd(r#"{"MessageType":"Play","Data":{"ItemIds":["a","b","c"],"StartIndex":1,"StartPositionTicks":930000000,"PlayCommand":"PlayNow"}}"#),
            RemoteCommand::Play { ids: vec!["a".into(), "b".into(), "c".into()], start_index: 1, start_position: 93.0, mode: PlayMode::Now }
        );
        // A start index past the end plays the last track rather than nothing.
        match cmd(r#"{"MessageType":"Play","Data":{"ItemIds":["a"],"StartIndex":5,"PlayCommand":"PlayLast"}}"#) {
            RemoteCommand::Play { start_index, mode, .. } => assert_eq!((start_index, mode), (0, PlayMode::Last)),
            c => panic!("{c:?}"),
        }
        assert_eq!(parse(r#"{"MessageType":"Play","Data":{"ItemIds":[],"PlayCommand":"PlayNow"}}"#), Incoming::Ignore);
    }

    #[test]
    fn parses_playstate_and_general_commands() {
        assert_eq!(cmd(r#"{"MessageType":"Playstate","Data":{"Command":"PlayPause"}}"#), RemoteCommand::PlayPause);
        assert_eq!(cmd(r#"{"MessageType":"Playstate","Data":{"Command":"Seek","SeekPositionTicks":125000000}}"#), RemoteCommand::Seek(12.5));
        assert_eq!(cmd(r#"{"MessageType":"Playstate","Data":{"Command":"NextTrack"}}"#), RemoteCommand::Next);
        assert_eq!(cmd(r#"{"MessageType":"GeneralCommand","Data":{"Name":"SetVolume","Arguments":{"Volume":"35"}}}"#), RemoteCommand::SetVolume(35));
        assert_eq!(cmd(r#"{"MessageType":"GeneralCommand","Data":{"Name":"SetVolume","Arguments":{"Volume":"250"}}}"#), RemoteCommand::SetVolume(100));
        assert_eq!(cmd(r#"{"MessageType":"GeneralCommand","Data":{"Name":"SetRepeatMode","Arguments":{"RepeatMode":"RepeatOne"}}}"#), RemoteCommand::SetRepeat(2));
        assert_eq!(cmd(r#"{"MessageType":"GeneralCommand","Data":{"Name":"SetShuffleQueue","Arguments":{"ShuffleMode":"Sorted"}}}"#), RemoteCommand::SetShuffle(false));
        assert_eq!(cmd(r#"{"MessageType":"GeneralCommand","Data":{"Name":"DisplayMessage","Arguments":{"Header":"Hi","Text":"Dinner!"}}}"#), RemoteCommand::Message("Dinner!".into()));
    }

    #[test]
    fn keepalive_and_unknown_messages() {
        assert_eq!(parse(r#"{"MessageId":"x","Data":60,"MessageType":"ForceKeepAlive"}"#), Incoming::KeepAlive(60));
        assert_eq!(parse(r#"{"MessageType":"KeepAlive"}"#), Incoming::Ignore);
        assert_eq!(parse(r#"{"MessageType":"UserDataChanged","Data":{}}"#), Incoming::Ignore);
        assert_eq!(parse(r#"{"MessageType":"Playstate","Data":{"Command":"Rewind"}}"#), Incoming::Ignore);
        assert_eq!(parse("not json"), Incoming::Ignore);
    }

    #[test]
    fn socket_urls() {
        assert_eq!(socket_url("http://10.0.0.2:8097"), "ws://10.0.0.2:8097/socket");
        assert_eq!(socket_url("https://music.example/jf/"), "wss://music.example/jf/socket");
    }
}
