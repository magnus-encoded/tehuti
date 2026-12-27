use core::{
    panic::AssertUnwindSafe,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};
use std::{
    collections::VecDeque,
    io::{self, Write as _},
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use super::{Line, Record};

pub const BATCH_SIZE: usize = 100;
pub const FLUSH_INTERVAL: Duration = Duration::from_secs(5);
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
pub const QUEUE_CAPACITY: usize = 1_000;
pub const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);
pub const SERVICE_NAME: &str = "tehuti";
pub const SCOPE_NAME: &str = "tehuti.modality_log";

const NANOS_PER_MS: u64 = 1_000_000;

#[must_use]
pub const fn service_version() -> &'static str {
    match option_env!("TEHUTI_VERSION") {
        Some(version) => version,
        None => env!("CARGO_PKG_VERSION"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    logs_url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EndpointError {
    #[error("otlp endpoint must start with http:// or https://")]
    MissingScheme,
    #[error("otlp endpoint is not a valid base url")]
    InvalidUrl,
}

impl Endpoint {
    /// # Errors
    /// Returns an error when the non-empty line is not a valid `http://` or `https://` base URL.
    pub fn parse(line: &str) -> Result<Option<Self>, EndpointError> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let Some(rest) = trimmed
            .strip_prefix("http://")
            .or_else(|| trimmed.strip_prefix("https://"))
        else {
            return Err(EndpointError::MissingScheme);
        };
        let base = trimmed.trim_end_matches('/');
        let rest_trimmed = rest.trim_end_matches('/');
        let host = rest_trimmed.split('/').next().unwrap_or_default();
        let valid_chars = base
            .chars()
            .all(|character| character.is_ascii_graphic() && !matches!(character, '"' | '\\' | '?' | '#'));
        if host.is_empty() || !valid_chars {
            return Err(EndpointError::InvalidUrl);
        }
        Ok(Some(Self {
            logs_url: format!("{base}/v1/logs"),
        }))
    }

    #[must_use]
    pub fn load(store: &crate::display_mode_store::Store) -> Option<Self> {
        match store.read() {
            Ok(None) => None,
            Ok(Some(first_line)) => match Self::parse(&first_line) {
                Ok(endpoint) => endpoint,
                Err(error) => {
                    tracing::warn!(
                        path = %store.path().display(),
                        %error,
                        "otlp endpoint ignored"
                    );
                    None
                }
            },
            Err(error) => {
                tracing::warn!(
                    path = %store.path().display(),
                    %error,
                    "otlp endpoint not read"
                );
                None
            }
        }
    }

    #[must_use]
    pub fn logs_url(&self) -> &str {
        &self.logs_url
    }
}

/// # Errors
/// Returns an error when neither the config directory nor home is available.
pub fn endpoint_store_from_env() -> io::Result<crate::display_mode_store::Store> {
    Ok(crate::display_mode_store::Store::new(
        crate::display_mode_store::config_root()?.join("tehuti/otlp-endpoint"),
    ))
}

fn attr_string(key: &str, value: &str) -> serde_json::Value {
    serde_json::json!({
        "key": key,
        "value": { "stringValue": value },
    })
}

fn attr_int(key: &str, value: u64) -> serde_json::Value {
    let signed = i64::try_from(value).unwrap_or(i64::MAX);
    serde_json::json!({
        "key": key,
        "value": { "intValue": signed.to_string() },
    })
}

fn record_body_and_attributes(record: &Record) -> (&'static str, Vec<serde_json::Value>) {
    let mut attributes = Vec::new();
    match record {
        Record::SessionStart => ("session_start", attributes),
        Record::SessionEnd => ("session_end", attributes),
        Record::Input {
            modality,
            app_id,
            key_class,
        } => {
            attributes.push(attr_string("tehuti.modality", modality.as_str()));
            if let Some(app) = app_id {
                attributes.push(attr_string("tehuti.app_id", app));
            }
            if let Some(class) = key_class {
                attributes.push(attr_string("tehuti.key_class", class.wire_str()));
            }
            ("input", attributes)
        }
        Record::Speech { outcome, app_id } => {
            attributes.push(attr_string("tehuti.outcome", outcome.wire_str()));
            if let Some(app) = app_id {
                attributes.push(attr_string("tehuti.app_id", app));
            }
            ("speech", attributes)
        }
        Record::Fallback {
            app_id,
            key_class,
            after_ms,
        } => {
            if let Some(app) = app_id {
                attributes.push(attr_string("tehuti.app_id", app));
            }
            attributes.push(attr_string("tehuti.key_class", key_class.wire_str()));
            attributes.push(attr_int("tehuti.after_ms", *after_ms));
            ("fallback", attributes)
        }
        Record::SurfaceOpened {
            surface,
            modality,
            app_id,
        } => {
            attributes.push(attr_string("tehuti.surface", surface.wire_str()));
            attributes.push(attr_string("tehuti.modality", modality.as_str()));
            if let Some(app) = app_id {
                attributes.push(attr_string("tehuti.app_id", app));
            }
            ("surface_opened", attributes)
        }
    }
}

#[must_use]
pub fn encode_batch(lines: &[Line]) -> serde_json::Value {
    let records: Vec<serde_json::Value> = lines
        .iter()
        .map(|line| {
            let (body, attributes) = record_body_and_attributes(&line.record);
            let time_unix_nano = line.time_unix_ms.saturating_mul(NANOS_PER_MS).to_string();
            serde_json::json!({
                "timeUnixNano": time_unix_nano,
                "body": { "stringValue": body },
                "attributes": attributes,
            })
        })
        .collect();
    serde_json::json!({
        "resourceLogs": [
            {
                "resource": {
                    "attributes": [
                        attr_string("service.name", SERVICE_NAME),
                        attr_string("service.version", service_version()),
                    ]
                },
                "scopeLogs": [
                    {
                        "scope": {
                            "name": SCOPE_NAME,
                        },
                        "logRecords": records,
                    }
                ]
            }
        ]
    })
}

pub trait Transport: Send + 'static {
    /// # Errors
    /// The request failed, was refused, timed out or was cancelled.
    fn post(&self, endpoint: &Endpoint, body: &str, timeout: Duration, cancel: &AtomicBool)
    -> io::Result<()>;
}

#[derive(Clone, Debug)]
pub struct CurlTransport {
    program: PathBuf,
}

impl Default for CurlTransport {
    fn default() -> Self {
        Self::program_at("curl".into())
    }
}

impl CurlTransport {
    pub const PACKAGE: &'static str = "curl";

    #[must_use]
    pub const fn program_at(program: PathBuf) -> Self {
        Self { program }
    }

    #[must_use]
    pub fn available(&self) -> bool {
        match std::process::Command::new(&self.program)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            Ok(_) => true,
            Err(error) => {
                tracing::warn!(
                    %error,
                    package = Self::PACKAGE,
                    "otlp activity log export needs curl; install the package to use it"
                );
                false
            }
        }
    }
}

fn format_max_time(timeout: Duration) -> String {
    let millis = timeout.subsec_millis();
    if timeout.as_secs() == 0 && millis == 0 {
        return "0.001".to_owned();
    }
    format!("{}.{millis:03}", timeout.as_secs())
}

impl Transport for CurlTransport {
    fn post(
        &self,
        endpoint: &Endpoint,
        body: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        if cancel.load(Ordering::Acquire) || timeout.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "otlp export cancelled"));
        }
        let max_time = format_max_time(timeout);
        let mut child = crate::child_process::command(&self.program)
            .args([
                "-q",
                "--silent",
                "--fail",
                "--max-time",
                &max_time,
                "--request",
                "POST",
                "--header",
                "Content-Type: application/json",
                "--header",
                "Expect:",
                "--data-binary",
                "@-",
                "--",
                endpoint.logs_url(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take()
            && let Err(error) = stdin.write_all(body.as_bytes())
        {
            drop(stdin);
            let _kill = child.kill();
            let _wait = child.wait();
            return Err(error);
        }
        wait_for_curl(&mut child, timeout, cancel)
    }
}

fn wait_for_curl(child: &mut std::process::Child, timeout: Duration, cancel: &AtomicBool) -> io::Result<()> {
    let started = Instant::now();
    let limit = timeout.saturating_add(Duration::from_millis(100));
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if cancel.load(Ordering::Acquire) || started.elapsed() > limit {
            let _kill = child.kill();
            let _wait = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "otlp export timed out"));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    if !status.success() {
        return Err(io::Error::other("otlp export request failed"));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub batch_size: usize,
    pub flush_interval: Duration,
    pub request_timeout: Duration,
    pub queue_capacity: usize,
    pub shutdown_wait: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            batch_size: BATCH_SIZE,
            flush_interval: FLUSH_INTERVAL,
            request_timeout: REQUEST_TIMEOUT,
            queue_capacity: QUEUE_CAPACITY,
            shutdown_wait: SHUTDOWN_WAIT,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    Running,
    Flush(Instant),
    Stop,
}

#[derive(Debug)]
struct QueueState {
    pending: VecDeque<Line>,
    first_queued_at: Option<Instant>,
    dropped_since_success: u64,
    mode: Mode,
    finished: bool,
}

#[derive(Debug)]
struct Shared {
    state: Mutex<QueueState>,
    wake: Condvar,
    done: Condvar,
    cancel: AtomicBool,
    dropped_total: Arc<AtomicU64>,
}

fn lock_state(mutex: &Mutex<QueueState>) -> MutexGuard<'_, QueueState> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
pub struct Exporter {
    shared: Arc<Shared>,
    config: Config,
}

impl Exporter {
    /// # Errors
    /// Returns an error when the export thread cannot be started.
    pub fn spawn<T: Transport>(endpoint: Endpoint, transport: T, config: Config) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(QueueState {
                pending: VecDeque::new(),
                first_queued_at: None,
                dropped_since_success: 0,
                mode: Mode::Running,
                finished: false,
            }),
            wake: Condvar::new(),
            done: Condvar::new(),
            cancel: AtomicBool::new(false),
            dropped_total: Arc::new(AtomicU64::new(0)),
        });
        let worker_shared = Arc::clone(&shared);
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        let _handle = std::thread::Builder::new()
            .name("otlp-modality-log".into())
            .spawn(move || {
                tracing::dispatcher::with_default(&dispatch, || {
                    run_worker(&worker_shared, &endpoint, &transport, config);
                });
            })?;
        Ok(Self { shared, config })
    }

    pub fn enqueue(&self, line: Line) {
        let notify = {
            let mut state = lock_state(&self.shared.state);
            if !matches!(state.mode, Mode::Running) {
                return;
            }
            if state.pending.len() >= self.config.queue_capacity {
                state.dropped_since_success = state.dropped_since_success.saturating_add(1);
                drop(state);
                let _previous = self.shared.dropped_total.fetch_add(1, Ordering::AcqRel);
                return;
            }
            let was_empty = state.pending.is_empty();
            state.pending.push_back(line);
            if was_empty {
                state.first_queued_at = Some(Instant::now());
                true
            } else {
                state.pending.len() >= self.config.batch_size.max(1)
            }
        };
        if notify {
            self.shared.wake.notify_one();
        }
    }

    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.shared.dropped_total.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn dropped_counter(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.shared.dropped_total)
    }

    pub fn flush_and_stop(&self) {
        let deadline = Instant::now()
            .checked_add(self.config.shutdown_wait)
            .unwrap_or_else(Instant::now);
        let mut state = lock_state(&self.shared.state);
        if matches!(state.mode, Mode::Stop) || state.finished {
            return;
        }
        state.mode = Mode::Flush(deadline);
        self.shared.wake.notify_all();
        while !state.finished {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                state.mode = Mode::Stop;
                drop(state);
                self.shared.cancel.store(true, Ordering::Release);
                self.shared.wake.notify_all();
                return;
            }
            let (next_state, _) = self
                .shared
                .done
                .wait_timeout(state, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            state = next_state;
        }
        drop(state);
    }

    pub fn stop_immediately(&self) {
        {
            let mut state = lock_state(&self.shared.state);
            state.mode = Mode::Stop;
            state.pending.clear();
            state.first_queued_at = None;
        }
        self.shared.cancel.store(true, Ordering::Release);
        self.shared.wake.notify_all();
    }
}

impl Drop for Exporter {
    fn drop(&mut self) {
        self.stop_immediately();
    }
}

fn pop_batch(state: &mut QueueState, batch_size: usize) -> Vec<Line> {
    let count = state.pending.len().min(batch_size.max(1));
    let batch: Vec<Line> = state.pending.drain(..count).collect();
    state.first_queued_at = (!state.pending.is_empty()).then(Instant::now);
    batch
}

fn next_batch(shared: &Shared, config: Config) -> Option<(Vec<Line>, Duration)> {
    let batch_size = config.batch_size.max(1);
    let mut state = lock_state(&shared.state);
    loop {
        match state.mode {
            Mode::Stop => {
                state.finished = true;
                shared.done.notify_all();
                return None;
            }
            Mode::Flush(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if state.pending.is_empty() || remaining.is_zero() {
                    state.finished = true;
                    shared.done.notify_all();
                    return None;
                }
                return Some((
                    pop_batch(&mut state, batch_size),
                    config.request_timeout.min(remaining),
                ));
            }
            Mode::Running => {
                if state.pending.len() >= batch_size {
                    return Some((pop_batch(&mut state, batch_size), config.request_timeout));
                }
                if let Some(first) = state.first_queued_at {
                    if state.pending.is_empty() {
                        state.first_queued_at = None;
                        continue;
                    }
                    let elapsed = first.elapsed();
                    if elapsed >= config.flush_interval {
                        return Some((pop_batch(&mut state, batch_size), config.request_timeout));
                    }
                    let wait = config.flush_interval.saturating_sub(elapsed);
                    let (next_state, _) = shared
                        .wake
                        .wait_timeout(state, wait)
                        .unwrap_or_else(PoisonError::into_inner);
                    state = next_state;
                } else {
                    state = shared.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }
}

fn record_dropped(shared: &Shared, count: u64) {
    {
        let mut state = lock_state(&shared.state);
        state.dropped_since_success = state.dropped_since_success.saturating_add(count);
    }
    let _previous = shared.dropped_total.fetch_add(count, Ordering::AcqRel);
}

fn take_dropped_since_success(shared: &Shared) -> u64 {
    let mut state = lock_state(&shared.state);
    core::mem::take(&mut state.dropped_since_success)
}

fn log_first_failure(error: &io::Error) {
    if error.kind() == io::ErrorKind::NotFound {
        tracing::warn!(
            %error,
            package = CurlTransport::PACKAGE,
            "otlp activity log export needs curl; install the package to use it"
        );
    } else {
        tracing::warn!(%error, "otlp activity log export failed");
    }
}

fn run_worker<T: Transport>(shared: &Arc<Shared>, endpoint: &Endpoint, transport: &T, config: Config) {
    let mut failing = false;
    while let Some((batch, timeout)) = next_batch(shared, config) {
        let count = u64::try_from(batch.len()).unwrap_or(u64::MAX);
        let body = encode_batch(&batch).to_string();
        let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
            transport.post(endpoint, &body, timeout, &shared.cancel)
        }))
        .unwrap_or_else(|_| Err(io::Error::other("otlp transport panicked")));
        match outcome {
            Ok(()) => {
                let dropped = take_dropped_since_success(shared);
                if failing || dropped > 0 {
                    failing = false;
                    tracing::info!(dropped, "otlp activity log export resumed");
                }
            }
            Err(error) => {
                if !shared.cancel.load(Ordering::Acquire) {
                    record_dropped(shared, count);
                    if !failing {
                        failing = true;
                        log_first_failure(&error);
                    }
                }
            }
        }
    }
}
