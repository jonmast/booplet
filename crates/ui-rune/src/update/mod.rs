//! Self-update for the macOS app (docs/research/auto-update.md).
//!
//! Three layers:
//!
//! * [`manifest`] and [`install`]: pure decisions (what the manifest means,
//!   whether its signature holds, where the bundle is, the directory swap).
//!   Always compiled and tested on Linux.
//! * [`Engine`]: the seam that does the work. The binary installs
//!   `worker::SystemEngine` (the `self-update` feature: network, unzip,
//!   swap, relaunch); tests install a scripted fake; every other build has none
//!   and the updater is simply off.
//! * [`Updates`]: the state machine `AppState` owns. It decides when to check
//!   (start, hourly, on focus), turns worker events into a [`Status`] the view
//!   reads, and applies a staged build on "Restart to update" or at quit.

pub mod install;
pub mod manifest;
#[cfg(feature = "self-update")]
pub mod worker;

use std::path::PathBuf;
use std::sync::mpsc;

/// The bundle id every installable update must carry (`scripts/mac-app`).
pub const BUNDLE_ID: &str = "com.booplet.rune";

/// The committed release public key (base64 of the raw 32-byte Ed25519 key,
/// written by `scripts/update-keygen`). Empty means updates are off.
pub const PUBLIC_KEY: &str = include_str!("../../assets/update-key.pub");

/// The GitHub repository the manifest is read from.
pub const REPO: &str = match option_env!("BOOPLET_UPDATE_REPO") {
    Some(repo) => repo,
    None => "jonmast/booplet",
};

/// Seconds after launch before the first check: sync and the first frames
/// come first.
pub const FIRST_CHECK_AFTER: f64 = 20.0;
/// Seconds between periodic checks.
pub const CHECK_INTERVAL: f64 = 60.0 * 60.0;
/// A focused window re-checks when the last check is at least this old, so
/// "push on Linux, walk to the Mac" finds the build without waiting an hour.
pub const FOCUS_RECHECK: f64 = 10.0 * 60.0;

/// What this binary was built as. Set by CI and `scripts/mac-app` through
/// compile-time environment variables; a plain `cargo build` has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    pub build: Option<u64>,
    pub channel: Option<String>,
    pub commit: Option<String>,
}

impl BuildInfo {
    pub fn current() -> BuildInfo {
        BuildInfo::from_env(
            option_env!("BOOPLET_BUILD"),
            option_env!("BOOPLET_UPDATE_CHANNEL"),
            option_env!("BOOPLET_COMMIT"),
        )
    }

    pub fn from_env(build: Option<&str>, channel: Option<&str>, commit: Option<&str>) -> BuildInfo {
        let text = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        BuildInfo {
            build: build.and_then(|b| b.trim().parse().ok()),
            channel: text(channel).filter(|c| {
                c.chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
            }),
            commit: text(commit),
        }
    }

    /// "build 1234 · edge · 0123abc", for the About pane.
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        match self.build {
            Some(build) => parts.push(format!("build {build}")),
            None => parts.push("development build".to_string()),
        }
        if let Some(channel) = &self.channel {
            parts.push(channel.clone());
        }
        if let Some(commit) = &self.commit {
            parts.push(commit.chars().take(7).collect());
        }
        parts.join(" · ")
    }
}

/// The platform's asset key in the manifest, if this platform self-updates.
pub fn target() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("macos-aarch64")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("macos-x86_64")
    } else {
        None
    }
}

/// The manifest for a channel: `edge` is a rolling prerelease tag; `stable`
/// follows GitHub's "latest" (non-draft, non-prerelease) release.
pub fn manifest_url(repo: &str, channel: &str) -> String {
    if channel == "stable" {
        format!("https://github.com/{repo}/releases/latest/download/latest.json")
    } else {
        format!("https://github.com/{repo}/releases/download/{channel}/latest.json")
    }
}

/// Everything the engine needs, or why the updater is off.
#[derive(Debug, Clone)]
pub struct Config {
    pub build: u64,
    pub channel: String,
    pub target: &'static str,
    pub key: ed25519_dalek::VerifyingKey,
    pub manifest_url: String,
}

pub fn config(
    info: &BuildInfo,
    key_text: &str,
    target: Option<&'static str>,
) -> Result<Config, String> {
    let build = info.build.ok_or("Development build: updates are off")?;
    let channel = info
        .channel
        .clone()
        .ok_or("This build has no update channel")?;
    let target =
        target.ok_or("Updates install on macOS only; this platform updates through its package")?;
    let key = manifest::parse_public_key(key_text).ok_or("This build has no update key")?;
    Ok(Config {
        build,
        manifest_url: manifest_url(REPO, &channel),
        channel,
        target,
        key,
    })
}

/// The binary's updater: the real engine where this build may update itself,
/// otherwise an [`Updates::off`] that says why.
pub fn system() -> Updates {
    #[cfg(feature = "self-update")]
    {
        match worker::SystemEngine::start() {
            Ok(engine) => Updates::with_engine(Box::new(engine), BuildInfo::current()),
            Err(why) => Updates::off(why),
        }
    }
    #[cfg(not(feature = "self-update"))]
    {
        Updates::off("This build does not update itself")
    }
}

/// The two update gestures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateMsg {
    /// Settings → About's "Check now".
    CheckNow,
    /// "Restart to update" (the header pill or the About card).
    Restart,
}

/// A build unpacked, verified and waiting beside the installed bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub build: u64,
    pub version: String,
    /// The installed bundle the swap replaces.
    pub installed: PathBuf,
    /// The verified new bundle.
    pub app: PathBuf,
}

/// What the worker reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    UpToDate,
    Downloading { build: u64, done: u64, total: u64 },
    Ready(Staged),
    Failed(String),
}

/// What the view shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// No engine in this build, and why.
    Off(String),
    /// Waiting for the first check.
    Idle,
    Checking,
    UpToDate,
    Downloading {
        build: u64,
        done: u64,
        total: u64,
    },
    Ready(Staged),
    /// The swap ran; the app is quitting or relaunching.
    Installed(u64),
    Failed(String),
}

impl Status {
    pub fn busy(&self) -> bool {
        matches!(self, Status::Checking | Status::Downloading { .. })
    }

    /// One status line for the About pane.
    pub fn text(&self) -> String {
        match self {
            Status::Off(why) => why.clone(),
            Status::Idle => "Not checked yet".into(),
            Status::Checking => "Checking for updates…".into(),
            Status::UpToDate => "Booplet is up to date".into(),
            Status::Downloading { build, done, total } if *total > 0 => format!(
                "Downloading build {build}… {}%",
                (done.saturating_mul(100) / total).min(100)
            ),
            Status::Downloading { build, .. } => format!("Downloading build {build}…"),
            Status::Ready(staged) => format!(
                "Build {} is ready: restart to update (or it installs when you quit)",
                staged.build
            ),
            Status::Installed(build) => format!("Build {build} installed"),
            Status::Failed(why) => format!("Update failed: {why}"),
        }
    }
}

/// Where the worker sends its events, waking the window each time.
#[derive(Clone)]
pub struct Sink {
    tx: mpsc::Sender<Event>,
    wake: Option<rune::Waker>,
}

impl Sink {
    pub fn send(&self, event: Event) {
        if self.tx.send(event).is_ok()
            && let Some(wake) = &self.wake
        {
            wake();
        }
    }
}

/// The seam that does the work.
pub trait Engine {
    /// Start one check (and, if there is a newer build, its download and
    /// stage). Runs off the UI thread; reports through `sink`.
    fn check(&mut self, sink: Sink);
    /// Swap the staged bundle in. With `relaunch`, also arrange for the new app
    /// to open once this process exits (the caller then quits).
    fn apply(&mut self, staged: &Staged, relaunch: bool) -> Result<(), String>;
}

/// The updater's state, owned by `AppState`.
pub struct Updates {
    pub status: Status,
    pub info: BuildInfo,
    engine: Option<Box<dyn Engine>>,
    rx: Option<mpsc::Receiver<Event>>,
    wake: Option<rune::Waker>,
    /// Frame-clock time of the next periodic check.
    next_check: f64,
    /// Frame-clock time the last check started.
    last_check: Option<f64>,
    /// Wall-clock seconds of the last finished check, for "checked at".
    pub last_checked_unix: Option<i64>,
}

/// What one [`Updates::tick`] did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Tick {
    pub changed: bool,
    /// A build became ready on this tick (the app toasts once).
    pub ready: Option<u64>,
    /// When to wake for the next check.
    pub wake_at: Option<f64>,
}

impl Updates {
    /// An updater that never runs: fixtures, tests, headless runs, and builds
    /// without the `self-update` feature.
    pub fn off(reason: impl Into<String>) -> Updates {
        Updates {
            status: Status::Off(reason.into()),
            info: BuildInfo::current(),
            engine: None,
            rx: None,
            wake: None,
            next_check: FIRST_CHECK_AFTER,
            last_check: None,
            last_checked_unix: None,
        }
    }

    pub fn with_engine(engine: Box<dyn Engine>, info: BuildInfo) -> Updates {
        Updates {
            status: Status::Idle,
            info,
            engine: Some(engine),
            ..Updates::off("")
        }
    }

    /// Whether this build can update itself at all (the About pane's card).
    pub fn enabled(&self) -> bool {
        self.engine.is_some()
    }

    pub fn attach_wake(&mut self, wake: rune::Waker) {
        self.wake = Some(wake);
    }

    pub fn ready(&self) -> Option<&Staged> {
        match &self.status {
            Status::Ready(staged) => Some(staged),
            _ => None,
        }
    }

    /// Start a check now. A no-op while one runs, once a build is staged or
    /// installed, or without an engine. Returns whether one started.
    pub fn check_now(&mut self, t: f64) -> bool {
        if self.status.busy() || matches!(self.status, Status::Ready(_) | Status::Installed(_)) {
            return false;
        }
        let Some(engine) = self.engine.as_mut() else {
            return false;
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.status = Status::Checking;
        self.last_check = Some(t);
        self.next_check = t + CHECK_INTERVAL;
        engine.check(Sink {
            tx,
            wake: self.wake.clone(),
        });
        true
    }

    /// Drain worker events and start a due check. `auto` is the settings
    /// switch; `focused` is the window's focus.
    pub fn tick(&mut self, t: f64, auto: bool, focused: bool) -> Tick {
        let mut out = Tick::default();
        if self.engine.is_none() {
            return out;
        }
        while let Some(event) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            out.changed = true;
            match event {
                Event::UpToDate => {
                    self.status = Status::UpToDate;
                    self.last_checked_unix = Some(crate::util::now_secs());
                }
                Event::Downloading { build, done, total } => {
                    self.status = Status::Downloading { build, done, total };
                }
                Event::Ready(staged) => {
                    out.ready = Some(staged.build);
                    self.status = Status::Ready(staged);
                    self.last_checked_unix = Some(crate::util::now_secs());
                }
                Event::Failed(why) => {
                    self.status = Status::Failed(why);
                    self.last_checked_unix = Some(crate::util::now_secs());
                }
            }
        }
        if !auto {
            return out;
        }
        let since = self.last_check.map(|last| t - last);
        let due =
            t >= self.next_check || (focused && since.is_some_and(|since| since >= FOCUS_RECHECK));
        if due && self.check_now(t) {
            out.changed = true;
        }
        if !self.status.busy() && !matches!(self.status, Status::Ready(_) | Status::Installed(_)) {
            out.wake_at = Some(self.next_check);
        }
        out
    }

    /// Install the staged build. `Ok(false)` when nothing is staged.
    pub fn apply(&mut self, relaunch: bool) -> Result<bool, String> {
        let Some(staged) = self.ready().cloned() else {
            return Ok(false);
        };
        let Some(engine) = self.engine.as_mut() else {
            return Ok(false);
        };
        match engine.apply(&staged, relaunch) {
            Ok(()) => {
                self.status = Status::Installed(staged.build);
                Ok(true)
            }
            Err(why) => {
                self.status = Status::Failed(why.clone());
                Err(why)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Replays a script of events per check and records applies.
    #[derive(Clone, Default)]
    struct Fake {
        script: Arc<Mutex<Vec<Vec<Event>>>>,
        checks: Arc<Mutex<u32>>,
        applied: Arc<Mutex<Vec<(u64, bool)>>>,
        fail_apply: bool,
    }

    impl Engine for Fake {
        fn check(&mut self, sink: Sink) {
            *self.checks.lock().unwrap() += 1;
            let events = {
                let mut script = self.script.lock().unwrap();
                if script.is_empty() {
                    vec![Event::UpToDate]
                } else {
                    script.remove(0)
                }
            };
            for event in events {
                sink.send(event);
            }
        }

        fn apply(&mut self, staged: &Staged, relaunch: bool) -> Result<(), String> {
            if self.fail_apply {
                return Err("disk full".into());
            }
            self.applied.lock().unwrap().push((staged.build, relaunch));
            Ok(())
        }
    }

    fn info() -> BuildInfo {
        BuildInfo::from_env(Some("100"), Some("edge"), Some("0123456789"))
    }

    fn staged(build: u64) -> Staged {
        Staged {
            build,
            version: "0.1.0".into(),
            installed: "/Applications/Booplet.app".into(),
            app: "/Applications/.booplet-update/101/Booplet.app".into(),
        }
    }

    #[test]
    fn build_info_reads_the_compile_time_values() {
        let info = info();
        assert_eq!(info.build, Some(100));
        assert_eq!(info.channel.as_deref(), Some("edge"));
        assert_eq!(info.label(), "build 100 · edge · 0123456");
        let dev = BuildInfo::from_env(None, Some(" "), None);
        assert_eq!(dev.build, None);
        assert_eq!(dev.channel, None);
        assert_eq!(dev.label(), "development build");
        assert_eq!(
            BuildInfo::from_env(Some("x"), Some("../evil"), None).channel,
            None,
            "a channel is a URL path segment, so only [A-Za-z0-9_-]"
        );
    }

    #[test]
    fn config_needs_a_build_a_channel_a_platform_and_a_key() {
        let key = "aleIptqNm44GQ4wU2d1XusvTLPwznf1aebYXoIGfWp8=";
        let ok = config(&info(), key, Some("macos-aarch64")).unwrap();
        assert_eq!(ok.build, 100);
        assert_eq!(
            ok.manifest_url,
            "https://github.com/jonmast/booplet/releases/download/edge/latest.json"
        );
        assert!(
            config(
                &BuildInfo::from_env(None, Some("edge"), None),
                key,
                Some("m")
            )
            .is_err()
        );
        assert!(config(&BuildInfo::from_env(Some("1"), None, None), key, Some("m")).is_err());
        assert!(config(&info(), key, None).is_err());
        assert!(
            config(&info(), "", Some("m")).is_err(),
            "no committed key, no updates"
        );
        assert_eq!(
            manifest_url("o/r", "stable"),
            "https://github.com/o/r/releases/latest/download/latest.json"
        );
    }

    #[test]
    fn the_first_check_waits_then_runs_hourly() {
        let fake = Fake::default();
        let mut updates = Updates::with_engine(Box::new(fake.clone()), info());
        let tick = updates.tick(1.0, true, true);
        assert_eq!(*fake.checks.lock().unwrap(), 0, "not during startup");
        assert_eq!(tick.wake_at, Some(FIRST_CHECK_AFTER));

        updates.tick(FIRST_CHECK_AFTER, true, true);
        assert_eq!(*fake.checks.lock().unwrap(), 1);
        // The fake answered synchronously; the next tick drains it.
        let tick = updates.tick(FIRST_CHECK_AFTER + 1.0, true, false);
        assert!(tick.changed);
        assert_eq!(updates.status, Status::UpToDate);
        assert_eq!(tick.wake_at, Some(FIRST_CHECK_AFTER + CHECK_INTERVAL));

        updates.tick(FIRST_CHECK_AFTER + CHECK_INTERVAL - 1.0, true, false);
        assert_eq!(*fake.checks.lock().unwrap(), 1);
        updates.tick(FIRST_CHECK_AFTER + CHECK_INTERVAL, true, false);
        assert_eq!(*fake.checks.lock().unwrap(), 2);
    }

    #[test]
    fn focus_rechecks_after_ten_minutes_and_auto_off_stops_timers() {
        let fake = Fake::default();
        let mut updates = Updates::with_engine(Box::new(fake.clone()), info());
        updates.tick(FIRST_CHECK_AFTER, true, false);
        updates.tick(FIRST_CHECK_AFTER + 60.0, true, true);
        assert_eq!(
            *fake.checks.lock().unwrap(),
            1,
            "too soon for a focus check"
        );
        updates.tick(FIRST_CHECK_AFTER + FOCUS_RECHECK, true, true);
        assert_eq!(*fake.checks.lock().unwrap(), 2);

        let tick = updates.tick(FIRST_CHECK_AFTER * 1000.0, false, true);
        assert_eq!(*fake.checks.lock().unwrap(), 2, "auto off: no timed check");
        assert_eq!(tick.wake_at, None);
        assert!(
            updates.check_now(FIRST_CHECK_AFTER * 1000.0),
            "a manual check still runs"
        );
    }

    #[test]
    fn a_ready_build_is_reported_once_and_applied() {
        let fake = Fake::default();
        fake.script.lock().unwrap().push(vec![
            Event::Downloading {
                build: 101,
                done: 5,
                total: 10,
            },
            Event::Ready(staged(101)),
        ]);
        let mut updates = Updates::with_engine(Box::new(fake.clone()), info());
        assert!(updates.check_now(0.0));
        assert!(!updates.check_now(0.0), "one check at a time");
        let tick = updates.tick(0.1, true, true);
        assert_eq!(tick.ready, Some(101));
        assert_eq!(updates.ready(), Some(&staged(101)));
        assert_eq!(
            tick.wake_at, None,
            "nothing more to check while a build waits"
        );
        assert!(
            !updates.check_now(10_000.0),
            "no re-check over a staged build"
        );
        assert_eq!(updates.tick(0.2, true, true).ready, None);

        assert_eq!(updates.apply(true), Ok(true));
        assert_eq!(*fake.applied.lock().unwrap(), vec![(101, true)]);
        assert_eq!(updates.status, Status::Installed(101));
        assert_eq!(updates.apply(false), Ok(false), "applied once");
    }

    #[test]
    fn a_failed_apply_is_shown_and_nothing_is_applied_without_a_stage() {
        let fake = Fake {
            fail_apply: true,
            ..Fake::default()
        };
        fake.script
            .lock()
            .unwrap()
            .push(vec![Event::Ready(staged(102))]);
        let mut updates = Updates::with_engine(Box::new(fake.clone()), info());
        assert_eq!(updates.apply(true), Ok(false));
        updates.check_now(0.0);
        updates.tick(0.1, true, true);
        assert!(updates.apply(false).is_err());
        assert!(matches!(updates.status, Status::Failed(ref why) if why == "disk full"));
    }

    #[test]
    fn an_off_updater_does_nothing() {
        let mut updates = Updates::off("Not in this build");
        assert!(!updates.enabled());
        assert!(!updates.check_now(100.0));
        assert_eq!(updates.tick(100_000.0, true, true), Tick::default());
        assert_eq!(updates.apply(true), Ok(false));
        assert_eq!(updates.status.text(), "Not in this build");
    }

    #[test]
    fn status_lines_read_well() {
        assert_eq!(
            Status::Downloading {
                build: 7,
                done: 50,
                total: 200
            }
            .text(),
            "Downloading build 7… 25%"
        );
        assert!(
            Status::Ready(staged(9))
                .text()
                .starts_with("Build 9 is ready")
        );
        assert_eq!(Status::Failed("x".into()).text(), "Update failed: x");
    }
}
