//! Dictation into a single-line text-input field drops trailing space and final punctuation;
//! multiline and terminal fields keep them.

#[cfg(test)]
pub mod harness;

#[cfg(test)]
mod dictation_single_line {
    use std::{os::unix::net::UnixStream, sync::Arc};

    use smithay::reexports::wayland_server::Display;
    use tehuti::state::{ClientState, Compositor};
    use tehuti_protocol::{Event, Text, parse_context};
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
    use wayland_protocols::wp::text_input::zv3::client::{
        zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        zwp_text_input_v3::{self, ContentHint, ContentPurpose, ZwpTextInputV3},
    };
    use wayland_protocols::xdg::shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::XdgToplevel,
        xdg_wm_base::{self, XdgWmBase},
    };

    #[derive(Debug)]
    struct ClientApp {
        hint: ContentHint,
        purpose: ContentPurpose,
        pending: String,
        commits: Vec<String>,
        done: bool,
    }

    impl Dispatch<WlRegistry, GlobalListContents> for ClientApp {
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

    impl Dispatch<WlKeyboard, ()> for ClientApp {
        fn event(
            app: &mut Self,
            _: &WlKeyboard,
            event: wl_keyboard::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_keyboard::Event::Key {
                state: WEnum::Value(KeyState::Released),
                ..
            } = event
            {
                app.done = true;
            }
        }
    }

    impl Dispatch<ZwpTextInputV3, ()> for ClientApp {
        fn event(
            app: &mut Self,
            input: &ZwpTextInputV3,
            event: zwp_text_input_v3::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwp_text_input_v3::Event::Enter { .. } => {
                    input.enable();
                    input.set_content_type(app.hint, app.purpose);
                    input.commit();
                }
                zwp_text_input_v3::Event::CommitString { text } => {
                    if let Some(chunk) = text {
                        app.pending.push_str(&chunk);
                    }
                }
                zwp_text_input_v3::Event::Done { .. } => {
                    app.commits.push(core::mem::take(&mut app.pending));
                }
                zwp_text_input_v3::Event::Leave { .. }
                | zwp_text_input_v3::Event::PreeditString { .. }
                | zwp_text_input_v3::Event::DeleteSurroundingText { .. }
                | zwp_text_input_v3::Event::Action { .. }
                | zwp_text_input_v3::Event::Language { .. }
                | zwp_text_input_v3::Event::PreeditHint { .. } => {}
                _ => panic!("unknown text-input event"),
            }
        }
    }

    delegate_noop!(ClientApp: ignore ZwpTextInputManagerV3);
    delegate_noop!(ClientApp: ignore WlCompositor);
    delegate_noop!(ClientApp: ignore WlSurface);
    delegate_noop!(ClientApp: ignore WlSeat);
    delegate_noop!(ClientApp: ignore XdgToplevel);

    fn run_field_client(
        stream: UnixStream,
        hint: ContentHint,
        purpose: ContentPurpose,
        ready: &crate::harness::Notifier<()>,
    ) -> Vec<String> {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<ClientApp>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
        let _keyboard = seat.get_keyboard(&handle, ());
        let manager: ZwpTextInputManagerV3 = globals.bind(&handle, 1..=1, ()).unwrap();
        let _text_input = manager.get_text_input(&seat, &handle, ());
        let surface = compositor.create_surface(&handle, ());
        let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg_surface.get_toplevel(&handle, ());
        toplevel.set_title("Files".into());
        toplevel.set_app_id("files".into());
        surface.commit();
        let mut app = ClientApp {
            hint,
            purpose,
            pending: String::new(),
            commits: Vec::new(),
            done: false,
        };
        let _first = queue.roundtrip(&mut app).unwrap();
        let _second = queue.roundtrip(&mut app).unwrap();
        ready.send(()).unwrap();
        while !app.done {
            let _dispatched = queue.blocking_dispatch(&mut app).unwrap();
        }
        let _final_roundtrip = queue.roundtrip(&mut app).unwrap();
        app.commits
    }

    fn dictate_into_field(hint: ContentHint, purpose: ContentPurpose, phrases: &[&str]) -> Vec<String> {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.instant_taps();
        let context = parse_context(
            "app_id = 'files'\nunmatched_speech = 'type'\n[buttons]\n[speech]\nconfirm = { key = 'enter' }",
        )
        .unwrap();
        compositor.set_contexts(vec![context]);
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || run_field_client(client_end, hint, purpose, &sender));
        harness.serve_until(&mut display, &mut compositor, || receiver.try_recv().is_ok());
        for phrase in phrases {
            compositor.handle(&Event::Speech {
                text: Text::new((*phrase).into()).unwrap(),
            });
        }
        compositor.handle(&Event::Speech {
            text: Text::new("confirm".into()).unwrap(),
        });
        harness.serve_until_ended(&mut display, &mut compositor, &[&client]);
        client.join()
    }

    #[test]
    fn search_and_location_fields_drop_trailing_space_and_final_punctuation() {
        let search = dictate_into_field(
            ContentHint::empty(),
            ContentPurpose::Normal,
            &[
                "photos",
                "Photos.",
                "holiday photos?",
                "notes.txt.",
                "/home/example/",
            ],
        );
        assert_eq!(
            search,
            vec![
                "photos",
                "Photos",
                "holiday photos",
                "notes.txt",
                "/home/example/"
            ]
        );

        let location = dictate_into_field(ContentHint::empty(), ContentPurpose::Url, &["example.com."]);
        assert_eq!(location, vec!["example.com"]);
    }

    #[test]
    fn multiline_and_terminal_fields_keep_trailing_space_and_punctuation() {
        let multiline = dictate_into_field(ContentHint::Multiline, ContentPurpose::Normal, &["Photos."]);
        assert_eq!(multiline, vec!["Photos. "]);

        let terminal = dictate_into_field(ContentHint::empty(), ContentPurpose::Terminal, &["git status."]);
        assert_eq!(terminal, vec!["git status. "]);
    }
}
