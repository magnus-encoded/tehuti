#![expect(clippy::disallowed_methods, reason = "test harness starts isolated processes")]
#![cfg(test)]

use core::time::Duration;
use smithay::reexports::wayland_server::Display;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;
use tehuti::input::{SyntheticPad, route};
use tehuti::state::Compositor;
use tehuti_protocol::{ButtonName, ButtonState, Event, Text, parse_context};
use zbus::blocking::{Connection, connection::Builder};
use zbus::zvariant::Value;

const PATH: &str = "/org/mpris/MediaPlayer2";
const WAIT: Duration = Duration::from_secs(5);

struct Bus {
    daemon: Child,
    address: String,
}

impl Drop for Bus {
    fn drop(&mut self) {
        drop(self.daemon.kill());
        drop(self.daemon.wait());
    }
}

impl Bus {
    fn start() -> Self {
        let daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut bus = Self {
            daemon,
            address: String::new(),
        };
        let mut output = BufReader::new(bus.daemon.stdout.take().unwrap());
        let _length = output.read_line(&mut bus.address).unwrap();
        assert!(
            bus.address.starts_with("unix:"),
            "private bus address: {:?}",
            bus.address
        );
        bus
    }

    fn compositor(&self, context: &str) -> (Display<Compositor>, Compositor) {
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.use_driver_clock();
        compositor.set_contexts(vec![
            parse_context(&format!("app_id = 'editor'\n{context}")).unwrap(),
        ]);
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        compositor.start_media(Some(self.address.trim().into()));
        (display, compositor)
    }

    fn player(&self, name: &str, initial: &'static str, hold: Option<mpsc::Receiver<()>>) -> Player {
        let (read, reads) = mpsc::channel();
        let (called, calls) = mpsc::channel();
        let status = Arc::new(Mutex::new(initial));
        let service = Service {
            status: status.clone(),
            read,
            called,
            hold: hold.map(Mutex::new),
        };
        let connection = Builder::address(self.address.trim())
            .unwrap()
            .serve_at(PATH, service)
            .unwrap()
            .name(format!("org.mpris.MediaPlayer2.{name}"))
            .unwrap()
            .build()
            .unwrap();
        Player {
            connection,
            status,
            reads,
            calls,
        }
    }
}

struct Service {
    status: Arc<Mutex<&'static str>>,
    read: mpsc::Sender<()>,
    called: mpsc::Sender<&'static str>,
    hold: Option<Mutex<mpsc::Receiver<()>>>,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl Service {
    #[zbus(property)]
    fn playback_status(&self) -> String {
        let status = self.status.lock().unwrap().to_string();
        let _sent = self.read.send(());
        status
    }

    fn pause(&self) {
        *self.status.lock().unwrap() = "Paused";
        let _sent = self.called.send("Pause");
        if let Some(hold) = &self.hold {
            let _held = hold.lock().unwrap().recv_timeout(WAIT);
        }
    }

    fn play(&self) {
        *self.status.lock().unwrap() = "Playing";
        let _sent = self.called.send("Play");
    }
}

struct Player {
    connection: Connection,
    status: Arc<Mutex<&'static str>>,
    reads: mpsc::Receiver<()>,
    calls: mpsc::Receiver<&'static str>,
}

impl Player {
    fn observed(&self) {
        self.reads.recv_timeout(WAIT).unwrap();
    }

    fn change(&self, status: &'static str) {
        *self.status.lock().unwrap() = status;
        let changed = HashMap::from([("PlaybackStatus", Value::from(status))]);
        self.connection
            .emit_signal(
                None::<&str>,
                PATH,
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &("org.mpris.MediaPlayer2.Player", changed, Vec::<&str>::new()),
            )
            .unwrap();
    }

    fn assert_idle(&self, expected: &str) {
        assert_eq!(*self.status.lock().unwrap(), expected);
        assert_eq!(self.calls.try_recv(), Err(mpsc::TryRecvError::Empty));
    }
}

fn say(compositor: &mut Compositor, phrase: &str) {
    compositor.handle(&Event::Speech {
        text: Text::new(phrase.into()).unwrap(),
    });
}

fn wait_for_notice(compositor: &mut Compositor) {
    let start = Instant::now();
    while compositor.visible_notice_text().as_deref() != Some("NO MEDIA PLAYER") {
        assert!(
            start.elapsed() < WAIT,
            "notice: {:?}",
            compositor.visible_notice_text()
        );
        compositor.handle(&Event::Tick {
            elapsed: Duration::ZERO,
        });
        std::thread::park_timeout(Duration::from_millis(2));
    }
}

#[test]
fn pause_reaches_the_player_that_started_last() {
    let bus = Bus::start();
    let first = bus.player("alpha", "Playing", None);
    let (_display, mut compositor) = bus.compositor("[buttons]");
    first.observed();
    let second = bus.player("zulu", "Playing", None);
    second.observed();
    say(&mut compositor, "pause");
    assert_eq!(second.calls.recv_timeout(WAIT).unwrap(), "Pause");
    second.assert_idle("Paused");
    first.assert_idle("Playing");
}

#[test]
fn play_resumes_the_player_that_played_last() {
    let bus = Bus::start();
    let other = bus.player("alpha", "Paused", None);
    let recent = bus.player("zulu", "Playing", None);
    let (_display, mut compositor) = bus.compositor("[buttons]");
    other.observed();
    recent.observed();
    say(&mut compositor, "pause the music");
    assert_eq!(recent.calls.recv_timeout(WAIT).unwrap(), "Pause");
    say(&mut compositor, "play");
    assert_eq!(recent.calls.recv_timeout(WAIT).unwrap(), "Play");
    say(&mut compositor, "play");
    wait_for_notice(&mut compositor);
    other.assert_idle("Paused");
    recent.assert_idle("Playing");
}

#[test]
fn a_context_mapping_wins_over_the_media_phrases() {
    let bus = Bus::start();
    let player = bus.player("alpha", "Playing", None);
    let (_display, mut compositor) = bus.compositor("[buttons]\n[speech]\npause = { key = 'space' }");
    player.observed();
    say(&mut compositor, "pause");
    assert!(
        compositor.holds_tapped_keys(),
        "the context must send its space key"
    );
    say(&mut compositor, "play");
    wait_for_notice(&mut compositor);
    player.assert_idle("Playing");
}

#[test]
fn media_phrases_without_a_player_show_a_notice() {
    let bus = Bus::start();
    let (_display, mut compositor) = bus.compositor("[buttons]");
    say(&mut compositor, "pause");
    wait_for_notice(&mut compositor);
}

#[test]
fn a_silent_player_does_not_delay_input() {
    let bus = Bus::start();
    let (release, hold) = mpsc::channel();
    let player = bus.player("alpha", "Playing", Some(hold));
    let (_display, mut compositor) = bus.compositor("[buttons]\nwest = { key = 'enter' }");
    player.observed();
    let mut pad = SyntheticPad::default();
    pad.push(Event::Button {
        name: ButtonName::West,
        state: ButtonState::Pressed,
    });
    let start = Instant::now();
    say(&mut compositor, "pause");
    assert_eq!(player.calls.recv_timeout(WAIT).unwrap(), "Pause");
    route(&mut compositor, &mut pad).unwrap();
    let elapsed = start.elapsed();
    assert!(compositor.holds_tapped_keys(), "pad press must deliver the key");
    assert!(elapsed < Duration::from_millis(100), "input took {elapsed:?}");
    wait_for_notice(&mut compositor);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "player call exceeded its deadline"
    );
    release.send(()).unwrap();
}

#[test]
fn play_uses_playback_changes_even_between_voice_commands() {
    let bus = Bus::start();
    let recent = bus.player("zulu", "Paused", None);
    let (_display, mut compositor) = bus.compositor("[buttons]");
    recent.observed();
    recent.change("Playing");
    recent.change("Paused");
    let other = bus.player("alpha", "Paused", None);
    other.observed();
    say(&mut compositor, "play the music");
    assert_eq!(recent.calls.recv_timeout(WAIT).unwrap(), "Play");
    other.assert_idle("Paused");
}

#[test]
fn repeating_pause_leaves_the_only_player_paused() {
    let bus = Bus::start();
    let player = bus.player("alpha", "Playing", None);
    let (_display, mut compositor) = bus.compositor("[buttons]");
    say(&mut compositor, "pause");
    assert_eq!(player.calls.recv_timeout(WAIT).unwrap(), "Pause");
    say(&mut compositor, "pause");
    wait_for_notice(&mut compositor);
    player.assert_idle("Paused");
}

#[test]
fn play_ignores_stopped_players() {
    let bus = Bus::start();
    let stopped = bus.player("alpha", "Stopped", None);
    let paused = bus.player("zulu", "Paused", None);
    let (_display, mut compositor) = bus.compositor("[buttons]");
    say(&mut compositor, "play");
    assert_eq!(paused.calls.recv_timeout(WAIT).unwrap(), "Play");
    stopped.assert_idle("Stopped");
}

#[test]
fn play_uses_bus_name_order_without_history() {
    let bus = Bus::start();
    let second = bus.player("zulu", "Paused", None);
    let first = bus.player("alpha", "Paused", None);
    let (_display, mut compositor) = bus.compositor("unmatched_speech = 'type'\n[buttons]");
    say(&mut compositor, "Play the music.");
    assert_eq!(first.calls.recv_timeout(WAIT).unwrap(), "Play");
    second.assert_idle("Paused");
}

#[test]
fn media_goals_appear_in_what_can_i_say() {
    let bus = Bus::start();
    let (_display, mut compositor) = bus.compositor("[buttons]");
    say(&mut compositor, "what can I say");
    let overlay = compositor.command_overlay().unwrap();
    for phrase in ["pause", "play"] {
        assert!(
            overlay
                .groups()
                .iter()
                .flat_map(|group| &group.items)
                .any(|item| item.voice.as_deref() == Some(phrase)),
            "missing {phrase}"
        );
    }
}
