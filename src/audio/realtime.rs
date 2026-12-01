//! Real-time scheduling for the sound card callback thread.
//!
//! When the CPU is saturated, a normal-priority callback thread misses its
//! deadline and the device plays a gap (an audible crack). Desktop Linux grants
//! unprivileged apps real-time priority through rtkit, the same way PipeWire and
//! browsers do; failing that we fall back to a high nice level.
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};
use std::time::{Duration, Instant};

const RTKIT: &str = "org.freedesktop.RealtimeKit1";
const RTKIT_PATH: &str = "/org/freedesktop/RealtimeKit1";
/// Inside a Flatpak the system bus is out of reach; the Realtime portal offers the same
/// calls on the session bus and maps the sandbox's process and thread ids for rtkit.
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_REALTIME: &str = "org.freedesktop.portal.Realtime";

/// rtkit, or the Realtime portal standing in for it.
struct Rtkit {
    bus: zbus::blocking::Connection,
    service: &'static str,
    path: &'static str,
    interface: &'static str,
}

impl Rtkit {
    fn connect() -> Result<Self, String> {
        if std::path::Path::new("/.flatpak-info").exists() {
            let bus = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
            return Ok(Self { bus, service: PORTAL, path: PORTAL_PATH, interface: PORTAL_REALTIME });
        }
        let bus = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
        Ok(Self { bus, service: RTKIT, path: RTKIT_PATH, interface: RTKIT })
    }

    fn call<B: serde::Serialize + zbus::zvariant::DynamicType>(&self, method: &str, body: &B) -> Result<(), String> {
        self.bus
            .call_method(Some(self.service), self.path, Some(self.interface), method, body)
            .map(drop)
            .map_err(|e| e.to_string())
    }

    fn property(&self, name: &str) -> Option<i64> {
        let reply = self
            .bus
            .call_method(Some(self.service), self.path, Some("org.freedesktop.DBus.Properties"), "Get", &(self.interface, name))
            .ok()?;
        let value: zbus::zvariant::OwnedValue = reply.body().deserialize().ok()?;
        i64::try_from(&value).ok().or_else(|| i32::try_from(&value).ok().map(i64::from))
    }
}
/// rtkit only serves processes that cap how long a real-time thread may run
/// without sleeping. The callback sleeps every few milliseconds.
const RT_TIME_LIMIT_US: u64 = 200_000;
const WANTED_PRIORITY: i32 = 10;
const FALLBACK_NICE: i32 = -15;

/// Learns the callback thread's id on its first call and promotes it from a
/// helper thread, so the audio callback itself never blocks on D-Bus.
#[derive(Clone, Default)]
pub struct Promoter {
    tid: Arc<AtomicI64>,
}

impl Promoter {
    /// Call at the top of every audio callback; costs one atomic load after the first call.
    #[inline]
    pub fn mark(&self) {
        if self.tid.load(Ordering::Relaxed) == 0 {
            // SAFETY: gettid has no preconditions.
            let tid = unsafe { libc::gettid() } as i64;
            self.tid.store(tid, Ordering::Release);
        }
    }

    /// Promote the callback thread once it has run.
    pub fn spawn(&self) {
        // Escape hatch, and lets the stress test measure the difference.
        if std::env::var_os("MEDU_AUDIO_NO_RT").is_some() {
            return;
        }
        let tid = self.tid.clone();
        let _ = std::thread::Builder::new().name("audio-rt".into()).spawn(move || {
            let start = Instant::now();
            let tid = loop {
                let tid = tid.load(Ordering::Acquire);
                if tid != 0 {
                    break tid;
                }
                if start.elapsed() > Duration::from_secs(10) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            if let Err(error) = promote(tid as u64, WANTED_PRIORITY) {
                eprintln!("audio: could not raise output thread priority: {error}");
            }
            // PipeWire's ALSA plugin feeds the sound server from its own thread in
            // our process, once per graph cycle (as short as ~5 ms). PipeWire should
            // make it real-time itself but does not always manage to; when it stays
            // at normal priority a busy CPU makes it miss cycles, which is the crack.
            for (tid, name) in own_threads() {
                if name.starts_with("data-loop") {
                    if let Err(error) = promote(tid, SERVER_PRIORITY) {
                        eprintln!("audio: could not raise {name} priority: {error}");
                    }
                }
            }
        });
    }
}

/// Raise the calling thread from a helper thread (the caller never waits on D-Bus).
///
/// `realtime` threads must sleep at least every few milliseconds: the kernel kills a
/// real-time thread that runs 200 ms without blocking (RLIMIT_RTTIME). Threads that can
/// burn CPU in bursts (decoding ahead, downloads) take the top normal priority instead.
pub fn promote_current(name: &'static str, realtime: bool) {
    if std::env::var_os("MEDU_AUDIO_NO_RT").is_some() {
        return;
    }
    // SAFETY: gettid has no preconditions.
    let tid = unsafe { libc::gettid() } as u64;
    let _ = std::thread::Builder::new().name("audio-rt".into()).spawn(move || {
        let result = if realtime { promote(tid, WANTED_PRIORITY) } else { high_priority(tid) };
        if let Err(error) = result {
            eprintln!("audio: could not raise {name} priority: {error}");
        }
    });
}

fn high_priority(tid: u64) -> Result<(), String> {
    let rtkit = Rtkit::connect()?;
    let min = rtkit.property("MinNiceLevel").unwrap_or(FALLBACK_NICE as i64) as i32;
    rtkit.call("MakeThreadHighPriorityWithPID", &(std::process::id() as u64, tid, FALLBACK_NICE.max(min)))
}

/// The sound server's deadline is the tightest, so its thread outranks ours.
const SERVER_PRIORITY: i32 = 15;

fn own_threads() -> Vec<(u64, String)> {
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else { return Vec::new() };
    tasks
        .flatten()
        .filter_map(|task| {
            let tid = task.file_name().to_str()?.parse().ok()?;
            let name = std::fs::read_to_string(task.path().join("comm")).ok()?;
            Some((tid, name.trim().to_string()))
        })
        .collect()
}

fn promote(tid: u64, priority: i32) -> Result<(), String> {
    let rtkit = Rtkit::connect()?;
    let pid = std::process::id() as u64;
    let realtime = limit_rt_time().and_then(|()| {
        let max = rtkit.property("MaxRealtimePriority").unwrap_or(WANTED_PRIORITY as i64) as u32;
        rtkit.call("MakeThreadRealtimeWithPID", &(pid, tid, (priority as u32).min(max)))
    });
    match realtime {
        Ok(()) => Ok(()),
        Err(rt_error) => {
            let min = rtkit.property("MinNiceLevel").unwrap_or(FALLBACK_NICE as i64) as i32;
            rtkit
                .call("MakeThreadHighPriorityWithPID", &(pid, tid, FALLBACK_NICE.max(min)))
                .map_err(|e| format!("real-time: {rt_error}; high priority: {e}"))
        }
    }
}

fn limit_rt_time() -> Result<(), String> {
    let mut current = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: plain syscalls on a valid, owned rlimit struct.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_RTTIME, &mut current) != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let cap = RT_TIME_LIMIT_US.min(current.rlim_max as u64) as libc::rlim_t;
        if current.rlim_cur != libc::RLIM_INFINITY && current.rlim_cur as u64 <= cap as u64 && current.rlim_max as u64 <= cap as u64 {
            return Ok(());
        }
        let limit = libc::rlimit { rlim_cur: cap, rlim_max: cap };
        if libc::setrlimit(libc::RLIMIT_RTTIME, &limit) != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a desktop session with rtkit: `cargo test -- --ignored realtime`.
    #[test]
    #[ignore]
    fn rtkit_promotes_the_marked_thread() {
        let promoter = Promoter::default();
        let marked = promoter.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let audio = std::thread::spawn(move || {
            marked.mark();
            // Stand in for the callback thread until the helper has promoted us.
            done_rx.recv().unwrap();
            // SAFETY: querying our own scheduling parameters.
            unsafe { (libc::sched_getscheduler(0), libc::getpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t)) }
        });
        while promoter.tid.load(Ordering::Acquire) == 0 {
            std::thread::yield_now();
        }
        promote(promoter.tid.load(Ordering::Acquire) as u64, WANTED_PRIORITY).unwrap();
        done_tx.send(()).unwrap();
        let (policy, nice) = audio.join().unwrap();
        // rtkit always adds SCHED_RESET_ON_FORK.
        let policy = policy & !libc::SCHED_RESET_ON_FORK;
        assert!(policy == libc::SCHED_RR || policy == libc::SCHED_FIFO || nice < 0, "policy {policy}, nice {nice}");
        println!("policy {policy} (RR={}), nice {nice}", libc::SCHED_RR);
    }
}
