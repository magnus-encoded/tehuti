//! Versioned session control, separate from synthetic input.
use core::time::Duration;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{self, BufRead, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::mpsc,
    time::Instant,
};

pub(crate) const MAX_PEERS: usize = 32;
const LIMIT: usize = 65_536;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(try_from = "u8")]
pub struct Percentage(u8);

impl TryFrom<u8> for Percentage {
    type Error = &'static str;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value <= 100 {
            Ok(Self(value))
        } else {
            Err("percentage must be from 0 to 100")
        }
    }
}

impl From<Percentage> for u8 {
    fn from(value: Percentage) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Volume {
    Read,
    Set(Percentage),
    Mute,
    Unmute,
    Toggle,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Audio {
    Inputs,
    Outputs,
    SetOutput(u32),
    NextOutput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wallpaper {
    List,
    Set(String),
    Next,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Record {
    Start,
    Stop,
    Toggle,
    Status,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Settings {
    Open,
    Close,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Update {
    Status,
    Check,
    Apply,
    Rollback,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Reply {
    Volume {
        volume: Percentage,
        muted: bool,
    },
    Inputs {
        inputs: Vec<Value>,
    },
    Outputs {
        outputs: Vec<Value>,
    },
    Output {
        #[serde(rename = "id")]
        node_id: u32,
        changed: bool,
    },
    Brightness {
        brightness: Percentage,
    },
    Recording {
        recording: bool,
    },
    Settings {
        open: bool,
    },
    Update {
        installed: Option<String>,
        previous: Option<String>,
        available: Option<String>,
        channel: &'static str,
        running: bool,
    },
}

pub(crate) type Responder = mpsc::Sender<Result<Reply, String>>;

#[derive(Debug)]
pub enum Response {
    Ready(Value),
    Pending(mpsc::Receiver<Result<Reply, String>>),
}

impl Command {
    const fn timeout(&self) -> Duration {
        if matches!(
            self,
            Self::Update {
                action: Update::Check
            }
        ) {
            CHECK_TIMEOUT
        } else {
            REQUEST_TIMEOUT
        }
    }

    pub(crate) const fn changes_controls(&self) -> bool {
        matches!(
            self,
            Self::Volume {
                action: Volume::Set(_) | Volume::Mute | Volume::Unmute | Volume::Toggle
            } | Self::Audio {
                action: Audio::SetOutput(_) | Audio::NextOutput
            } | Self::Wallpaper {
                action: Wallpaper::Set(_) | Wallpaper::Next
            } | Self::Brightness { percent: Some(_) }
                | Self::Record {
                    action: Record::Start | Record::Stop | Record::Toggle
                }
                | Self::Settings { .. }
                | Self::PluginRestart { .. }
                | Self::Update {
                    action: Update::Apply | Update::Rollback
                }
        )
    }
}

impl Response {
    #[must_use]
    pub fn ready(self) -> Option<Value> {
        match self {
            Self::Ready(value) => Some(value),
            Self::Pending(_) => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[serde(rename = "v")]
    pub version: u8,
    pub command: Command,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "name", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Status,
    Volume {
        action: Volume,
    },
    Audio {
        action: Audio,
    },
    Wallpaper {
        action: Wallpaper,
    },
    Brightness {
        percent: Option<Percentage>,
    },
    Record {
        action: Record,
    },
    Settings {
        action: Settings,
    },
    Update {
        action: Update,
    },
    Windows,
    Workspaces,
    Outputs,
    Events,
    EventsSnapshot,
    Layout {
        action: tehuti_protocol::LayoutAction,
    },
    Focus {
        #[serde(rename = "id")]
        identity: u64,
    },
    Close {
        #[serde(rename = "id")]
        identity: Option<u64>,
    },
    Launch {
        app: String,
    },
    LaunchCommand {
        program: String,
        arguments: Vec<String>,
    },
    Notice {
        text: String,
    },
    DisplayMode {
        mode: String,
    },
    DisplayScale {
        scale: u32,
    },
    Shot {
        path: PathBuf,
    },
    ShotWindow {
        path: PathBuf,
    },
    ContextList,
    ContextActive,
    ContextReload,
    ContextCheck {
        path: Option<PathBuf>,
    },
    PluginList,
    PluginRestart {
        plugin: String,
    },
    SessionRestart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Size {
    pub width: i32,
    pub height: i32,
}

/// Session state, pad usage, window lifecycle and count-only keyboard summaries.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Button {
        sequence: u64,
        name: tehuti_protocol::ButtonName,
        state: tehuti_protocol::ButtonState,
    },
    Sticks {
        sequence: u64,
        left: (i16, i16),
        right: (i16, i16),
    },
    KeyboardSummary {
        sequence: u64,
        inputs: std::collections::BTreeMap<String, u64>,
        character_edits: u64,
        word_edits: u64,
    },
    WindowAdded {
        sequence: u64,
        #[serde(rename = "id")]
        identity: u64,
        app_id: Option<String>,
        title: Option<String>,
    },
    WindowRemoved {
        sequence: u64,
        #[serde(rename = "id")]
        identity: u64,
        app_id: Option<String>,
        title: Option<String>,
    },
    WindowConfigured {
        sequence: u64,
        #[serde(rename = "id")]
        identity: u64,
        size: Size,
    },
    WindowCommitted {
        sequence: u64,
        #[serde(rename = "id")]
        identity: u64,
        size: Size,
    },
    Focus {
        #[serde(rename = "id")]
        identity: Option<u64>,
        focused: bool,
    },
    Context {
        app_id: String,
        title: Option<String>,
    },
    Workspace {
        #[serde(rename = "id")]
        identity: u64,
        focused: bool,
    },
    Window {
        #[serde(rename = "id")]
        identity: u64,
        focused: bool,
    },
    Mode {
        name: String,
        width: i32,
        height: i32,
        refresh_mhz: i32,
        scale: f64,
    },
    Notice {
        text: String,
    },
}

/// # Errors
/// Requires the session's runtime directory.
pub fn socket_path() -> io::Result<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(|directory| PathBuf::from(directory).join("tehuti-control/ctl"))
        .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subscription {
    None,
    Events,
    Snapshot,
}

#[derive(Debug)]
struct Peer {
    stream: UnixStream,
    input: Vec<u8>,
    output: Vec<u8>,
    pending: VecDeque<Vec<u8>>,
    written: usize,
    started: Instant,
    timeout: Duration,
    subscription: Subscription,
    waiting: Option<mpsc::Receiver<Result<Reply, String>>>,
    last: Option<Value>,
    last_state: Vec<Value>,
    log_cursor: u64,
    sequence: u64,
}

#[derive(Debug)]
pub struct Server {
    listener: UnixListener,
    path: PathBuf,
    peers: Vec<Peer>,
}

impl Server {
    /// # Errors
    /// Refuses nonprivate directories and existing live sockets.
    pub fn bind(path: PathBuf) -> io::Result<Self> {
        let directory = path
            .parent()
            .ok_or_else(|| io::Error::other("missing control directory"))?;
        if let Err(error) = std::fs::DirBuilder::new().mode(0o700).create(directory)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
        let metadata = std::fs::symlink_metadata(directory)?;
        if !metadata.is_dir()
            || metadata.mode() & 0o077 != 0
            || metadata.uid() != rustix::process::getuid().as_raw()
        {
            return Err(io::Error::other(
                "control directory must be private and owned by the session user",
            ));
        }
        if let Ok(socket_metadata) = std::fs::symlink_metadata(&path) {
            if !socket_metadata.file_type().is_socket() {
                return Err(io::Error::other("control path is not a socket"));
            }
            match UnixStream::connect(&path) {
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(&path)?;
                }
                _ => return Err(io::Error::other("another session owns the control socket")),
            }
        }
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            path,
            peers: vec![],
        })
    }

    /// Services bounded requests; slow subscribers are disconnected.
    pub fn poll(&mut self, mut execute: impl FnMut(Command) -> Result<Response, String>) {
        for _ in 0..16 {
            if self.peers.len() >= MAX_PEERS {
                break;
            }
            let Ok((stream, _)) = self.listener.accept() else {
                break;
            };
            if !same_user(&stream) || stream.set_nonblocking(true).is_err() {
                continue;
            }
            self.peers.push(Peer {
                stream,
                input: vec![],
                output: vec![],
                pending: VecDeque::new(),
                written: 0,
                started: Instant::now(),
                timeout: REQUEST_TIMEOUT,
                subscription: Subscription::None,
                waiting: None,
                last: None,
                last_state: vec![],
                log_cursor: 0,
                sequence: 0,
            });
        }
        self.peers.retain_mut(|peer| service(peer, &mut execute));
    }
}

fn same_user(stream: &UnixStream) -> bool {
    rustix::net::sockopt::socket_peercred(stream)
        .is_ok_and(|credentials| credentials.uid == rustix::process::getuid())
}

fn service(peer: &mut Peer, execute: &mut impl FnMut(Command) -> Result<Response, String>) -> bool {
    let subscribed = peer.subscription != Subscription::None;
    if peer.started.elapsed() > peer.timeout
        && (!subscribed || !peer.output.is_empty() || !peer.pending.is_empty())
    {
        return false;
    }
    if subscribed {
        let mut probe = [0; 1];
        match peer.stream.read(&mut probe) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            _ => return false,
        }
    }
    if peer.output.is_empty() && peer.pending.is_empty() {
        match peer.subscription {
            Subscription::None => {
                if !read_request(peer, execute) {
                    return false;
                }
                if peer.pending.is_empty() {
                    return true;
                }
            }
            Subscription::Events => {
                if !poll_events(peer, execute) {
                    return false;
                }
            }
            Subscription::Snapshot => {
                if !poll_snapshot(peer, execute) {
                    return false;
                }
            }
        }
    }
    write_output(peer)
}

fn read_request(peer: &mut Peer, execute: &mut impl FnMut(Command) -> Result<Response, String>) -> bool {
    if let Some(waiting) = &peer.waiting {
        let result = match waiting.try_recv() {
            Ok(reply) => reply.map(|value| json!(value)),
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => Err("device worker unavailable".into()),
        };
        return queue_response(peer, result);
    }
    let mut buffer = [0; 4096];
    match peer.stream.read(&mut buffer) {
        Ok(0) => return false,
        Ok(count) => peer
            .input
            .extend_from_slice(buffer.get(..count).unwrap_or_default()),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return true,
        Err(_) => return false,
    }
    if peer.input.len() > LIMIT {
        return false;
    }
    let Some(end) = peer.input.iter().position(|byte| *byte == b'\n') else {
        return true;
    };
    let result = decode_request(peer.input.get(..end).unwrap_or_default()).and_then(|request| {
        if request.version != 1 {
            return Err("unsupported ctl version".into());
        }
        peer.subscription = if matches!(request.command, Command::Events) {
            Subscription::Events
        } else if matches!(request.command, Command::EventsSnapshot) {
            Subscription::Snapshot
        } else {
            Subscription::None
        };
        peer.timeout = request.command.timeout();
        execute(request.command)
    });
    match result {
        Ok(Response::Pending(waiting)) => {
            peer.waiting = Some(waiting);
            true
        }
        Ok(Response::Ready(value)) => queue_response(peer, Ok(value)),
        Err(error) => queue_response(peer, Err(error)),
    }
}

fn queue_response(peer: &mut Peer, result: Result<Value, String>) -> bool {
    let reply = match result {
        Ok(value) if peer.subscription == Subscription::Events => {
            let Value::Array(items) = value else {
                return false;
            };
            let (state_items, log_items) = split_events(items);
            peer.log_cursor = max_sequence(&log_items);
            peer.last_state = tracked_state(&state_items);
            json!({"v": 1, "event": "state", "sequence": 0, "data": state_items})
        }
        Ok(value) if peer.subscription == Subscription::Snapshot => {
            peer.last = Some(value.clone());
            json!({"v": 1, "event": "state", "sequence": 0, "data": value})
        }
        Ok(value) => json!({"v": 1, "ok": value}),
        Err(error) => {
            peer.subscription = Subscription::None;
            json!({"v": 1, "error": error})
        }
    };
    queue_line(peer, &reply)
}

fn poll_events(peer: &mut Peer, execute: &mut impl FnMut(Command) -> Result<Response, String>) -> bool {
    let Ok(Response::Ready(Value::Array(items))) = execute(Command::Events) else {
        return false;
    };
    let (state_items, log_items) = split_events(items);
    for item in log_items {
        let Some(sequence) = item.get("sequence").and_then(Value::as_u64) else {
            continue;
        };
        if sequence <= peer.log_cursor {
            continue;
        }
        peer.log_cursor = sequence;
        if !queue_event(peer, &item) {
            return false;
        }
    }
    let current_state = tracked_state(&state_items);
    if current_state != peer.last_state {
        for item in &current_state {
            if !peer.last_state.contains(item) && !queue_event(peer, item) {
                return false;
            }
        }
        peer.last_state = current_state;
    }
    true
}

fn poll_snapshot(peer: &mut Peer, execute: &mut impl FnMut(Command) -> Result<Response, String>) -> bool {
    let Ok(Response::Ready(snapshot)) = execute(Command::EventsSnapshot) else {
        return false;
    };
    if peer.last.as_ref() == Some(&snapshot) {
        return true;
    }
    peer.sequence = peer.sequence.saturating_add(1);
    let reply = json!({"v": 1, "event": "state", "sequence": peer.sequence, "data": snapshot});
    peer.last = Some(snapshot);
    queue_line(peer, &reply)
}

fn queue_event(peer: &mut Peer, item: &Value) -> bool {
    let Some(kind) = item.get("kind").and_then(Value::as_str) else {
        return false;
    };
    peer.sequence = peer.sequence.saturating_add(1);
    queue_line(
        peer,
        &json!({"v": 1, "event": kind, "sequence": peer.sequence, "data": item}),
    )
}

fn queue_line(peer: &mut Peer, value: &Value) -> bool {
    let mut bytes = value.to_string().into_bytes();
    if bytes.len() > 4_194_304 {
        return false;
    }
    bytes.push(b'\n');
    peer.pending.push_back(bytes);
    true
}

fn write_output(peer: &mut Peer) -> bool {
    loop {
        if peer.output.is_empty() {
            let Some(next) = peer.pending.pop_front() else {
                return peer.subscription != Subscription::None;
            };
            peer.output = next;
            peer.written = 0;
            peer.started = Instant::now();
        }
        match peer
            .stream
            .write(peer.output.get(peer.written..).unwrap_or_default())
        {
            Ok(0) => return false,
            Ok(count) => {
                peer.written = peer.written.saturating_add(count);
                if peer.written < peer.output.len() {
                    return true;
                }
                peer.output.clear();
                peer.written = 0;
                if peer.subscription == Subscription::None {
                    return false;
                }
            }
            Err(error) => return error.kind() == io::ErrorKind::WouldBlock,
        }
    }
}

fn split_events(items: Vec<Value>) -> (Vec<Value>, Vec<Value>) {
    let mut state = Vec::new();
    let mut log = Vec::new();
    for item in items {
        if item.get("sequence").is_some() {
            log.push(item);
        } else {
            state.push(item);
        }
    }
    (state, log)
}

fn max_sequence(items: &[Value]) -> u64 {
    items
        .iter()
        .filter_map(|item| item.get("sequence").and_then(Value::as_u64))
        .max()
        .unwrap_or(0)
}

fn tracked_state(state_items: &[Value]) -> Vec<Value> {
    state_items
        .iter()
        .filter(|item| item.get("kind").and_then(Value::as_str) != Some("window"))
        .cloned()
        .collect()
}

fn decode_request(bytes: &[u8]) -> Result<Request, String> {
    let invalid = || "invalid ctl request".to_owned();
    let value: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let request = Request::deserialize(&value).map_err(|_| invalid())?;
    let supplied = value
        .get("command")
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    let command = serde_json::to_value(&request.command).map_err(|_| invalid())?;
    let fields = command.as_object().ok_or_else(invalid)?;
    if supplied.keys().any(|key| !fields.contains_key(key)) {
        return Err(invalid());
    }
    Ok(request)
}

impl Drop for Server {
    fn drop(&mut self) {
        let _removed = std::fs::remove_file(&self.path);
    }
}

/// # Errors
/// Reports transport and remote errors. Events stream until the consumer closes stdout.
pub fn send(path: &Path, command: Command, output: &mut impl Write) -> io::Result<()> {
    let events = matches!(command, Command::Events | Command::EventsSnapshot);
    let mut stream = UnixStream::connect(path)?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    if !events {
        stream.set_read_timeout(Some(command.timeout().saturating_add(Duration::from_secs(1))))?;
    }
    serde_json::to_writer(&mut stream, &Request { version: 1, command })?;
    stream.write_all(b"\n")?;
    let mut reader = io::BufReader::new(stream);
    loop {
        let mut bytes = Vec::new();
        let count = Read::by_ref(&mut reader)
            .take(4_194_305)
            .read_until(b'\n', &mut bytes)?;
        if count == 0 || count > 4_194_304 || bytes.last() != Some(&b'\n') {
            return Err(io::Error::other("invalid ctl response"));
        }
        let value: Value = serde_json::from_slice(&bytes)?;
        if value.get("v").and_then(Value::as_u64) != Some(1) {
            return Err(io::Error::other("unsupported ctl response version"));
        }
        if let Some(error) = value.get("error").and_then(Value::as_str) {
            return Err(io::Error::other(error.to_owned()));
        }
        output.write_all(&bytes)?;
        output.flush()?;
        if !events {
            return Ok(());
        }
    }
}
