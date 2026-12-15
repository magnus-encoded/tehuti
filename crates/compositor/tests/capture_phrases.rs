#![cfg(test)]

use core::time::Duration;
use smithay::{
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::wayland_server::Display,
};
use std::{
    io::Write as _,
    os::{fd::AsFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, mpsc},
    thread,
    time::Instant,
};
use tehuti::{
    driver::{Driver, Request},
    state::{ClientState, Compositor},
};
use tehuti_core::dispatch::{Effect, Input, State, step};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_output::WlOutput,
        wl_registry::WlRegistry,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::XdgToplevel,
    xdg_wm_base::{self, XdgWmBase},
};

const WINDOW: (i32, i32) = (320, 240);

fn clean_home(test: &str) -> Option<PathBuf> {
    if let Some(pictures) = std::env::var_os("CAPTURE_PICTURES") {
        return Some(PathBuf::from(pictures));
    }
    let directory = tempfile::tempdir().unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--test-threads=1"])
        .env("CAPTURE_PICTURES", directory.path().join("Pictures"))
        .env("XDG_PICTURES_DIR", directory.path().join("Pictures"))
        .env("HOME", directory.path())
        .env("XDG_CONFIG_HOME", directory.path().join("config"))
        .env("XDG_DATA_HOME", directory.path().join("data"))
        .env("XDG_DATA_DIRS", directory.path().join("none"))
        .env("TEHUTI_TEST_SIZE", "1280x720")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{test}: {}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    None
}

fn pictures_in(pictures: &Path) -> Vec<image::RgbaImage> {
    let Ok(entries) = std::fs::read_dir(pictures.join("Screenshots")) else {
        return Vec::new();
    };
    entries
        .map(|entry| image::open(entry.unwrap().path()).unwrap().to_rgba8())
        .collect()
}

fn say(compositor: &mut Compositor, phrase: &str) {
    compositor.say(Text::new(phrase.into()).unwrap());
}

fn button(compositor: &mut Compositor, name: ButtonName, state: ButtonState) {
    compositor.handle(&Event::Button { name, state });
}

fn press(compositor: &mut Compositor, name: ButtonName) {
    button(compositor, name, ButtonState::Pressed);
    button(compositor, name, ButtonState::Released);
}

#[test]
fn saying_screenshot_runs_the_menu_screenshot_command() {
    let effects = spoken_effects(State::default(), "Screenshot.");
    assert!(effects.contains(&Effect::RunMenuCommand(tehuti_core::menu::Command::Screenshot)));
    let Some(pictures) = clean_home("saying_screenshot_runs_the_menu_screenshot_command") else {
        return;
    };
    let display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
    say(&mut compositor, "screenshot");
    let shots = pictures_in(&pictures);
    assert_eq!(shots.len(), 1);
    assert_eq!(shots[0].dimensions(), (1280, 720));
    assert!(
        compositor
            .visible_notice_text()
            .unwrap()
            .starts_with("SCREENSHOT SAVED:")
    );
}

#[test]
fn saying_screenshot_window_captures_only_the_focused_window() {
    let Some(pictures) = clean_home("saying_screenshot_window_captures_only_the_focused_window") else {
        return;
    };
    with_window(|compositor| {
        say(compositor, "screenshot window");
        let shots = pictures_in(&pictures);
        assert_eq!(shots.len(), 1);
        assert_eq!(shots[0].dimensions(), (320, 240));
    });
}

#[test]
fn screenshot_window_keeps_a_window_past_the_screen_edge_whole() {
    let Some(pictures) = clean_home("screenshot_window_keeps_a_window_past_the_screen_edge_whole") else {
        return;
    };
    with_window(|compositor| {
        let window = compositor.space.elements().next().unwrap().clone();
        compositor.space.map_element(window, (1200, 600), true);
        say(compositor, "screenshot window");
        let shots = pictures_in(&pictures);
        assert_eq!(shots.len(), 1);
        assert_eq!(shots[0].dimensions(), (320, 240));
        assert!(
            shots[0]
                .pixels()
                .all(|pixel| *pixel == image::Rgba([255, 255, 255, 255]))
        );
    });
}

#[test]
fn saying_start_and_stop_recording_toggles_recording() {
    if clean_home("saying_start_and_stop_recording_toggles_recording").is_none() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
    let colour = Rc::new(core::cell::RefCell::new(()));
    compositor.set_capture_source(&colour, |(), _, _| {
        Ok(image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 255])))
    });
    compositor.set_recording_runtime(Rc::new(FakeEncoder));
    let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
    let indicator = |shown: &Compositor| {
        shown
            .voice_bar()
            .segments()
            .iter()
            .any(|segment| segment.text == "RECORDING")
    };
    assert!(!indicator(&compositor));
    say(&mut compositor, "start recording");
    let started = driver.execute(&mut compositor, Request::Scene).unwrap();
    assert_eq!(started["recording"], true);
    assert!(indicator(&compositor));
    say(&mut compositor, "stop recording");
    let stopped = driver.execute(&mut compositor, Request::Scene).unwrap();
    assert_eq!(stopped["recording"], false);
    assert!(!indicator(&compositor));
}

#[test]
fn capture_chord_opens_the_capture_choice_and_a_confirms() {
    let Some(pictures) = clean_home("capture_chord_opens_the_capture_choice_and_a_confirms") else {
        return;
    };
    with_window(|compositor| {
        let chord = |open_with: &mut Compositor| {
            button(open_with, ButtonName::Guide, ButtonState::Pressed);
            press(open_with, ButtonName::South);
            button(open_with, ButtonName::Guide, ButtonState::Released);
            let open = open_with.choice().filter(|shown| shown.is_open()).unwrap();
            let labels: Vec<_> = open
                .choice()
                .entries()
                .iter()
                .map(|entry| entry.label.as_str())
                .collect();
            assert_eq!(labels, ["SCREENSHOT", "SCREENSHOT WINDOW", "START RECORDING"]);
            assert_eq!(open.selected(), Some(0));
        };
        chord(compositor);
        press(compositor, ButtonName::East);
        assert!(compositor.choice().is_none_or(|open| !open.is_open()));
        assert!(pictures_in(&pictures).is_empty(), "B cancels with no picture");
        chord(compositor);
        compositor.sample_sticks(tehuti_core::dispatch::Sticks {
            left: (0, 0),
            right: (0, 1000),
        });
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(100),
        });
        compositor.sample_sticks(tehuti_core::dispatch::Sticks::default());
        assert_eq!(
            compositor.choice().and_then(tehuti_core::choice::Open::selected),
            Some(1)
        );
        press(compositor, ButtonName::South);
        let shots = pictures_in(&pictures);
        assert_eq!(shots.len(), 1);
        assert_eq!(shots[0].dimensions(), (320, 240));
    });
}

#[test]
fn capture_choice_cancels_after_duplicate_guide_east_presses() {
    let Some(pictures) = clean_home("capture_choice_cancels_after_duplicate_guide_east_presses") else {
        return;
    };
    let display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
    button(&mut compositor, ButtonName::Guide, ButtonState::Pressed);
    button(&mut compositor, ButtonName::East, ButtonState::Pressed);
    button(&mut compositor, ButtonName::East, ButtonState::Pressed);
    press(&mut compositor, ButtonName::South);
    assert!(
        compositor
            .choice()
            .is_some_and(tehuti_core::choice::Open::is_open)
    );
    press(&mut compositor, ButtonName::East);
    assert!(compositor.choice().is_none_or(|open| !open.is_open()));
    assert_eq!(pictures_in(&pictures).len(), 0);
}

#[test]
fn capture_choice_starts_and_stops_recording_with_its_spoken_label() {
    if clean_home("capture_choice_starts_and_stops_recording_with_its_spoken_label").is_none() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
    let colour = Rc::new(core::cell::RefCell::new(()));
    compositor.set_capture_source(&colour, |(), _, _| {
        Ok(image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 255])))
    });
    compositor.set_recording_runtime(Rc::new(FakeEncoder));
    let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
    for (label, recording) in [("START RECORDING", true), ("STOP RECORDING", false)] {
        button(&mut compositor, ButtonName::Guide, ButtonState::Pressed);
        press(&mut compositor, ButtonName::South);
        button(&mut compositor, ButtonName::Guide, ButtonState::Released);
        let open = compositor.choice().filter(|open| open.is_open()).unwrap();
        assert_eq!(open.choice().entries().len(), 3);
        assert_eq!(open.choice().entries()[2].label, label);
        press(&mut compositor, ButtonName::DpadDown);
        press(&mut compositor, ButtonName::DpadDown);
        assert_eq!(compositor.choice().unwrap().selected(), Some(2));
        if let Some(shots) = std::env::var_os("SHOT_DIR") {
            let path = PathBuf::from(shots).join(format!("pr1101-{recording}.png"));
            let _shot = driver.execute(&mut compositor, Request::Shot { path }).unwrap();
        }
        press(&mut compositor, ButtonName::South);
        assert_eq!(
            driver.execute(&mut compositor, Request::Scene).unwrap()["recording"],
            recording
        );
        assert_eq!(
            compositor
                .voice_bar()
                .segments()
                .iter()
                .any(|segment| segment.text == "RECORDING"),
            recording
        );
    }
}

#[derive(Debug)]
struct FakeEncoder;

#[derive(Debug)]
struct Discard;

impl std::io::Write for Discard {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl tehuti::recording_encoder::Sink for Discard {
    fn finish(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl tehuti::recording_encoder::Runtime for FakeEncoder {
    fn now(&self) -> Duration {
        Duration::ZERO
    }
    fn audio_sources(
        &self,
        _microphone: &tehuti_core::dispatch::MicrophoneChoice,
    ) -> std::io::Result<Vec<String>> {
        Ok(vec!["speakers.monitor".into()])
    }
    fn spawn(
        &self,
        _command: &std::process::Command,
    ) -> std::io::Result<Box<dyn tehuti::recording_encoder::Sink>> {
        Ok(Box::new(Discard))
    }
    fn timeline(&self, _path: &Path) -> std::io::Result<Box<dyn std::io::Write>> {
        Ok(Box::new(Discard))
    }
}

#[derive(Default)]
struct App {
    configured: Option<u32>,
}

impl Dispatch<WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as wayland_client::Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<XdgWmBase, ()> for App {
    fn event(
        _: &mut Self,
        wm_base: &XdgWmBase,
        event: xdg_wm_base::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}
impl Dispatch<XdgSurface, ()> for App {
    fn event(
        app: &mut Self,
        _: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            app.configured = Some(serial);
        }
    }
}
delegate_noop!(App: ignore XdgToplevel);
delegate_noop!(App: ignore WlSurface);
delegate_noop!(App: ignore WlCompositor);
delegate_noop!(App: ignore WlOutput);
delegate_noop!(App: ignore WlShm);
delegate_noop!(App: ignore WlShmPool);
delegate_noop!(App: ignore WlBuffer);

fn draw(shm: &WlShm, surface: &WlSurface, handle: &QueueHandle<App>) {
    let (width, height) = WINDOW;
    let bytes = width.saturating_mul(height).saturating_mul(4);
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&vec![255; usize::try_from(bytes).unwrap()])
        .unwrap();
    let pool = shm.create_pool(file.as_fd(), bytes, handle, ());
    let buffer = pool.create_buffer(
        0,
        width,
        height,
        width.saturating_mul(4),
        wl_shm::Format::Argb8888,
        handle,
        (),
    );
    surface.attach(Some(&buffer), 0, 0);
    surface.damage_buffer(0, 0, width, height);
    surface.commit();
}

fn client(stream: UnixStream, ready: &mpsc::Sender<()>, stop: &mpsc::Receiver<()>) {
    let connection = Connection::from_socket(stream).unwrap();
    let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
    let handle = queue.handle();
    let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
    let wm_base: XdgWmBase = globals.bind(&handle, 2..=6, ()).unwrap();
    let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
    let surface = compositor.create_surface(&handle, ());
    let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg.get_toplevel(&handle, ());
    toplevel.set_app_id("org.example.Capture".into());
    toplevel.set_min_size(WINDOW.0, WINDOW.1);
    toplevel.set_max_size(WINDOW.0, WINDOW.1);
    surface.commit();
    let mut app = App::default();
    for _ in 0..20 {
        let _events = queue.roundtrip(&mut app).unwrap();
        if let Some(serial) = app.configured.take() {
            xdg.ack_configure(serial);
            draw(&shm, &surface, &handle);
        }
    }
    ready.send(()).unwrap();
    stop.recv().unwrap();
}

fn pump(display: &mut Display<Compositor>, compositor: &mut Compositor) {
    let _dispatched = display.dispatch_clients(compositor).unwrap();
    compositor.space.refresh();
    display.flush_clients().unwrap();
    thread::sleep(Duration::from_millis(1));
}

fn with_window(body: impl FnOnce(&mut Compositor)) {
    let mut display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let output = Output::new(
        "test".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Example".into(),
            model: "Test".into(),
        },
    );
    let _global = tehuti::registry::create_output_global(&output, &display.handle());
    tehuti::scale::apply(
        &output,
        Mode {
            size: (1920, 1080).into(),
            refresh: 60_000,
        },
        1,
    );
    compositor.space.map_output(&output, (0, 0));
    compositor.output = Some(output);
    compositor.fill_output();
    let (server, stream) = UnixStream::pair().unwrap();
    let _client = display
        .handle()
        .insert_client(server, Arc::new(ClientState::default()))
        .unwrap();
    let (ready, received) = mpsc::channel();
    let (stop, stopped) = mpsc::channel();
    let thread = thread::spawn(move || client(stream, &ready, &stopped));
    let started = Instant::now();
    while received.try_recv().is_err() {
        assert!(started.elapsed() < Duration::from_secs(20), "client timed out");
        pump(&mut display, &mut compositor);
    }
    body(&mut compositor);
    stop.send(()).unwrap();
    thread.join().unwrap();
}

fn spoken_effects(mut state: State, phrase: &str) -> Vec<Effect> {
    let mut input = Input::Event {
        event: Event::Speech {
            text: Text::new(phrase.into()).unwrap(),
        },
        elapsed: Duration::ZERO,
    };
    let mut effects = Vec::new();
    for _ in 0..32 {
        let (next, stepped) = step(state, input);
        state = next;
        input = Input::Resume;
        for effect in stepped {
            if matches!(effect, Effect::QueryPlugin(_)) {
                input = Input::PluginActive(true);
            } else if matches!(effect, Effect::DispatchPlugin { .. }) {
                input = Input::PluginRequest(None);
            } else if effect == Effect::ReadClock {
                input = Input::ClockRead(Duration::ZERO);
            } else if matches!(effect, Effect::PollSpeech(_)) {
                input = Input::SpeechPolled(vec![]);
            } else if effect == Effect::Supervise {
                input = Input::Supervised(vec![]);
            }
            effects.push(effect);
        }
        if state.busy() == 0 {
            break;
        }
    }
    effects
}
