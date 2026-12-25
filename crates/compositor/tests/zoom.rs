#![cfg(test)]

pub mod harness;

use core::time::Duration;
use std::{os::unix::net::UnixStream, sync::Arc};

use smithay::reexports::wayland_server::Display;
use tehuti::{
    adjuster::raster,
    state::{ClientState, Compositor},
};
use tehuti_core::{
    adjuster::{STEP_REPEAT_DELAY, STEP_REPEAT_INTERVAL},
    layout::Command as LayoutCommand,
    tap_hold::TAP_HOLD,
};
use tehuti_protocol::{ButtonName, ButtonState, Event, KeyName, Text, parse_context};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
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
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};

const CONTROL_MASK: u32 = 4;
const ALT_MASK: u32 = 8;
const MODIFIER_CODES: [u32; 4] = [29, 42, 56, 125];

type Chord = (u32, u32);

#[derive(Debug, Default)]
struct AppClient {
    mods: u32,
    chords: Vec<Chord>,
    closed: bool,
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

fn run_app(stream: UnixStream, app_id: String, ready: &harness::Notifier<()>) -> Vec<Chord> {
    let connection = Connection::from_socket(stream).unwrap();
    let (globals, mut queue) = registry_queue_init::<AppClient>(&connection).unwrap();
    let handle = queue.handle();
    let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
    let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
    let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
    let _keyboard = seat.get_keyboard(&handle, ());
    let surface = compositor.create_surface(&handle, ());
    let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg_surface.get_toplevel(&handle, ());
    toplevel.set_title(app_id.clone());
    toplevel.set_app_id(app_id);
    surface.commit();
    let mut client = AppClient::default();
    let _mapped = queue.roundtrip(&mut client).unwrap();
    let _focused = queue.roundtrip(&mut client).unwrap();
    ready.send(()).unwrap();
    while !client.closed {
        let _dispatched = queue.blocking_dispatch(&mut client).unwrap();
    }
    let _drained = queue.roundtrip(&mut client).unwrap();
    client.chords
}

fn say(compositor: &mut Compositor, phrase: &str) {
    compositor.handle(&Event::Speech {
        text: Text::new(phrase.into()).unwrap(),
    });
}

fn button(compositor: &mut Compositor, name: ButtonName, state: ButtonState) {
    compositor.handle(&Event::Button { name, state });
}

fn tap(compositor: &mut Compositor, name: ButtonName) {
    button(compositor, name, ButtonState::Pressed);
    button(compositor, name, ButtonState::Released);
}

fn release_taps(clock: &mut harness::FakeClock, compositor: &mut Compositor) {
    for _ in 0..16 {
        if !compositor.holds_tapped_keys() {
            return;
        }
        clock.advance(compositor, TAP_HOLD);
    }
}

fn with_one_app(
    contexts: &[&str],
    app_id: &str,
    scenario: impl FnOnce(&mut Compositor, &mut harness::FakeClock),
) -> Vec<Chord> {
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
    let owned_app_id = app_id.to_owned();
    let worker = harness.client(move || run_app(client_end, owned_app_id, &ready_tx));
    let mut scenario = Some(scenario);
    let mut closing = false;
    harness.serve_turns(&mut display, &mut compositor, |compositor| {
        if ready_rx.try_recv().is_ok()
            && let Some(run) = scenario.take()
        {
            run(compositor, &mut clock);
            if compositor.adjuster().is_some() {
                tap(compositor, ButtonName::South);
            }
            release_taps(&mut clock, compositor);
            say(compositor, "close");
            closing = true;
        }
        closing && worker.has_ended()
    });
    worker.join()
}

fn with_two_apps(
    contexts: &[&str],
    first_app: &str,
    second_app: &str,
    scenario: impl FnOnce(&mut Compositor, &mut harness::FakeClock),
) -> (Vec<Chord>, Vec<Chord>) {
    let mut display: Display<Compositor> = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let mut clock = harness::FakeClock::install(&mut compositor);
    compositor.set_contexts(
        contexts
            .iter()
            .map(|source| parse_context(source).unwrap())
            .collect(),
    );
    let (server_a, client_a) = UnixStream::pair().unwrap();
    let _a = display
        .handle()
        .insert_client(server_a, Arc::new(ClientState::default()))
        .unwrap();
    let (server_b, client_b) = UnixStream::pair().unwrap();
    let _b = display
        .handle()
        .insert_client(server_b, Arc::new(ClientState::default()))
        .unwrap();
    let mut harness = harness::Harness::new();
    let (ready_a_tx, ready_a_rx) = harness.channel();
    let (ready_b_tx, ready_b_rx) = harness.channel();
    let first_id = first_app.to_owned();
    let second_id = second_app.to_owned();
    let worker_a = harness.client(move || run_app(client_a, first_id, &ready_a_tx));
    let worker_b = harness.client(move || run_app(client_b, second_id, &ready_b_tx));
    let mut a_ready = false;
    let mut b_ready = false;
    let mut scenario = Some(scenario);
    let mut closing = false;
    harness.serve_turns(&mut display, &mut compositor, |compositor| {
        if ready_a_rx.try_recv().is_ok() {
            a_ready = true;
        }
        if ready_b_rx.try_recv().is_ok() {
            b_ready = true;
        }
        if a_ready
            && b_ready
            && let Some(run) = scenario.take()
        {
            compositor.apply_layout_command(LayoutCommand::FocusColumnLeft);
            run(compositor, &mut clock);
            if compositor.adjuster().is_some() {
                tap(compositor, ButtonName::South);
            }
            release_taps(&mut clock, compositor);
            say(compositor, "close");
            say(compositor, "close");
            closing = true;
        }
        closing && worker_a.has_ended() && worker_b.has_ended()
    });
    (worker_a.join(), worker_b.join())
}

const FIRST_CONTEXT: &str = "app_id = 'org.example.First'\n\
[zoom]\n\
in = { key = 'equal', mods = ['ctrl'] }\n\
out = { key = 'minus', mods = ['ctrl'] }\n";

const SECOND_CONTEXT: &str = "app_id = 'org.example.Second'\n\
[zoom]\n\
in = { key = 'page_up', mods = ['alt'] }\n\
out = { key = 'page_down', mods = ['alt'] }\n";

#[test]
fn saying_zoom_opens_the_zoom_adjuster() {
    let chords = with_one_app(&[FIRST_CONTEXT], "org.example.First", |compositor, _| {
        assert!(compositor.adjuster().is_none(), "adjuster starts closed");
        say(compositor, "zoom");
        let gauge = compositor
            .adjuster()
            .expect("saying zoom must open the zoom adjuster");
        assert!(gauge.is_zoom(), "open adjuster must be the zoom adjuster");
        assert_eq!(gauge.unit_label(), "zoom", "zoom adjuster must show no value");
        assert!(
            raster(gauge).is_some(),
            "zoom adjuster must rasterize for display"
        );
        tap(compositor, ButtonName::East);
        assert!(
            compositor.adjuster().is_none(),
            "back must close the zoom adjuster"
        );
    });
    assert!(
        chords.is_empty(),
        "opening and closing the zoom adjuster must send no key, got {chords:?}"
    );
}

#[test]
fn zoom_adjuster_steps_send_the_contexts_chords() {
    let chords = with_one_app(&[FIRST_CONTEXT], "org.example.First", |compositor, clock| {
        say(compositor, "zoom");
        assert!(
            compositor
                .adjuster()
                .is_some_and(tehuti_core::adjuster::Gauge::is_zoom),
            "zoom adjuster must be open"
        );
        tap(compositor, ButtonName::DpadUp);
        release_taps(clock, compositor);
        tap(compositor, ButtonName::DpadDown);
        release_taps(clock, compositor);
    });
    assert_eq!(
        chords,
        vec![
            (KeyName::Equal.evdev_code(), CONTROL_MASK),
            (KeyName::Minus.evdev_code(), CONTROL_MASK),
        ],
        "step up must send zoom-in once and step down must send zoom-out once"
    );
}

#[test]
fn holding_a_zoom_step_repeats_the_chord() {
    let chords = with_one_app(&[FIRST_CONTEXT], "org.example.First", |compositor, clock| {
        say(compositor, "zoom");
        button(compositor, ButtonName::DpadUp, ButtonState::Pressed);
        clock.advance(
            compositor,
            STEP_REPEAT_DELAY.saturating_sub(Duration::from_millis(1)),
        );
        clock.advance(compositor, Duration::from_millis(1));
        clock.advance(
            compositor,
            STEP_REPEAT_INTERVAL.saturating_sub(Duration::from_millis(1)),
        );
        clock.advance(compositor, Duration::from_millis(1));
        clock.advance(compositor, STEP_REPEAT_INTERVAL);
        button(compositor, ButtonName::DpadUp, ButtonState::Released);
        clock.advance(compositor, STEP_REPEAT_INTERVAL.saturating_mul(3));
    });
    let zoom_in = (KeyName::Equal.evdev_code(), CONTROL_MASK);
    assert_eq!(
        chords,
        vec![zoom_in, zoom_in, zoom_in, zoom_in],
        "initial press plus three repeats at delay and interval, then stop on release"
    );
}

#[test]
fn zoom_adjuster_uses_each_contexts_own_chords() {
    let (first_chords, second_chords) = with_two_apps(
        &[FIRST_CONTEXT, SECOND_CONTEXT],
        "org.example.First",
        "org.example.Second",
        |compositor, clock| {
            say(compositor, "zoom");
            tap(compositor, ButtonName::DpadUp);
            release_taps(clock, compositor);
            tap(compositor, ButtonName::DpadDown);
            release_taps(clock, compositor);
            tap(compositor, ButtonName::South);

            compositor.apply_layout_command(LayoutCommand::FocusColumnRight);
            say(compositor, "zoom");
            tap(compositor, ButtonName::DpadUp);
            release_taps(clock, compositor);
            tap(compositor, ButtonName::DpadDown);
            release_taps(clock, compositor);
        },
    );
    assert_eq!(
        first_chords,
        vec![
            (KeyName::Equal.evdev_code(), CONTROL_MASK),
            (KeyName::Minus.evdev_code(), CONTROL_MASK),
        ],
        "first context must receive only its own zoom chords"
    );
    assert_eq!(
        second_chords,
        vec![
            (KeyName::PageUp.evdev_code(), ALT_MASK),
            (KeyName::PageDown.evdev_code(), ALT_MASK),
        ],
        "second context must receive only its own zoom chords"
    );
}

#[test]
fn a_focus_change_closes_the_zoom_adjuster() {
    let (first_chords, second_chords) = with_two_apps(
        &[FIRST_CONTEXT, SECOND_CONTEXT],
        "org.example.First",
        "org.example.Second",
        |compositor, clock| {
            say(compositor, "zoom");
            assert!(
                compositor
                    .adjuster()
                    .is_some_and(tehuti_core::adjuster::Gauge::is_zoom),
                "zoom adjuster must open on first app"
            );
            compositor.apply_layout_command(LayoutCommand::FocusColumnRight);
            assert!(
                compositor.adjuster().is_none(),
                "focus change must close the zoom adjuster"
            );
            tap(compositor, ButtonName::DpadUp);
            release_taps(clock, compositor);
        },
    );
    assert!(
        first_chords.is_empty(),
        "first app must receive no zoom chord after focus leaves, got {first_chords:?}"
    );
    assert!(
        second_chords.is_empty(),
        "second app must receive no zoom chord after adjuster closes, got {second_chords:?}"
    );
}

#[test]
fn saying_zoom_without_zoom_chords_reports_unsupported() {
    let plain = "app_id = 'org.example.Plain'\n[buttons]\n";
    let chords = with_one_app(&[plain], "org.example.Plain", |compositor, _| {
        say(compositor, "zoom");
        assert!(
            compositor.adjuster().is_none(),
            "zoom adjuster must not open without zoom chords"
        );
        let notice = compositor
            .visible_notice_text()
            .expect("unsupported zoom must show a notice");
        let lower = notice.to_ascii_lowercase();
        assert!(
            lower.contains("zoom") && lower.contains("not supported"),
            "notice must say zoom is not supported, got: {notice}"
        );
    });
    assert!(
        chords.is_empty(),
        "unsupported zoom must send no key, got {chords:?}"
    );
}

#[test]
fn spoken_zoom_steps_send_no_key() {
    let chords = with_one_app(&[FIRST_CONTEXT], "org.example.First", |compositor, _| {
        for phrase in ["zoom in", "zoom out", "zoom in three times"] {
            say(compositor, phrase);
            assert!(
                compositor.adjuster().is_none(),
                "{phrase} must not open the zoom adjuster"
            );
        }
        say(compositor, "zoom");
        assert!(
            compositor
                .adjuster()
                .is_some_and(tehuti_core::adjuster::Gauge::is_zoom),
            "saying zoom opens the adjuster for the same context"
        );
    });
    assert!(
        chords.is_empty(),
        "spoken zoom steps must send no key, got {chords:?}"
    );
}

#[test]
fn zoom_adjuster_with_only_one_direction_ignores_the_other() {
    let one_way = "app_id = 'org.example.OneWay'\n\
[zoom]\n\
in = { key = 'equal', mods = ['ctrl'] }\n";
    let chords = with_one_app(&[one_way], "org.example.OneWay", |compositor, clock| {
        say(compositor, "zoom");
        assert!(
            compositor
                .adjuster()
                .is_some_and(tehuti_core::adjuster::Gauge::is_zoom),
            "adjuster must open when only zoom.in is set"
        );
        tap(compositor, ButtonName::DpadDown);
        release_taps(clock, compositor);
        tap(compositor, ButtonName::DpadUp);
        release_taps(clock, compositor);
    });
    assert_eq!(
        chords,
        vec![(KeyName::Equal.evdev_code(), CONTROL_MASK)],
        "missing zoom.out does nothing while zoom.in still sends its chord"
    );
}

#[test]
fn zoom_sequence_chords_deliver_each_step() {
    let sequenced = "app_id = 'org.example.Seq'\n\
[zoom]\n\
in = { sequence = [{ key = 'b', mods = ['ctrl'] }, { key = 'equal' }] }\n";
    let chords = with_one_app(&[sequenced], "org.example.Seq", |compositor, clock| {
        say(compositor, "zoom");
        tap(compositor, ButtonName::DpadUp);
        release_taps(clock, compositor);
    });
    assert_eq!(
        chords,
        vec![
            (KeyName::B.evdev_code(), CONTROL_MASK),
            (KeyName::Equal.evdev_code(), 0),
        ],
        "zoom sequence must deliver each step in order"
    );
}

#[test]
fn context_speech_zoom_follows_width_precedence() {
    let shadowed = "app_id = 'org.example.Both'\n\
[zoom]\n\
in = { key = 'equal', mods = ['ctrl'] }\n\
[speech]\n\
zoom = { key = 'z' }\n";
    let chords = with_one_app(&[shadowed], "org.example.Both", |compositor, _| {
        say(compositor, "zoom");
        assert!(
            compositor
                .adjuster()
                .is_some_and(tehuti_core::adjuster::Gauge::is_zoom),
            "saying zoom opens the zoom adjuster just as saying width opens the width adjuster"
        );
    });
    assert!(
        chords.is_empty(),
        "context [speech] zoom must not fire instead of the adjuster, got {chords:?}"
    );
}

#[test]
fn holding_a_long_zoom_sequence_does_not_queue_past_release() {
    let sequenced = "app_id = 'org.example.LongSeq'\n\
[zoom]\n\
in = { sequence = [{ key = 'a' }, { key = 'b' }, { key = 'c' }, { key = 'd' }] }\n";
    let mut drain_ms = 0_u64;
    let chords = with_one_app(&[sequenced], "org.example.LongSeq", |compositor, clock| {
        say(compositor, "zoom");
        button(compositor, ButtonName::DpadUp, ButtonState::Pressed);
        for _ in 0..1000 {
            clock.advance(compositor, Duration::from_millis(10));
        }
        assert_eq!(
            compositor.visible_notice_text(),
            None,
            "holding a long zoom sequence must not overflow the key sequence queue"
        );
        button(compositor, ButtonName::DpadUp, ButtonState::Released);
        for _ in 0..200 {
            if !compositor.holds_tapped_keys() {
                break;
            }
            clock.advance(compositor, Duration::from_millis(10));
            drain_ms = drain_ms.saturating_add(10);
        }
        assert!(
            !compositor.holds_tapped_keys(),
            "held sequence must finish draining after release"
        );
        clock.advance(compositor, Duration::from_secs(1));
        assert!(
            !compositor.holds_tapped_keys(),
            "no further zoom sequence may start after release"
        );
    });
    let expected = [
        (KeyName::A.evdev_code(), 0),
        (KeyName::B.evdev_code(), 0),
        (KeyName::C.evdev_code(), 0),
        (KeyName::D.evdev_code(), 0),
    ];
    let one_sequence_ms = u64::try_from(TAP_HOLD.as_millis()).unwrap() * 4;
    assert!(
        drain_ms <= one_sequence_ms,
        "at most the in-flight sequence may finish after release ({drain_ms} ms > {one_sequence_ms} ms)"
    );
    assert!(
        chords.len() >= expected.len() * 2,
        "holding must deliver repeated sequences, got {} keys",
        chords.len()
    );
    assert_eq!(
        chords.len() % expected.len(),
        0,
        "every started sequence must complete cleanly, got {} keys",
        chords.len()
    );
    for chunk in chords.chunks_exact(expected.len()) {
        assert_eq!(chunk, expected);
    }
}

#[test]
fn holding_a_zoom_sequence_with_long_key_hold_stops_on_release() {
    let slow = "app_id = 'org.example.SlowSeq'\n\
key_hold_ms = 120\n\
[zoom]\n\
in = { sequence = [{ key = 'a' }, { key = 'b' }] }\n";
    let mut drain_ms = 0_u64;
    let chords = with_one_app(&[slow], "org.example.SlowSeq", |compositor, clock| {
        say(compositor, "zoom");
        button(compositor, ButtonName::DpadUp, ButtonState::Pressed);
        for _ in 0..300 {
            clock.advance(compositor, Duration::from_millis(10));
        }
        assert_eq!(
            compositor.visible_notice_text(),
            None,
            "holding a slow zoom sequence must not overflow the key sequence queue"
        );
        button(compositor, ButtonName::DpadUp, ButtonState::Released);
        for _ in 0..200 {
            if !compositor.holds_tapped_keys() {
                break;
            }
            clock.advance(compositor, Duration::from_millis(10));
            drain_ms = drain_ms.saturating_add(10);
        }
        assert!(!compositor.holds_tapped_keys());
        clock.advance(compositor, Duration::from_secs(1));
        assert!(!compositor.holds_tapped_keys());
    });
    let expected = [(KeyName::A.evdev_code(), 0), (KeyName::B.evdev_code(), 0)];
    assert!(
        drain_ms <= 240,
        "at most the in-flight sequence may finish after release ({drain_ms} ms > 240 ms)"
    );
    assert!(
        chords.len() >= expected.len() * 2,
        "holding must repeat the slow sequence, got {} keys",
        chords.len()
    );
    assert_eq!(chords.len() % expected.len(), 0);
    for chunk in chords.chunks_exact(expected.len()) {
        assert_eq!(chunk, expected);
    }
}

#[test]
fn zoom_adjuster_follows_title_context_changes() {
    let first = "app_id = 'org.example.Titled'\n\
title = 'one'\n\
[zoom]\n\
in = { key = 'a' }\n";
    let second = "app_id = 'org.example.Titled'\n\
title = 'two'\n\
[zoom]\n\
in = { key = 'b' }\n";
    let chords = with_one_app(&[first, second], "org.example.Titled", |compositor, clock| {
        compositor.focused_title_changed(Some("org.example.Titled".into()), "one".into());
        say(compositor, "zoom");
        assert!(
            compositor
                .adjuster()
                .is_some_and(tehuti_core::adjuster::Gauge::is_zoom)
        );
        tap(compositor, ButtonName::DpadUp);
        release_taps(clock, compositor);

        compositor.focused_title_changed(Some("org.example.Titled".into()), "two".into());
        assert!(
            compositor
                .adjuster()
                .is_some_and(tehuti_core::adjuster::Gauge::is_zoom)
        );
        tap(compositor, ButtonName::DpadUp);
        release_taps(clock, compositor);

        compositor.focused_title_changed(Some("org.example.Titled".into()), "three".into());
        assert!(
            compositor.adjuster().is_none(),
            "zoom adjuster must close when the retitled context has no [zoom]"
        );
        tap(compositor, ButtonName::DpadUp);
        release_taps(clock, compositor);
    });
    assert_eq!(
        chords,
        vec![(KeyName::A.evdev_code(), 0), (KeyName::B.evdev_code(), 0)],
        "steps must use the current title context's zoom chords and stop when none apply"
    );
}

#[test]
fn zoom_adjuster_follows_context_reload() {
    let initial = "app_id = 'org.example.Reload'\n\
[zoom]\n\
in = { key = 'a' }\n";
    let updated = "app_id = 'org.example.Reload'\n\
[zoom]\n\
in = { key = 'b' }\n";
    let plain = "app_id = 'org.example.Reload'\n\
[buttons]\n";
    let chords = with_one_app(&[initial], "org.example.Reload", |compositor, clock| {
        say(compositor, "zoom");
        assert!(
            compositor
                .adjuster()
                .is_some_and(tehuti_core::adjuster::Gauge::is_zoom)
        );
        compositor.reload_contexts(Ok(vec![parse_context(updated).unwrap()]));
        assert!(
            compositor
                .adjuster()
                .is_some_and(tehuti_core::adjuster::Gauge::is_zoom)
        );
        tap(compositor, ButtonName::DpadUp);
        release_taps(clock, compositor);

        compositor.reload_contexts(Ok(vec![parse_context(plain).unwrap()]));
        assert!(
            compositor.adjuster().is_none(),
            "zoom adjuster must close when a reload removes [zoom]"
        );
        tap(compositor, ButtonName::DpadUp);
        release_taps(clock, compositor);
    });
    assert_eq!(
        chords,
        vec![(KeyName::B.evdev_code(), 0)],
        "reloaded zoom chords must take effect immediately and stop when removed"
    );
}

fn launcher_compositor(directory: &std::path::Path) -> (Display<Compositor>, Compositor) {
    std::fs::write(
        directory.join("destinations.toml"),
        "[[destinations]]\nname = \"Quasar\"\n[[destinations.routes]]\n\
         steps = [{ icon = \"book\", target = { kind = \"action\", value = { type = \"notice\", text = \"Quasar\" } } }]\n\
         [[destinations]]\nname = \"Zoom\"\n[[destinations.routes]]\n\
         steps = [{ icon = \"video\", target = { kind = \"action\", value = { type = \"notice\", text = \"Zoom app\" } } }]\n",
    )
    .unwrap();
    let display: Display<Compositor> = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    compositor.configure_destinations(tehuti::destinations::Paths {
        config: directory.into(),
        projects: directory.join("projects"),
        data: Vec::new(),
    });
    let plain = parse_context("app_id = 'org.example.Plain'\n[buttons]\n").unwrap();
    let zoomable = parse_context(FIRST_CONTEXT).unwrap();
    compositor.set_contexts(vec![plain, zoomable]);
    (display, compositor)
}

#[test]
fn saying_zoom_in_the_launcher_searches_when_context_has_no_zoom() {
    let directory = tempfile::tempdir().unwrap();
    let (_display, mut compositor) = launcher_compositor(directory.path());

    compositor.handle(&Event::Focus {
        app_id: Some("org.example.Plain".into()),
        title: String::new(),
    });
    say(&mut compositor, "open quasar");
    assert!(compositor.choice_list().is_some());
    say(&mut compositor, "zoom");
    assert!(
        compositor.choice_list().is_some(),
        "saying zoom without [zoom] must keep the launcher open as a search"
    );
    assert!(compositor.adjuster().is_none());
    assert_ne!(
        compositor.visible_notice_text().as_deref(),
        Some("ZOOM NOT SUPPORTED")
    );
    let first_match = compositor
        .choice_list()
        .and_then(|list| list.candidates().first().map(|row| row.candidate.name.clone()));
    assert_eq!(first_match.as_deref(), Some("Zoom"));

    compositor.handle(&Event::Focus {
        app_id: Some("org.example.First".into()),
        title: String::new(),
    });
    say(&mut compositor, "open quasar");
    assert!(compositor.choice_list().is_some());
    say(&mut compositor, "zoom");
    assert!(
        compositor.choice_list().is_none(),
        "saying zoom with [zoom] configured closes the launcher to open the adjuster"
    );
    assert!(
        compositor
            .adjuster()
            .is_some_and(tehuti_core::adjuster::Gauge::is_zoom)
    );
}
