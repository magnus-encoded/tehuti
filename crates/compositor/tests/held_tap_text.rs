#![expect(clippy::disallowed_methods, reason = "test harness starts isolated processes")]
#[cfg(test)]
pub mod harness;

#[cfg(test)]
#[expect(
    clippy::missing_panics_doc,
    reason = "test scenarios: panics are the failure report"
)]
pub mod held_tap_text {
    use std::{os::unix::net::UnixStream, sync::Arc};

    use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
    use tehuti::{
        driver::{Driver, Request},
        key_release::KeyRelease,
        state::{ClientState, Compositor},
    };
    use tehuti_core::tap_hold::TAP_HOLD;
    use tehuti_protocol::{ButtonName, ButtonState, Event, KeyName, Text};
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
    use wayland_protocols::{
        wp::text_input::zv3::client::{
            zwp_text_input_manager_v3::ZwpTextInputManagerV3,
            zwp_text_input_v3::{self, ZwpTextInputV3},
        },
        xdg::shell::client::{
            xdg_surface::{self, XdgSurface},
            xdg_toplevel::XdgToplevel,
            xdg_wm_base::{self, XdgWmBase},
        },
    };

    const KEY_ESC: u32 = 1;
    const KEY_ENTER: u32 = 28;
    const KEY_L: u32 = 38;
    const KEY_SLASH: u32 = 53;
    const CONTROL_MASK: u32 = 4;

    const PATH: &str = "/tmp/notes";
    const PATH_KEYS: [u32; 10] = [KEY_SLASH, 20, 50, 25, KEY_SLASH, 49, 24, 20, 18, 31];

    const CONTEXT: &str = "app_id = 'files'\nunmatched_speech = 'type'\n[buttons]\n[speech]\n\
        location = { key = 'l', mods = ['ctrl'] }\nconfirm = { key = 'enter' }\nfinished = { key = 'escape' }\n\
        previous = { layout = 'focus-column-left' }\n";

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Seen {
        Press { key: u32, mods: u32 },
        Release(u32),
        Text { text: String, mods: u32 },
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Note {
        Ready,
        FocusKeySeen,
    }

    #[derive(Debug, Default)]
    struct Field {
        seen: Vec<Seen>,
        mods: u32,
        pending: String,
        text_input: Option<ZwpTextInputV3>,
        focus_key_seen: bool,
    }

    impl Field {
        fn finished(&self) -> bool {
            self.seen.contains(&Seen::Release(KEY_ESC))
        }

        fn position(&self, wanted: impl Fn(&Seen) -> bool) -> Option<usize> {
            self.seen.iter().position(wanted)
        }

        fn texts(&self) -> Vec<(&str, u32)> {
            self.seen
                .iter()
                .filter_map(|seen| match seen {
                    Seen::Text { text, mods } => Some((text.as_str(), *mods)),
                    Seen::Press { .. } | Seen::Release(_) => None,
                })
                .collect()
        }

        fn presses(&self) -> Vec<(u32, u32)> {
            self.seen
                .iter()
                .filter_map(|seen| match seen {
                    Seen::Press { key, mods } => Some((*key, *mods)),
                    Seen::Release(_) | Seen::Text { .. } => None,
                })
                .collect()
        }
    }

    impl Dispatch<WlKeyboard, ()> for Field {
        fn event(
            field: &mut Self,
            _: &WlKeyboard,
            event: wl_keyboard::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_keyboard::Event::Modifiers { mods_depressed, .. } = event {
                field.mods = mods_depressed;
            }
            if let wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(state),
                ..
            } = event
            {
                if state != KeyState::Pressed {
                    field.seen.push(Seen::Release(key));
                    return;
                }
                field.seen.push(Seen::Press {
                    key,
                    mods: field.mods,
                });
                if (key == KEY_L || key == KEY_ENTER) && field.mods & CONTROL_MASK != 0 {
                    field.focus_key_seen = true;
                    if let Some(input) = &field.text_input {
                        input.enable();
                        input.commit();
                    }
                }
            }
        }
    }

    impl Dispatch<ZwpTextInputV3, ()> for Field {
        fn event(
            field: &mut Self,
            _: &ZwpTextInputV3,
            event: zwp_text_input_v3::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let zwp_text_input_v3::Event::CommitString { text: Some(text) } = &event {
                field.pending.push_str(text);
            }
            if matches!(event, zwp_text_input_v3::Event::Done { .. }) && !field.pending.is_empty() {
                let text = core::mem::take(&mut field.pending);
                field.seen.push(Seen::Text {
                    text,
                    mods: field.mods,
                });
            }
        }
    }

    impl Dispatch<WlRegistry, GlobalListContents> for Field {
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

    impl Dispatch<XdgWmBase, ()> for Field {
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

    impl Dispatch<XdgSurface, ()> for Field {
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

    delegate_noop!(Field: ignore WlCompositor);
    delegate_noop!(Field: ignore WlSurface);
    delegate_noop!(Field: ignore WlSeat);
    delegate_noop!(Field: ignore XdgToplevel);
    delegate_noop!(Field: ignore ZwpTextInputManagerV3);

    fn run_files(
        stream: UnixStream,
        windows: usize,
        uses_text_input: bool,
        notes: &crate::harness::Notifier<Note>,
    ) -> Field {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<Field>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
        let _keyboard = seat.get_keyboard(&handle, ());
        let manager: ZwpTextInputManagerV3 = globals.bind(&handle, 1..=1, ()).unwrap();
        let mut field = Field {
            text_input: uses_text_input.then(|| manager.get_text_input(&seat, &handle, ())),
            ..Field::default()
        };
        let _windows: Vec<_> = (0..windows)
            .map(|_| {
                let surface = compositor.create_surface(&handle, ());
                let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
                let toplevel = xdg_surface.get_toplevel(&handle, ());
                toplevel.set_title("Files".into());
                toplevel.set_app_id("files".into());
                surface.commit();
                let _mapped = queue.roundtrip(&mut field).unwrap();
                let _focused = queue.roundtrip(&mut field).unwrap();
                (surface, xdg_surface, toplevel)
            })
            .collect();
        notes.send(Note::Ready).unwrap();
        let mut reported = false;
        while !field.finished() {
            let _dispatched = queue.blocking_dispatch(&mut field).unwrap();
            if field.focus_key_seen && !reported {
                reported = true;
                let _enabled = queue.roundtrip(&mut field).unwrap();
                notes.send(Note::FocusKeySeen).unwrap();
            }
        }
        let _rest = queue.roundtrip(&mut field).unwrap();
        field
    }

    fn say(compositor: &mut Compositor, phrase: &str) {
        compositor.handle(&Event::Speech {
            text: Text::new(phrase.into()).unwrap(),
        });
    }

    fn dictate_after_focus_key(
        windows: usize,
        uses_text_input: bool,
        after_dictation: impl Fn(&mut Compositor),
    ) -> Field {
        dictate_with_context(CONTEXT, windows, uses_text_input, |_| {}, after_dictation, |_| {})
    }

    fn dictate_with_context(
        context: &str,
        windows: usize,
        uses_text_input: bool,
        before_dictation: impl Fn(&mut Compositor),
        after_dictation: impl Fn(&mut Compositor),
        after_release: impl Fn(&mut Compositor),
    ) -> Field {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let mut clock = crate::harness::FakeClock::install(&mut compositor);
        compositor.set_contexts(vec![tehuti_protocol::parse_context(context).unwrap()]);
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (notifier, notes) = harness.channel();
        let worker = harness.client(move || run_files(client_end, windows, uses_text_input, &notifier));
        let mut released = false;
        let mut field_releasing = false;
        harness.serve_turns(&mut display, &mut compositor, |compositor| {
            match notes.try_recv() {
                Ok(Note::Ready) => {
                    before_dictation(compositor);
                    say(compositor, "location");
                    say(compositor, PATH);
                    after_dictation(compositor);
                }
                Ok(Note::FocusKeySeen) => {
                    released = true;
                    field_releasing = true;
                }
                Err(_) => {}
            }
            if released {
                clock.advance(compositor, TAP_HOLD);
                after_release(compositor);
                say(compositor, "finished");
                released = false;
            }
            if field_releasing {
                while compositor.holds_tapped_keys() {
                    clock.advance(compositor, TAP_HOLD);
                }
            }
            worker.has_ended()
        });
        worker.join()
    }

    fn assert_arrives_after_focus_key_release(field: &Field, arrival: usize) {
        let l_up = field
            .position(|seen| *seen == Seen::Release(KEY_L))
            .expect("L came up");
        assert!(
            l_up < arrival,
            "the path arrived while L was down: {:?}",
            field.seen
        );
    }

    pub fn dictated_text_after_focus_key_waits_for_text_input_and_key_release() {
        let field = dictate_after_focus_key(1, true, |_| {});
        let texts = field.texts();
        assert_eq!(
            texts.iter().map(|(text, _)| text.trim_end()).collect::<Vec<_>>(),
            [PATH],
            "the path arrives once, through text input: {:?}",
            field.seen
        );
        assert_eq!(texts[0].1 & CONTROL_MASK, 0, "Control was still down");
        let arrival = field.position(|seen| matches!(seen, Seen::Text { .. })).unwrap();
        assert_arrives_after_focus_key_release(&field, arrival);
        assert!(
            !field.presses().iter().any(|(key, _)| PATH_KEYS.contains(key)),
            "no path character arrived as a key: {:?}",
            field.seen
        );
    }

    pub fn dictated_text_after_focus_key_falls_back_to_unmodified_keys_without_text_input() {
        let field = dictate_after_focus_key(1, false, |_| {});
        assert!(field.texts().is_empty(), "the client has no text input");
        let presses = field.presses();
        let path_presses: Vec<_> = presses
            .iter()
            .copied()
            .filter(|(key, _)| PATH_KEYS.contains(key))
            .collect();
        assert_eq!(
            path_presses.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
            PATH_KEYS,
            "{:?}",
            field.seen
        );
        assert!(
            path_presses.iter().all(|(_, mods)| *mods == 0),
            "a modifier was down while the path was typed: {:?}",
            field.seen
        );
        let first = field
            .position(|seen| matches!(seen, Seen::Press { key: KEY_SLASH, .. }))
            .unwrap();
        assert_arrives_after_focus_key_release(&field, first);
    }

    pub fn focus_change_cancels_queued_text_and_follow_up_key_after_held_tap() {
        let field = dictate_after_focus_key(2, true, |compositor| {
            say(compositor, "confirm");
            say(compositor, "previous");
        });
        assert!(field.focus_key_seen, "Ctrl+L reached the focused window");
        assert!(
            field.texts().is_empty(),
            "queued text was dropped: {:?}",
            field.seen
        );
        assert!(
            !field
                .presses()
                .iter()
                .any(|(key, _)| *key == KEY_ENTER || PATH_KEYS.contains(key)),
            "the queued path and Enter were dropped: {:?}",
            field.seen
        );
        assert!(field.finished(), "a key after the focus change still arrives");
    }

    #[test]
    fn failed_queued_key_forgets_dropped_dictation() {
        if std::env::var_os("TEHUTI_QUEUED_KEY_TEST").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "held_tap_text::failed_queued_key_forgets_dropped_dictation",
                    "--test-threads=1",
                ])
                .env("TEHUTI_QUEUED_KEY_TEST", "1")
                .env("XKB_DEFAULT_LAYOUT", "ru")
                .env("XKB_DEFAULT_VARIANT", "")
                .env("XKB_DEFAULT_OPTIONS", "")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let context = CONTEXT.replace("key = 'l'", "key = 'enter'")
            + "broken = { key = 'c' }\nundo = { undo_dictation = true }\n";
        let field = dictate_with_context(
            &context,
            1,
            true,
            |_| {},
            |compositor| {
                say(compositor, "broken");
                say(compositor, "discarded words");
            },
            |compositor| say(compositor, "undo"),
        );
        assert_eq!(field.texts().len(), 1, "{:?}", field.seen);
        assert_eq!(field.texts()[0].0.trim_end(), PATH);
        assert_eq!(
            field.presses().iter().filter(|(key, _)| *key == 14).count(),
            1,
            "undo after dropped dictation sends one Backspace: {:?}",
            field.seen
        );
    }

    #[test]
    fn held_key_edges_follow_queued_text_and_keys() {
        let context = CONTEXT.replace("[buttons]", "[buttons]\nsouth = { key = 'x', hold = true }");
        let field = dictate_with_context(
            &context,
            1,
            false,
            |_| {},
            |compositor| {
                compositor.handle(&Event::Button {
                    name: ButtonName::South,
                    state: ButtonState::Pressed,
                });
                say(compositor, "confirm");
                compositor.handle(&Event::Button {
                    name: ButtonName::South,
                    state: ButtonState::Released,
                });
            },
            |_| {},
        );
        let path = field
            .position(|seen| matches!(seen, Seen::Press { key: KEY_SLASH, .. }))
            .unwrap();
        let down = field
            .position(|seen| matches!(seen, Seen::Press { key: 45, .. }))
            .unwrap();
        let enter = field
            .position(|seen| matches!(seen, Seen::Press { key: KEY_ENTER, .. }))
            .unwrap();
        let release = field.position(|seen| *seen == Seen::Release(45)).unwrap();
        assert!(path < down && down < enter && enter < release, "{:?}", field.seen);
    }

    #[test]
    fn focus_change_releases_held_key_with_queued_key_up() {
        let context = CONTEXT.replace("[buttons]", "[buttons]\nsouth = { key = 'x', hold = true }");
        let field = dictate_with_context(
            &context,
            2,
            true,
            |compositor| {
                compositor.handle(&Event::Button {
                    name: ButtonName::South,
                    state: ButtonState::Pressed,
                });
            },
            |compositor| {
                compositor.handle(&Event::Button {
                    name: ButtonName::South,
                    state: ButtonState::Released,
                });
                say(compositor, "previous");
            },
            |_| {},
        );
        assert!(field.focus_key_seen, "Ctrl+L reached the focused window");
        assert!(field.texts().is_empty(), "{:?}", field.seen);
        let down = field
            .position(|seen| matches!(seen, Seen::Press { key: 45, .. }))
            .expect("the held key went down before dictation");
        let release = field
            .position(|seen| *seen == Seen::Release(45))
            .expect("dropping the queue released the held key");
        assert!(down < release, "{:?}", field.seen);
    }

    pub fn driver_key_tap_releases_on_clock_advance() {
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let mut event_loop: EventLoop<'static, Compositor> = EventLoop::try_new().unwrap();
        let handle = event_loop.handle();
        let _tapped = driver
            .execute(&mut compositor, Request::Key { key: KeyName::Escape })
            .unwrap();
        assert!(compositor.holds_tapped_keys());
        crate::harness::pump_for(
            &mut event_loop,
            &mut compositor,
            TAP_HOLD.saturating_mul(2),
            |compositor| KeyRelease::for_session(true).arm(compositor, &handle, itself),
        );
        assert!(
            compositor.holds_tapped_keys(),
            "wall-clock time alone does not release a key under --test-driver"
        );
        assert!(
            compositor.take_release_request().is_some(),
            "the driver-clock timer leaves release requests for clock advance"
        );
        let _early = driver
            .execute(&mut compositor, Request::Advance { milliseconds: 39 })
            .unwrap();
        assert!(compositor.holds_tapped_keys());
        let _due = driver
            .execute(&mut compositor, Request::Advance { milliseconds: 1 })
            .unwrap();
        assert!(
            !compositor.holds_tapped_keys(),
            "advancing the clock released the key"
        );
    }

    pub fn nested_session_without_test_driver_releases_key_taps_on_wall_clock() {
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        KeyRelease::for_session(false).configure(&mut compositor);
        compositor.use_driver_clock();
        compositor.set_contexts(vec![tehuti_protocol::parse_context(CONTEXT).unwrap()]);
        compositor.handle(&Event::Focus {
            app_id: Some("files".into()),
            title: "Files".into(),
        });
        let mut event_loop: EventLoop<'static, Compositor> = EventLoop::try_new().unwrap();
        let handle = event_loop.handle();
        say(&mut compositor, "finished");
        assert!(compositor.holds_tapped_keys(), "Escape went down");
        crate::harness::pump_until(&mut event_loop, &mut compositor, |compositor| {
            KeyRelease::for_session(false).arm(compositor, &handle, itself);
            !compositor.holds_tapped_keys()
        });
    }

    pub fn nested_session_driver_request_keeps_wall_clock_key_release() {
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        KeyRelease::for_session(false).configure(&mut compositor);
        let _scene = driver.execute(&mut compositor, Request::Scene).unwrap();
        compositor.set_contexts(vec![tehuti_protocol::parse_context(CONTEXT).unwrap()]);
        compositor.handle(&Event::Focus {
            app_id: Some("files".into()),
            title: "Files".into(),
        });
        let mut event_loop: EventLoop<'static, Compositor> = EventLoop::try_new().unwrap();
        let handle = event_loop.handle();
        say(&mut compositor, "finished");
        assert!(compositor.holds_tapped_keys(), "Escape went down");
        crate::harness::pump_until(&mut event_loop, &mut compositor, |compositor| {
            KeyRelease::for_session(false).arm(compositor, &handle, itself);
            !compositor.holds_tapped_keys()
        });
    }

    const fn itself(compositor: &mut Compositor) -> &mut Compositor {
        compositor
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictated_text_after_focus_key_waits_for_text_input_and_key_release() {
    held_tap_text::dictated_text_after_focus_key_waits_for_text_input_and_key_release();
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictated_text_after_focus_key_falls_back_to_unmodified_keys_without_text_input() {
    held_tap_text::dictated_text_after_focus_key_falls_back_to_unmodified_keys_without_text_input();
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn focus_change_cancels_queued_text_and_follow_up_key_after_held_tap() {
    held_tap_text::focus_change_cancels_queued_text_and_follow_up_key_after_held_tap();
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn driver_key_tap_releases_on_clock_advance() {
    held_tap_text::driver_key_tap_releases_on_clock_advance();
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn nested_session_without_test_driver_releases_key_taps_on_wall_clock() {
    held_tap_text::nested_session_without_test_driver_releases_key_taps_on_wall_clock();
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the module's scenarios run as top-level tests"
)]
fn nested_session_driver_request_keeps_wall_clock_key_release() {
    held_tap_text::nested_session_driver_request_keeps_wall_clock_key_release();
}
