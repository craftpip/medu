//! What the macOS capture helper (macos.swift) reports, and what to tell the listener.
//!
//! The helper checks the Screen & System Audio Recording permission before it starts, and
//! writes one line first: `READY`, `DENIED` (no permission), `RESTART` (permission is on but
//! ScreenCaptureKit still refuses: macOS applies it only after MĒDU restarts) or
//! `ERROR <code>\t<domain>\t<message>`. Plain logic, so it is tested on every platform.

/// System Settings → Privacy & Security → Screen & System Audio Recording.
pub const SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// ScreenCaptureKit's error domain and the codes worth their own words (SCStreamError.Code).
const SC_DOMAIN: &str = "com.apple.ScreenCaptureKit.SCStreamErrorDomain";
const USER_DECLINED: i64 = -3801;
const CONNECTION_INVALID: i64 = -3804;
const CONNECTION_INTERRUPTED: i64 = -3805;
const NO_WINDOW_LIST: i64 = -3813;
const NO_DISPLAY_LIST: i64 = -3814;
const NO_CAPTURE_SOURCE: i64 = -3815;
const USER_STOPPED: i64 = -3817;
const AUDIO_FAILED: i64 = -3818;

/// Why capture didn't start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Screen & System Audio Recording is off for MĒDU.
    Denied,
    /// It is on, but this run of MĒDU can't use it yet.
    NeedsRestart,
    /// No display to capture from (none connected, or the Mac is locked or asleep).
    NoDisplay,
    /// Stopped from macOS's own controls (the menu bar's recording indicator).
    Stopped,
    /// Anything else, in plain words.
    Failed(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&advice(self, false).message)
    }
}

impl std::error::Error for Problem {}

/// The helper's first line: `Ok` when it is capturing.
pub fn parse_reply(line: &str) -> Result<(), Problem> {
    let line = line.trim_end_matches(['\n', '\r']);
    match line {
        "READY" => Ok(()),
        "DENIED" => Err(Problem::Denied),
        "RESTART" => Err(Problem::NeedsRestart),
        "" => Err(Problem::Failed("The part of MĒDU that captures sound stopped before it started. Try again.".into())),
        _ => {
            let Some(rest) = line.strip_prefix("ERROR ") else {
                return Err(Problem::Failed("macOS couldn't start capturing this Mac's sound. Try again.".into()));
            };
            let mut parts = rest.splitn(3, '\t');
            let code = parts.next().and_then(|c| c.trim().parse::<i64>().ok()).unwrap_or(0);
            let domain = parts.next().unwrap_or("");
            Err(plain_error(code, domain))
        }
    }
}

/// A ScreenCaptureKit (or helper) error in plain words.
pub fn plain_error(code: i64, domain: &str) -> Problem {
    if domain == SC_DOMAIN {
        return match code {
            USER_DECLINED => Problem::Denied,
            NO_DISPLAY_LIST | NO_WINDOW_LIST | NO_CAPTURE_SOURCE => Problem::NoDisplay,
            USER_STOPPED => Problem::Stopped,
            CONNECTION_INVALID | CONNECTION_INTERRUPTED => Problem::Failed("The connection to macOS's screen and audio capture was interrupted. Try again.".into()),
            AUDIO_FAILED => Problem::Failed("macOS couldn't start capturing sound. Try again.".into()),
            _ => Problem::Failed(format!("macOS couldn't start capturing this Mac's sound (error {code}). Try again; if it keeps happening, reopen MĒDU.")),
        };
    }
    // The helper's own: no display to capture from.
    if domain == "Medu Echo" && code == 1 {
        return Problem::NoDisplay;
    }
    Problem::Failed(format!("macOS couldn't start capturing this Mac's sound (error {code}). Try again; if it keeps happening, reopen MĒDU."))
}

/// What the Echo setup panel offers next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open System Settings, then reopen MĒDU (Try Again stays).
    OpenSettings,
    /// Reopen MĒDU.
    Restart,
    TryAgain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advice {
    /// For the Echo setup panel.
    pub message: String,
    /// One line, for a toast.
    pub toast: String,
    pub action: Action,
}

/// What to say about `problem`. `opened_settings`: the listener went to System Settings from
/// the panel during this run, so a permission still off here has most likely been turned on
/// there and only waits for MĒDU to restart.
pub fn advice(problem: &Problem, opened_settings: bool) -> Advice {
    let restart = || Advice {
        message: "If you turned on MĒDU in System Settings, reopen MĒDU to finish: macOS applies Screen & System Audio Recording only after MĒDU restarts.".into(),
        toast: "Reopen MĒDU to finish turning on Echo".into(),
        action: Action::Restart,
    };
    match problem {
        Problem::Denied if opened_settings => restart(),
        Problem::Denied => Advice {
            message: "MĒDU needs Screen & System Audio Recording to send this Mac's sound with Echo. Turn on MĒDU in System Settings, then reopen MĒDU.".into(),
            toast: "Echo needs Screen & System Audio Recording".into(),
            action: Action::OpenSettings,
        },
        Problem::NeedsRestart => Advice {
            message: "Screen & System Audio Recording is on for MĒDU, but macOS applies it only after MĒDU restarts. Reopen MĒDU to finish.".into(),
            ..restart()
        },
        Problem::NoDisplay => Advice {
            message: "Echo captures this Mac's sound through its display. Wake the Mac and unlock it (a display must be connected), then try again.".into(),
            toast: "Wake and unlock this Mac, then try Echo again".into(),
            action: Action::TryAgain,
        },
        Problem::Stopped => Advice {
            message: "Capturing this Mac's sound was stopped from macOS's controls. Try again to start it.".into(),
            toast: "Echo was stopped by macOS".into(),
            action: Action::TryAgain,
        },
        Problem::Failed(why) => Advice { message: why.clone(), toast: "Echo couldn't capture this Mac's sound".into(), action: Action::TryAgain },
    }
}

/// The app bundle (…/MĒDU.app) MĒDU runs from, for reopening it.
pub fn bundle_of(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_app = bundle.extension().is_some_and(|e| e == "app");
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app).then(|| bundle.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helper_s_first_line_says_what_happened() {
        assert_eq!(parse_reply("READY\n"), Ok(()));
        assert_eq!(parse_reply("DENIED\n"), Err(Problem::Denied));
        assert_eq!(parse_reply("RESTART\n"), Err(Problem::NeedsRestart));
        assert_eq!(parse_reply(&format!("ERROR -3801\t{SC_DOMAIN}\tThe user declined TCCs\n")), Err(Problem::Denied));
        assert_eq!(parse_reply(&format!("ERROR -3814\t{SC_DOMAIN}\tNo displays\n")), Err(Problem::NoDisplay));
        assert_eq!(parse_reply(&format!("ERROR -3817\t{SC_DOMAIN}\tStopped\n")), Err(Problem::Stopped));
        assert_eq!(parse_reply("ERROR 1\tMedu Echo\tNo display available for system audio capture\n"), Err(Problem::NoDisplay));
        // Nothing at all: the helper died; junk: still a plain failure.
        assert!(matches!(parse_reply(""), Err(Problem::Failed(_))));
        assert!(matches!(parse_reply("Something odd"), Err(Problem::Failed(_))));
    }

    #[test]
    fn raw_errors_never_reach_the_listener() {
        for (code, domain, raw) in [(-3805, SC_DOMAIN, "SCStreamErrorDomain error -3805"), (-3899, SC_DOMAIN, "Internal"), (-50, "NSOSStatusErrorDomain", "paramErr")] {
            let Err(Problem::Failed(text)) = parse_reply(&format!("ERROR {code}\t{domain}\t{raw}")) else { panic!("{code}") };
            assert!(!text.contains(raw) && !text.contains("Domain"), "{text}");
            assert!(text.contains("Try again"), "{text}");
        }
    }

    #[test]
    fn each_problem_gets_its_message_and_next_step() {
        let denied = advice(&Problem::Denied, false);
        assert_eq!(denied.action, Action::OpenSettings);
        assert_eq!(denied.message, "MĒDU needs Screen & System Audio Recording to send this Mac's sound with Echo. Turn on MĒDU in System Settings, then reopen MĒDU.");
        // Back from System Settings and still off for this run: it needs a restart.
        let after = advice(&Problem::Denied, true);
        assert_eq!(after.action, Action::Restart);
        assert!(after.message.contains("reopen MĒDU to finish"));
        let restart = advice(&Problem::NeedsRestart, false);
        assert_eq!(restart.action, Action::Restart);
        assert!(restart.message.contains("Reopen MĒDU to finish"));
        assert_eq!(advice(&Problem::NoDisplay, true).action, Action::TryAgain);
        assert_eq!(advice(&Problem::Stopped, false).action, Action::TryAgain);
        assert_eq!(advice(&Problem::Failed("x".into()), false).message, "x");
        assert!(advice(&Problem::Denied, false).toast.len() < 60);
    }

    #[test]
    fn reopening_finds_the_app_bundle() {
        use std::path::Path;
        assert_eq!(bundle_of(Path::new("/Applications/MĒDU.app/Contents/MacOS/medu")).as_deref(), Some(Path::new("/Applications/MĒDU.app")));
        assert_eq!(bundle_of(Path::new("/Users/me/medu/target/release/medu")), None);
        assert_eq!(bundle_of(Path::new("/medu")), None);
    }
}
