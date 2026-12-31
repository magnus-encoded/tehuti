#![expect(
    clippy::redundant_pub_crate,
    reason = "unreachable_pub requires crate visibility for these internal items"
)]

use core::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use std::{
    ffi::OsStr,
    io::{self, Read as _, Write as _},
    os::unix::process::CommandExt as _,
    process::{Child, Command, Stdio},
    time::Instant,
};

pub(crate) static NOTICES: std::sync::OnceLock<std::sync::mpsc::Sender<String>> = std::sync::OnceLock::new();

static SHOWN: std::sync::Mutex<Shown> = std::sync::Mutex::new(Shown(Vec::new()));

const REPEAT_AFTER: Duration = Duration::from_secs(600);

struct Shown(Vec<(String, Instant)>);

impl Shown {
    fn admits(&mut self, message: &str, now: Instant) -> bool {
        self.0
            .retain(|(_, at)| now.saturating_duration_since(*at) < REPEAT_AFTER);
        if self.0.iter().any(|(shown, _)| shown == message) {
            return false;
        }
        self.0.push((message.to_owned(), now));
        true
    }
}

pub(crate) fn notice(message: String) {
    let admitted = SHOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .admits(&message, Instant::now());
    if admitted && let Some(sender) = NOTICES.get() {
        let _sent = sender.send(message);
    }
}

pub(crate) fn curl_available(path: &std::path::Path) -> bool {
    let search = std::env::var_os("PATH").unwrap_or_default();
    if crate::system_menu::is_installed(&path.to_string_lossy(), &search) {
        return true;
    }
    let error = Failure::Missing(Program::Curl.name());
    tracing::warn!(%error, "install curl to enable this feature");
    notice(error.to_string());
    false
}

macro_rules! programs {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub(crate) enum Program { $($variant),+ }

        impl Program {
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$variant),+];

            pub(crate) const fn name(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }
        }
    };
}

programs! {
    Brightness => "brightnessctl",
    Curl => "curl",
    Dbus => "dbus-update-activation-environment",
    Ddc => "ddcutil",
    Encoder => "ffmpeg",
    Pulse => "pactl",
    Parec => "parec",
    Plugin => "plugin",
    Dump => "pw-dump",
    Record => "pw-record",
    Satellite => "xwayland-satellite",
    Speech => "tehuti-speech",
    Systemctl => "systemctl",
    Tailscale => "tailscale",
    Update => "tehuti-update",
    Volume => "wpctl",
    Keymap => "xkbcomp",
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failure {
    #[error("{0} not found")]
    Missing(&'static str),
    #[error("{0}: {1}")]
    Failed(&'static str, String),
    #[error("{0} timed out")]
    Timeout(&'static str),
    #[error("{0}: unreadable reply")]
    Unreadable(&'static str),
}

impl From<Failure> for io::Error {
    fn from(error: Failure) -> Self {
        let kind = match error {
            Failure::Missing(_) => io::ErrorKind::NotFound,
            Failure::Failed(..) => io::ErrorKind::Other,
            Failure::Timeout(_) => io::ErrorKind::TimedOut,
            Failure::Unreadable(_) => io::ErrorKind::InvalidData,
        };
        Self::new(kind, error)
    }
}

impl Program {
    pub(crate) fn at_path(self, path: impl AsRef<OsStr>) -> Invocation {
        Invocation {
            name: self.name(),
            command: crate::child_process::command(path),
        }
    }

    pub(crate) fn invoke(self) -> Invocation {
        self.at_path(self.name())
    }

    pub(crate) const fn unreadable(self) -> Failure {
        Failure::Unreadable(self.name())
    }
}

pub(crate) struct Invocation {
    name: &'static str,
    pub(crate) command: Command,
}

impl Invocation {
    pub(crate) fn run<T>(
        self,
        timeout: Duration,
        decode: impl FnOnce(&str) -> Option<T>,
    ) -> Result<T, Failure> {
        self.request(timeout, &[], None, decode)
    }

    pub(crate) fn request<T>(
        self,
        timeout: Duration,
        input: &[u8],
        cancel: Option<&AtomicBool>,
        decode: impl FnOnce(&str) -> Option<T>,
    ) -> Result<T, Failure> {
        let name = self.name;
        let bytes = self.capture(timeout, input, cancel, false)?;
        core::str::from_utf8(&bytes.output)
            .ok()
            .and_then(decode)
            .ok_or(Failure::Unreadable(name))
    }

    pub(crate) fn help(mut self) -> Result<String, Failure> {
        let name = self.name;
        let _args = self.command.arg("--help");
        let mut capture = self.capture(Duration::from_secs(2), &[], None, false)?;
        capture.output.push(b' ');
        capture.output.extend(capture.errors);
        String::from_utf8(capture.output).map_err(|_| Failure::Unreadable(name))
    }

    pub(crate) fn sample(self) -> Result<Vec<u8>, Failure> {
        let name = self.name;
        let audio = self.capture(Duration::from_secs(1), &[], None, true)?.output;
        if audio.is_empty() || !audio.len().is_multiple_of(2) {
            return Err(Failure::Unreadable(name));
        }
        Ok(audio)
    }

    fn capture(
        mut self,
        timeout: Duration,
        input: &[u8],
        cancel: Option<&AtomicBool>,
        sample: bool,
    ) -> Result<Capture, Failure> {
        let name = self.name;
        let mut child = self
            .command
            .process_group(0)
            .stdin(if input.is_empty() {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    Failure::Missing(name)
                } else {
                    Failure::Failed(name, error.to_string())
                }
            })?;
        let result = collect(&mut child, name, input, timeout, cancel, sample);
        if child.try_wait().ok().flatten().is_none() {
            crate::shutdown::terminate(&mut child, true);
        }
        result
    }
}

struct Capture {
    output: Vec<u8>,
    errors: Vec<u8>,
}

fn drain(pipe: &mut impl io::Read, bytes: &mut Vec<u8>, limit: usize) -> io::Result<()> {
    let remaining = limit.saturating_add(1).saturating_sub(bytes.len());
    match pipe
        .take(u64::try_from(remaining).unwrap_or_default())
        .read_to_end(bytes)
    {
        Err(error) if error.kind() != io::ErrorKind::WouldBlock => Err(error),
        _ => Ok(()),
    }
}

fn nonblock(
    stdout: &std::process::ChildStdout,
    stderr: &std::process::ChildStderr,
    stdin: Option<&std::process::ChildStdin>,
) -> io::Result<()> {
    use rustix::fs::{OFlags, fcntl_setfl};
    fcntl_setfl(stdout, OFlags::NONBLOCK)?;
    fcntl_setfl(stderr, OFlags::NONBLOCK)?;
    if let Some(pipe) = stdin {
        fcntl_setfl(pipe, OFlags::NONBLOCK)?;
    }
    Ok(())
}

fn write_input(stdin: &mut Option<std::process::ChildStdin>, input: &mut &[u8]) -> io::Result<()> {
    if let Some(pipe) = stdin {
        match pipe.write(input) {
            Ok(count) => *input = input.get(count..).unwrap_or_default(),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => *stdin = None,
            Err(error) => return Err(error),
        }
        if input.is_empty() {
            *stdin = None;
        }
    }
    Ok(())
}

fn collect(
    child: &mut Child,
    name: &'static str,
    mut input: &[u8],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    sample: bool,
) -> Result<Capture, Failure> {
    const LIMIT: usize = 4_194_304;
    let start = Instant::now();
    let failed = |error: io::Error| Failure::Failed(name, error.to_string());
    let mut stdout = child.stdout.take().ok_or(Failure::Unreadable(name))?;
    let mut stderr = child.stderr.take().ok_or(Failure::Unreadable(name))?;
    let mut stdin = child.stdin.take();
    nonblock(&stdout, &stderr, stdin.as_ref()).map_err(failed)?;
    let mut output = Vec::new();
    let mut errors = Vec::new();
    loop {
        let status = child.try_wait().map_err(failed)?;
        drain(&mut stdout, &mut output, LIMIT).map_err(failed)?;
        drain(&mut stderr, &mut errors, LIMIT).map_err(failed)?;
        if let Some(exit) = status {
            if !exit.success() {
                let message = String::from_utf8_lossy(if errors.is_empty() && !sample {
                    &output
                } else {
                    &errors
                });
                let line = message.lines().map(str::trim).find(|line| !line.is_empty());
                let reason = line.map_or_else(|| exit.to_string(), |text| format!("{exit}: {text:.200}"));
                return Err(Failure::Failed(name, reason));
            }
            if !input.is_empty() || output.len() > LIMIT {
                return Err(Failure::Unreadable(name));
            }
            return Ok(Capture { output, errors });
        }
        if output.len() > LIMIT || errors.len() > LIMIT {
            return Err(Failure::Unreadable(name));
        }
        if start.elapsed() >= timeout || cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return if sample && !output.is_empty() {
                Ok(Capture { output, errors })
            } else {
                Err(Failure::Timeout(name))
            };
        }
        write_input(&mut stdin, &mut input).map_err(failed)?;
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn a_failure_that_keeps_coming_back_is_shown_once_in_ten_minutes() {
        let mut shown = Shown(Vec::new());
        let start = Instant::now();
        let after = |seconds| start.checked_add(Duration::from_secs(seconds)).unwrap();
        assert!(shown.admits("xkbcomp not found", start));
        assert!(!shown.admits("xkbcomp not found", after(5)));
        assert!(!shown.admits("xkbcomp not found", after(599)));
        assert!(shown.admits("xkbcomp timed out", after(6)));
        assert!(shown.admits("xkbcomp not found", after(600)));
    }

    #[test]
    fn every_outside_program_reports_all_four_failures() {
        let root = tempfile::tempdir().unwrap();
        for program in Program::ALL {
            let name = program.name();
            let path = root.path().join(name);
            let run = || {
                program
                    .at_path(&path)
                    .run(Duration::from_millis(150), |text| text.trim().parse::<u32>().ok())
            };
            let install = |body: &str| {
                std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            };
            assert_eq!(run().unwrap_err().to_string(), format!("{name} not found"));
            install("echo 42; echo refused >&2; echo second >&2; exit 7");
            assert_eq!(
                run().unwrap_err().to_string(),
                format!("{name}: exit status: 7: refused")
            );
            install("exec /bin/sleep 30");
            assert_eq!(run().unwrap_err().to_string(), format!("{name} timed out"));
            install("echo nonsense");
            assert_eq!(
                run().unwrap_err().to_string(),
                format!("{name}: unreadable reply")
            );
            install("echo 42");
            assert_eq!(run().unwrap(), 42);
        }
    }
}
