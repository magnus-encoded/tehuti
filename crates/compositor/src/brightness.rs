//! Hardware brightness control (sysfs backlight with DDC fallback) run away from the event loop.

use core::fmt;
use core::time::Duration;
use std::{
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::mpsc,
    time::Instant,
};
use tehuti_core::adjuster::{BRIGHTNESS_MAX, BRIGHTNESS_MIN, clamp_brightness};

const SYSFS_BACKLIGHT_ROOT: &str = "/sys/class/backlight";
const DDC_TIMEOUT: Duration = Duration::from_secs(3);
const BRIGHTNESSCTL_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Read,
    Set(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No sysfs backlight device or DDC display was found.
    NoDevice,
    /// A brightness read or write failed on an available backend.
    Failed(String),
    MissingI2cModule,
    NoI2cGroupAccess,
    MissingDdcutil,
    MonitorUnresponsive,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDevice => formatter.write_str("no backlight device"),
            Self::Failed(reason) => formatter.write_str(reason),
            Self::MissingI2cModule => formatter.write_str("i2c-dev module is not loaded"),
            Self::NoI2cGroupAccess => formatter.write_str("no I2C group access"),
            Self::MissingDdcutil => formatter.write_str("ddcutil is not installed"),
            Self::MonitorUnresponsive => formatter.write_str("monitor DDC unavailable"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Read(Result<u8, Error>),
    Set(Result<(), Error>),
}

#[derive(Debug)]
enum Work {
    Command(Request),
    Control(Request, crate::ctl::Responder),
    Sample(mpsc::Sender<Option<u8>>),
}

#[derive(Debug)]
pub struct Backend {
    requests: mpsc::Sender<(Work, Option<String>)>,
    replies: mpsc::Receiver<Reply>,
    written: mpsc::Receiver<u8>,
}

impl Backend {
    /// # Errors
    /// The worker thread could not be started.
    pub fn start() -> io::Result<Self> {
        Self::with_drivers(
            PathBuf::from(SYSFS_BACKLIGHT_ROOT),
            PathBuf::from("/sys/class/drm"),
            run_ddc,
            run_brightnessctl,
        )
    }

    /// Starts a worker backed by a custom sysfs directory and DDC runner, for tests.
    ///
    /// # Errors
    /// The worker thread could not be started.
    pub fn with_sysfs_and_ddc(
        sysfs_root: PathBuf,
        run_ddc: impl FnMut(&[String]) -> Result<String, Error> + Send + 'static,
    ) -> io::Result<Self> {
        Self::with_sysfs_ddc_and_drm(sysfs_root, PathBuf::new(), run_ddc)
    }

    /// Starts a worker with filesystem and DDC device boundaries supplied by the caller.
    ///
    /// # Errors
    /// The worker thread could not be started.
    pub fn with_sysfs_ddc_and_drm(
        sysfs_root: PathBuf,
        drm_root: PathBuf,
        run_ddc: impl FnMut(&[String]) -> Result<String, Error> + Send + 'static,
    ) -> io::Result<Self> {
        Self::with_drivers(sysfs_root, drm_root, run_ddc, |_, _| {
            Err(Error::Failed("permission denied writing backlight".into()))
        })
    }

    fn with_drivers(
        sysfs_root: PathBuf,
        drm_root: PathBuf,
        mut ddc: impl FnMut(&[String]) -> Result<String, Error> + Send + 'static,
        mut permission_fallback: impl FnMut(&str, u8) -> Result<(), Error> + Send + 'static,
    ) -> io::Result<Self> {
        let (requests, input) = mpsc::channel::<(Work, Option<String>)>();
        let (output, replies) = mpsc::channel();
        let (written_output, written) = mpsc::channel();
        let _worker = std::thread::Builder::new()
            .name("brightness".into())
            .spawn(move || {
                run_worker(
                    &sysfs_root,
                    &drm_root,
                    &mut ddc,
                    &mut permission_fallback,
                    &input,
                    &output,
                    &written_output,
                );
            })?;
        Ok(Self {
            requests,
            replies,
            written,
        })
    }

    /// # Errors
    /// The brightness worker exited.
    pub fn request(&self, request: Request) -> Result<(), String> {
        self.request_for_output(request, None)
    }

    /// Requests brightness on one connector, or the first DDC display when none is known.
    ///
    /// # Errors
    /// The brightness worker exited.
    pub fn request_for_output(&self, request: Request, connector: Option<String>) -> Result<(), String> {
        self.requests
            .send((Work::Command(request), connector))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn control(
        &self,
        request: Request,
        connector: Option<String>,
        sender: crate::ctl::Responder,
    ) -> Result<(), String> {
        self.requests
            .send((Work::Control(request, sender), connector))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn sample(
        &self,
        connector: Option<String>,
        sender: mpsc::Sender<Option<u8>>,
    ) -> Result<(), String> {
        self.requests
            .send((Work::Sample(sender), connector))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn poll_written(&self) -> impl Iterator<Item = u8> + '_ {
        self.written.try_iter()
    }

    pub fn poll(&self) -> impl Iterator<Item = Reply> + '_ {
        self.replies.try_iter()
    }
}

fn run_worker(
    sysfs_root: &Path,
    drm_root: &Path,
    ddc: &mut dyn FnMut(&[String]) -> Result<String, Error>,
    permission_fallback: &mut dyn FnMut(&str, u8) -> Result<(), Error>,
    input: &mpsc::Receiver<QueuedWork>,
    output: &mpsc::Sender<Reply>,
    written_output: &mpsc::Sender<u8>,
) {
    let mut ddc_max: Option<u64> = None;
    let mut selected = None;
    let mut pending = VecDeque::new();
    let mut unavailable = false;
    let mut selected_connector = None;
    loop {
        let Some((request, connector, samples)) = next_work(input, &mut pending, sysfs_root) else {
            break;
        };
        let selector = ddc_selector(drm_root, connector.as_deref());
        if selector != selected || connector != selected_connector {
            unavailable = false;
            selected_connector = connector;
            ddc_max = None;
            selected = selector;
        }
        let mut targeted_ddc = |args: &[String]| {
            let selected = selected.as_ref().ok_or(Error::MonitorUnresponsive)?;
            let mut targeted = args.to_vec();
            targeted.extend(selected.iter().cloned());
            ddc(&targeted)
        };
        let (request, responder) = match request {
            Work::Command(command) => (command, None),
            Work::Control(command, sender) => (command, Some(sender)),
            Work::Sample(sender) => {
                let value = sample_brightness(sysfs_root, &mut ddc_max, &mut unavailable, &mut targeted_ddc);
                let _sent = sender.send(value);
                continue;
            }
        };
        let reply = handle_request(
            request,
            sysfs_root,
            &mut ddc_max,
            &mut targeted_ddc,
            permission_fallback,
        );
        if matches!(reply, Reply::Read(Err(_))) && find_sysfs_device(sysfs_root).is_none() {
            unavailable = true;
        }
        if let Request::Set(value) = request {
            let value = matches!(reply, Reply::Set(Ok(()))).then(|| clamp_brightness(value));
            if value.is_some() {
                unavailable = false;
            }
            publish_written(value, written_output, samples);
        }
        if let Some(sender) = responder {
            let _sent = sender.send(control_reply(request, reply));
        } else if output.send(reply).is_err() {
            break;
        }
    }
}

fn control_reply(request: Request, reply: Reply) -> Result<crate::ctl::Reply, String> {
    let level = match (request, reply) {
        (_, Reply::Read(result)) => result.map_err(|error| error.to_string())?,
        (Request::Set(value), Reply::Set(result)) => {
            result.map_err(|error| error.to_string())?;
            clamp_brightness(value)
        }
        (Request::Read, Reply::Set(_)) => return Err("missing brightness reading".into()),
    };
    Ok(crate::ctl::Reply::Brightness {
        brightness: level.try_into()?,
    })
}

fn publish_written(value: Option<u8>, output: &mpsc::Sender<u8>, samples: Vec<SampleSender>) {
    if let Some(value) = value {
        let _sent = output.send(value);
    }
    for sender in samples {
        let _sent = sender.send(value);
    }
}

type QueuedWork = (Work, Option<String>);
type SampleSender = mpsc::Sender<Option<u8>>;

fn next_work(
    input: &mpsc::Receiver<QueuedWork>,
    pending: &mut VecDeque<QueuedWork>,
    sysfs_root: &Path,
) -> Option<(Work, Option<String>, Vec<SampleSender>)> {
    if pending.is_empty() {
        let work = input.recv().ok()?;
        pending.push_back(work);
    }
    pending.extend(input.try_iter());
    let index = pending
        .iter()
        .position(|(work, _)| !matches!(work, Work::Sample(_)))
        .unwrap_or(0);
    let (mut request, connector) = pending.remove(index)?;
    let mut samples = Vec::new();
    if matches!(request, Work::Command(Request::Set(_))) {
        while let Some((next, next_connector)) = pending.pop_front() {
            if next_connector == connector {
                match next {
                    Work::Sample(sender) => samples.push(sender),
                    Work::Command(Request::Set(_)) if find_sysfs_device(sysfs_root).is_none() => {
                        request = next;
                    }
                    other @ (Work::Command(_) | Work::Control(..)) => {
                        pending.push_front((other, next_connector));
                        break;
                    }
                }
            } else {
                pending.push_front((next, next_connector));
                break;
            }
        }
        pending.retain(|(work, target)| {
            if target == &connector
                && let Work::Sample(sender) = work
            {
                samples.push(sender.clone());
                false
            } else {
                true
            }
        });
    }
    Some((request, connector, samples))
}

fn sample_brightness(
    sysfs_root: &Path,
    ddc_max: &mut Option<u64>,
    unavailable: &mut bool,
    ddc: &mut dyn FnMut(&[String]) -> Result<String, Error>,
) -> Option<u8> {
    if *unavailable && find_sysfs_device(sysfs_root).is_none() {
        return None;
    }
    let value = read_brightness(sysfs_root, ddc_max, ddc);
    *unavailable = value.is_err() && find_sysfs_device(sysfs_root).is_none();
    value.ok()
}

fn handle_request(
    request: Request,
    sysfs_root: &Path,
    ddc_max: &mut Option<u64>,
    ddc: &mut dyn FnMut(&[String]) -> Result<String, Error>,
    permission_fallback: &mut dyn FnMut(&str, u8) -> Result<(), Error>,
) -> Reply {
    match request {
        Request::Read => Reply::Read(read_brightness(sysfs_root, ddc_max, ddc)),
        Request::Set(value) => {
            if find_sysfs_device(sysfs_root).is_none()
                && ddc_max.is_none()
                && let Err(error) = read_brightness(sysfs_root, ddc_max, ddc)
            {
                return Reply::Set(Err(error));
            }
            Reply::Set(write_brightness(
                sysfs_root,
                clamp_brightness(value),
                *ddc_max,
                ddc,
                permission_fallback,
            ))
        }
    }
}

fn ddc_selector(drm_root: &Path, connector: Option<&str>) -> Option<Vec<String>> {
    if let Some(connector) = connector
        && let Ok(entries) = std::fs::read_dir(drm_root)
    {
        let mut paths: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            let matches = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.split_once('-'))
                .is_some_and(|(_, name)| name == connector);
            if !matches {
                continue;
            }
            if let Ok(buses) = std::fs::read_dir(path.join("ddc/i2c-dev")) {
                for entry in buses.flatten() {
                    if let Some(bus) = entry
                        .file_name()
                        .to_str()
                        .and_then(|name| name.strip_prefix("i2c-"))
                        && bus.parse::<u32>().is_ok()
                    {
                        return Some(vec!["--bus".into(), bus.into()]);
                    }
                }
            }
        }
    }
    connector.is_none().then(|| vec!["--display".into(), "1".into()])
}

fn read_brightness(
    sysfs_root: &Path,
    ddc_max: &mut Option<u64>,
    ddc: &mut dyn FnMut(&[String]) -> Result<String, Error>,
) -> Result<u8, Error> {
    if let Some(device) = find_sysfs_device(sysfs_root) {
        return read_sysfs(&device);
    }
    let output = ddc(&["getvcp".into(), "10".into(), "--terse".into()])?;
    let (current, max) = parse_ddc_terse(&output)?;
    *ddc_max = Some(max);
    Ok(raw_to_percent(current, max))
}

fn write_brightness(
    sysfs_root: &Path,
    percent: u8,
    ddc_max: Option<u64>,
    ddc: &mut dyn FnMut(&[String]) -> Result<String, Error>,
    permission_fallback: &mut dyn FnMut(&str, u8) -> Result<(), Error>,
) -> Result<(), Error> {
    if let Some(device) = find_sysfs_device(sysfs_root) {
        return write_sysfs(&device, percent, permission_fallback);
    }
    let max = ddc_max.unwrap_or(100);
    let target = percent_to_raw(percent, max);
    let _output = ddc(&["setvcp".into(), "10".into(), target.to_string()])?;
    Ok(())
}

/// Converts a raw sysfs or DDC reading into a clamped percentage (`1..=100`).
#[must_use]
pub fn raw_to_percent(raw: u64, max: u64) -> u8 {
    if max == 0 {
        return BRIGHTNESS_MIN;
    }
    let clamped = raw.min(max);
    let rounded = u128::from(clamped)
        .saturating_mul(100)
        .saturating_add(u128::from(max / 2))
        .checked_div(u128::from(max))
        .unwrap_or_default();
    let percent = u8::try_from(rounded).unwrap_or(BRIGHTNESS_MAX);
    clamp_brightness(percent)
}

/// Converts a brightness percentage (`1..=100`) into a raw value in `1..=max` (or `0` when `max == 0`).
#[must_use]
pub fn percent_to_raw(percent: u8, max: u64) -> u64 {
    if max == 0 {
        return 0;
    }
    let clamped = clamp_brightness(percent);
    let rounded = u128::from(clamped)
        .saturating_mul(u128::from(max))
        .saturating_add(50)
        .checked_div(100)
        .unwrap_or_default();
    u64::try_from(rounded).unwrap_or(max).clamp(1, max)
}

/// Parses `ddcutil getvcp 10 --terse` output (`VCP 10 C <current> <max>`).
///
/// # Errors
/// Returns [`Error::Failed`] when no valid continuous VCP 10 line is present.
pub fn parse_ddc_terse(text: &str) -> Result<(u64, u64), Error> {
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if let ["VCP", "10", "C", current, max, ..] = tokens.as_slice() {
            let current: u64 = current
                .parse()
                .map_err(|_| Error::Failed("invalid DDC brightness value".into()))?;
            let max: u64 = max
                .parse()
                .map_err(|_| Error::Failed("invalid DDC maximum value".into()))?;
            if max == 0 {
                return Err(Error::Failed("DDC maximum brightness is zero".into()));
            }
            return Ok((current, max));
        }
    }
    Err(Error::Failed("invalid DDC brightness reply".into()))
}

struct SysfsDevice {
    name: String,
    brightness_path: PathBuf,
    actual_path: PathBuf,
    max: u64,
    rank: u8,
}

fn find_sysfs_device(root: &Path) -> Option<SysfsDevice> {
    let entries = std::fs::read_dir(root).ok()?;
    let mut best: Option<SysfsDevice> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(max) = read_u64(&path.join("max_brightness")) else {
            continue;
        };
        if max == 0 {
            continue;
        }
        let brightness_path = path.join("brightness");
        let actual_path = path.join("actual_brightness");
        if !brightness_path.exists() && !actual_path.exists() {
            continue;
        }
        let rank = sysfs_type_rank(&path.join("type"));
        let candidate = SysfsDevice {
            name,
            brightness_path,
            actual_path,
            max,
            rank,
        };
        let replace = best.as_ref().is_none_or(|chosen| {
            candidate.rank < chosen.rank || (candidate.rank == chosen.rank && candidate.name < chosen.name)
        });
        if replace {
            best = Some(candidate);
        }
    }
    best
}

fn sysfs_type_rank(path: &Path) -> u8 {
    match std::fs::read_to_string(path).ok().as_deref().map(str::trim) {
        Some("raw") => 0,
        Some("platform") => 1,
        Some("firmware") => 2,
        _ => 3,
    }
}

fn read_u64(path: &Path) -> Result<u64, Error> {
    let text = std::fs::read_to_string(path).map_err(|error| Error::Failed(error.to_string()))?;
    text.trim()
        .parse::<u64>()
        .map_err(|_| Error::Failed("invalid backlight value".into()))
}

fn read_sysfs(device: &SysfsDevice) -> Result<u8, Error> {
    let raw = read_u64(&device.actual_path).or_else(|_| read_u64(&device.brightness_path))?;
    Ok(raw_to_percent(raw, device.max))
}

fn write_sysfs(
    device: &SysfsDevice,
    percent: u8,
    permission_fallback: &mut dyn FnMut(&str, u8) -> Result<(), Error>,
) -> Result<(), Error> {
    let raw = percent_to_raw(percent, device.max);
    match std::fs::write(&device.brightness_path, raw.to_string()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            permission_fallback(&device.name, percent)
        }
        Err(error) => Err(Error::Failed(error.to_string())),
    }
}

fn run_command(program: &str, args: &[String], timeout: Duration) -> Result<Output, Error> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                Error::NoDevice
            } else {
                Error::Failed(error.to_string())
            }
        })?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(10));
            }
            result => {
                let _killed = child.kill();
                let _reaped = child.wait();
                return Err(Error::Failed(result.err().map_or_else(
                    || "brightness command timed out".into(),
                    |error| error.to_string(),
                )));
            }
        }
    }
    child
        .wait_with_output()
        .map_err(|error| Error::Failed(error.to_string()))
}

fn run_ddc(args: &[String]) -> Result<String, Error> {
    let has_i2c = std::fs::read_dir("/dev").is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("i2c-"))
        })
    });
    run_ddc_with(args, has_i2c, |args| run_command("ddcutil", args, DDC_TIMEOUT))
}

fn run_ddc_with(
    args: &[String],
    has_i2c: bool,
    command: impl FnOnce(&[String]) -> Result<Output, Error>,
) -> Result<String, Error> {
    if !has_i2c {
        return Err(Error::MissingI2cModule);
    }
    let output = command(args).map_err(|error| match error {
        Error::NoDevice => Error::MissingDdcutil,
        Error::Failed(_)
        | Error::MissingI2cModule
        | Error::NoI2cGroupAccess
        | Error::MissingDdcutil
        | Error::MonitorUnresponsive => Error::MonitorUnresponsive,
    })?;
    if !output.status.success() {
        let diagnostics = format!(
            "{} {}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        )
        .to_lowercase();
        return Err(parse_ddc_failure(&diagnostics));
    }
    String::from_utf8(output.stdout).map_err(|error| Error::Failed(error.to_string()))
}

fn parse_ddc_failure(diagnostics: &str) -> Error {
    let diagnostics = diagnostics.to_lowercase();
    if diagnostics.contains("permission denied")
        || diagnostics.contains("access denied")
        || diagnostics.contains("does not have read/write access")
    {
        Error::NoI2cGroupAccess
    } else if diagnostics.contains("i2c-dev") && diagnostics.contains("not loaded") {
        Error::MissingI2cModule
    } else {
        Error::MonitorUnresponsive
    }
}

fn run_brightnessctl(device: &str, percent: u8) -> Result<(), Error> {
    let args = [
        "--device".into(),
        device.into(),
        "set".into(),
        format!("{percent}%"),
    ];
    let output = run_command("brightnessctl", &args, BRIGHTNESSCTL_TIMEOUT).map_err(|error| match error {
        Error::NoDevice => Error::Failed("permission denied writing backlight".into()),
        other @ (Error::Failed(_)
        | Error::MissingI2cModule
        | Error::NoI2cGroupAccess
        | Error::MissingDdcutil
        | Error::MonitorUnresponsive) => other,
    })?;
    if !output.status.success() {
        return Err(Error::Failed("brightnessctl failed".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Backend, Error, Reply, Request, run_ddc_with};
    use core::time::Duration;
    use std::{os::unix::process::ExitStatusExt, process::Output, time::Instant};

    #[test]
    fn queued_set_answers_two_samples_without_reading_ddc() {
        let sysfs = tempfile::tempdir().unwrap();
        let (started, wait) = std::sync::mpsc::channel();
        let (resume, blocked) = std::sync::mpsc::channel();
        let reads = std::sync::Arc::new(core::sync::atomic::AtomicUsize::new(0));
        let counted = reads.clone();
        let mut first_write = true;
        let backend = Backend::with_sysfs_and_ddc(sysfs.path().to_path_buf(), move |args| {
            if args[0] == "getvcp" {
                let _previous = counted.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
            } else if first_write {
                first_write = false;
                started.send(()).unwrap();
                blocked.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            Ok("VCP 10 C 40 100".into())
        })
        .unwrap();
        backend.request(Request::Set(45)).unwrap();
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        reads.store(0, core::sync::atomic::Ordering::SeqCst);
        let (sender, samples) = std::sync::mpsc::channel();
        backend.sample(None, sender.clone()).unwrap();
        backend.sample(None, sender).unwrap();
        backend.request(Request::Set(70)).unwrap();
        resume.send(()).unwrap();
        for _ in 0..2 {
            assert_eq!(samples.recv_timeout(Duration::from_secs(2)).unwrap(), Some(70));
        }
        assert_eq!(reads.load(core::sync::atomic::Ordering::SeqCst), 0);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut written = Vec::new();
        while written.len() < 2 {
            written.extend(backend.poll_written());
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(written, [45, 70]);
    }

    #[test]
    fn failed_corner_read_disables_ddc_until_a_successful_set() {
        let sysfs = tempfile::tempdir().unwrap();
        let calls = std::sync::Arc::new(core::sync::atomic::AtomicUsize::new(0));
        let counted = calls.clone();
        let backend = Backend::with_sysfs_and_ddc(sysfs.path().to_path_buf(), move |_| {
            let call = counted.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
            if call == 0 {
                Err(Error::MonitorUnresponsive)
            } else {
                Ok("VCP 10 C 40 100".into())
            }
        })
        .unwrap();
        let (sender, samples) = std::sync::mpsc::channel();
        for _ in 0..4 {
            backend.sample(None, sender.clone()).unwrap();
            assert_eq!(samples.recv_timeout(Duration::from_secs(2)).unwrap(), None);
        }
        assert_eq!(calls.load(core::sync::atomic::Ordering::SeqCst), 1);
        backend.request(Request::Set(60)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(reply) = backend.poll().next() {
                assert_eq!(reply, Reply::Set(Ok(())));
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        backend.sample(None, sender).unwrap();
        assert_eq!(samples.recv_timeout(Duration::from_secs(2)).unwrap(), Some(40));
        assert_eq!(calls.load(core::sync::atomic::Ordering::SeqCst), 4);
    }

    #[test]
    fn backend_classifies_ddc_failures() {
        for (has_i2c, command_result, expected) in [
            (false, Err(Error::NoDevice), Error::MissingI2cModule),
            (true, Err(Error::NoDevice), Error::MissingDdcutil),
            (
                true,
                Err(Error::Failed("timed out".into())),
                Error::MonitorUnresponsive,
            ),
            (
                true,
                Ok("open /dev/i2c-4: Permission denied"),
                Error::NoI2cGroupAccess,
            ),
            (true, Ok("Access denied"), Error::NoI2cGroupAccess),
            (
                true,
                Ok("User does not have read/write access to /dev/i2c-4"),
                Error::NoI2cGroupAccess,
            ),
            (true, Ok("i2c-dev module is not loaded"), Error::MissingI2cModule),
            (true, Ok("No displays found"), Error::MonitorUnresponsive),
            (true, Ok("DDC communication failed"), Error::MonitorUnresponsive),
        ] {
            let sysfs = tempfile::tempdir().unwrap();
            let backend = Backend::with_sysfs_and_ddc(sysfs.path().to_path_buf(), move |args| {
                run_ddc_with(args, has_i2c, |_| {
                    command_result.clone().map(|diagnostics| Output {
                        status: std::process::ExitStatus::from_raw(256),
                        stdout: Vec::new(),
                        stderr: diagnostics.as_bytes().to_vec(),
                    })
                })
            })
            .unwrap();
            for request in [Request::Read, Request::Set(40)] {
                backend.request(request).unwrap();
                let deadline = Instant::now().checked_add(Duration::from_secs(2)).unwrap();
                let reply = loop {
                    if let Some(reply) = backend.poll().next() {
                        break reply;
                    }
                    assert!(Instant::now() < deadline, "brightness reply timed out");
                    std::thread::yield_now();
                };
                let expected = match request {
                    Request::Read => Reply::Read(Err(expected.clone())),
                    Request::Set(_) => Reply::Set(Err(expected.clone())),
                };
                assert_eq!(reply, expected);
            }
        }
    }
}
