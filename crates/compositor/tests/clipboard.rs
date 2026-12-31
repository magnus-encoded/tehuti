#![expect(clippy::disallowed_methods, reason = "test harness starts isolated processes")]
#![cfg(test)]

pub mod harness;

use std::{
    io::Write as _,
    os::{fd::AsFd as _, unix::net::UnixStream},
    path::Path,
    process::Command,
    sync::Arc,
};

use smithay::reexports::wayland_server::Display;
use tehuti::{
    config_check::{Severity, check},
    driver::{Driver, Request},
    state::{ClientState, Compositor},
};
use tehuti_core::tap_hold::TAP_HOLD;
use tehuti_protocol::{ButtonName, ButtonState, Event, KeyName, Text, parse_context};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_keyboard::{self, KeyState, WlKeyboard},
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    wp::text_input::zv3::client::{
        zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        zwp_text_input_v3::{self, ContentHint, ContentPurpose, ZwpTextInputV3},
    },
    xdg::shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    },
};

const SHIFT_MASK: u32 = 1;
const CONTROL_MASK: u32 = 4;
const ALT_MASK: u32 = 8;
const CTRL_SHIFT_MASK: u32 = CONTROL_MASK | SHIFT_MASK;
const MODIFIER_CODES: [u32; 4] = [29, 42, 56, 125];

type Chord = (u32, u32);

#[derive(Debug, Default)]
struct AppClient {
    mods: u32,
    chords: Vec<Chord>,
    pending_text: String,
    texts: Vec<String>,
    closed: bool,
}

#[derive(Debug, Default)]
struct AppOutput {
    chords: Vec<Chord>,
    texts: Vec<String>,
}

impl Dispatch<WlKeyboard, ()> for AppClient {
    fn event(
        client: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Modifiers { mods_depressed, .. } = event {
            client.mods = mods_depressed;
        }
        if let wl_keyboard::Event::Key {
            key,
            state: WEnum::Value(KeyState::Pressed),
            ..
        } = event
            && !MODIFIER_CODES.contains(&key)
        {
            client.chords.push((key, client.mods));
        }
    }
}

impl Dispatch<ZwpTextInputV3, ()> for AppClient {
    fn event(
        client: &mut Self,
        _: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_text_input_v3::Event::CommitString { text: Some(text) } = &event {
            client.pending_text.push_str(text);
        }
        if matches!(event, zwp_text_input_v3::Event::Done { .. }) && !client.pending_text.is_empty() {
            client.texts.push(core::mem::take(&mut client.pending_text));
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for AppClient {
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

impl Dispatch<XdgWmBase, ()> for AppClient {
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

impl Dispatch<XdgSurface, ()> for AppClient {
    fn event(
        _: &mut Self,
        surface: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
        }
    }
}

impl Dispatch<XdgToplevel, ()> for AppClient {
    fn event(
        client: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, xdg_toplevel::Event::Close) {
            client.closed = true;
        }
    }
}

delegate_noop!(AppClient: ignore WlCompositor);
delegate_noop!(AppClient: ignore WlSurface);
delegate_noop!(AppClient: ignore WlSeat);
delegate_noop!(AppClient: ignore WlShm);
delegate_noop!(AppClient: ignore WlShmPool);
delegate_noop!(AppClient: ignore WlBuffer);
delegate_noop!(AppClient: ignore ZwpTextInputManagerV3);

fn attach_shm_buffer(shm: &WlShm, surface: &WlSurface, handle: &QueueHandle<AppClient>) {
    const WIDTH: i32 = 80;
    const HEIGHT: i32 = 80;
    const STRIDE: i32 = WIDTH.saturating_mul(4);
    const BYTES: i32 = STRIDE.saturating_mul(HEIGHT);
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&vec![255; usize::try_from(BYTES).unwrap()])
        .unwrap();
    let pool = shm.create_pool(file.as_fd(), BYTES, handle, ());
    let buffer = pool.create_buffer(0, WIDTH, HEIGHT, STRIDE, wl_shm::Format::Argb8888, handle, ());
    surface.attach(Some(&buffer), 0, 0);
    surface.damage_buffer(0, 0, WIDTH, HEIGHT);
    surface.commit();
}

fn run_app(
    stream: UnixStream,
    app_id: Option<String>,
    purpose: Option<ContentPurpose>,
    ready: &harness::Notifier<()>,
) -> AppOutput {
    let connection = Connection::from_socket(stream).unwrap();
    let (globals, mut queue) = registry_queue_init::<AppClient>(&connection).unwrap();
    let handle = queue.handle();
    let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
    let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
    let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
    let _keyboard = seat.get_keyboard(&handle, ());
    let text_input = purpose.map(|_| {
        let manager: ZwpTextInputManagerV3 = globals.bind(&handle, 1..=1, ()).unwrap();
        manager.get_text_input(&seat, &handle, ())
    });
    let surface = compositor.create_surface(&handle, ());
    let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg_surface.get_toplevel(&handle, ());
    let mut client = AppClient::default();
    if let Some(app_id) = app_id {
        toplevel.set_title(app_id.clone());
        toplevel.set_app_id(app_id);
        surface.commit();
    } else {
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
        surface.commit();
        let _configured = queue.roundtrip(&mut client).unwrap();
        attach_shm_buffer(&shm, &surface, &handle);
    }
    let _mapped = queue.roundtrip(&mut client).unwrap();
    let _focused = queue.roundtrip(&mut client).unwrap();
    if let (Some(input), Some(purpose)) = (&text_input, purpose) {
        input.enable();
        input.set_content_type(ContentHint::Multiline, purpose);
        input.commit();
        let _enabled = queue.roundtrip(&mut client).unwrap();
    }
    ready.send(()).unwrap();
    while !client.closed {
        let _dispatched = queue.blocking_dispatch(&mut client).unwrap();
    }
    let _drained = queue.roundtrip(&mut client).unwrap();
    AppOutput {
        chords: client.chords,
        texts: client.texts,
    }
}

fn say(compositor: &mut Compositor, phrase: &str) {
    compositor.handle(&Event::Speech {
        text: Text::new(phrase.into()).unwrap(),
    });
}

fn tap(compositor: &mut Compositor, name: ButtonName) {
    compositor.handle(&Event::Button {
        name,
        state: ButtonState::Pressed,
    });
    compositor.handle(&Event::Button {
        name,
        state: ButtonState::Released,
    });
}

fn release_taps(clock: &mut harness::FakeClock, compositor: &mut Compositor) {
    for _ in 0..32 {
        if !compositor.holds_tapped_keys() {
            return;
        }
        clock.advance(compositor, TAP_HOLD);
    }
}

fn with_app(
    contexts: &[&str],
    app_id: &str,
    purpose: Option<ContentPurpose>,
    scenario: impl FnOnce(&mut Compositor, &mut harness::FakeClock),
) -> AppOutput {
    with_optional_app(contexts, Some(app_id), purpose, scenario)
}

fn with_optional_app(
    contexts: &[&str],
    app_id: Option<&str>,
    purpose: Option<ContentPurpose>,
    scenario: impl FnOnce(&mut Compositor, &mut harness::FakeClock),
) -> AppOutput {
    let mut display: Display<Compositor> = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let mut clock = harness::FakeClock::install(&mut compositor);
    compositor.set_contexts(
        contexts
            .iter()
            .map(|source| parse_context(source).unwrap())
            .collect(),
    );
    let (server_end, client_end) = UnixStream::pair().unwrap();
    let _client = display
        .handle()
        .insert_client(server_end, Arc::new(ClientState::default()))
        .unwrap();
    let mut harness = harness::Harness::new();
    let (ready_tx, ready_rx) = harness.channel();
    let owned_app_id = app_id.map(str::to_owned);
    let worker = harness.client(move || run_app(client_end, owned_app_id, purpose, &ready_tx));
    let mut scenario = Some(scenario);
    let mut closing = false;
    harness.serve_turns(&mut display, &mut compositor, |compositor| {
        if ready_rx.try_recv().is_ok()
            && let Some(run) = scenario.take()
        {
            run(compositor, &mut clock);
            release_taps(&mut clock, compositor);
            say(compositor, "close");
            closing = true;
        }
        closing && worker.has_ended()
    });
    worker.join()
}

fn write(directory: &Path, relative: &str, text: &str) {
    let path = directory.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn clipboard_verbs_send_the_usual_keys_to_an_application() {
    let plain = "app_id = 'org.example.Editor'\n[buttons]\n";
    let output = with_app(&[plain], "org.example.Editor", None, |compositor, clock| {
        for phrase in ["copy", "cut", "paste", "select all"] {
            say(compositor, phrase);
            release_taps(clock, compositor);
        }
        assert_eq!(compositor.visible_notice_text(), None);
    });
    assert_eq!(
        output.chords,
        vec![
            (KeyName::C.evdev_code(), CONTROL_MASK),
            (KeyName::X.evdev_code(), CONTROL_MASK),
            (KeyName::V.evdev_code(), CONTROL_MASK),
            (KeyName::A.evdev_code(), CONTROL_MASK),
        ],
        "copy, cut, paste and select all must send Ctrl+C, Ctrl+X, Ctrl+V and Ctrl+A"
    );

    let unconfigured = with_app(&[], "org.example.Unknown", None, |compositor, clock| {
        for phrase in ["Copy.", "Cut!", "Paste?", "Select all."] {
            say(compositor, phrase);
            release_taps(clock, compositor);
        }
    });
    assert_eq!(
        unconfigured.chords,
        vec![
            (KeyName::C.evdev_code(), CONTROL_MASK),
            (KeyName::X.evdev_code(), CONTROL_MASK),
            (KeyName::V.evdev_code(), CONTROL_MASK),
            (KeyName::A.evdev_code(), CONTROL_MASK),
        ],
        "an application with no context must also receive the default clipboard keys"
    );
}

fn assert_terminal_clipboard_defaults(
    contexts: &[&str],
    app_id: &str,
    purpose: Option<ContentPurpose>,
    label: &str,
) {
    let mut notices = Vec::new();
    let output = with_app(contexts, app_id, purpose, |compositor, clock| {
        say(compositor, "copy");
        release_taps(clock, compositor);
        assert_eq!(compositor.visible_notice_text(), None);

        say(compositor, "paste");
        release_taps(clock, compositor);
        assert_eq!(compositor.visible_notice_text(), None);

        for phrase in ["cut", "select all"] {
            say(compositor, phrase);
            release_taps(clock, compositor);
            notices.push(
                compositor
                    .visible_notice_text()
                    .unwrap_or_else(|| panic!("{phrase} on {label} must show a notice")),
            );
        }
    });
    assert_eq!(
        output.chords,
        vec![
            (KeyName::C.evdev_code(), CTRL_SHIFT_MASK),
            (KeyName::V.evdev_code(), CTRL_SHIFT_MASK),
        ],
        "{label} must get Ctrl+Shift+C and Ctrl+Shift+V, never Ctrl+C"
    );
    assert!(
        !output.chords.contains(&(KeyName::C.evdev_code(), CONTROL_MASK)),
        "Ctrl+C must never be sent to {label}"
    );
    assert_eq!(notices[0], "CUT NOT SUPPORTED");
    assert_eq!(notices[1], "SELECT ALL NOT SUPPORTED");
}

#[test]
fn clipboard_verbs_never_send_ctrl_c_to_a_terminal() {
    let terminal = "app_id = 'org.example.Term'\n[keyboard]\nterminal = true\n";
    assert_terminal_clipboard_defaults(&[terminal], "org.example.Term", None, "terminal = true");
    assert_terminal_clipboard_defaults(
        &[],
        "org.example.PurposeTerm",
        Some(ContentPurpose::Terminal),
        "terminal field purpose",
    );
}

fn assert_invalid_clipboard_configs_fail() {
    let text_error = parse_context(
        "app_id = 'org.example.Bad'\n\
         [clipboard]\n\
         copy = { text = 'nope' }\n",
    )
    .expect_err("a text action in [clipboard] must be rejected");
    assert!(text_error.contains("clipboard.copy"), "{text_error}");

    let global_error = parse_context(
        "app_id = '*'\n\
         [clipboard]\n\
         copy = { key = 'c', mods = ['ctrl'] }\n",
    )
    .expect_err("[clipboard] in the global * context must be rejected");
    assert!(
        global_error.contains("global") || global_error.contains("clipboard"),
        "{global_error}"
    );

    let directory = tempfile::tempdir().unwrap();
    write(
        directory.path(),
        "bad/context.toml",
        "app_id = 'org.example.Bad'\n[clipboard]\ncopy = { text = 'nope' }\n",
    );
    write(
        directory.path(),
        "global/context.toml",
        "app_id = '*'\n[clipboard]\ncopy = { key = 'c', mods = ['ctrl'] }\n",
    );
    let report = check(directory.path());
    assert!(report.has_errors(), "{report}");
    assert_eq!(
        report
            .findings
            .iter()
            .filter(|finding| finding.severity == Severity::Error)
            .count(),
        2,
        "{report}"
    );
}

#[test]
fn a_context_names_its_own_clipboard_keys() {
    let partial = "app_id = 'org.example.Custom'\n\
        [clipboard]\n\
        copy = { key = 'y', mods = ['ctrl', 'alt'] }\n";
    let output = with_app(&[partial], "org.example.Custom", None, |compositor, clock| {
        for phrase in ["copy", "cut", "paste", "select all"] {
            say(compositor, phrase);
            release_taps(clock, compositor);
        }
    });
    assert_eq!(
        output.chords,
        vec![
            (KeyName::Y.evdev_code(), CONTROL_MASK | ALT_MASK),
            (KeyName::X.evdev_code(), CONTROL_MASK),
            (KeyName::V.evdev_code(), CONTROL_MASK),
            (KeyName::A.evdev_code(), CONTROL_MASK),
        ],
        "overriding copy must keep the defaults for cut, paste and select all"
    );

    let sequenced = "app_id = 'org.example.Seq'\n\
        [clipboard]\n\
        copy = { sequence = [{ key = 'b', mods = ['ctrl'] }, { key = 'y' }] }\n";
    let seq_output = with_app(&[sequenced], "org.example.Seq", None, |compositor, clock| {
        say(compositor, "copy");
        release_taps(clock, compositor);
    });
    assert_eq!(
        seq_output.chords,
        vec![
            (KeyName::B.evdev_code(), CONTROL_MASK),
            (KeyName::Y.evdev_code(), 0),
        ],
        "a clipboard sequence must send each step in order"
    );

    assert_invalid_clipboard_configs_fail();
}

#[test]
fn a_context_cannot_take_over_a_clipboard_verb() {
    let shadowed = "app_id = 'org.example.Greedy'\n\
        [speech]\n\
        copy = { key = 'z' }\n";
    let output = with_app(&[shadowed], "org.example.Greedy", None, |compositor, clock| {
        say(compositor, "copy");
        release_taps(clock, compositor);
    });
    assert_eq!(
        output.chords,
        vec![(KeyName::C.evdev_code(), CONTROL_MASK)],
        "mapping copy in [speech] must still send the clipboard key"
    );

    let directory = tempfile::tempdir().unwrap();
    write(directory.path(), "greedy/context.toml", shadowed);
    let report = check(directory.path());
    assert!(!report.has_errors(), "{report}");
    assert_eq!(report.findings.len(), 1, "{report}");
    assert_eq!(report.findings[0].severity, Severity::Warning);
    assert!(
        report.findings[0].message.contains("\"copy\" never fires"),
        "{report}"
    );
    assert!(
        report.findings[0].message.contains("clipboard phrase"),
        "{report}"
    );

    let cli = Command::new(env!("CARGO_BIN_EXE_tehuti"))
        .args(["--check-config".as_ref(), directory.path().as_os_str()])
        .env_clear()
        .output()
        .unwrap();
    assert!(cli.status.success(), "{cli:?}");
    let stdout = String::from_utf8(cli.stdout).unwrap();
    assert!(stdout.contains("copy"), "{stdout}");
    assert!(stdout.contains("1 warnings"), "{stdout}");
}

#[test]
fn a_sentence_with_a_clipboard_word_is_dictated() {
    let writer = "app_id = 'org.example.Notes'\nunmatched_speech = 'type'\n[buttons]\n";
    let output = with_app(
        &[writer],
        "org.example.Notes",
        Some(ContentPurpose::Normal),
        |compositor, clock| {
            say(compositor, "copy the file");
            release_taps(clock, compositor);
            say(compositor, "copy");
            release_taps(clock, compositor);
        },
    );
    assert_eq!(
        output.texts,
        vec!["copy the file "],
        "only the sentence must reach dictation unchanged, not the bare clipboard verb"
    );
    assert_eq!(
        output.chords,
        vec![(KeyName::C.evdev_code(), CONTROL_MASK)],
        "only the whole phrase copy must send the clipboard key"
    );
}

#[test]
fn clipboard_verbs_with_no_focused_window_do_nothing_and_show_no_notice() {
    let display: Display<Compositor> = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    for phrase in ["copy", "cut", "paste", "select all"] {
        say(&mut compositor, phrase);
        assert_eq!(
            compositor.visible_notice_text(),
            None,
            "{phrase} without a focused window must show no notice"
        );
        assert!(
            !compositor.holds_tapped_keys(),
            "{phrase} without a focused window must send no key"
        );
    }
}

#[test]
fn clipboard_verbs_appear_in_the_what_can_i_say_overlay_and_run_on_confirm() {
    let dir = tempfile::tempdir().unwrap();
    let mut driver = Driver::bind(dir.path(), tehuti::backend::Backend::Nested).unwrap();
    let plain = "app_id = 'org.example.Editor'\n[buttons]\n";
    let output = with_app(&[plain], "org.example.Editor", None, |compositor, clock| {
        say(compositor, "what can I say");
        let scene = driver.execute(compositor, Request::Scene).unwrap();
        assert_eq!(scene["overlays"]["command_overlay"], true);
        let global_group = scene["command_overlay"]["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|group| group["kind"] == "global")
            .expect("global group must exist");
        let entries = global_group["entries"].as_array().unwrap();
        let voices: Vec<&str> = entries
            .iter()
            .filter_map(|entry| entry["voice"].as_str())
            .collect();
        for expected in ["copy", "cut", "paste", "select all"] {
            assert!(
                voices.contains(&expected),
                "command overlay must list {expected:?}, got {voices:?}"
            );
        }

        let copy_index = entries
            .iter()
            .position(|entry| entry["voice"] == "copy")
            .expect("copy entry must be present");
        for _ in 0..copy_index {
            tap(compositor, ButtonName::DpadDown);
        }
        tap(compositor, ButtonName::South);
        release_taps(clock, compositor);
        assert!(compositor.command_overlay().is_none());
    });
    assert_eq!(
        output.chords,
        vec![(KeyName::C.evdev_code(), CONTROL_MASK)],
        "confirming copy in the command overlay must send the clipboard key"
    );
}

#[test]
fn shipped_kitty_context_sends_ctrl_shift_clipboard_keys() {
    let kitty = include_str!("../../../dist/contexts/kitty/context.toml");
    let mut notices = Vec::new();
    let output = with_app(&[kitty], "kitty", None, |compositor, clock| {
        say(compositor, "copy");
        release_taps(clock, compositor);
        assert_eq!(compositor.visible_notice_text(), None);
        say(compositor, "paste");
        release_taps(clock, compositor);
        assert_eq!(compositor.visible_notice_text(), None);
        for phrase in ["cut", "select all"] {
            say(compositor, phrase);
            release_taps(clock, compositor);
            notices.push(
                compositor
                    .visible_notice_text()
                    .unwrap_or_else(|| panic!("{phrase} on kitty must show a notice")),
            );
        }
    });
    assert_eq!(
        output.chords,
        vec![
            (KeyName::C.evdev_code(), CTRL_SHIFT_MASK),
            (KeyName::V.evdev_code(), CTRL_SHIFT_MASK),
        ],
        "shipped kitty context must send Ctrl+Shift+C and Ctrl+Shift+V, never Ctrl+X or Ctrl+A"
    );
    assert_eq!(notices, vec!["CUT NOT SUPPORTED", "SELECT ALL NOT SUPPORTED"]);
}

#[test]
fn a_context_cannot_take_over_a_clipboard_verb_in_the_what_can_i_say_overlay() {
    let dir = tempfile::tempdir().unwrap();
    let mut driver = Driver::bind(dir.path(), tehuti::backend::Backend::Nested).unwrap();
    let shadowed = "app_id = 'org.example.Greedy'\n\
        [speech]\n\
        copy = { key = 'z' }\n\
        duplicate = { key = 'd' }\n";
    let output = with_app(&[shadowed], "org.example.Greedy", None, |compositor, clock| {
        say(compositor, "what can I say");
        let scene = driver.execute(compositor, Request::Scene).unwrap();
        let groups = scene["command_overlay"]["groups"].as_array().unwrap();
        let context_group = groups
            .iter()
            .find(|group| group["kind"] == "context")
            .expect("context group must exist");
        let context_voices: Vec<&str> = context_group["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|entry| entry["voice"].as_str())
            .collect();
        assert!(
            !context_voices.contains(&"copy"),
            "reserved clipboard phrase must not appear in context group: {context_voices:?}"
        );
        assert!(
            context_voices.contains(&"duplicate"),
            "non-reserved phrase must remain in context group: {context_voices:?}"
        );

        let global_group = groups
            .iter()
            .find(|group| group["kind"] == "global")
            .expect("global group must exist");
        let global_entries = global_group["entries"].as_array().unwrap();
        let copy_index = global_entries
            .iter()
            .position(|entry| entry["voice"] == "copy")
            .expect("built-in copy entry must stay in global group");
        tap(compositor, ButtonName::DpadRight);
        for _ in 0..copy_index {
            tap(compositor, ButtonName::DpadDown);
        }
        tap(compositor, ButtonName::South);
        release_taps(clock, compositor);
        assert!(compositor.command_overlay().is_none());
    });
    assert_eq!(
        output.chords,
        vec![(KeyName::C.evdev_code(), CONTROL_MASK)],
        "confirming copy in the overlay must send Ctrl+C, not the shadowed context key"
    );
}

#[test]
fn anonymous_focused_window_receives_default_clipboard_keys() {
    let output = with_optional_app(&[], None, None, |compositor, clock| {
        for phrase in ["copy", "cut", "paste", "select all"] {
            say(compositor, phrase);
            release_taps(clock, compositor);
        }
        assert_eq!(compositor.visible_notice_text(), None);
    });
    assert_eq!(
        output.chords,
        vec![
            (KeyName::C.evdev_code(), CONTROL_MASK),
            (KeyName::X.evdev_code(), CONTROL_MASK),
            (KeyName::V.evdev_code(), CONTROL_MASK),
            (KeyName::A.evdev_code(), CONTROL_MASK),
        ],
        "a focused window with neither app_id nor title must receive the default clipboard keys"
    );
}

#[test]
fn terminal_with_partial_clipboard_table_keeps_terminal_defaults() {
    let terminal = "app_id = 'org.example.TermCustom'\n\
        [keyboard]\n\
        terminal = true\n\
        [clipboard]\n\
        copy = { key = 'y', mods = ['ctrl', 'alt'] }\n";
    let mut cut_notice = None;
    let output = with_app(
        &[terminal],
        "org.example.TermCustom",
        None,
        |compositor, clock| {
            say(compositor, "copy");
            release_taps(clock, compositor);
            say(compositor, "paste");
            release_taps(clock, compositor);
            say(compositor, "cut");
            release_taps(clock, compositor);
            cut_notice = compositor.visible_notice_text();
        },
    );
    assert_eq!(
        output.chords,
        vec![
            (KeyName::Y.evdev_code(), CONTROL_MASK | ALT_MASK),
            (KeyName::V.evdev_code(), CTRL_SHIFT_MASK),
        ],
        "partial [clipboard] on a terminal must keep Ctrl+Shift+V for paste and nothing for cut"
    );
    assert_eq!(cut_notice.as_deref(), Some("CUT NOT SUPPORTED"));
}

#[test]
fn clipboard_verbs_are_suppressed_in_password_fields_and_dictated_in_open_keyboard() {
    let plain = "app_id = 'org.example.Login'\n[buttons]\nwest = { close = 'focused' }\n";
    let password_output = with_app(
        &[plain],
        "org.example.Login",
        Some(ContentPurpose::Password),
        |compositor, clock| {
            say(compositor, "copy");
            release_taps(clock, compositor);
            say(compositor, "paste");
            release_taps(clock, compositor);
            tap(compositor, ButtonName::West);
        },
    );
    assert!(
        password_output.chords.is_empty(),
        "clipboard verbs must not fire in password fields, got {:?}",
        password_output.chords
    );

    let keyboard_output = with_app(&[plain], "org.example.Login", None, |compositor, clock| {
        say(compositor, "keyboard");
        assert!(compositor.on_screen_keyboard().is_open());
        say(compositor, "copy");
        release_taps(clock, compositor);
        assert_eq!(compositor.on_screen_keyboard().draft(), "copy");
        tap(compositor, ButtonName::East);
    });
    assert!(
        keyboard_output.chords.is_empty(),
        "saying copy while the on-screen keyboard is open must dictate into the draft, got {:?}",
        keyboard_output.chords
    );
}
