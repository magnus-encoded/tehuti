#![expect(clippy::disallowed_methods, reason = "test harness starts isolated processes")]
#![cfg(test)]

pub mod harness;

use core::sync::atomic::{AtomicUsize, Ordering};
use core::time::Duration;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Instant;

use smithay::input::keyboard::xkb;
use smithay::reexports::wayland_server::Display;
use tehuti::keyboard_layout::{
    DEFAULT_LAYOUT, EnvironmentLayout, LOCALE_SERVICE_PATH, LayoutNames, LayoutSource, choose_layout,
    compile_or_default, resolve_layout,
};
use tehuti::state::{ClientState, Compositor};
use tehuti_core::tap_hold::TAP_HOLD;
use tehuti_protocol::{ButtonName, ButtonState, Event};
use wayland_client::{
    Connection as WaylandConnection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_compositor::WlCompositor,
        wl_keyboard::{self, KeyState, WlKeyboard},
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::XdgToplevel,
    xdg_wm_base::{self, XdgWmBase},
};
use zbus::Guid;
use zbus::blocking::{Connection as DbusConnection, connection::Builder};

const KEY_ESC: u32 = 1;

#[derive(Clone)]
struct LocaleConfig {
    layout: String,
    model: String,
    variant: String,
    options: String,
    queries: Arc<AtomicUsize>,
    silent: Option<Arc<(Mutex<bool>, Condvar)>>,
}

struct FakeLocale1(LocaleConfig);

#[zbus::interface(name = "org.freedesktop.locale1")]
impl FakeLocale1 {
    #[zbus(property)]
    fn x11_layout(&self) -> String {
        let _previous = self.0.queries.fetch_add(1, Ordering::SeqCst);
        if let Some(gate) = &self.0.silent {
            let (lock, condvar) = &**gate;
            let guard = lock.lock().expect("silent lock");
            let _result = condvar
                .wait_timeout_while(guard, Duration::from_secs(10), |released| !*released)
                .expect("silent wait");
        }
        self.0.layout.clone()
    }

    #[zbus(property)]
    fn x11_model(&self) -> String {
        let _previous = self.0.queries.fetch_add(1, Ordering::SeqCst);
        self.0.model.clone()
    }

    #[zbus(property)]
    fn x11_variant(&self) -> String {
        let _previous = self.0.queries.fetch_add(1, Ordering::SeqCst);
        self.0.variant.clone()
    }

    #[zbus(property)]
    fn x11_options(&self) -> String {
        let _previous = self.0.queries.fetch_add(1, Ordering::SeqCst);
        self.0.options.clone()
    }
}

struct LocaleFixture {
    client: DbusConnection,
    queries: Arc<AtomicUsize>,
    silent: Option<Arc<(Mutex<bool>, Condvar)>>,
    _server: DbusConnection,
}

impl Drop for LocaleFixture {
    fn drop(&mut self) {
        if let Some(gate) = &self.silent {
            let (lock, condvar) = &**gate;
            let mut released = lock.lock().expect("silent lock");
            *released = true;
            drop(released);
            condvar.notify_all();
        }
    }
}

#[expect(
    deprecated,
    reason = "the replacement takes an async-io stream and would add a direct dependency"
)]
fn start_locale_service(
    layout: &str,
    model: &str,
    variant: &str,
    options: &str,
    serve: bool,
    silent: bool,
) -> LocaleFixture {
    let queries = Arc::new(AtomicUsize::new(0));
    let gate = silent.then(|| Arc::new((Mutex::new(false), Condvar::new())));
    let config = LocaleConfig {
        layout: layout.to_owned(),
        model: model.to_owned(),
        variant: variant.to_owned(),
        options: options.to_owned(),
        queries: Arc::clone(&queries),
        silent: gate.clone(),
    };
    let (server_stream, client_stream) = UnixStream::pair().expect("socket pair");
    let serving = thread::spawn(move || {
        let mut builder = Builder::unix_stream(server_stream)
            .p2p()
            .server(Guid::generate())
            .expect("server builder");
        if serve {
            builder = builder
                .serve_at(LOCALE_SERVICE_PATH, FakeLocale1(config))
                .expect("serve locale1");
        }
        builder.build().expect("server connection")
    });
    let client = Builder::unix_stream(client_stream)
        .p2p()
        .method_timeout(Duration::from_secs(10))
        .build()
        .expect("client connection");
    let server = serving.join().expect("server thread");
    LocaleFixture {
        client,
        queries,
        silent: gate,
        _server: server,
    }
}

fn keymap_types_text(keymap: &xkb::Keymap, target: &str) -> bool {
    let mut state = xkb::State::new(keymap);
    for layout in 0..keymap.num_layouts() {
        for mask in 0..256 {
            let _changed = state.update_mask(mask, 0, 0, 0, 0, layout);
            for code in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
                if state.key_get_utf8(xkb::Keycode::new(code)) == target {
                    return true;
                }
            }
        }
    }
    false
}

fn default_us_keymap_string() -> String {
    let context = xkb::Context::new(xkb::CONTEXT_NO_ENVIRONMENT_NAMES);
    let keymap = xkb::Keymap::new_from_names(
        &context,
        "",
        "",
        DEFAULT_LAYOUT,
        "",
        None,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )
    .expect("compile default US keymap");
    keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)
}

#[test]
fn the_system_layout_is_used_without_an_environment_layout() {
    let fixture = start_locale_service("no", "", "", "", true, false);
    let chosen = choose_layout(&EnvironmentLayout::default(), Some(&fixture.client));
    assert_eq!(chosen.names.layout(), "no");
    assert_eq!(chosen.source, LayoutSource::System);
    assert_eq!(chosen.source.as_str(), "system");

    let compiled = compile_or_default(chosen).expect("compile Norwegian keymap");
    assert_eq!(compiled.chosen.names.layout(), "no");
    assert_eq!(compiled.chosen.source, LayoutSource::System);
    assert!(
        keymap_types_text(&compiled.keymap, "ø"),
        "compiled Norwegian keymap must type ø"
    );
}

#[test]
fn an_environment_layout_wins_over_the_system_layout() {
    let fixture = start_locale_service("no", "", "", "", true, false);
    let environment = EnvironmentLayout {
        layout: Some("de".to_owned()),
        ..EnvironmentLayout::default()
    };
    let chosen = choose_layout(&environment, Some(&fixture.client));
    assert_eq!(chosen.names.layout(), "de");
    assert_eq!(chosen.source, LayoutSource::Environment);
    assert_eq!(chosen.source.as_str(), "environment");
    assert_eq!(fixture.queries.load(Ordering::SeqCst), 0);

    let compiled = compile_or_default(chosen).expect("compile German keymap");
    assert!(
        keymap_types_text(&compiled.keymap, "ö"),
        "compiled German keymap must type ö"
    );
}

#[test]
fn a_silent_layout_service_falls_back_within_a_second() {
    let fixture = start_locale_service("no", "", "", "", true, true);
    let started = Instant::now();
    let compiled = resolve_layout(&EnvironmentLayout::default(), Some(&fixture.client))
        .expect("fallback keymap compiles");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_secs(2),
        "silent layout service took {elapsed:?}, expected under 2s"
    );
    assert_eq!(compiled.chosen.source, LayoutSource::Default);
    assert_eq!(compiled.chosen.names.layout(), DEFAULT_LAYOUT);
    assert_eq!(
        compiled.keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1),
        default_us_keymap_string()
    );
}

#[test]
fn an_unknown_system_layout_falls_back_to_the_default() {
    let fixture = start_locale_service("nonsense", "", "", "", true, false);
    let compiled = resolve_layout(&EnvironmentLayout::default(), Some(&fixture.client))
        .expect("unknown layout falls back to default");
    assert_eq!(compiled.chosen.source, LayoutSource::Default);
    assert_eq!(compiled.chosen.names.layout(), DEFAULT_LAYOUT);
    assert_eq!(
        compiled.keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1),
        default_us_keymap_string()
    );

    let display: Display<Compositor> = Display::new().expect("wayland display");
    let compositor = Compositor::new_with_keyboard_layout(
        &display.handle(),
        &EnvironmentLayout::default(),
        Some(&fixture.client),
    )
    .expect("unknown layout never stops startup");
    assert_eq!(compositor.keymap(), default_us_keymap_string());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientNote {
    Ready(usize),
}

#[derive(Debug, Default)]
struct KeyboardClient {
    keymap_source: String,
    map_count: usize,
    entries: Vec<(String, Vec<u8>)>,
    key_counts_at_leave: Vec<usize>,
    keys: Vec<(u32, KeyState)>,
    finished: bool,
}

impl Dispatch<WlKeyboard, ()> for KeyboardClient {
    fn event(
        client: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap { fd: descriptor, .. } => {
                client.map_count = client.map_count.saturating_add(1);
                client.keymap_source.clear();
                let mut keymap_file = std::fs::File::from(descriptor);
                let _offset = keymap_file.seek(SeekFrom::Start(0)).expect("seek keymap");
                let _bytes = keymap_file
                    .read_to_string(&mut client.keymap_source)
                    .expect("read keymap");
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(state),
                ..
            } => {
                if key == KEY_ESC && state == KeyState::Released {
                    client.finished = true;
                    return;
                }
                if key != KEY_ESC {
                    client.keys.push((key, state));
                }
            }
            wl_keyboard::Event::Enter { keys, .. } => {
                client.entries.push((client.keymap_source.clone(), keys));
            }
            wl_keyboard::Event::Leave { .. } => client.key_counts_at_leave.push(client.keys.len()),
            wl_keyboard::Event::Modifiers { .. }
            | wl_keyboard::Event::RepeatInfo { .. }
            | wl_keyboard::Event::Key { .. }
            | _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for KeyboardClient {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as wayland_client::Proxy>::Event,
        _: &GlobalListContents,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgWmBase, ()> for KeyboardClient {
    fn event(
        _: &mut Self,
        wm_base: &XdgWmBase,
        event: xdg_wm_base::Event,
        (): &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for KeyboardClient {
    fn event(
        _: &mut Self,
        surface: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
        }
    }
}

delegate_noop!(KeyboardClient: ignore WlCompositor);
delegate_noop!(KeyboardClient: ignore WlSurface);
delegate_noop!(KeyboardClient: ignore WlSeat);
delegate_noop!(KeyboardClient: ignore XdgToplevel);

fn run_keyboard_client(
    stream: UnixStream,
    notes: &harness::Notifier<ClientNote>,
    windows: &[&str],
) -> KeyboardClient {
    let connection = WaylandConnection::from_socket(stream).expect("client connection");
    let (globals, mut queue) = registry_queue_init::<KeyboardClient>(&connection).expect("registry");
    let handle = queue.handle();
    let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).expect("wl_compositor");
    let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).expect("xdg_wm_base");
    let seat: WlSeat = globals.bind(&handle, 1..=1, ()).expect("wl_seat");
    let _keyboard = seat.get_keyboard(&handle, ());
    let mut client = KeyboardClient::default();

    for (index, app_id) in windows.iter().enumerate() {
        let surface = compositor.create_surface(&handle, ());
        let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg_surface.get_toplevel(&handle, ());
        toplevel.set_title("Notes".into());
        toplevel.set_app_id((*app_id).into());
        surface.commit();
        let _mapped = queue.roundtrip(&mut client).expect("map roundtrip");
        let _focused = queue.roundtrip(&mut client).expect("focus roundtrip");
        client.finished = false;
        notes.send(ClientNote::Ready(index)).expect("send ready");

        while !client.finished {
            let _dispatched = queue.blocking_dispatch(&mut client).expect("dispatch");
        }
        let _drained = queue.roundtrip(&mut client).expect("final roundtrip");
    }
    client
}

fn decode_key_events(keymap: &xkb::Keymap, keys: &[(u32, KeyState)]) -> String {
    let context = xkb::Context::new(xkb::CONTEXT_NO_ENVIRONMENT_NAMES);
    let table = xkb::compose::Table::new_from_locale(
        &context,
        std::ffi::OsStr::new("en_US.UTF-8"),
        xkb::compose::COMPILE_NO_FLAGS,
    )
    .expect("compose table");
    let mut compose = xkb::compose::State::new(&table, xkb::compose::STATE_NO_FLAGS);
    let mut state = xkb::State::new(keymap);
    let mut text = String::new();
    for &(key, event) in keys {
        let code = xkb::Keycode::new(key.saturating_add(8));
        match event {
            KeyState::Pressed => {
                let _fed = compose.feed(state.key_get_one_sym(code));
                match compose.status() {
                    xkb::compose::Status::Composed => {
                        text.push_str(&compose.utf8().unwrap_or_default());
                        compose.reset();
                    }
                    xkb::compose::Status::Nothing => text.push_str(&state.key_get_utf8(code)),
                    xkb::compose::Status::Composing | xkb::compose::Status::Cancelled => {}
                }
                let _changed = state.update_key(code, xkb::KeyDirection::Down);
            }
            KeyState::Released => {
                let _changed = state.update_key(code, xkb::KeyDirection::Up);
            }
            KeyState::Repeated | _ => panic!("unexpected key state"),
        }
    }
    text
}

#[test]
fn layout_text_and_client_keymap_agree() {
    assert_eq!(typed_with_system_layout("no", "ø"), "ø");
}

#[test]
fn text_only_a_dead_key_reaches_is_typed_with_a_space() {
    assert_eq!(typed_with_system_layout("no", "~/^`a"), "~/^`a");
    assert_eq!(typed_with_system_layout("de", "^`"), "^`");
}

#[test]
fn text_from_a_second_layout_is_skipped_instead_of_mistyped() {
    assert_eq!(typed_with_system_layout("us,ru", "aжb"), "ab");
}

fn typed_with_system_layout(layout: &str, typed: &str) -> String {
    let fixture = start_locale_service(layout, "", "", "", true, false);
    let mut display: Display<Compositor> = Display::new().expect("wayland display");
    let mut compositor = Compositor::new_with_keyboard_layout(
        &display.handle(),
        &EnvironmentLayout::default(),
        Some(&fixture.client),
    )
    .expect("compositor starts with the system layout");
    let mut clock = harness::FakeClock::install(&mut compositor);
    let context = tehuti_protocol::parse_context(&format!(
        "app_id = 'notes'\n[buttons]\nsouth = {{ text = '{typed}' }}\neast = {{ key = 'escape' }}\n",
    ))
    .expect("parse test context");
    compositor.set_contexts(vec![context]);

    let (server_end, client_end) = UnixStream::pair().expect("wayland socket pair");
    let _wayland_client = display
        .handle()
        .insert_client(server_end, Arc::new(ClientState::default()))
        .expect("insert client");
    let mut test_harness = harness::Harness::new();
    let (notifier, notes) = test_harness.channel();
    let worker = test_harness.client(move || run_keyboard_client(client_end, &notifier, &["notes"]));

    let mut triggered = false;
    test_harness.serve_turns(&mut display, &mut compositor, |compositor| {
        if !triggered && matches!(notes.try_recv(), Ok(ClientNote::Ready(0))) {
            triggered = true;
            for button in [ButtonName::South, ButtonName::East] {
                for state in [ButtonState::Pressed, ButtonState::Released] {
                    compositor.handle(&Event::Button { name: button, state });
                }
                while compositor.holds_tapped_keys() {
                    clock.advance(compositor, TAP_HOLD);
                }
            }
        }
        worker.has_ended()
    });

    let client = worker.join();
    let client_keymap_source = client.keymap_source.trim_end_matches('\0');
    assert_eq!(client_keymap_source, compositor.keymap());

    let client_keymap = client_map(client_keymap_source);
    if typed == "ø" {
        assert!(
            keymap_types_text(&client_keymap, "ø"),
            "client keymap must hold ø"
        );
    }
    decode_key_events(&client_keymap, &client.keys)
}

#[test]
fn environment_values_without_a_layout_keep_applying() {
    let environment = EnvironmentLayout {
        options: Some("ctrl:swapcaps".to_owned()),
        ..EnvironmentLayout::default()
    };
    let fixture = start_locale_service("no", "", "", "terminate:ctrl_alt_bksp", true, false);
    for (connection, layout) in [(Some(&fixture.client), "no"), (None, DEFAULT_LAYOUT)] {
        let chosen = choose_layout(&environment, connection);
        assert_eq!(chosen.names.layout(), layout);
        assert_eq!(chosen.names.options(), Some("ctrl:swapcaps"));
    }
}

#[test]
fn an_unusable_environment_variant_never_stops_the_start() {
    let environment = EnvironmentLayout {
        variant: Some("nonsense".to_owned()),
        ..EnvironmentLayout::default()
    };
    let compiled = resolve_layout(&environment, None).expect("the default layout still compiles");
    assert_eq!(compiled.chosen.names, LayoutNames::default_us());
}

#[test]
fn system_model_variant_and_options_are_forwarded() {
    let fixture = start_locale_service("us", "pc104", "dvorak", "ctrl:swapcaps", true, false);
    let compiled = resolve_layout(&EnvironmentLayout::default(), Some(&fixture.client))
        .expect("compile system Dvorak keymap");
    assert_eq!(compiled.chosen.source, LayoutSource::System);
    assert_eq!(compiled.chosen.names.layout(), "us");
    assert_eq!(compiled.chosen.names.model(), "pc104");
    assert_eq!(compiled.chosen.names.variant(), "dvorak");
    assert_eq!(compiled.chosen.names.options(), Some("ctrl:swapcaps"));
    assert!(
        compiled.keymap.layout_get_name(0).contains("Dvorak"),
        "compiled keymap layout name was {}",
        compiled.keymap.layout_get_name(0)
    );
}

#[test]
fn missing_service_and_empty_layout_fall_back_to_default() {
    let without_bus = choose_layout(&EnvironmentLayout::default(), None);
    assert_eq!(without_bus.source, LayoutSource::Default);
    assert_eq!(without_bus.names.layout(), DEFAULT_LAYOUT);

    let unserved = start_locale_service("no", "", "", "", false, false);
    let without_service = choose_layout(&EnvironmentLayout::default(), Some(&unserved.client));
    assert_eq!(without_service.source, LayoutSource::Default);
    assert_eq!(without_service.names.layout(), DEFAULT_LAYOUT);

    let empty = start_locale_service("", "", "", "", true, false);
    let empty_layout = choose_layout(&EnvironmentLayout::default(), Some(&empty.client));
    assert_eq!(empty_layout.source, LayoutSource::Default);
    assert_eq!(empty_layout.names.layout(), DEFAULT_LAYOUT);
}

#[test]
fn invalid_environment_layout_and_nul_bytes_fall_back_without_panicking() {
    assert!(
        LayoutNames::new(
            String::new(),
            String::new(),
            "no\0us".to_owned(),
            String::new(),
            None,
        )
        .is_err(),
        "NUL byte in layout must be rejected"
    );
    assert!(
        LayoutNames::new(
            String::new(),
            String::new(),
            "no".to_owned(),
            String::new(),
            Some("ctrl:nocaps\0".to_owned()),
        )
        .is_err(),
        "NUL byte in options must be rejected"
    );

    let bogus_env = EnvironmentLayout {
        layout: Some("nonsense".to_owned()),
        ..EnvironmentLayout::default()
    };
    let compiled = resolve_layout(&bogus_env, None).expect("invalid env layout falls back");
    assert_eq!(compiled.chosen.source, LayoutSource::Default);
    assert_eq!(compiled.chosen.names.layout(), DEFAULT_LAYOUT);

    let nul_service = start_locale_service("no\0", "", "", "", true, false);
    let from_nul = choose_layout(&EnvironmentLayout::default(), Some(&nul_service.client));
    assert_eq!(from_nul.source, LayoutSource::Default);
    assert_eq!(from_nul.names.layout(), DEFAULT_LAYOUT);
}

#[derive(Clone)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn layout_selection_logs_source_and_layout() {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let writer = LogBuffer(Arc::clone(&buffer));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();

    let fixture = start_locale_service("no", "", "", "", true, false);
    let _compiled = tracing::subscriber::with_default(subscriber, || {
        resolve_layout(&EnvironmentLayout::default(), Some(&fixture.client))
            .expect("resolve Norwegian layout")
    });

    let logged = String::from_utf8(buffer.lock().expect("log lock").clone()).expect("utf8 logs");
    assert!(
        logged.contains("source=system") && logged.contains("layout=\"no\""),
        "expected source=system and layout=\"no\" in log, got: {logged}"
    );
}

fn client_map(source: &str) -> xkb::Keymap {
    xkb::Keymap::new_from_string(
        &xkb::Context::new(xkb::CONTEXT_NO_ENVIRONMENT_NAMES),
        source.trim_end_matches('\0').to_owned(),
        xkb::KEYMAP_FORMAT_TEXT_V1,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )
    .expect("compile advertised keymap")
}

fn focus_windows(
    windows: &'static [&'static str],
    contexts: &[&str],
    mut focused: impl FnMut(&mut Compositor, usize),
) -> KeyboardClient {
    let mut display = Display::<Compositor>::new().unwrap();
    let session = EnvironmentLayout {
        layout: Some("no".into()),
        options: Some("caps:escape".into()),
        ..EnvironmentLayout::default()
    };
    let mut compositor = Compositor::new_with_keyboard_layout(&display.handle(), &session, None).unwrap();
    compositor.instant_taps();
    compositor.set_contexts(
        contexts
            .iter()
            .map(|source| tehuti_protocol::parse_context(source).unwrap())
            .collect(),
    );
    let (server, stream) = UnixStream::pair().unwrap();
    let _client = display
        .handle()
        .insert_client(server, Arc::new(ClientState::default()))
        .unwrap();
    let mut harness = harness::Harness::new();
    let (notifier, notes) = harness.channel();
    let worker = harness.client(move || run_keyboard_client(stream, &notifier, windows));
    harness.serve_turns(&mut display, &mut compositor, |compositor| {
        if let Ok(ClientNote::Ready(index)) = notes.try_recv() {
            focused(compositor, index);
            for pressed in [true, false] {
                compositor.host_key(xkb::Keycode::new(9), pressed);
            }
        }
        worker.has_ended()
    });
    worker.join()
}

const US_NOTES: &str = "app_id = 'notes'\n[keyboard]\nlayout = 'us'";

#[test]
fn a_context_layout_applies_while_its_window_has_focus() {
    let client = focus_windows(&["notes", "plain"], &[US_NOTES], |_, _| {});
    assert_eq!(client.entries.len(), 2);
    let american = client_map(&client.entries[0].0);
    assert_eq!(american.layout_get_name(0), "English (US)");
    assert_eq!(
        american.key_get_syms_by_level(xkb::Keycode::new(66), 0, 0),
        &[xkb::keysym_from_name("Escape", xkb::KEYSYM_NO_FLAGS)]
    );
    assert_eq!(client_map(&client.entries[1].0).layout_get_name(0), "Norwegian");
}

#[test]
fn focus_between_windows_with_one_layout_sends_no_new_keymap() {
    let client = focus_windows(&["notes", "plain"], &[], |_, _| {});
    assert_eq!(client.entries.len(), 2);
    assert_eq!(client.map_count, 1);
    let overridden = focus_windows(&["notes", "notes"], &[US_NOTES], |_, _| {});
    assert_eq!(overridden.entries.len(), 2);
    assert_eq!(overridden.map_count, 2);
}

#[test]
fn no_key_stays_down_across_a_layout_change() {
    let client = focus_windows(&["notes", "plain"], &[US_NOTES], |compositor, index| {
        compositor.host_key(xkb::Keycode::new(38), index == 0);
    });
    assert_eq!(client.keys, [(30, KeyState::Pressed), (30, KeyState::Released)]);
    assert_eq!(client.key_counts_at_leave, [2]);
    assert_eq!(client.entries[1].1, Vec::<u8>::new());
}

fn check_context(source: &str) -> (bool, String) {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("context.toml"), source).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_tehuti"))
        .arg("--check-config")
        .arg(directory.path())
        .env_clear()
        .env("XKB_DEFAULT_LAYOUT", "no")
        .output()
        .unwrap();
    (output.status.success(), String::from_utf8(output.stdout).unwrap())
}

#[test]
fn an_unknown_context_layout_keeps_the_session_layout() {
    let source = "app_id = 'notes'\n[keyboard]\nlayout = 'nosuch'";
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let writer = LogBuffer(Arc::clone(&buffer));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let client = tracing::subscriber::with_default(subscriber, || {
        focus_windows(&["notes", "plain", "notes"], &[source], |_, _| {})
    });
    let logged = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
    let warnings: Vec<_> = logged
        .lines()
        .filter(|line| line.contains("WARN") && line.contains("nosuch"))
        .collect();
    assert_eq!(warnings.len(), 1, "{logged}");
    assert!(warnings[0].contains("notes"), "{logged}");
    assert_eq!(client.map_count, 1);
    assert_eq!(client_map(&client.entries[0].0).layout_get_name(0), "Norwegian");
    let (success, report) = check_context(source);
    assert!(success, "{report}");
    assert_eq!(report.matches("nosuch").count(), 1, "{report}");
    assert!(report.contains("notes") && report.contains("warning"), "{report}");
}

#[test]
fn a_layout_in_the_global_context_is_an_error() {
    for (source, expected) in [
        ("app_id = '*'\n[keyboard]\nlayout = 'us'", "system layout"),
        (
            "app_id = 'notes'\n[keyboard]\nvariant = 'nodeadkeys'",
            "keyboard.variant requires keyboard.layout",
        ),
    ] {
        let (success, report) = check_context(source);
        assert!(!success && report.contains(expected), "{report}");
    }
}

#[test]
fn reloading_the_focused_context_changes_text_and_key_actions_together() {
    let client = focus_windows(&["notes"], &[US_NOTES], |compositor, _| {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("context.toml"),
            r#"
app_id = "notes"
[keyboard]
layout = "de"
variant = "nodeadkeys"
[buttons]
south = { text = "z^" }
east = { key = "y" }
"#,
        )
        .unwrap();
        compositor.apply_reload(tehuti::contexts::reload(directory.path()));
        for name in [ButtonName::South, ButtonName::East] {
            for state in [ButtonState::Pressed, ButtonState::Released] {
                compositor.handle(&Event::Button { name, state });
            }
        }
    });
    let german = client_map(&client.keymap_source);
    assert_eq!(german.layout_get_name(0), "German (no dead keys)");
    assert_eq!(decode_key_events(&german, &client.keys), "z^y");
}
