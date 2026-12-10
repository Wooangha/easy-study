//! In-app updates of the native app without its UI (DESIGN §24): the Tauri shell's update.rs and what
//! tauri-plugin-updater 2.12 did for it — read latest.json, pick this copy's file, download it, verify it, install it —
//! with the same endpoint, latest.json keys, asset names, signatures and temp folder names, so the release that switches
//! apps is installed by the Tauri app's updater, and the releases after it by this crate.
//! - Only a file this copy fetched itself is installed: minisign-verified with the public key the app compiles in
//!   (tauri.conf.json's `pubkey`), bound to latest.json's version (the trusted comment's `version:`, the plugin's
//!   requireSignedVersion), newer than this build, and signed for this platform's file (`file:`).
//! - The download streams to a file of its own next to where it is installed (never into memory), and is verified
//!   before anything is replaced; an install that fails puts the old app back.
//! - deb, rpm and Arch installs and development builds only check (through the AppImage's key) and link to the
//!   release page.
//! - Errors are a fixed `Problem` (the app shows its own text for each); `Error::detail` (paths, user names) is for the
//!   log only.
//!
//! Blocking: the app calls it off its UI thread.

pub mod fetch;
pub mod install;
pub mod kind;
pub mod manifest;
pub mod signature;
pub mod staging;

use std::time::Duration;

pub use fetch::{Client, Downloaded, Timeouts, Verify};
pub use kind::{Bundle, Install, Kind, Reason};
pub use manifest::{Checked, Manifest, Update};

/// The one endpoint the app checks (tauri.conf.json `plugins.updater.endpoints`, release-assets.mjs UPDATER_ENDPOINT).
pub const ENDPOINT: &str = "https://github.com/Wooangha/easy-study-releases/releases/latest/download/latest.json";
pub const RELEASES_URL: &str = "https://github.com/Wooangha/easy-study-releases/releases";
/// The app's name in the names of the temp folders and the Windows installer (the Tauri app's package name, which the
/// plugin used): the cleanup finds what the Tauri app left, and the other way round.
pub const APP_NAME: &str = "easy-study";
/// The first automatic check after launch, then one every CHECK_EVERY (wall clock, so a laptop that slept checks when
/// it wakes); a check asked for (settings, menu) at most every MANUAL_EVERY.
pub const FIRST_CHECK: Duration = Duration::from_secs(15);
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
pub const MANUAL_EVERY: Duration = Duration::from_secs(30);
/// latest.json's notes are not signed: plain text, at most this many characters.
pub const NOTES_MAX: usize = 2000;

/// What went wrong, as the app tells it: one fixed text each (update.rs `describe`), never an error's own words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// latest.json has no file for this platform.
    NoFile,
    /// The signature does not verify with the app's key, or was made for another version.
    Signature,
    /// The file is not what this copy installs: another platform's, or not an archive or installer of the app.
    WrongFile,
    /// No answer, an error status, a download that stalled.
    Network,
    /// The app's files could not be replaced: the text depends on the OS (macOS: the administrator's password,
    /// Linux: the AppImage's folder, Windows: the installer).
    Permission,
    /// Windows: the installer could not be written or started.
    Installer,
    /// The download was cancelled (not an error to show).
    Cancelled,
    Other,
}

/// A failure: what to tell (`problem`) and what to log (`detail`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub problem: Problem,
    pub detail: String,
}

impl Error {
    pub fn new(problem: Problem, detail: impl Into<String>) -> Error {
        Error { problem, detail: detail.into() }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.problem, self.detail)
    }
}

impl std::error::Error for Error {}

/// The problem an I/O error stands for (`os`: std::env::consts::OS): permissions are the user's to fix, and on
/// Windows every I/O failure is the installer's (update.rs describe).
pub fn io_problem(err: &std::io::Error, os: &str) -> Problem {
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => Problem::Permission,
        _ if os == "windows" => Problem::Installer,
        _ => Problem::Other,
    }
}

pub(crate) fn io_error(what: &str, err: std::io::Error) -> Error {
    Error::new(io_problem(&err, std::env::consts::OS), format!("{what}: {err}"))
}

pub fn release_url(version: Option<&str>) -> String {
    match version {
        Some(v) => format!("{RELEASES_URL}/tag/v{v}"),
        None => format!("{RELEASES_URL}/latest"),
    }
}

/// latest.json's notes as the app shows them: trimmed, at most NOTES_MAX characters, None when empty.
pub fn plain_notes(notes: &str) -> Option<String> {
    let notes = notes.trim();
    (!notes.is_empty()).then(|| notes.chars().take(NOTES_MAX).collect::<String>().trim_end().to_string())
}

/// Where the update stands (update.rs Phase).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    Latest,
    Available,
    Downloading,
    Downloaded,
    Installing,
    Error,
}

/// Why a check runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// The schedule: failures are silent (the settings show the last one).
    Auto,
    /// Asked for (settings, menu): at most every MANUAL_EVERY.
    Manual,
    /// The first step of an install.
    ForInstall,
}

/// The phase and error after a failed check. `before`: the phase it started from; `held`: a found version is kept
/// (Some(true): downloaded too); `stuck`: the notice of an update that did not take (after_update), which outlives
/// automatic failures.
pub fn after_failure<E: Clone>(how: How, before: Phase, held: Option<bool>, error: E, stuck: Option<E>) -> (Phase, Option<E>) {
    match (held, how) {
        (Some(true), _) => (Phase::Downloaded, None),
        (Some(false), _) => (Phase::Available, None),
        (None, How::Auto) => match (stuck, before) {
            // The notice stays until a check finds something (the download link goes with it).
            (Some(notice), _) => (Phase::Error, Some(notice)),
            // Silent: back to idle.
            (None, Phase::Checking | Phase::Error) => (Phase::Idle, None),
            (None, other) => (other, None),
        },
        (None, _) => (Phase::Error, Some(error)),
    }
}

/// What a launch finds of an install started by the last one (desktop.json `updatedFrom`, written just before the
/// install and cleared at the next launch).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterUpdate {
    None,
    /// The new version runs: a toast.
    Updated { from: String },
    /// Still the old version (the installer failed or was stopped, the old copy started again): offering the same
    /// one-click install again would loop, so this launch links to the release page instead.
    DidNotTake,
}

pub fn after_update(updated_from: Option<&str>, current: &str) -> AfterUpdate {
    match updated_from {
        None => AfterUpdate::None,
        Some(from) if from == current => AfterUpdate::DidNotTake,
        Some(from) => AfterUpdate::Updated { from: from.to_string() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_trimmed_plain_text() {
        assert_eq!(plain_notes("  \n "), None);
        assert_eq!(plain_notes(" 고친 점\n- 하나 ").as_deref(), Some("고친 점\n- 하나"));
        assert_eq!(plain_notes(&"가".repeat(3000)).unwrap().chars().count(), NOTES_MAX);
    }

    #[test]
    fn release_urls() {
        assert_eq!(release_url(Some("0.5.1")), "https://github.com/Wooangha/easy-study-releases/releases/tag/v0.5.1");
        assert_eq!(release_url(None), "https://github.com/Wooangha/easy-study-releases/releases/latest");
    }

    #[test]
    fn failed_checks() {
        let (network, no_file) = (Problem::Network, Problem::NoFile);
        // A notice the app made of AfterUpdate::DidNotTake (any type the app keeps its errors in).
        let stuck = Problem::Other;
        // Automatic: silent (back to idle, or where it was); a found version stays.
        assert_eq!(after_failure(How::Auto, Phase::Idle, None, network, None), (Phase::Idle, None));
        assert_eq!(after_failure(How::Auto, Phase::Error, None, network, None), (Phase::Idle, None));
        assert_eq!(after_failure(How::Auto, Phase::Latest, None, network, None), (Phase::Latest, None));
        assert_eq!(after_failure(How::Auto, Phase::Available, Some(false), network, None), (Phase::Available, None));
        assert_eq!(after_failure(How::Manual, Phase::Error, Some(true), network, None), (Phase::Downloaded, None));
        // Asked for: the error shows.
        assert_eq!(after_failure(How::Manual, Phase::Latest, None, network, None), (Phase::Error, Some(network)));
        assert_eq!(after_failure(How::ForInstall, Phase::Idle, None, no_file, None), (Phase::Error, Some(no_file)));
        // An update that did not take: an automatic failure does not wipe the notice (nor the download link with it).
        assert_eq!(after_failure(How::Auto, Phase::Error, None, network, Some(stuck)), (Phase::Error, Some(stuck)));
        assert_eq!(after_failure(How::Auto, Phase::Idle, None, network, Some(stuck)), (Phase::Error, Some(stuck)));
        assert_eq!(after_failure(How::Auto, Phase::Error, Some(false), network, Some(stuck)), (Phase::Available, None));
        // Texts work as well as fixed problems.
        assert_eq!(after_failure(How::Manual, Phase::Idle, None, "x", None), (Phase::Error, Some("x")));
    }

    #[test]
    fn the_launch_after_an_install() {
        assert_eq!(after_update(None, "0.7.0"), AfterUpdate::None);
        assert_eq!(after_update(Some("0.6.20"), "0.7.0"), AfterUpdate::Updated { from: "0.6.20".into() });
        assert_eq!(after_update(Some("0.7.0"), "0.7.0"), AfterUpdate::DidNotTake);
    }

    #[test]
    fn io_errors_map_to_fixed_problems() {
        // The raw error (a path, a user name) stays in `detail`; the problem is one of the fixed ones.
        let io = |kind| std::io::Error::new(kind, "/home/someone/private/path");
        assert_eq!(io_problem(&io(std::io::ErrorKind::PermissionDenied), "macos"), Problem::Permission);
        assert_eq!(io_problem(&io(std::io::ErrorKind::PermissionDenied), "linux"), Problem::Permission);
        assert_eq!(io_problem(&io(std::io::ErrorKind::PermissionDenied), "windows"), Problem::Permission);
        // Windows: ShellExecuteW could not start the installer (quarantined, blocked by policy), or its file.
        assert_eq!(io_problem(&io(std::io::ErrorKind::Other), "windows"), Problem::Installer);
        assert_eq!(io_problem(&io(std::io::ErrorKind::Other), "macos"), Problem::Other);
        let e = io_error("moving the app aside", io(std::io::ErrorKind::NotFound));
        assert_eq!(e.problem, if cfg!(windows) { Problem::Installer } else { Problem::Other });
        assert!(e.detail.starts_with("moving the app aside: ") && e.to_string().contains("private/path"));
    }
}
