//! Background release checking, update/rollback script execution, and failed-start tracking.

use crate::outside::{Invocation, Program};
use core::{fmt::Write as _, time::Duration};
use std::{
    fs,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{SystemTime, UNIX_EPOCH},
};
use tehuti_core::update::ReleaseInfo;

/// Default interval between background release checks.
pub const DEFAULT_CHECK_INTERVAL: Duration = Duration::from_hours(6);

/// Uptime after which a start counts as healthy and clears earlier failure markers.
pub const HEALTHY_UPTIME: Duration = Duration::from_secs(30);

/// Recent unconfirmed starts needed before the next start offers rollback.
pub const FAILED_STARTS_THRESHOLD: usize = 2;

/// Window in seconds during which failed starts count together.
pub const FAILED_STARTS_WINDOW_SECS: u64 = 10 * 60;

const ROLLBACK_OFFER_FILE: &str = "rollback-offer";
const START_ATTEMPTS_FILE: &str = "start-attempts";

/// Paths and policy for checking, applying and rolling back releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Path to the `tehuti-update` script, when installed.
    pub script: Option<PathBuf>,
    /// Release directory holding `tehuti`, `tehuti.prev`, `*.version`, and `tehuti.skip`.
    pub lib_dir: PathBuf,
    /// State directory holding `start-attempts` and `rollback-offer`.
    pub state_dir: PathBuf,
    pub channel: Option<String>,
    /// Delay between background checks.
    pub check_interval: Duration,
}

/// Completion reported by a background update or rollback worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionResult {
    /// `tehuti-update` succeeded.
    Updated {
        installed: Option<String>,
        previous: Option<String>,
    },
    /// `tehuti-update --rollback` succeeded.
    RolledBack {
        installed: Option<String>,
        previous: Option<String>,
    },
    /// The script failed or could not be started.
    Failed { action: &'static str, reason: String },
}

#[derive(Debug)]
struct RunningCheck {
    channel: Option<String>,
    receiver: Receiver<Result<ReleaseInfo, String>>,
    responders: Vec<crate::ctl::Responder>,
}

/// Manages release checks, update/rollback execution and failed-start markers off the compositor loop.
#[derive(Debug)]
pub struct Manager {
    config: Config,
    channel: tehuti_core::update::Channel,
    check: Option<RunningCheck>,
    action_rx: Option<Receiver<ActionResult>>,
    healthy_marked: bool,
}

impl Manager {
    /// Builds a manager from the session's XDG and `TEHUTI_*` environment variables.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let lib_dir = std::env::var_os("TEHUTI_LIB")
            .filter(|value| !value.is_empty())
            .map_or_else(|| home.join(".local/lib/tehuti"), PathBuf::from);
        let state_dir = std::env::var_os("XDG_STATE_HOME")
            .filter(|value| !value.is_empty())
            .map_or_else(|| home.join(".local/state"), PathBuf::from)
            .join("tehuti");
        let script = discover_script(&home);
        let channel = std::env::var("TEHUTI_CHANNEL")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        Some(Self::new(Config {
            script,
            lib_dir,
            state_dir,
            channel,
            check_interval: DEFAULT_CHECK_INTERVAL,
        }))
    }

    /// Builds a manager with explicit paths and script location.
    #[must_use]
    pub fn new(mut config: Config) -> Self {
        let channel = config
            .channel
            .as_deref()
            .map_or_else(tehuti_core::update::Channel::default, |value| {
                tehuti_core::update::Channel::parse(value).unwrap_or_else(|| {
                    tracing::warn!(value, "unknown release channel; using latest");
                    tehuti_core::update::Channel::default()
                })
            });
        config.channel = Some(channel.name().to_owned());
        Self {
            config,
            channel,
            check: None,
            action_rx: None,
            healthy_marked: false,
        }
    }

    /// Interval between background release checks.
    #[must_use]
    pub const fn check_interval(&self) -> Duration {
        self.config.check_interval
    }

    /// Reads local release metadata and records this start; returns `(info, offer_rollback)`.
    #[must_use]
    pub fn initial_state(&self, now_secs: u64) -> (ReleaseInfo, bool) {
        let info = read_local_release_info(&self.config.lib_dir);
        let repeated_failures = record_start(&self.config.state_dir, now_secs);
        let offer = repeated_failures && info.previous.is_some();
        (info, offer)
    }

    /// Marks the current start healthy and clears prior failed-start markers.
    pub fn mark_healthy(&mut self) {
        if !self.healthy_marked {
            clear_start_failures(&self.config.state_dir);
            self.healthy_marked = true;
        }
    }

    /// Marks the current start healthy once `uptime` reaches [`HEALTHY_UPTIME`].
    pub fn poll_healthy(&mut self, uptime: Duration) {
        if !self.healthy_marked && uptime >= HEALTHY_UPTIME {
            self.mark_healthy();
        }
    }

    #[must_use]
    pub const fn channel(&self) -> Option<tehuti_core::update::Channel> {
        Some(self.channel)
    }

    pub fn switch_channel(&mut self, channel: tehuti_core::update::Channel) -> bool {
        if self.channel == channel {
            return false;
        }
        self.channel = channel;
        self.config.channel = Some(channel.name().to_owned());
        self.check = None;
        self.start_check();
        true
    }

    /// Launches `tehuti-update --check` in the background when no check is already running.
    pub fn start_check(&mut self) {
        if self.check.is_some() {
            return;
        }
        let Some(script) = self.config.script.clone() else {
            return;
        };
        let lib_dir = self.config.lib_dir.clone();
        let channel = self.config.channel.clone();
        let (sender, receiver) = mpsc::channel();
        self.check = Some(RunningCheck {
            channel: channel.clone(),
            receiver,
            responders: Vec::new(),
        });
        let _worker = std::thread::spawn(move || {
            let mut request = Program::Update.at_path(script);
            let _arg = request.arg("--check");
            apply_env(&mut request, &lib_dir, channel.as_deref());
            let result = request.run(Duration::from_secs(50), |stdout| {
                let skipped = read_skipped_tag(&lib_dir);
                let prev_ok = is_executable_file(&lib_dir.join("tehuti.prev"));
                parse_check_output(stdout, skipped.as_deref(), prev_ok)
            });
            let _sent = sender.send(result.map_err(|error| format!("release check failed: {error}")));
        });
    }

    pub(crate) fn control_check(&mut self, sender: crate::ctl::Responder) -> Result<(), String> {
        self.start_check();
        let check = self.check.as_mut().ok_or("update script unavailable")?;
        if check.responders.len() >= crate::ctl::MAX_PEERS {
            return Err("too many pending update checks".into());
        }
        check.responders.push(sender);
        Ok(())
    }

    /// Launches `tehuti-update` in the background.
    ///
    /// # Errors
    /// Returns an error if an update/rollback is already running or the script is missing.
    pub fn start_apply(&mut self) -> Result<(), String> {
        self.start_action(false)
    }

    /// Launches `tehuti-update --rollback` in the background.
    ///
    /// # Errors
    /// Returns an error if an update/rollback is already running or the script is missing.
    pub fn start_rollback(&mut self) -> Result<(), String> {
        self.start_action(true)
    }

    fn start_action(&mut self, rollback: bool) -> Result<(), String> {
        if self.action_rx.is_some() {
            return Err("ALREADY RUNNING".into());
        }
        let Some(script) = self.config.script.clone() else {
            return Err("TEHUTI-UPDATE NOT FOUND".into());
        };
        let lib_dir = self.config.lib_dir.clone();
        let state_dir = self.config.state_dir.clone();
        let channel = self.config.channel.clone();
        let (sender, receiver) = mpsc::channel();
        self.action_rx = Some(receiver);
        let _worker = std::thread::spawn(move || {
            let outcome = run_update_script(&script, &lib_dir, &state_dir, channel.as_deref(), rollback);
            let _sent = sender.send(outcome);
        });
        Ok(())
    }

    /// Returns a completed background release check, if one arrived.
    pub fn poll_check(&mut self) -> Option<ReleaseInfo> {
        self.poll_check_with_replies()?.0.ok()
    }

    pub(crate) fn poll_check_with_replies(
        &mut self,
    ) -> Option<(Result<ReleaseInfo, String>, Vec<crate::ctl::Responder>)> {
        let check = self.check.as_ref()?;
        let received = match check.receiver.try_recv() {
            Ok(info) => info,
            Err(mpsc::TryRecvError::Disconnected) => Err("tehuti-update worker stopped".into()),
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        let completed = self.check.take()?;
        if completed.channel != self.config.channel {
            self.start_check();
            if let Some(restarted) = &mut self.check {
                restarted.responders = completed.responders;
            }
            return None;
        }
        Some((received, completed.responders))
    }

    /// Returns a completed background update or rollback outcome, if one arrived.
    pub fn poll_action(&mut self) -> Option<ActionResult> {
        let receiver = self.action_rx.as_ref()?;
        match receiver.try_recv() {
            Ok(result) => {
                self.action_rx = None;
                Some(result)
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.action_rx = None;
                Some(ActionResult::Failed {
                    action: "UPDATE",
                    reason: "WORKER STOPPED".into(),
                })
            }
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}

/// Current unix timestamp in seconds, or 0 if the wall clock precedes the epoch.
#[must_use]
pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

/// Reads installed and fallback tags from `lib_dir` without touching the network.
#[must_use]
pub fn read_local_release_info(lib_dir: &Path) -> ReleaseInfo {
    let installed = read_tag_file(&lib_dir.join("tehuti.version"));
    let previous = if is_executable_file(&lib_dir.join("tehuti.prev")) {
        Some(read_tag_file(&lib_dir.join("tehuti.prev.version")).unwrap_or_else(|| "unknown".into()))
    } else {
        None
    };
    ReleaseInfo {
        installed,
        previous,
        available: None,
    }
}

/// Reads the release tag skipped after a rollback (`tehuti.skip`), if present.
#[must_use]
pub fn read_skipped_tag(lib_dir: &Path) -> Option<String> {
    read_tag_file(&lib_dir.join("tehuti.skip"))
}

/// Parses `tehuti-update --check` output into [`ReleaseInfo`].
#[must_use]
pub fn parse_check_output(stdout: &str, skipped: Option<&str>, prev_executable: bool) -> Option<ReleaseInfo> {
    let line = stdout.lines().find(|line| {
        line.contains("installed ") && line.contains(", fallback ") && line.contains(", newest ")
    })?;
    let (_, after_installed) = line.split_once("installed ")?;
    let (installed_raw, after_fallback) = after_installed.split_once(", fallback ")?;
    let (fallback_raw, after_newest) = after_fallback.split_once(", newest ")?;
    let newest_raw = after_newest.split_whitespace().next().unwrap_or_default();

    let installed = normalize_tag(installed_raw);
    let fallback = normalize_tag(fallback_raw);
    let newest = normalize_tag(newest_raw);
    let previous = if prev_executable {
        Some(fallback.unwrap_or_else(|| "unknown".into()))
    } else {
        None
    };
    let available = installed
        .as_deref()
        .zip(newest.as_deref())
        .and_then(|(current, latest)| {
            (current != latest && skipped != Some(latest)).then(|| latest.to_owned())
        });
    Some(ReleaseInfo {
        installed,
        previous,
        available,
    })
}

/// Records this start in `state_dir` and returns true when repeated failed starts warrant offering rollback.
#[must_use]
pub fn record_start(state_dir: &Path, now_secs: u64) -> bool {
    let offer_path = state_dir.join(ROLLBACK_OFFER_FILE);
    let mut offer = offer_path.exists();
    if offer {
        let _removed = fs::remove_file(&offer_path);
    }

    let attempts_path = state_dir.join(START_ATTEMPTS_FILE);
    let mut recent: Vec<u64> = fs::read_to_string(&attempts_path)
        .ok()
        .map_or_else(Vec::new, |text| {
            text.lines()
                .filter_map(|line| line.trim().parse::<u64>().ok())
                .filter(|timestamp| now_secs.saturating_sub(*timestamp) <= FAILED_STARTS_WINDOW_SECS)
                .collect()
        });

    if recent.len() >= FAILED_STARTS_THRESHOLD {
        offer = true;
    }

    recent.push(now_secs);
    if recent.len() > 8 {
        let excess = recent.len().saturating_sub(8);
        let _drained = recent.drain(..excess);
    }
    if fs::create_dir_all(state_dir).is_ok() {
        let mut body = String::new();
        for timestamp in &recent {
            let _formatted = writeln!(body, "{timestamp}");
        }
        let _written = fs::write(&attempts_path, body);
    }
    offer
}

/// Clears pending failed-start markers from `state_dir`.
pub fn clear_start_failures(state_dir: &Path) {
    let _attempts = fs::remove_file(state_dir.join(START_ATTEMPTS_FILE));
    let _offer = fs::remove_file(state_dir.join(ROLLBACK_OFFER_FILE));
}

fn discover_script(home: &Path) -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("TEHUTI_UPDATE_SCRIPT").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(configured);
        if is_executable_file(&path) {
            return Some(path);
        }
    }
    let local_bin = home.join(".local/bin/tehuti-update");
    if is_executable_file(&local_bin) {
        return Some(local_bin);
    }
    if let Some(release_dir) = std::env::var_os("TEHUTI_RELEASE_DIRECTORY").filter(|value| !value.is_empty())
    {
        for candidate in ["scripts/tehuti-update", "dist/tehuti-update"] {
            let path = PathBuf::from(&release_dir).join(candidate);
            if is_executable_file(&path) {
                return Some(path);
            }
        }
    }
    let search_path = std::env::var_os("PATH").unwrap_or_default();
    crate::system_menu::is_installed("tehuti-update", &search_path).then(|| PathBuf::from("tehuti-update"))
}

fn run_update_script(
    script: &Path,
    lib_dir: &Path,
    state_dir: &Path,
    channel: Option<&str>,
    rollback: bool,
) -> ActionResult {
    let mut request =
        Program::Update
            .at_path(script)
            .telling(&["not installed", "no asset", "to roll back to"]);
    if rollback {
        let _arg = request.arg("--rollback");
    }
    apply_env(&mut request, lib_dir, channel);
    let action = if rollback { "ROLLBACK" } else { "UPDATE" };
    match request.run(Duration::from_hours(1), |_| Some(())) {
        Ok(()) => {
            if rollback {
                clear_start_failures(state_dir);
            }
            let info = read_local_release_info(lib_dir);
            if rollback {
                ActionResult::RolledBack {
                    installed: info.installed,
                    previous: info.previous,
                }
            } else {
                ActionResult::Updated {
                    installed: info.installed,
                    previous: info.previous,
                }
            }
        }
        Err(error) => ActionResult::Failed {
            action,
            reason: error.to_string(),
        },
    }
}

pub(crate) fn offline(error: &str) -> bool {
    [
        "Could not resolve host",
        "Failed to connect",
        "Could not connect",
        "Network is unreachable",
    ]
    .iter()
    .any(|sign| error.contains(sign))
}

fn apply_env(command: &mut Invocation, lib_dir: &Path, channel: Option<&str>) {
    let _lib = command.env("TEHUTI_LIB", lib_dir);
    if let Some(channel) = channel {
        let _channel = command.env("TEHUTI_CHANNEL", channel);
    }
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

fn read_tag_file(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    normalize_tag(&text)
}

fn normalize_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unknown") {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_update_gives_the_cause_not_the_line_beside_it() {
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("tehuti-update");
        for (body, cause) in [
            (
                "echo 'curl: (6) Could not resolve host: api.example.test' >&2; echo '2026-12-31 no release found for a/b'",
                "curl: (6) Could not resolve host: api.example.test",
            ),
            (
                "echo 'newer pre-release v2 exists'; echo 'tehuti.tar.gz checksum mismatch; not installed'",
                "tehuti.tar.gz checksum mismatch; not installed",
            ),
            (
                "echo 'newer pre-release v2 exists'; echo \"v1 has no asset matching 'x86_64'\"",
                "v1 has no asset matching 'x86_64'",
            ),
            (
                "echo 'no release with a x86_64 build found for a/b'",
                "no release with a x86_64 build found for a/b",
            ),
            (
                "echo 'no tehuti.prev to roll back to'",
                "no tehuti.prev to roll back to",
            ),
        ] {
            fs::write(&script, format!("#!/bin/sh\n{body}\nexit 1\n")).unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
            let result = run_update_script(&script, root.path(), root.path(), None, false);
            let ActionResult::Failed { reason, .. } = result else {
                panic!("{body} succeeded");
            };
            assert_eq!(reason, format!("tehuti-update: exit status: 1: {cause}"));
        }
    }

    #[test]
    fn parse_check_output_detects_newer_release_and_respects_skip() {
        let line = "channel latest: installed v0.148.1, fallback v0.148.0, newest v0.148.2 (https://example.test/tehuti.tar.gz)\n";
        let info = parse_check_output(line, None, true);
        assert_eq!(
            info,
            Some(ReleaseInfo {
                installed: Some("v0.148.1".into()),
                previous: Some("v0.148.0".into()),
                available: Some("v0.148.2".into()),
            })
        );

        let skipped = parse_check_output(line, Some("v0.148.2"), true);
        assert_eq!(
            skipped,
            Some(ReleaseInfo {
                installed: Some("v0.148.1".into()),
                previous: Some("v0.148.0".into()),
                available: None,
            })
        );

        let current_line = "channel latest: installed v0.148.2, fallback unknown, newest v0.148.2\n";
        let current = parse_check_output(current_line, None, false);
        assert_eq!(
            current,
            Some(ReleaseInfo {
                installed: Some("v0.148.2".into()),
                previous: None,
                available: None,
            })
        );
    }

    #[test]
    fn repeated_failed_starts_trigger_rollback_offer_until_cleared() -> Result<(), Box<dyn core::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let state_dir = directory.path();
        assert!(
            !record_start(state_dir, 1000),
            "first start must not offer rollback"
        );
        assert!(
            !record_start(state_dir, 1020),
            "second start must not offer rollback yet"
        );
        assert!(
            record_start(state_dir, 1040),
            "third start after two failed starts offers rollback"
        );
        clear_start_failures(state_dir);
        assert!(
            !record_start(state_dir, 1050),
            "clearing failures resets the offer"
        );
        Ok(())
    }

    #[test]
    fn session_rollback_offer_marker_is_consumed_once() -> Result<(), Box<dyn core::error::Error>> {
        let directory = tempfile::tempdir()?;
        let state_dir = directory.path();
        fs::write(state_dir.join(ROLLBACK_OFFER_FILE), "1000\n")?;
        assert!(
            record_start(state_dir, 1005),
            "session rollback marker triggers rollback offer"
        );
        assert!(
            !record_start(state_dir, 1010),
            "marker is consumed so the next start does not repeat it"
        );
        Ok(())
    }
}
