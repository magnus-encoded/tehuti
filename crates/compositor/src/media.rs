use core::time::Duration;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak, mpsc};
use std::thread;
use tehuti_core::phrases::Playback;
use zbus::blocking::{Connection, MessageIterator, connection::Builder, fdo::DBusProxy};
use zbus::message::Type;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{MatchRule, Message};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub(crate) const NOTICE: &str = "NO MEDIA PLAYER";

#[derive(Debug)]
pub(crate) struct Media {
    requests: Arc<mpsc::SyncSender<Request>>,
    failures: mpsc::Receiver<()>,
}

enum Request {
    Signal(Message),
    Command(Playback),
}

impl Media {
    pub(crate) fn start(address: Option<String>) -> std::io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel(64);
        let requests = Arc::new(sender);
        let signals = Arc::downgrade(&requests);
        let (report, failures) = mpsc::channel();
        let _worker = thread::Builder::new().name("media".into()).spawn(move || {
            let result = connect(address.as_deref()).and_then(|connection| {
                let result = run(&connection, signals, &receiver, &report);
                drop(connection.close());
                result
            });
            if let Err(error) = result {
                tracing::warn!(%error, "media session bus unavailable");
                for request in receiver {
                    if matches!(request, Request::Command(_)) {
                        let _reported = report.send(());
                    }
                }
            }
        })?;
        Ok(Self { requests, failures })
    }

    pub(crate) fn request(&self, goal: Playback) -> bool {
        self.requests.try_send(Request::Command(goal)).is_ok()
    }

    pub(crate) fn failed(&self) -> bool {
        self.failures.try_recv().is_ok()
    }
}

fn connect(address: Option<&str>) -> zbus::Result<Connection> {
    let builder = match address {
        Some(address) => Builder::address(address)?,
        None => Builder::session()?,
    };
    builder.method_timeout(Duration::from_secs(1)).build()
}

fn run(
    connection: &Connection,
    signals: Weak<mpsc::SyncSender<Request>>,
    requests: &mpsc::Receiver<Request>,
    report: &mpsc::Sender<()>,
) -> zbus::Result<()> {
    let bus = DBusProxy::new(connection)?;
    let messages = MessageIterator::from(connection);
    let _listener = thread::Builder::new()
        .name("media-signals".into())
        .spawn(move || {
            for message in messages {
                let Ok(message) = message else { break };
                if message.message_type() == Type::Signal {
                    let Some(sender) = signals.upgrade() else { break };
                    if sender.send(Request::Signal(message)).is_err() {
                        break;
                    }
                }
            }
        })?;
    bus.add_match_rule(
        MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(PROPERTIES)?
            .path(PATH)?
            .member("PropertiesChanged")?
            .add_arg(PLAYER)?
            .build(),
    )?;
    bus.add_match_rule(
        MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")?
            .interface("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg0ns("org.mpris.MediaPlayer2")?
            .build(),
    )?;
    let mut players = Players::default();
    players.refresh(connection, &bus)?;
    for request in requests {
        match request {
            Request::Signal(message) => players.signal(connection, &message),
            Request::Command(goal) => {
                if !players.apply(connection, &bus, goal).unwrap_or(false) {
                    let _reported = report.send(());
                }
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct Players {
    by_name: BTreeMap<String, Player>,
    starts: u64,
}

struct Player {
    owner: String,
    status: Status,
    started: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Playing,
    Paused,
    Stopped,
}

impl Status {
    fn parse(value: &str) -> Self {
        match value {
            "Playing" => Self::Playing,
            "Paused" => Self::Paused,
            _ => Self::Stopped,
        }
    }
}

impl Players {
    fn refresh(&mut self, connection: &Connection, bus: &DBusProxy<'_>) -> zbus::Result<()> {
        let mut names = bus.list_names()?;
        names.retain(|name| name.as_str().starts_with(PREFIX));
        self.by_name
            .retain(|name, _| names.iter().any(|live| live.as_str() == name.as_str()));
        names.sort_by(|left, right| right.as_str().cmp(left.as_str()));
        for name in names {
            self.read(connection, name.as_str());
        }
        Ok(())
    }

    fn read(&mut self, connection: &Connection, name: &str) {
        let Ok((owner, status)) = playback_status(connection, name) else {
            drop(self.by_name.remove(name));
            return;
        };
        if self.by_name.get(name).is_none_or(|player| player.owner != owner) {
            drop(self.by_name.insert(
                name.into(),
                Player {
                    owner,
                    status: Status::Stopped,
                    started: 0,
                },
            ));
        }
        if let Some(player) = self.by_name.get_mut(name) {
            player.observe(status, &mut self.starts);
        }
    }

    fn signal(&mut self, connection: &Connection, message: &Message) {
        let header = message.header();
        let Some(sender) = header.sender() else { return };
        let body = message.body();
        match header.member().map(zbus::names::MemberName::as_str) {
            Some("NameOwnerChanged") if sender.as_str() == "org.freedesktop.DBus" => {
                if let Ok((name, _, owner)) = body.deserialize::<(&str, &str, &str)>()
                    && name.starts_with(PREFIX)
                {
                    if owner.is_empty() {
                        drop(self.by_name.remove(name));
                    } else {
                        self.read(connection, name);
                    }
                }
            }
            Some("PropertiesChanged") => {
                let Ok((PLAYER, changed, _)) =
                    body.deserialize::<(&str, HashMap<&str, Value<'_>>, Vec<&str>)>()
                else {
                    return;
                };
                if let Some(Value::Str(status)) = changed.get("PlaybackStatus") {
                    for player in self
                        .by_name
                        .values_mut()
                        .filter(|player| player.owner == sender.as_str())
                    {
                        player.observe(Status::parse(status), &mut self.starts);
                    }
                }
            }
            _ => {}
        }
    }

    fn apply(&mut self, connection: &Connection, bus: &DBusProxy<'_>, goal: Playback) -> zbus::Result<bool> {
        self.refresh(connection, bus)?;
        let target = self
            .by_name
            .values()
            .rev()
            .filter(|player| match goal {
                Playback::Pause => player.status == Status::Playing,
                Playback::Play => player.status != Status::Stopped,
            })
            .max_by_key(|player| player.started);
        let Some(player) = target else { return Ok(false) };
        let method = match goal {
            Playback::Pause => "Pause",
            Playback::Play if player.status == Status::Paused => "Play",
            Playback::Play => return Ok(false),
        };
        let _reply = connection.call_method(Some(player.owner.as_str()), PATH, Some(PLAYER), method, &())?;
        Ok(true)
    }
}

impl Player {
    fn observe(&mut self, status: Status, starts: &mut u64) {
        if status == Status::Playing && self.status != status {
            *starts = starts.saturating_add(1);
            self.started = *starts;
        }
        self.status = status;
    }
}

fn playback_status(connection: &Connection, name: &str) -> zbus::Result<(String, Status)> {
    let reply = connection.call_method(
        Some(name),
        PATH,
        Some(PROPERTIES),
        "Get",
        &(PLAYER, "PlaybackStatus"),
    )?;
    let owner = reply
        .header()
        .sender()
        .ok_or(zbus::Error::MissingField)?
        .to_string();
    let value = reply.body().deserialize::<OwnedValue>()?;
    Ok((owner, Status::parse(&String::try_from(value)?)))
}
