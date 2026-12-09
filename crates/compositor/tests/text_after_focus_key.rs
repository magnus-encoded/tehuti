//! End-to-end tests for dictated text arriving right after a focus-changing context key.

#[cfg(test)]
pub mod harness;

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Seek, SeekFrom},
        os::unix::net::UnixStream,
        sync::Arc,
    };

    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        driver::{Driver, Request},
        state::{ClientState, Compositor},
    };
    use tehuti_protocol::KeyName;
    use wayland_client::{
        Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_compositor::WlCompositor,
            wl_keyboard::{self, KeyState, WlKeyboard},
            wl_registry::{self, WlRegistry},
            wl_seat::WlSeat,
            wl_surface::WlSurface,
        },
    };
    use wayland_protocols::{
        wp::text_input::zv3::client::{
            zwp_text_input_manager_v3::ZwpTextInputManagerV3,
            zwp_text_input_v3::{self, ZwpTextInputV3},
        },
        xdg::shell::client::{
            xdg_surface::{self, XdgSurface},
            xdg_toplevel::{self, XdgToplevel},
            xdg_wm_base::{self, XdgWmBase},
        },
    };

    const APP_ID: &str = "org.example.Files";
    const KEY_L: u32 = KeyName::L.evdev_code();
    const KEY_T: u32 = KeyName::T.evdev_code();
    const KEY_ENTER: u32 = KeyName::Enter.evdev_code();

    struct ClientApp {
        text_input: Option<ZwpTextInputV3>,
        enable_on_ctrl_l: bool,
        opened_location: bool,
        location_notifier: Option<crate::harness::Notifier<()>>,
        close_requested: bool,
        keymap_source: String,
        modifiers: (u32, u32, u32),
        group: u32,
        keys: Vec<(u32, KeyState)>,
        key_modifiers: Vec<(u32, u32)>,
        keyboard_text: String,
        pending_text: String,
        committed_text: String,
    }

    impl ClientApp {
        const fn new(enable_on_ctrl_l: bool, location_notifier: crate::harness::Notifier<()>) -> Self {
            Self {
                text_input: None,
                enable_on_ctrl_l,
                opened_location: false,
                location_notifier: Some(location_notifier),
                close_requested: false,
                keymap_source: String::new(),
                modifiers: (0, 0, 0),
                group: 0,
                keys: Vec::new(),
                key_modifiers: Vec::new(),
                keyboard_text: String::new(),
                pending_text: String::new(),
                committed_text: String::new(),
            }
        }

        fn decode_pressed_key(&mut self, key: u32) {
            use smithay::input::keyboard::xkb;
            let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
            let keymap = xkb::Keymap::new_from_string(
                &context,
                self.keymap_source.trim_end_matches('\0').into(),
                xkb::KEYMAP_FORMAT_TEXT_V1,
                xkb::KEYMAP_COMPILE_NO_FLAGS,
            )
            .unwrap();
            let mut xkb_state = xkb::State::new(&keymap);
            let _changed = xkb_state.update_mask(
                self.modifiers.0,
                self.modifiers.1,
                self.modifiers.2,
                0,
                0,
                self.group,
            );
            self.keyboard_text.push_str(
                &xkb_state.key_get_utf8(smithay::input::keyboard::Keycode::new(key.saturating_add(8))),
            );
        }

        fn on_ctrl_l(&mut self, connection: &Connection) {
            if self.opened_location {
                return;
            }
            self.opened_location = true;
            if self.enable_on_ctrl_l
                && let Some(input) = &self.text_input
            {
                input.enable();
                input.commit();
                connection.flush().unwrap();
            }
            if let Some(notifier) = self.location_notifier.take() {
                let _sent = notifier.send(());
            }
        }
    }

    delegate_noop!(ClientApp: ignore WlCompositor);
    delegate_noop!(ClientApp: ignore WlSurface);
    delegate_noop!(ClientApp: ignore WlSeat);
    delegate_noop!(ClientApp: ignore ZwpTextInputManagerV3);

    impl Dispatch<WlRegistry, GlobalListContents> for ClientApp {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<XdgWmBase, ()> for ClientApp {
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

    impl Dispatch<XdgSurface, ()> for ClientApp {
        fn event(
            _: &mut Self,
            xdg_surface: &XdgSurface,
            event: xdg_surface::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure { serial } = event {
                xdg_surface.ack_configure(serial);
            }
        }
    }

    impl Dispatch<XdgToplevel, ()> for ClientApp {
        fn event(
            app: &mut Self,
            _: &XdgToplevel,
            event: xdg_toplevel::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if matches!(event, xdg_toplevel::Event::Close) {
                app.close_requested = true;
            }
        }
    }

    impl Dispatch<WlKeyboard, ()> for ClientApp {
        fn event(
            app: &mut Self,
            _: &WlKeyboard,
            event: wl_keyboard::Event,
            (): &(),
            connection: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                wl_keyboard::Event::Keymap { fd: descriptor, .. } => {
                    app.keymap_source.clear();
                    let mut keymap_file = std::fs::File::from(descriptor);
                    let _offset = keymap_file.seek(SeekFrom::Start(0)).unwrap();
                    let _bytes = keymap_file.read_to_string(&mut app.keymap_source).unwrap();
                }
                wl_keyboard::Event::Modifiers {
                    mods_depressed,
                    mods_latched,
                    mods_locked,
                    group,
                    ..
                } => {
                    app.modifiers = (mods_depressed, mods_latched, mods_locked);
                    app.group = group;
                }
                wl_keyboard::Event::Key {
                    key,
                    state: WEnum::Value(state),
                    ..
                } => {
                    app.keys.push((key, state));
                    if state == KeyState::Pressed {
                        app.key_modifiers.push((key, app.modifiers.0));
                        app.decode_pressed_key(key);
                        if key == KEY_L && app.modifiers.0 != 0 {
                            app.on_ctrl_l(connection);
                        }
                    }
                }
                wl_keyboard::Event::Enter { .. }
                | wl_keyboard::Event::Leave { .. }
                | wl_keyboard::Event::RepeatInfo { .. }
                | wl_keyboard::Event::Key { .. } => {}
                _ => panic!("unexpected keyboard event"),
            }
        }
    }

    impl Dispatch<ZwpTextInputV3, ()> for ClientApp {
        fn event(
            app: &mut Self,
            _: &ZwpTextInputV3,
            event: zwp_text_input_v3::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwp_text_input_v3::Event::CommitString { text: Some(chunk) } => {
                    app.pending_text.push_str(&chunk);
                }
                zwp_text_input_v3::Event::Done { .. } => {
                    app.committed_text
                        .push_str(&core::mem::take(&mut app.pending_text));
                }
                zwp_text_input_v3::Event::CommitString { text: None }
                | zwp_text_input_v3::Event::Enter { .. }
                | zwp_text_input_v3::Event::Leave { .. }
                | zwp_text_input_v3::Event::PreeditString { .. }
                | zwp_text_input_v3::Event::DeleteSurroundingText { .. }
                | zwp_text_input_v3::Event::Action { .. }
                | zwp_text_input_v3::Event::Language { .. }
                | zwp_text_input_v3::Event::PreeditHint { .. } => {}
                _ => panic!("unexpected text-input event"),
            }
        }
    }

    fn run_file_manager_client(
        stream: UnixStream,
        enable_on_ctrl_l: bool,
        ready: &crate::harness::Notifier<()>,
        location_notifier: crate::harness::Notifier<()>,
    ) -> ClientApp {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<ClientApp>(&connection).unwrap();
        let handle = queue.handle();
        let wl_compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
        let _keyboard = seat.get_keyboard(&handle, ());
        let manager: ZwpTextInputManagerV3 = globals.bind(&handle, 1..=1, ()).unwrap();
        let text_input = manager.get_text_input(&seat, &handle, ());
        let surface = wl_compositor.create_surface(&handle, ());
        let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg_surface.get_toplevel(&handle, ());
        toplevel.set_title("Files".into());
        toplevel.set_app_id(APP_ID.into());
        surface.commit();

        let mut app = ClientApp::new(enable_on_ctrl_l, location_notifier);
        app.text_input = Some(text_input);
        let _initial = queue.roundtrip(&mut app).unwrap();
        ready.send(()).unwrap();
        while !app.close_requested {
            let _dispatched = queue.blocking_dispatch(&mut app).unwrap();
        }
        let _drained = queue.roundtrip(&mut app).unwrap();
        app
    }

    fn file_manager_context() -> tehuti_protocol::Context {
        tehuti_protocol::parse_context(
            r#"
app_id = "org.example.Files"
unmatched_speech = "type"

[speech]
"go to" = { key = "l", mods = ["ctrl"] }
confirm = { key = "enter" }
"#,
        )
        .unwrap()
    }

    fn run_location_dictation(enable_on_ctrl_l: bool, path: &str) -> ClientApp {
        let directory = tempfile::tempdir().unwrap();
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_contexts(vec![file_manager_context()]);
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let (server, client_stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (ready_tx, ready_rx) = harness.channel();
        let (location_tx, location_rx) = harness.channel();
        let client = harness
            .client(move || run_file_manager_client(client_stream, enable_on_ctrl_l, &ready_tx, location_tx));
        harness.serve_until(&mut display, &mut compositor, || ready_rx.try_recv().is_ok());

        for phrase in ["go to", path, "confirm"] {
            let _reply = driver
                .execute(&mut compositor, Request::Say { text: phrase.into() })
                .unwrap();
        }
        harness.serve_until(&mut display, &mut compositor, || location_rx.try_recv().is_ok());
        let _dispatched = display.dispatch_clients(&mut compositor).unwrap();
        for _step in 0..2 {
            let _tick = driver
                .execute(&mut compositor, Request::Advance { milliseconds: 40 })
                .unwrap();
            display.flush_clients().unwrap();
        }
        let _close = driver
            .execute(&mut compositor, Request::Say { text: "close".into() })
            .unwrap();
        harness.serve_until_ended(&mut display, &mut compositor, &[&client]);
        client.join()
    }

    #[test]
    fn dictated_text_after_focus_key_waits_for_text_input_and_key_release() {
        let app = run_location_dictation(true, "/home/example/drafts");
        assert_eq!(
            app.committed_text, "/home/example/drafts ",
            "dictated path should commit once the location field enables text-input"
        );
        assert!(
            app.keys.contains(&(KEY_ENTER, KeyState::Released)),
            "follow-up confirm key should press and release after the path"
        );
        let enter_mods = app
            .key_modifiers
            .iter()
            .find_map(|(key, mods)| (*key == KEY_ENTER).then_some(*mods));
        assert_eq!(
            enter_mods,
            Some(0),
            "confirm key must not inherit Ctrl from the earlier focus shortcut"
        );
    }

    #[test]
    fn dictated_text_after_focus_key_falls_back_to_unmodified_keys_without_text_input() {
        let app = run_location_dictation(false, "/tmp/out");
        assert_eq!(
            app.committed_text, "",
            "client never enabled text-input so delivery uses key taps"
        );
        assert!(
            app.keyboard_text.ends_with("/tmp/out \r"),
            "fallback text should decode cleanly without Ctrl held, got {:?}",
            app.keyboard_text
        );
        let after_ctrl_l = app
            .key_modifiers
            .iter()
            .position(|(key, _)| *key == KEY_L)
            .map_or_default(|index| &app.key_modifiers[index.saturating_add(1)..]);
        assert!(
            after_ctrl_l.iter().all(|(_, mods)| *mods == 0),
            "every fallback character and Enter must arrive with Ctrl released: {after_ctrl_l:?}"
        );
    }

    #[test]
    fn driver_key_tap_releases_on_clock_advance() {
        let directory = tempfile::tempdir().unwrap();
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let (server, client_stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (ready_tx, ready_rx) = harness.channel();
        let (location_tx, _location_rx) = harness.channel();
        let client =
            harness.client(move || run_file_manager_client(client_stream, false, &ready_tx, location_tx));
        harness.serve_until(&mut display, &mut compositor, || ready_rx.try_recv().is_ok());

        let _key = driver
            .execute(&mut compositor, Request::Key { key: KeyName::T })
            .unwrap();
        let _tick = driver
            .execute(&mut compositor, Request::Advance { milliseconds: 40 })
            .unwrap();
        let _close = driver
            .execute(&mut compositor, Request::Say { text: "close".into() })
            .unwrap();
        harness.serve_until_ended(&mut display, &mut compositor, &[&client]);
        let app = client.join();
        assert_eq!(
            app.keys,
            vec![(KEY_T, KeyState::Pressed), (KEY_T, KeyState::Released)],
            "driver key tap should release once the manual clock advances past hold time"
        );
    }
}
