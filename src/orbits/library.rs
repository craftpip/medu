//! The songs Orbits' song path knows: worked out on one background thread, from where each is
//! being heard onwards, a stretch at a time, and kept on disk once whole.
//!
//! The reader says which songs it wants, most wanted first (the one heard now, then those
//! after it) and from where (`want`); the thread works on the first that isn't done, ten
//! seconds of it at first, so the path ahead fills in within a moment, then half a minute at a
//! time, and to the start once it has reached the end. A seek far ahead starts it again from
//! there. A song streamed from a server is read from its download as it arrives.

use super::analysis::{self, hop_at, Decoder, Timeline, MARGIN};
use crate::audio::Source;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A song as far as it is known, shared with the thread working it out.
pub type Song = Arc<Mutex<Timeline>>;

/// Seconds worked out first, from where the song is heard, and then at a time.
const FIRST: f32 = 10.0;
const THEN: f32 = 30.0;
/// The most kept on disk.
const DISK: u64 = 64 << 20;

struct Job {
    key: u64,
    source: Source,
    /// Where it is heard (or will start), seconds.
    at: f64,
    song: Song,
    wanted: bool,
    /// Nothing to do until then (a download not started yet, a failure).
    later: Option<Instant>,
    done: bool,
}

struct Shared {
    jobs: Mutex<Vec<Job>>,
    cv: Condvar,
    dir: PathBuf,
}

pub struct Library {
    shared: Arc<Shared>,
}

/// Which song `source` is, for the disk: the file and its size and age, or the server's copy.
pub fn key(source: &Source) -> u64 {
    let id = match source {
        Source::File(p) => {
            let m = std::fs::metadata(p).ok();
            let age = m.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            format!("file:{}:{}:{age}", p.display(), m.map_or(0, |m| m.len()))
        }
        Source::Http { cache, .. } => format!("http:{}", cache.display()),
    };
    // FNV-1a.
    id.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

impl Library {
    /// Kept in `dir`.
    pub fn new(dir: PathBuf) -> Library {
        let shared = Arc::new(Shared { jobs: Mutex::new(Vec::new()), cv: Condvar::new(), dir });
        let s = shared.clone();
        std::thread::Builder::new()
            .name("medu-orbits-songs".into())
            .spawn(move || {
                // Behind everything that plays.
                #[cfg(target_os = "linux")]
                unsafe {
                    libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, 10);
                }
                work(&s)
            })
            .expect("orbits songs thread");
        Library { shared }
    }

    /// These songs, most wanted first, each from `at` seconds. The rest are let be.
    pub fn want(&self, wanted: &[(Source, f64)]) {
        let mut jobs = self.shared.jobs.lock().unwrap();
        let mut changed = false;
        for j in jobs.iter_mut() {
            if j.wanted && !wanted.iter().any(|(s, _)| *s == j.source) {
                j.wanted = false;
                changed = true;
            }
        }
        let mut order = Vec::with_capacity(wanted.len());
        for (source, at) in wanted {
            let i = match jobs.iter().position(|j| j.source == *source) {
                Some(i) => i,
                None => {
                    changed = true;
                    jobs.push(Job { key: key(source), source: source.clone(), at: *at, song: Arc::new(Mutex::new(Timeline::new(analysis::HOP))), wanted: true, later: None, done: false });
                    jobs.len() - 1
                }
            };
            let j = &mut jobs[i];
            if !j.wanted || (j.at - at).abs() > 1.0 {
                changed = true;
            }
            j.wanted = true;
            j.at = *at;
            order.push(j.key);
        }
        // Most wanted first; then the rest, of which only a few are kept.
        jobs.sort_by_key(|j| order.iter().position(|k| *k == j.key).unwrap_or(usize::MAX));
        jobs.truncate(wanted.len().max(8));
        drop(jobs);
        if changed {
            self.shared.cv.notify_all();
        }
    }

    /// What is known of `source`, if it is wanted.
    pub fn song(&self, source: &Source) -> Option<Song> {
        self.shared.jobs.lock().unwrap().iter().find(|j| j.source == *source).map(|j| j.song.clone())
    }
}

/// Where one song's decoding has got to.
struct Cursor {
    key: u64,
    dec: Decoder,
    hop_n: usize,
    /// Samples from frame `first` on.
    buf: Vec<f32>,
    first: usize,
    /// The next frame to work out.
    next: usize,
    ended: bool,
}

fn work(shared: &Shared) {
    let mut cursor: Option<Cursor> = None;
    loop {
        // The most wanted song not done.
        let picked = {
            let jobs = shared.jobs.lock().unwrap();
            let now = Instant::now();
            let found = jobs.iter().position(|j| j.wanted && !j.done && j.later.is_none_or(|t| t <= now));
            match found {
                Some(i) => Some((jobs[i].key, jobs[i].source.clone(), jobs[i].at, jobs[i].song.clone())),
                None => {
                    let soonest = jobs.iter().filter(|j| j.wanted && !j.done).filter_map(|j| j.later).min();
                    let wait = soonest.map_or(Duration::from_secs(5), |t| t.saturating_duration_since(now).max(Duration::from_millis(50)));
                    let _ = shared.cv.wait_timeout(jobs, wait);
                    None
                }
            }
        };
        let Some((key, source, at, song)) = picked else { continue };
        // A decoder that panics on a strange file costs that song, not the thread.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| step(shared, &mut cursor, key, &source, at, &song)))
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the decoder gave up on this file")));
        let mut jobs = shared.jobs.lock().unwrap();
        if let Some(j) = jobs.iter_mut().find(|j| j.key == key) {
            match result {
                Ok(Step::More) => {}
                Ok(Step::Done) => {
                    j.done = true;
                    cursor = None;
                }
                Ok(Step::NotYet) => j.later = Some(Instant::now() + Duration::from_millis(300)),
                Err(e) => {
                    eprintln!("Orbits: can't work out the song ahead ({e})");
                    j.later = Some(Instant::now() + Duration::from_secs(60));
                    cursor = None;
                    // The song's lock may have been held when it gave up.
                    if j.song.is_poisoned() {
                        j.song.clear_poison();
                    }
                }
            }
        }
    }
}

enum Step {
    More,
    Done,
    /// Its file isn't there yet.
    NotYet,
}

/// One stretch of the song.
fn step(shared: &Shared, cursor: &mut Option<Cursor>, key: u64, source: &Source, at: f64, song: &Song) -> anyhow::Result<Step> {
    let path = shared.dir.join(format!("{key:016x}.motl"));
    if cursor.as_ref().is_none_or(|c| c.key != key) {
        *cursor = None;
        if song.lock().unwrap().frames.is_empty() {
            if let Some(mut tl) = std::fs::read(&path).ok().and_then(|b| Timeline::from_bytes(&b)) {
                tl.form = Some(std::sync::Arc::new(super::form::Form::of(&tl)));
                *song.lock().unwrap() = tl;
                return Ok(Step::Done);
            }
        }
        let Some(media) = open(source)? else { return Ok(Step::NotYet) };
        let dec = Decoder::new(media)?;
        let (hop_n, hop) = hop_at(dec.rate);
        {
            let mut tl = song.lock().unwrap();
            if tl.frames.is_empty() || tl.hop != hop {
                *tl = Timeline::new(hop);
            }
        }
        *cursor = Some(Cursor { key, dec, hop_n, buf: Vec::new(), first: 0, next: usize::MAX, ended: false });
    }
    let c = cursor.as_mut().unwrap();
    let (hop_n, rate) = (c.hop_n, c.dec.rate);
    let hop = hop_n as f64 / rate as f64;
    let margin = (MARGIN as f64 / hop) as usize;
    let (start, known_after, first_chunk) = {
        let tl = song.lock().unwrap();
        let from = (at.max(0.0) / hop) as usize;
        let Some(start) = tl.first_unknown(from) else {
            let bytes = whole(&tl);
            drop(tl);
            save(shared, &path, bytes);
            return Ok(Step::Done);
        };
        let known_after = tl.known.iter().skip(start).position(|k| *k).map(|i| start + i);
        // Nothing known near where it is heard: a short stretch first.
        let near = tl.known.get(from).copied().unwrap_or(false);
        (start, known_after, !near)
    };
    if c.next != start {
        // Somewhere else: go there, with context before it.
        let from = start.saturating_sub(margin);
        let at_sample = c.dec.seek(from as f64 * hop)? as usize;
        let first = at_sample.div_ceil(hop_n);
        c.buf.clear();
        c.first = first;
        c.next = start.max(first);
        c.ended = false;
        // Up to the grid.
        let skip = first * hop_n - at_sample;
        if skip > 0 {
            let mut dropped = Vec::new();
            if !c.dec.read(&mut dropped, skip)? {
                c.ended = true;
            }
            c.buf.extend_from_slice(&dropped[skip.min(dropped.len())..]);
        }
    }
    let chunk = ((if first_chunk { FIRST } else { THEN }) as f64 / hop) as usize;
    let mut to = c.next + chunk;
    if let Some(k) = known_after {
        to = to.min(k.max(c.next + 1));
    }
    // Decode up to the stretch's end and its context after.
    let need = (to + margin).saturating_sub(c.first) * hop_n;
    if !c.ended && c.buf.len() < need {
        let more = need - c.buf.len();
        if !c.dec.read(&mut c.buf, more)? {
            c.ended = true;
        }
    }
    let have = c.first + c.buf.len() / hop_n;
    let to = to.min(have);
    if to > c.next {
        let frames = analysis::analyse_span(&c.buf[..(have - c.first) * hop_n], rate, c.first, c.next, to);
        song.lock().unwrap().put(c.next, &frames);
    }
    if c.ended && to >= have {
        song.lock().unwrap().end_at(have);
    }
    if to > c.next || c.ended {
        shape_up(song);
    }
    // Keep the context for the next stretch.
    let keep = to.saturating_sub(margin).max(c.first);
    c.buf.drain(..((keep - c.first) * hop_n).min(c.buf.len()));
    c.first = keep;
    c.next = to;
    if c.ended && to >= have {
        // The rest is before it: start again from there next time.
        c.next = usize::MAX;
    }
    let tl = song.lock().unwrap();
    if tl.complete() {
        let bytes = whole(&tl);
        drop(tl);
        save(shared, &path, bytes);
        return Ok(Step::Done);
    }
    Ok(Step::More)
}

/// Work out the song's form again from all that is known of it (the picture keeps reading it
/// meanwhile: it is only locked to copy it and to put the form in).
fn shape_up(song: &Song) {
    let tl = {
        let tl = song.lock().unwrap();
        Timeline { hop: tl.hop, frames: tl.frames.clone(), known: tl.known.clone(), ended: tl.ended, form: None }
    };
    let form = std::sync::Arc::new(super::form::Form::of(&tl));
    song.lock().unwrap().form = Some(form);
}

/// A whole song as it is kept on disk (None if it isn't whole). Only this is done with the
/// song locked: the picture reads it every frame, so the disk is written after.
fn whole(tl: &Timeline) -> Option<Vec<u8>> {
    (tl.complete() && !tl.frames.is_empty()).then(|| tl.to_bytes())
}

/// Keep a whole song, and keep the folder to its size (the oldest go).
fn save(shared: &Shared, path: &Path, bytes: Option<Vec<u8>>) {
    let Some(bytes) = bytes else { return };
    let _ = std::fs::create_dir_all(&shared.dir);
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
    let Ok(entries) = std::fs::read_dir(&shared.dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, p) in files {
        if total <= DISK {
            break;
        }
        let _ = std::fs::remove_file(p);
        total -= len;
    }
}

/// The song's file: on disk, or a server's copy, whole or still arriving. None: not yet.
fn open(source: &Source) -> anyhow::Result<Option<Box<dyn symphonia::core::io::MediaSource>>> {
    match source {
        Source::File(p) => Ok(Some(Box::new(std::fs::File::open(p)?))),
        Source::Http { cache, .. } => {
            if cache.exists() {
                return Ok(Some(Box::new(std::fs::File::open(cache)?)));
            }
            Ok(downloading(cache).map(|part| Box::new(Arriving { file: part.1, cache: cache.clone(), part: part.0, stalled: None }) as _))
        }
    }
}

/// The download under way into `cache` (`stream.rs` names it `<stem>.<pid>-<n>.part`).
fn downloading(cache: &Path) -> Option<(PathBuf, std::fs::File)> {
    let dir = cache.parent()?;
    let stem = cache.file_stem()?.to_string_lossy().into_owned();
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with(&format!("{stem}.")) && name.ends_with(".part") {
            let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
            if newest.as_ref().is_none_or(|n| t > n.0) {
                newest = Some((t, e.path()));
            }
        }
    }
    let path = newest?.1;
    let file = std::fs::File::open(&path).ok()?;
    Some((path, file))
}

/// A file still being downloaded: reading past what has arrived waits for more, until the
/// download is done (it becomes `cache`) or stops.
struct Arriving {
    file: std::fs::File,
    cache: PathBuf,
    part: PathBuf,
    stalled: Option<Instant>,
}

impl Read for Arriving {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.file.read(buf)?;
            if n > 0 || buf.is_empty() {
                self.stalled = None;
                return Ok(n);
            }
            // Finished (renamed to the cache), or given up (the part is gone): the end.
            if self.cache.exists() || !self.part.exists() {
                let n = self.file.read(buf)?;
                return Ok(n);
            }
            let since = *self.stalled.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_secs(30) {
                return Ok(0);
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

impl Seek for Arriving {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(pos)
    }
}

impl symphonia::core::io::MediaSource for Arriving {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_song_is_known_by_its_file_or_its_server_copy() {
        let a = Source::Http { url: "u1".into(), auth: "x".into(), cache: "/c/1.flac".into() };
        let b = Source::Http { url: "u2".into(), auth: "y".into(), cache: "/c/1.flac".into() };
        let c = Source::Http { url: "u1".into(), auth: "x".into(), cache: "/c/2.flac".into() };
        assert_eq!(key(&a), key(&b), "the same copy, whatever the address");
        assert_ne!(key(&a), key(&c));
        assert_ne!(key(&Source::File("/x".into())), key(&Source::File("/y".into())));
    }

    /// A WAV of `secs` seconds with a kick every half second, written to `path`.
    fn wav(path: &Path, secs: f32, rate: u32) {
        let n = (secs * rate as f32) as usize;
        let mut s = vec![0i16; n];
        for k in 1..(secs * 2.0) as usize {
            let start = (k as f32 * 0.5 * rate as f32) as usize;
            let mut phase = 0.0f32;
            for i in 0..(0.2 * rate as f32) as usize {
                let t = i as f32 / rate as f32;
                phase += 2.0 * std::f32::consts::PI * (50.0 + 60.0 * (-t * 30.0).exp()) / rate as f32;
                if start + i < n {
                    s[start + i] = (0.8 * phase.sin() * (-t * 18.0).exp() * 32767.0) as i16;
                }
            }
        }
        let mut b = Vec::new();
        let data = (n * 2) as u32;
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data.to_le_bytes());
        for x in s {
            b.extend_from_slice(&x.to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }

    fn kicks(tl: &Timeline) -> Vec<f32> {
        tl.frames.iter().enumerate().filter(|(i, f)| tl.known[*i] && f.hits[analysis::KICK] > 0).map(|(i, _)| i as f32 * tl.hop).collect()
    }

    #[test]
    fn the_path_ahead_is_ready_first_then_the_rest_then_it_is_kept() {
        let dir = std::env::temp_dir().join(format!("medu-orbits-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("song.wav");
        wav(&file, 60.0, 44_100);
        let lib = Library::new(dir.join("cache"));
        let source = Source::File(file.clone());
        let started = Instant::now();
        lib.want(&[(source.clone(), 30.0)]);
        let song = lib.song(&source).unwrap();
        // The next ten seconds from where it is heard, soon.
        let ahead = loop {
            if song.lock().unwrap().at(39.0).is_some() {
                break started.elapsed();
            }
            assert!(started.elapsed() < Duration::from_secs(5), "nothing worked out");
            std::thread::sleep(Duration::from_millis(2));
        };
        let whole = loop {
            if song.lock().unwrap().complete() {
                break started.elapsed();
            }
            assert!(started.elapsed() < Duration::from_secs(20), "never finished");
            std::thread::sleep(Duration::from_millis(5));
        };
        eprintln!("10 s ahead ready in {:.0} ms; the whole minute in {:.0} ms", ahead.as_secs_f64() * 1000.0, whole.as_secs_f64() * 1000.0);
        let tl = song.lock().unwrap().clone();
        let wanted: Vec<f32> = (1..120).map(|k| k as f32 * 0.5).collect();
        let found = kicks(&tl);
        assert_eq!(found.len(), wanted.len(), "{found:?}");
        assert!(found.iter().zip(&wanted).all(|(f, w)| (f - w).abs() <= 0.03), "{found:?}");
        assert!((tl.duration() - 60.0).abs() < 0.05);
        // Kept: another library reads it back at once.
        let t = Instant::now();
        while !std::fs::read_dir(dir.join("cache")).is_ok_and(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "motl"))) {
            assert!(t.elapsed() < Duration::from_secs(2), "never kept");
            std::thread::sleep(Duration::from_millis(1));
        }
        let again = Library::new(dir.join("cache"));
        again.want(&[(source.clone(), 0.0)]);
        let s2 = again.song(&source).unwrap();
        let t = Instant::now();
        while !s2.lock().unwrap().complete() {
            assert!(t.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(1));
        }
        // The same song, and its form worked out (again) from it.
        let back = s2.lock().unwrap().clone();
        assert_eq!((&back.frames, &back.known, back.ended, back.hop), (&tl.frames, &tl.known, tl.ended, tl.hop));
        let whole = super::super::form::Form::of(&tl);
        while s2.lock().unwrap().form.as_deref() != Some(&whole) {
            assert!(t.elapsed() < Duration::from_secs(2), "its form is never worked out");
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A real song's times: `MEDU_ORBITS_SONG=file cargo test --release real_song_times --
    /// --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_song_times() {
        let file = PathBuf::from(std::env::var_os("MEDU_ORBITS_SONG").expect("MEDU_ORBITS_SONG"));
        let t = Instant::now();
        let mut dec = Decoder::new(Box::new(std::fs::File::open(&file).unwrap())).unwrap();
        let mut s = Vec::new();
        while dec.read(&mut s, 1 << 20).unwrap() {}
        let decoded = t.elapsed();
        let tl = analysis::analyse(&s, dec.rate);
        eprintln!(
            "{:.0} s of song: decoded in {:.0} ms, analysed in {:.0} ms; {} kicks, {} snares, {} hats, {} section changes",
            tl.duration(),
            decoded.as_secs_f64() * 1000.0,
            (t.elapsed() - decoded).as_secs_f64() * 1000.0,
            tl.frames.iter().filter(|f| f.hits[analysis::KICK] > 0).count(),
            tl.frames.iter().filter(|f| f.hits[analysis::SNARE] > 0).count(),
            tl.frames.iter().filter(|f| f.hits[analysis::HAT] > 0).count(),
            tl.frames.iter().filter(|f| f.boundary > 0).count(),
        );
        let t = Instant::now();
        let mut dec = Decoder::new(Box::new(std::fs::File::open(PathBuf::from(std::env::var_os("MEDU_ORBITS_SONG").unwrap())).unwrap())).unwrap();
        let opened = t.elapsed();
        let landed = dec.seek(tl.duration() / 3.0).unwrap();
        eprintln!("opened in {:.0} ms, sought a third in in {:.0} ms (landed {:.2} s off)", opened.as_secs_f64() * 1000.0, (t.elapsed() - opened).as_secs_f64() * 1000.0, landed as f64 / dec.rate as f64 - tl.duration() / 3.0);
        let dir = std::env::temp_dir().join(format!("medu-orbits-real-{}", std::process::id()));
        let lib = Library::new(dir.clone());
        let source = Source::File(file);
        let started = Instant::now();
        let at = tl.duration() / 3.0;
        lib.want(&[(source.clone(), at)]);
        let song = lib.song(&source).unwrap();
        while song.lock().unwrap().at(at + 9.9).is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let ahead = started.elapsed();
        while !song.lock().unwrap().complete() {
            std::thread::sleep(Duration::from_millis(2));
        }
        eprintln!("From a third of the way in: 10 s ahead ready in {:.0} ms, all of it in {:.0} ms", ahead.as_secs_f64() * 1000.0, started.elapsed().as_secs_f64() * 1000.0);
        let _ = std::fs::remove_dir_all(dir);
    }
}
