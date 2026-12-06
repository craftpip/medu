//! A seekable media source backed by an HTTP download in progress.
//!
//! The response body is written to a cache file by a background thread while
//! the decoder reads from the same file, blocking when it catches up with the
//! download. Finished downloads are kept so replaying a track is instant.
//! Dropped connections are resumed with a range request instead of failing
//! the track, and `Progress` lets the engine see how far ahead the download
//! is so it can buffer instead of stuttering on a slow network.
//!
//! A read far ahead of the download (starting deep inside a long file: an FM station
//! joined part way through an hours-long mix) does not wait for everything before it: the
//! download jumps there with a range request. The file then has a hole in it, so it is not
//! kept for next time.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use symphonia::core::io::MediaSource;

const MAX_ATTEMPTS: u32 = 8;
/// A read this far past the download's end jumps the download there. Ordinary songs are
/// smaller than this from end to end, so they still arrive whole and are kept.
const JUMP_AHEAD: u64 = 12 * 1024 * 1024;

#[derive(Default)]
struct State {
    /// Bytes `start..downloaded` of the file are here to be read.
    start: u64,
    downloaded: u64,
    /// The decoder wants the download to carry on from here instead.
    jump: Option<u64>,
    /// The server answers range requests with the range asked for.
    ranged: bool,
    total: Option<u64>,
    done: bool,
    error: Option<String>,
}

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
    cancelled: AtomicBool,
    /// Where the decoder is currently reading.
    read_pos: AtomicU64,
}

/// A view of a download for the playback engine.
#[derive(Clone)]
pub struct Progress(Arc<Shared>);

impl Progress {
    /// Bytes downloaded but not yet read by the decoder.
    pub fn lead(&self) -> u64 {
        let st = self.0.state.lock().unwrap();
        let at = self.0.read_pos.load(Ordering::Relaxed);
        // Nothing in hand while the download is on its way to where the decoder is.
        if st.jump.is_some() || at < st.start { 0 } else { st.downloaded.saturating_sub(at) }
    }
    /// True once nothing more will arrive (finished or failed).
    pub fn finished(&self) -> bool {
        let st = self.0.state.lock().unwrap();
        st.done || st.error.is_some()
    }
    pub fn total(&self) -> Option<u64> {
        self.0.state.lock().unwrap().total
    }
}

pub struct HttpStream {
    file: File,
    pos: u64,
    shared: Arc<Shared>,
    interrupt: Arc<AtomicBool>,
}

static PART_COUNTER: AtomicU64 = AtomicU64::new(0);

/// One connection attempt: append whatever arrives to `writer`.
/// Returns Ok(true) when the body is complete.
fn fetch(client: &reqwest::blocking::Client, url: &str, auth: &str, writer: &mut File, sh: &Shared) -> Result<bool, String> {
    let have = sh.state.lock().unwrap().downloaded;
    let mut req = client.get(url).header("Authorization", auth);
    // Always a range, even from the start: the answer tells us whether jumps are possible.
    req = req.header("Range", format!("bytes={have}-"));
    let mut resp = req.send().map_err(|e| e.to_string())?;
    let status = resp.status();
    writer.seek(SeekFrom::Start(have)).map_err(|e| format!("fatal: {e}"))?;
    if have > 0 && status != reqwest::StatusCode::PARTIAL_CONTENT {
        // The server cannot resume (e.g. a transcode); we cannot stitch the stream back together.
        return Err(format!("fatal: connection lost and the server cannot resume (HTTP {status})"));
    }
    if status.is_client_error() {
        return Err(format!("fatal: HTTP {status}"));
    }
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    if have == 0 {
        let mut st = sh.state.lock().unwrap();
        st.total = resp.content_length().filter(|l| *l > 0);
        st.ranged = status == reqwest::StatusCode::PARTIAL_CONTENT && st.total.is_some();
        drop(st);
        sh.cv.notify_all();
    }
    // Testing aid: MEDU_THROTTLE_KBPS=<n> simulates a slow connection.
    let throttle: Option<f64> = std::env::var("MEDU_THROTTLE_KBPS").ok().and_then(|v| v.parse().ok());
    let mut buf = vec![0u8; if throttle.is_some() { 4 * 1024 } else { 32 * 1024 }];
    loop {
        if sh.cancelled.load(Ordering::Relaxed) {
            return Err("fatal: cancelled".into());
        }
        if sh.state.lock().unwrap().jump.is_some() {
            return Err("jump".into());
        }
        let n = resp.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n]).map_err(|e| format!("fatal: {e}"))?;
        sh.state.lock().unwrap().downloaded += n as u64;
        sh.cv.notify_all();
        if let Some(kbps) = throttle {
            std::thread::sleep(Duration::from_secs_f64(n as f64 / (kbps.max(1.0) * 1024.0)));
        }
    }
    let st = sh.state.lock().unwrap();
    Ok(st.total.map(|t| st.downloaded >= t).unwrap_or(true))
}

/// Open `cache` if it is already complete, otherwise start downloading `url`
/// into it and return a source that can be read while the download runs.
pub fn open(url: &str, auth: &str, cache: &Path, interrupt: Arc<AtomicBool>) -> io::Result<(Box<dyn MediaSource>, Option<Progress>)> {
    if cache.exists() {
        return Ok((Box::new(File::open(cache)?), None));
    }
    if let Some(dir) = cache.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let n = PART_COUNTER.fetch_add(1, Ordering::Relaxed);
    let part: PathBuf = cache.with_extension(format!("{}-{n}.part", std::process::id()));
    let mut writer = File::create(&part)?;
    let reader = File::open(&part)?;
    let shared = Arc::new(Shared {
        state: Mutex::new(State::default()),
        cv: Condvar::new(),
        cancelled: AtomicBool::new(false),
        read_pos: AtomicU64::new(0),
    });

    let (url, auth, cache, sh) = (url.to_string(), auth.to_string(), cache.to_path_buf(), shared.clone());
    std::thread::Builder::new()
        .name("medu-download".into())
        .spawn(move || {
            // Streaming the track ahead of playback; top normal priority (it can burst).
            #[cfg(target_os = "linux")]
            crate::audio::realtime::promote_current("download", false);
            let client = reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .timeout(None)
                // Notice dead connections instead of waiting on them forever.
                .tcp_keepalive(Duration::from_secs(10))
                .build();
            let mut result: Result<(), String> = Err("could not create HTTP client".into());
            if let Ok(client) = client {
                let mut attempt = 0;
                loop {
                    let before = sh.state.lock().unwrap().downloaded;
                    match fetch(&client, &url, &auth, &mut writer, &sh) {
                        Ok(true) => {
                            result = Ok(());
                            break;
                        }
                        Ok(false) => result = Err("connection closed early".into()),
                        Err(e) if e == "jump" => {
                            // Carry on from where the decoder is reading.
                            let mut st = sh.state.lock().unwrap();
                            if let Some(to) = st.jump.take() {
                                st.start = to;
                                st.downloaded = to;
                            }
                            drop(st);
                            sh.cv.notify_all();
                            attempt = 0;
                            continue;
                        }
                        Err(e) if e.starts_with("fatal: ") => {
                            result = Err(e["fatal: ".len()..].to_string());
                            break;
                        }
                        Err(e) => result = Err(e),
                    }
                    // Progress since the last try earns a fresh set of attempts.
                    if sh.state.lock().unwrap().downloaded > before {
                        attempt = 0;
                    }
                    attempt += 1;
                    if attempt >= MAX_ATTEMPTS || sh.cancelled.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500 * attempt.min(6) as u64));
                }
            }
            let _ = writer.flush();
            let mut st = sh.state.lock().unwrap();
            match result {
                // A jump left a hole: the decoder may come back for it, so wait to be asked.
                Ok(()) if st.start > 0 => {
                    st.done = true;
                    loop {
                        if sh.cancelled.load(Ordering::Relaxed) {
                            break;
                        }
                        if st.jump.is_some() {
                            // Not reached in practice: a finished download is not resumed. The
                            // reader gets an error and the engine asks for the track again.
                            st.error = Some("the part of the file wanted was skipped".into());
                            break;
                        }
                        st = sh.cv.wait_timeout(st, Duration::from_millis(200)).unwrap().0;
                    }
                    drop(st);
                    let _ = std::fs::remove_file(&part);
                }
                Ok(()) => {
                    st.done = true;
                    st.total = Some(st.downloaded);
                    drop(st);
                    let _ = std::fs::rename(&part, &cache);
                }
                Err(e) => {
                    st.error = Some(e);
                    drop(st);
                    let _ = std::fs::remove_file(&part);
                }
            }
            sh.cv.notify_all();
        })?;

    let progress = Progress(shared.clone());
    Ok((Box::new(HttpStream { file: reader, pos: 0, shared, interrupt }), Some(progress)))
}

impl HttpStream {
    /// Block until byte `upto` is available, the download ends, or we are interrupted.
    /// Returns the number of bytes currently downloaded.
    fn wait_for(&self, upto: u64) -> io::Result<u64> {
        let mut st = self.shared.state.lock().unwrap();
        loop {
            // Far ahead of the download, or behind where it last jumped to: have it carry on
            // from here, when the server can.
            let at = upto.saturating_sub(1);
            let outside = at < st.start || at > st.downloaded + JUMP_AHEAD;
            if upto != u64::MAX && outside && st.ranged && !st.done && st.jump != Some(at) && st.total.is_some_and(|t| at < t) {
                st.jump = Some(at);
            }
            if st.jump.is_none() && at >= st.start && (st.downloaded >= upto || st.done) {
                return Ok(st.downloaded);
            }
            if st.done && at < st.start {
                return Err(io::Error::new(io::ErrorKind::Other, "that part of the file was skipped"));
            }
            if let Some(e) = &st.error {
                return Err(io::Error::new(io::ErrorKind::Other, e.clone()));
            }
            if self.interrupt.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Other, "interrupted"));
            }
            st = self.shared.cv.wait_timeout(st, Duration::from_millis(50)).unwrap().0;
        }
    }
}

impl HttpStream {
    /// The file's length: known once the server has answered, or when a stream of unknown
    /// length has ended.
    fn wait_total(&self) -> io::Result<u64> {
        let mut st = self.shared.state.lock().unwrap();
        loop {
            if let Some(t) = st.total {
                return Ok(t);
            }
            if st.done {
                return Ok(st.downloaded);
            }
            if let Some(e) = &st.error {
                return Err(io::Error::new(io::ErrorKind::Other, e.clone()));
            }
            if self.interrupt.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Other, "interrupted"));
            }
            st = self.shared.cv.wait_timeout(st, Duration::from_millis(50)).unwrap().0;
        }
    }
}

impl Read for HttpStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let available = self.wait_for(self.pos + 1)?;
        if available <= self.pos {
            return Ok(0);
        }
        let n = buf.len().min((available - self.pos) as usize);
        self.file.seek(SeekFrom::Start(self.pos))?;
        let n = self.file.read(&mut buf[..n])?;
        self.pos += n as u64;
        self.shared.read_pos.store(self.pos, Ordering::Relaxed);
        Ok(n)
    }
}

impl Seek for HttpStream {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => {
                // The size comes with the server's first answer: wait for that, not for the
                // whole file (only a stream of unknown length has to arrive in full).
                let total = self.wait_total()?;
                total as i64 + d
            }
        };
        if target < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = target as u64;
        self.shared.read_pos.store(self.pos, Ordering::Relaxed);
        Ok(self.pos)
    }
}

impl MediaSource for HttpStream {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        self.shared.state.lock().unwrap().total
    }
}

impl Drop for HttpStream {
    fn drop(&mut self) {
        // Stop a download nobody is listening to any more.
        self.shared.cancelled.store(true, Ordering::Relaxed);
    }
}
