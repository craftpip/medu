//! ScreenCaptureKit runs in an embedded helper so its async callbacks and privacy
//! prompts stay outside Slint's event loop. Its stdout feeds the existing PCM ring.
use super::mac_permission::{parse_reply, Problem};
use super::Source;
use std::sync::atomic::{AtomicBool, Ordering};
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;
use std::hash::{Hash, Hasher};

pub fn supported() -> bool {
    Command::new("/usr/bin/sw_vers").arg("-productVersion").output().ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|v| v.trim().split('.').next()?.parse::<u32>().ok())
        .is_some_and(|major| major >= 13)
}

/// macOS's permission prompt is asked for once a run; after that the setup panel guides.
static ASKED: AtomicBool = AtomicBool::new(false);

pub struct Capture {
    child: Child,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Capture {
    pub fn start(source: &Source, mut ring: rtrb::Producer<i16>) -> anyhow::Result<Self> {
        // Keep the helper's path stable between sessions so macOS can remember
        // recording permission. Never execute a helper supplied by another user.
        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/medu-echo-capture"));
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hash);
        let cache = directories::ProjectDirs::from("", "", "cadenza")
            .ok_or_else(|| anyhow::anyhow!("Couldn't find the user cache folder"))?;
        let dir = cache.cache_dir().join("echo-capture");
        std::fs::create_dir_all(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        let path = dir.join(format!("medu-echo-capture-{:x}", hash.finish()));
        if !path.exists() {
            let staging = dir.join(uuid::Uuid::new_v4().to_string());
            std::fs::write(&staging, bytes)?;
            std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700))?;
            std::fs::rename(&staging, &path)?;
        }
        (|| -> anyhow::Result<Self> {
            let mode = match source { Source::All => "all", Source::ExceptMedu => "except", Source::App(name) => name };
            let mut command = Command::new(&path);
            command.arg(mode).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
            // The first try in a run may ask macOS to show its permission prompt.
            if !ASKED.swap(true, Ordering::Relaxed) {
                command.env("MEDU_ECHO_ASK", "1");
            }
            let child = command.spawn()?;
            let mut capture = Self { child, reader: None };
            let stdout = capture.child.stdout.take().unwrap();
            let (ready, started) = std::sync::mpsc::channel();
            capture.reader = Some(std::thread::Builder::new().name("echo-capture".into()).spawn(move || {
                let mut input = BufReader::new(stdout);
                let mut header = String::new();
                let _ = input.read_line(&mut header);
                let reply = parse_reply(&header);
                let ok = reply.is_ok();
                let _ = ready.send(reply);
                if !ok { return; }
                let mut bytes = [0u8; 3840];
                // Read whole stereo frames, preserving alignment across pipe reads.
                while input.read_exact(&mut bytes).is_ok() {
                    for frame in bytes.chunks_exact(4) {
                        if ring.slots() >= 2 {
                            let _ = ring.push(i16::from_le_bytes([frame[0], frame[1]]));
                            let _ = ring.push(i16::from_le_bytes([frame[2], frame[3]]));
                        }
                    }
                }
            })?);
            match started.recv_timeout(Duration::from_secs(60)) {
                Ok(Ok(())) => Ok(capture),
                // A `Problem`, which the Echo panel turns into words and a next step.
                Ok(Err(problem)) => Err(problem.into()),
                Err(_) => Err(Problem::Failed("macOS took too long to start capturing this Mac's sound. Try again.".into()).into()),
            }
        })()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Kill also releases pending permission requests and blocked pipe writes.
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() { let _ = reader.join(); }
    }
}
