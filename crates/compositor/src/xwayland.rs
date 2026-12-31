//! Optional X11 satellite discovery and supervision.

use crate::outside::{Failure, Program};
use core::sync::atomic::{AtomicBool, Ordering};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
};

static SATELLITE_PID: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

pub(crate) fn is_satellite(pid: u32) -> bool {
    SATELLITE_PID.load(core::sync::atomic::Ordering::Relaxed) == pid
}

/// Chooses the first executable satellite in PATH order.
#[must_use]
pub fn find_binary(directories: &[PathBuf], executable: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    directories
        .iter()
        .map(|directory| directory.join("xwayland-satellite"))
        .find(|path| executable(path))
}

/// Chooses a free local X11 display from the first 1024 numbers.
#[must_use]
pub fn choose_display(occupied: impl Fn(u16) -> bool) -> Option<u16> {
    (0..1024).find(|number| !occupied(*number))
}

/// Discovers the installed satellite and a free display without starting a process.
#[must_use]
pub fn discover() -> Option<(PathBuf, String)> {
    use std::os::unix::fs::PermissionsExt as _;
    let directories: Vec<_> =
        std::env::var_os("PATH").map_or_else(Vec::new, |path| std::env::split_paths(&path).collect());
    let Some(binary) = find_binary(&directories, |path| {
        path.metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }) else {
        tracing::info!("xwayland-satellite is not installed; staying Wayland-only");
        return None;
    };
    let Some(number) = choose_display(|number| {
        [format!("/tmp/.X{number}-lock"), format!("/tmp/.X11-unix/X{number}")].iter().any(|path| {
            !matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        })
    }) else {
        tracing::warn!("no free X11 display; staying Wayland-only");
        return None;
    };
    Some((binary, format!(":{number}")))
}

#[derive(Debug)]
pub struct Satellite {
    binary: PathBuf,
    display: String,
    socket: std::ffi::OsString,
    child: Option<std::process::Child>,
    restart: crate::child_process::Restart,
    keymap: KeymapSync,
}

impl Satellite {
    #[must_use]
    pub fn new(binary: PathBuf, display: String, socket: std::ffi::OsString) -> Self {
        Self {
            binary,
            display,
            socket,
            child: None,
            restart: crate::child_process::Restart::default(),
            keymap: KeymapSync::default(),
        }
    }

    /// Whether a satellite process is currently running.
    #[must_use]
    pub const fn is_running(&self) -> bool {
        self.child.is_some()
    }

    /// Applies the compositor map and reports whether the upload has completed.
    pub fn sync_keymap(&mut self, elapsed: core::time::Duration, keymap: &str) -> bool {
        if self.child.is_none() {
            return false;
        }
        let display = &self.display;
        let lasting = self
            .keymap
            .poll(elapsed, keymap, |keymap| upload_keymap(display, keymap));
        if let Some(failure) = lasting {
            crate::outside::notice(failure.to_string());
        }
        self.keymap.pending.is_none() && self.keymap.applied == keymap
    }

    /// Polls child status and starts due attempts without waiting for child exit.
    pub fn poll(&mut self, elapsed: core::time::Duration) {
        self.restart.advance(elapsed, self.child.is_some());
        if let Some(running) = self.child.as_mut() {
            match running.try_wait() {
                Ok(None) => return,
                Ok(Some(status)) => crate::outside::notice(Program::Satellite.ended(&status).to_string()),
                Err(error) => crate::outside::notice(Program::Satellite.ended(&error).to_string()),
            }
            if let Some(mut child) = self.child.take() {
                crate::shutdown::terminate(&mut child, true);
            }
            self.keymap = KeymapSync::default();
            self.restart.failed();
            return;
        }
        if !self.restart.ready() {
            return;
        }
        let mut command = Program::Satellite.at_path(&self.binary);
        let _configured = command
            .arg(&self.display)
            .env("WAYLAND_DISPLAY", &self.socket)
            .own_group();
        match command.start(Stdio::null(), Stdio::inherit(), Stdio::inherit()) {
            Ok(child) => {
                tracing::info!(display = %self.display, pid = child.id(), "xwayland-satellite started");
                SATELLITE_PID.store(child.id(), core::sync::atomic::Ordering::Relaxed);
                self.child = Some(child);
            }
            Err(error) => {
                crate::outside::notice(error.to_string());
                self.restart.failed();
            }
        }
    }
}

impl Drop for Satellite {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            crate::shutdown::terminate(&mut child, true);
        }
    }
}

const FIRST_KEYMAP_RETRY: core::time::Duration = core::time::Duration::from_millis(250);
const LAST_KEYMAP_RETRY: core::time::Duration = core::time::Duration::from_secs(5);

#[derive(Debug, Default)]
struct KeymapSync {
    applied: String,
    pending: Option<Upload>,
    retry: core::time::Duration,
    last_retry: core::time::Duration,
}

#[derive(Debug)]
struct Upload {
    submitted: String,
    cancel: Arc<AtomicBool>,
    result: Receiver<Result<(), Failure>>,
}

impl Drop for Upload {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl KeymapSync {
    fn poll(
        &mut self,
        elapsed: core::time::Duration,
        keymap: &str,
        upload: impl FnOnce(&str) -> std::io::Result<Upload>,
    ) -> Option<Failure> {
        self.retry = self.retry.saturating_sub(elapsed);
        let mut lasting = None;
        if let Some(pending) = &self.pending {
            match pending.result.try_recv() {
                Err(TryRecvError::Empty) => return None,
                Ok(Ok(())) => {
                    self.applied.clone_from(&pending.submitted);
                    self.last_retry = core::time::Duration::ZERO;
                }
                Ok(Err(error)) => lasting = self.failed(error),
                Err(TryRecvError::Disconnected) => {
                    lasting = self.failed(Program::Keymap.ended(&"worker stopped"));
                }
            }
            self.pending = None;
        }
        if self.applied == keymap || !self.retry.is_zero() {
            return lasting;
        }
        match upload(keymap) {
            Ok(started) => self.pending = Some(started),
            Err(error) => lasting = self.failed(Program::Keymap.ended(&error)),
        }
        lasting
    }

    fn failed(&mut self, error: Failure) -> Option<Failure> {
        let known = self.last_retry == LAST_KEYMAP_RETRY;
        self.last_retry = self
            .last_retry
            .saturating_mul(2)
            .clamp(FIRST_KEYMAP_RETRY, LAST_KEYMAP_RETRY);
        self.retry = self.last_retry;
        tracing::info!(%error, "X11 keymap not applied yet");
        (!known && self.last_retry == LAST_KEYMAP_RETRY).then_some(error)
    }
}

fn upload_keymap(display: &str, keymap: &str) -> std::io::Result<Upload> {
    let text = x11_keymap(keymap)?;
    let mut command = Program::Keymap.invoke();
    let _args = command.args(["-w", "0", "-", display]);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::clone(&cancel);
    let (sender, result) = std::sync::mpsc::channel();
    let _worker = std::thread::Builder::new()
        .name("xkbcomp".into())
        .spawn(move || {
            let limit = core::time::Duration::from_secs(5);
            let _sent = sender.send(command.request(limit, text.as_bytes(), Some(&cancelled), |_| Some(())));
        })?;
    Ok(Upload {
        submitted: keymap.to_owned(),
        cancel,
        result,
    })
}

fn x11_keymap(keymap: &str) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind};
    let (prefix, section) = keymap
        .split_once("\nxkb_types")
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "keymap has no types"))?;
    let (types, suffix) = section
        .split_once("\n};")
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "keymap types are not closed"))?;
    let mut count = types
        .lines()
        .filter(|line| line.trim_start().starts_with("type \""))
        .count();
    let mut result = format!("{prefix}\nxkb_types{types}");
    // Unnamed levels make some X servers report uninitialised atoms to readers.
    // X servers validate old type indexes before replacing symbols, so an update whose type
    // table is smaller than the one it replaces is rejected: never shrink the table. Padding every
    // keymap to 255 (the protocol's type-index cap, a CARD8 count) keeps the size constant across
    // layout changes. The padding types are harmless: no key's symbols reference them.
    // https://github.com/mirror/xserver/blob/master/xkb/xkb.c (_XkbSetMapChecks)
    for index in 0..255 {
        if count >= 255 {
            break;
        }
        let name = format!("\"TEHUTI_UNUSED_{index}\"");
        if !types.contains(&name) {
            result.push_str("\n\ttype ");
            result.push_str(&name);
            result.push_str(" { modifiers = None; map[None] = Level1; level_name[Level1] = \"Any\"; };");
            count = count.saturating_add(1);
        }
    }
    result.push_str("\n};");
    result.push_str(suffix);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::time::Duration;

    const STEP: Duration = Duration::from_millis(10);

    #[derive(Debug, Default)]
    struct Start {
        applied_at: Option<Duration>,
        attempts: Vec<Duration>,
        notices: Vec<Duration>,
    }

    fn start(accepts_from: Duration, until: Duration) -> Start {
        let mut sync = KeymapSync::default();
        let mut seen = Start::default();
        let mut now = Duration::ZERO;
        while now < until {
            let attempts = &mut seen.attempts;
            let failure = sync.poll(STEP, "norwegian", |keymap: &str| {
                attempts.push(now);
                let (sender, result) = std::sync::mpsc::channel();
                let answer = if now >= accepts_from {
                    Ok(())
                } else {
                    Err(Program::Keymap.ended(&"Cannot open display"))
                };
                sender.send(answer).unwrap();
                Ok(Upload {
                    submitted: keymap.to_owned(),
                    cancel: Arc::default(),
                    result,
                })
            });
            if failure.is_some() {
                seen.notices.push(now);
            }
            if seen.applied_at.is_none() && sync.applied == "norwegian" {
                seen.applied_at = Some(now);
            }
            now = now.saturating_add(STEP);
        }
        seen
    }

    #[test]
    fn the_keymap_reaches_an_x_server_soon_after_it_starts() {
        let seen = start(Duration::from_millis(300), Duration::from_secs(20));
        let applied = seen.applied_at.unwrap();
        assert!(applied <= Duration::from_secs(1), "applied at {applied:?}");
        assert_eq!(seen.attempts.len(), 3, "nothing is sent after it is applied");
    }

    #[test]
    fn a_starting_x_server_raises_no_notice() {
        let seen = start(Duration::from_millis(300), Duration::from_secs(20));
        assert_eq!(seen.notices, Vec::<Duration>::new());
    }

    #[test]
    fn a_keymap_that_keeps_failing_is_reported_once_and_tried_less_often() {
        let seen = start(Duration::MAX, Duration::from_mins(1));
        assert_eq!(seen.applied_at, None);
        assert_eq!(seen.notices.len(), 1, "{:?}", seen.notices);
        let gaps: Vec<_> = seen
            .attempts
            .windows(2)
            .map(|pair| pair[1].saturating_sub(pair[0]))
            .collect();
        assert!(gaps.is_sorted(), "{gaps:?}");
        assert!(gaps[0] >= Duration::from_millis(200), "{gaps:?}");
        let last = *gaps.last().unwrap();
        assert!(
            last >= Duration::from_secs(5) && last <= Duration::from_millis(5_100),
            "{gaps:?}"
        );
    }
}
