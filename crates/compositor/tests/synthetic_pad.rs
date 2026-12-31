//! End to end without a display or devices: a synthetic pad press reaches a Wayland client as a key.

#[cfg(test)]
pub mod harness;

#[cfg(test)]
mod synthetic_pad {
    /// A compositor whose taps release at once; the tests here do not run the release timer.
    fn instant_compositor(display: &Display<Compositor>) -> Compositor {
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.instant_taps();
        compositor
    }

    use core::{
        sync::atomic::{AtomicU64, Ordering},
        time::Duration,
    };
    use std::{
        io::{Read, Seek, SeekFrom},
        os::unix::net::UnixStream,
        sync::{Arc, mpsc},
        thread,
    };

    use proptest::prelude::*;
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        input::{SyntheticPad, route},
        state::{ClientState, Compositor},
    };
    use tehuti_protocol::{ButtonName, ButtonState, Event};
    use wayland_client::{
        Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_compositor::WlCompositor,
            wl_data_device::{self, WlDataDevice},
            wl_data_device_manager::WlDataDeviceManager,
            wl_data_offer::{self, WlDataOffer},
            wl_data_source::WlDataSource,
            wl_keyboard::{self, KeyState, WlKeyboard},
            wl_registry::WlRegistry,
            wl_seat::WlSeat,
            wl_surface::WlSurface,
        },
    };
    use wayland_protocols::wp::text_input::zv3::client::{
        zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        zwp_text_input_v3::{self, ZwpTextInputV3},
    };
    use wayland_protocols::xdg::shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::XdgToplevel,
        xdg_wm_base::{self, XdgWmBase},
    };

    #[test]
    fn default_compositor_labels_agent_windows_with_the_project() {
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut pad = SyntheticPad::default();
        pad.push(Event::Focus {
            app_id: Some("kitty".into()),
            title: "Claude: atlas".into(),
        });
        route(&mut compositor, &mut pad).unwrap();
        assert_eq!(compositor.voice_bar().segments()[0].text, "atlas");
    }

    #[test]
    fn disconnect_and_seat_pause_cancel_escape_before_reconnect() {
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        for first in [ButtonName::Guide, ButtonName::Start] {
            for name in [ButtonName::Start, ButtonName::Guide] {
                compositor.controller_input(tehuti_core::controller::Input::Event(Event::Button {
                    name,
                    state: ButtonState::Pressed,
                }));
            }
            compositor.handle(&Event::Tick {
                elapsed: Duration::from_millis(2999),
            });
            compositor.controller_input(tehuti_core::controller::Input::Disconnected);
            compositor.controller_input(tehuti_core::controller::Input::Reconnected);
            compositor.controller_input(tehuti_core::controller::Input::Event(Event::Button {
                name: first,
                state: ButtonState::Pressed,
            }));
            compositor.handle(&Event::Tick {
                elapsed: Duration::from_secs(4),
            });
            assert!(!compositor.quit_requested());
            compositor.controller_input(tehuti_core::controller::Input::Disconnected);
            compositor.controller_input(tehuti_core::controller::Input::Reconnected);
        }
    }

    /// `KEY_ENTER` from linux/input-event-codes.h, as `wl_keyboard.key` reports it.
    const KEY_ENTER: u32 = 28;
    const KEY_LEFT_SHIFT: u32 = 42;

    #[derive(Debug, PartialEq, Eq)]
    enum Trace {
        Mods(u32),
        Key(u32, KeyState),
    }

    #[derive(Debug, Default)]
    struct App {
        keys: Vec<(u32, KeyState)>,
        key_times: Vec<u32>,
        repeat_info: Option<(i32, i32)>,
        clicks: Vec<(u32, wayland_client::protocol::wl_pointer::ButtonState)>,
        pointer_focused: Option<wayland_client::backend::ObjectId>,
        motions: Vec<(f64, f64)>,
        axes: Vec<(
            wayland_client::backend::ObjectId,
            wayland_client::protocol::wl_pointer::Axis,
            f64,
        )>,
        focused: Option<wayland_client::backend::ObjectId>,
        focus_serial: u32,
        selection: Option<WlDataOffer>,
        offered_mime_types: Vec<String>,
        close_requested: bool,
        window_configures: Vec<(i32, i32, bool)>,
        text: String,
        keyboard_text: String,
        keymap_source: String,
        pending_text: String,
        commit_lengths: Vec<usize>,
        suppress_enable: bool,
        content_purpose: Option<zwp_text_input_v3::ContentPurpose>,
        multiline: bool,
        surrounding: Option<(String, i32, i32)>,
        deletions: Vec<(u32, u32)>,
        pending_deletion: (u32, u32),
        modifiers: (u32, u32, u32),
        key_modifiers: Vec<(u32, u32)>,
        /// Every `wl_keyboard.modifiers` depressed mask and each key press, in arrival order.
        keyboard_trace: Vec<Trace>,
        dmabuf_modifiers: Vec<(u32, u64)>,
        dmabuf_main_device: Vec<u8>,
        dmabuf_import_result: Option<bool>,
        group: u32,
    }

    use wayland_protocols::wp::linux_dmabuf::zv1::client::{
        zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
        zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1},
        zwp_linux_dmabuf_v1::{self, ZwpLinuxDmabufV1},
    };

    fn run_dmabuf_client(
        supports_dmabuf: bool,
        device: Option<libc::dev_t>,
        accepts_import: bool,
    ) -> (Option<u32>, App, u64) {
        use smithay::backend::allocator::{Format, Fourcc, Modifier};
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut harness = crate::harness::Harness::new();
        let formats = if supports_dmabuf {
            vec![Format {
                code: Fourcc::Argb8888,
                modifier: Modifier::Linear,
            }]
        } else {
            vec![]
        };
        let imports = Arc::new(AtomicU64::new(0));
        let imported = imports.clone();
        compositor
            .enable_dmabuf(&display.handle(), formats, device, move |_| {
                let _previous = imported.fetch_add(1, Ordering::Relaxed);
                accepts_import
            })
            .unwrap();
        let (server, client) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let client_thread = harness.client(move || dmabuf_client(client, device));
        harness.serve_until_ended(&mut display, &mut compositor, &[&client_thread]);
        let (version, app) = client_thread.join();
        (version, app, imports.load(Ordering::Relaxed))
    }

    impl Dispatch<ZwpLinuxDmabufV1, ()> for App {
        fn event(
            state: &mut Self,
            _: &ZwpLinuxDmabufV1,
            event: zwp_linux_dmabuf_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let zwp_linux_dmabuf_v1::Event::Modifier {
                format,
                modifier_hi,
                modifier_lo,
            } = event
            {
                state
                    .dmabuf_modifiers
                    .push((format, (u64::from(modifier_hi) << 32) | u64::from(modifier_lo)));
            }
        }
    }

    impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for App {
        fn event(
            state: &mut Self,
            _: &ZwpLinuxDmabufFeedbackV1,
            event: zwp_linux_dmabuf_feedback_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let zwp_linux_dmabuf_feedback_v1::Event::MainDevice { device } = event {
                state.dmabuf_main_device = device;
            }
        }
    }

    impl Dispatch<ZwpLinuxBufferParamsV1, ()> for App {
        fn event(
            state: &mut Self,
            _: &ZwpLinuxBufferParamsV1,
            event: zwp_linux_buffer_params_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwp_linux_buffer_params_v1::Event::Failed => state.dmabuf_import_result = Some(false),
                zwp_linux_buffer_params_v1::Event::Created { buffer } => {
                    state.dmabuf_import_result = Some(true);
                    buffer.destroy();
                }
                _ => {}
            }
        }

        wayland_client::event_created_child!(App, ZwpLinuxBufferParamsV1, [
            0 => (wayland_client::protocol::wl_buffer::WlBuffer, ())
        ]);
    }

    delegate_noop!(App: ignore wayland_client::protocol::wl_buffer::WlBuffer);

    fn dmabuf_client(stream: UnixStream, device: Option<libc::dev_t>) -> (Option<u32>, App) {
        use std::os::fd::AsFd;
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let version = globals.contents().with_list(|list| {
            list.iter()
                .find(|global| global.interface == "zwp_linux_dmabuf_v1")
                .map(|global| global.version)
        });
        let mut app = App::default();
        if version.is_some() {
            let dmabuf: ZwpLinuxDmabufV1 = globals.bind(&handle, 3..=3, ()).unwrap();
            let _formats_roundtrip = queue.roundtrip(&mut app).unwrap();
            if device.is_some() {
                let feedback_dmabuf: ZwpLinuxDmabufV1 = globals.bind(&handle, 4..=4, ()).unwrap();
                let _feedback = feedback_dmabuf.get_default_feedback(&handle, ());
                let _feedback_roundtrip = queue.roundtrip(&mut app).unwrap();
            }
            let file = tempfile::tempfile().unwrap();
            file.set_len(1024).unwrap();
            let params = dmabuf.create_params(&handle, ());
            params.add(file.as_fd(), 0, 0, 64, 0, 0);
            params.create(
                16,
                16,
                u32::from_le_bytes(*b"AR24"),
                zwp_linux_buffer_params_v1::Flags::empty(),
            );
            let _import_roundtrip = queue.roundtrip(&mut app).unwrap();
        }
        (version, app)
    }

    #[test]
    fn dmabuf_global_formats_feedback_and_imports_follow_renderer_capabilities() {
        for (supports_dmabuf, device, accepts_import) in [
            (false, None, false),
            (true, None, false),
            (true, Some(1234), false),
            (true, Some(1234), true),
        ] {
            let (version, app, imports) = run_dmabuf_client(supports_dmabuf, device, accepts_import);
            assert_eq!(
                version.is_some(),
                supports_dmabuf,
                "only import-capable renderers advertise dmabuf"
            );
            if supports_dmabuf {
                assert_eq!(
                    app.dmabuf_modifiers,
                    [(u32::from_le_bytes(*b"AR24"), 0)],
                    "only renderer formats are advertised"
                );
                assert_eq!(
                    app.dmabuf_import_result,
                    Some(accepts_import),
                    "the client receives the renderer's import result"
                );
                assert_eq!(imports, 1, "the renderer validates each dmabuf");
                if let Some(device) = device {
                    assert!(
                        version.is_some_and(|version| version >= 4),
                        "render node enables feedback"
                    );
                    assert_eq!(
                        app.dmabuf_main_device,
                        device.to_ne_bytes(),
                        "feedback names the render node"
                    );
                } else {
                    assert_eq!(
                        version,
                        Some(3),
                        "missing render node uses legacy format negotiation"
                    );
                }
            }
        }
    }

    use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};

    delegate_noop!(App: ignore WpViewporter);
    delegate_noop!(App: ignore WpViewport);

    fn viewporter_client(stream: UnixStream) -> Result<(), String> {
        let connection = Connection::from_socket(stream).map_err(|error| error.to_string())?;
        let (globals, mut queue) =
            registry_queue_init::<App>(&connection).map_err(|error| error.to_string())?;
        let handle = queue.handle();
        let compositor: WlCompositor = globals
            .bind(&handle, 1..=4, ())
            .map_err(|error| error.to_string())?;
        let viewporter: WpViewporter = globals
            .bind(&handle, 1..=1, ())
            .map_err(|error| error.to_string())?;
        let mut app = App::default();
        let surface = compositor.create_surface(&handle, ());
        let viewport = viewporter.get_viewport(&surface, &handle, ());
        viewport.set_source(0.0, 0.0, 8.0, 8.0);
        viewport.set_destination(32, 32);
        surface.commit();
        let _first = queue.roundtrip(&mut app).map_err(|error| error.to_string())?;
        viewport.set_destination(-5, -5);
        queue
            .roundtrip(&mut app)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    #[test]
    fn viewporter_is_advertised_and_rejects_invalid_destinations() {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut harness = crate::harness::Harness::new();
        let (server, client) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let client_thread = harness.client(move || viewporter_client(client));
        harness.serve_until_ended(&mut display, &mut compositor, &[&client_thread]);
        let result = client_thread.join();
        let error = result.expect_err("negative destination is a protocol error, binding itself succeeded");
        assert!(
            error.contains("viewport") || error.contains("Protocol"),
            "{error}"
        );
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

    impl Dispatch<WlDataDevice, ()> for App {
        fn event(
            app: &mut Self,
            _: &WlDataDevice,
            event: wl_data_device::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_data_device::Event::Selection { id: selection } = event {
                app.selection = selection;
            }
        }

        wayland_client::event_created_child!(App, WlDataDevice, [
            0 => (WlDataOffer, ())
        ]);
    }

    impl Dispatch<WlDataOffer, ()> for App {
        fn event(
            app: &mut Self,
            _: &WlDataOffer,
            event: wl_data_offer::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_data_offer::Event::Offer { mime_type } = event {
                app.offered_mime_types.push(mime_type);
            }
        }
    }

    delegate_noop!(App: ignore WlDataDeviceManager);
    delegate_noop!(App: ignore WlDataSource);

    #[test]
    fn selection_is_offered_to_another_client_after_keyboard_focus_changes() {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut harness = crate::harness::Harness::new();
        let streams: Vec<_> = (0..2)
            .map(|_| {
                let (server, client) = UnixStream::pair().unwrap();
                let _client = display
                    .handle()
                    .insert_client(server, Arc::new(ClientState::default()))
                    .unwrap();
                client
            })
            .collect();
        let client = harness.client(move || check_clipboard_clients(streams));
        harness.serve_until_ended(&mut display, &mut compositor, &[&client]);
        client.join();
    }

    fn check_clipboard_clients(streams: Vec<UnixStream>) {
        let mut clients = Vec::new();
        for (index, stream) in streams.into_iter().enumerate() {
            let connection = Connection::from_socket(stream).unwrap();
            let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
            let handle = queue.handle();
            let wayland: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
            let shell: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
            let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
            let keyboard = seat.get_keyboard(&handle, ());
            let manager: WlDataDeviceManager = globals.bind(&handle, 3..=3, ()).unwrap();
            let device = manager.get_data_device(&seat, &handle, ());
            let mut app = App::default();
            let _unfocused = queue.roundtrip(&mut app).unwrap();
            assert!(app.selection.is_none());
            assert_eq!(app.offered_mime_types, Vec::<String>::new());
            let surface = wayland.create_surface(&handle, ());
            let xdg = shell.get_xdg_surface(&surface, &handle, ());
            let toplevel = xdg.get_toplevel(&handle, ());
            toplevel.set_title("Test window".into());
            toplevel.set_app_id("clipboard-test".into());
            surface.commit();
            let _created = queue.roundtrip(&mut app).unwrap();
            let _focused = queue.roundtrip(&mut app).unwrap();
            assert_eq!(app.focused, Some(wayland_client::Proxy::id(&surface)));
            let source = manager.create_data_source(&handle, ());
            if index == 0 {
                source.offer("text/plain;charset=utf-8".into());
                device.set_selection(Some(&source), app.focus_serial);
                let _selected = queue.roundtrip(&mut app).unwrap();
            } else {
                assert!(
                    app.selection.is_some(),
                    "the newly focused client receives the selection"
                );
                assert_eq!(app.offered_mime_types, ["text/plain;charset=utf-8"]);
            }
            clients.push((
                connection, queue, surface, xdg, toplevel, keyboard, device, source,
            ));
        }
        assert_eq!(clients.len(), 2);
    }

    fn update_client_focus(app: &mut App, event: &wl_keyboard::Event) {
        match event {
            wl_keyboard::Event::Enter { surface, serial, .. } => {
                app.focus_serial = *serial;
                app.focused = Some(wayland_client::Proxy::id(surface));
            }
            wl_keyboard::Event::Leave { .. } => app.focused = None,
            wl_keyboard::Event::Keymap { .. }
            | wl_keyboard::Event::Key { .. }
            | wl_keyboard::Event::Modifiers { .. }
            | wl_keyboard::Event::RepeatInfo { .. }
            | _ => {}
        }
    }

    impl Dispatch<WlKeyboard, ()> for App {
        fn event(
            app: &mut Self,
            _: &WlKeyboard,
            event: wl_keyboard::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            update_client_focus(app, &event);
            if let wl_keyboard::Event::RepeatInfo { rate, delay } = &event {
                app.repeat_info = Some((*rate, *delay));
            }
            if let wl_keyboard::Event::Keymap { fd: descriptor, .. } = event {
                app.keymap_source.clear();
                let mut keymap_file = std::fs::File::from(descriptor);
                let _offset = keymap_file.seek(SeekFrom::Start(0)).unwrap();
                let _bytes = keymap_file.read_to_string(&mut app.keymap_source).unwrap();
                return;
            }
            if let wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } = &event
            {
                app.modifiers = (*mods_depressed, *mods_latched, *mods_locked);
                app.keyboard_trace.push(Trace::Mods(*mods_depressed));
                app.group = *group;
            }
            if let wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(state),
                time,
                ..
            } = event
            {
                app.key_times.push(time);
                app.keys.push((key, state));
                app.keyboard_trace.push(Trace::Key(key, state));
                if state == KeyState::Pressed {
                    use smithay::input::keyboard::xkb;
                    app.key_modifiers.push((key, app.modifiers.0));
                    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
                    let keymap = xkb::Keymap::new_from_string(
                        &context,
                        app.keymap_source.trim_end_matches('\0').into(),
                        xkb::KEYMAP_FORMAT_TEXT_V1,
                        xkb::KEYMAP_COMPILE_NO_FLAGS,
                    )
                    .unwrap();
                    let mut xkb_state = xkb::State::new(&keymap);
                    let _changed = xkb_state.update_mask(
                        app.modifiers.0,
                        app.modifiers.1,
                        app.modifiers.2,
                        0,
                        0,
                        app.group,
                    );
                    app.keyboard_text.push_str(
                        &xkb_state
                            .key_get_utf8(smithay::input::keyboard::Keycode::new(key.saturating_add(8))),
                    );
                }
            }
        }
    }

    impl Dispatch<ZwpTextInputV3, ()> for App {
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
                    if !app.suppress_enable {
                        input.enable();
                        if let Some(purpose) = app.content_purpose {
                            input.set_content_type(
                                if app.multiline {
                                    zwp_text_input_v3::ContentHint::Multiline
                                } else {
                                    zwp_text_input_v3::ContentHint::empty()
                                },
                                purpose,
                            );
                        }
                        if let Some((text, cursor, anchor)) = &app.surrounding {
                            input.set_surrounding_text(text.clone(), *cursor, *anchor);
                        }
                        input.commit();
                    }
                }
                zwp_text_input_v3::Event::CommitString { text } => {
                    if let Some(text) = text {
                        app.commit_lengths.push(text.len());
                        app.pending_text.push_str(&text);
                    }
                }
                zwp_text_input_v3::Event::Done { serial } => {
                    assert_eq!(serial, 1);
                    if let Some((text, cursor, anchor)) = &mut app.surrounding {
                        let cursor_byte = usize::try_from(*cursor).unwrap();
                        let anchor_byte = usize::try_from(*anchor).unwrap();
                        let start = cursor_byte
                            .min(anchor_byte)
                            .saturating_sub(usize::try_from(app.pending_deletion.0).unwrap());
                        let end = cursor_byte
                            .max(anchor_byte)
                            .saturating_add(usize::try_from(app.pending_deletion.1).unwrap());
                        if text.is_char_boundary(start) && text.is_char_boundary(end) {
                            text.replace_range(start..end, &app.pending_text);
                            *cursor = i32::try_from(start.saturating_add(app.pending_text.len())).unwrap();
                            *anchor = *cursor;
                        }
                    }
                    app.pending_deletion = (0, 0);
                    app.text.push_str(&core::mem::take(&mut app.pending_text));
                }
                zwp_text_input_v3::Event::DeleteSurroundingText {
                    before_length,
                    after_length,
                } => {
                    app.deletions.push((before_length, after_length));
                    app.pending_deletion = (before_length, after_length);
                }
                zwp_text_input_v3::Event::Leave { .. }
                | zwp_text_input_v3::Event::PreeditString { .. }
                | zwp_text_input_v3::Event::Action { .. }
                | zwp_text_input_v3::Event::Language { .. }
                | zwp_text_input_v3::Event::PreeditHint { .. } => {}
                _ => panic!("unknown text-input event"),
            }
        }
    }
    delegate_noop!(App: ignore ZwpTextInputManagerV3);

    delegate_noop!(App: ignore WlCompositor);
    delegate_noop!(App: ignore WlSurface);
    delegate_noop!(App: ignore WlSeat);
    impl Dispatch<XdgToplevel, ()> for App {
        fn event(
            app: &mut Self,
            _: &XdgToplevel,
            event: <XdgToplevel as wayland_client::Proxy>::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wayland_protocols::xdg::shell::client::xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } = &event
            {
                let fullscreen = states
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|state| u32::from_ne_bytes(*state) == 2);
                app.window_configures.push((*width, *height, fullscreen));
            }
            if matches!(
                event,
                wayland_protocols::xdg::shell::client::xdg_toplevel::Event::Close
            ) {
                app.close_requested = true;
            }
        }
    }

    impl Dispatch<wayland_client::protocol::wl_pointer::WlPointer, ()> for App {
        fn event(
            app: &mut Self,
            _: &wayland_client::protocol::wl_pointer::WlPointer,
            event: wayland_client::protocol::wl_pointer::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use wayland_client::protocol::wl_pointer::Event as PointerEvent;
            if let PointerEvent::Enter { surface, .. } = &event {
                app.pointer_focused = Some(wayland_client::Proxy::id(surface));
            }
            if matches!(&event, PointerEvent::Leave { .. }) {
                app.pointer_focused = None;
            }
            if let PointerEvent::Motion {
                surface_x, surface_y, ..
            } = &event
            {
                app.motions.push((*surface_x, *surface_y));
            }
            if let PointerEvent::Axis {
                axis: WEnum::Value(axis),
                value,
                ..
            } = &event
            {
                app.axes.push((
                    app.pointer_focused.clone().expect("axis has pointer focus"),
                    *axis,
                    *value,
                ));
            }
            if let wayland_client::protocol::wl_pointer::Event::Button {
                button,
                state: WEnum::Value(state),
                ..
            } = event
            {
                app.clicks.push((button, state));
            }
        }
    }

    delegate_noop!(App: ignore wayland_client::protocol::wl_shm::WlShm);
    delegate_noop!(App: ignore wayland_client::protocol::wl_shm_pool::WlShmPool);

    fn assert_pointer_scroll_target(
        app: &App,
        surface: &WlSurface,
        other_surface: &WlSurface,
        mouse_mode: bool,
    ) {
        let target = if mouse_mode { surface } else { other_surface };
        assert_eq!(
            app.axes,
            vec![(
                wayland_client::Proxy::id(target),
                wayland_client::protocol::wl_pointer::Axis::VerticalScroll,
                7.5
            )]
        );
        assert_eq!(app.focused, Some(wayland_client::Proxy::id(other_surface)));
        assert_eq!(app.pointer_focused, Some(wayland_client::Proxy::id(surface)));
    }

    fn run_pointer_client(
        stream: UnixStream,
        ready: &crate::harness::Notifier<()>,
        scroll_mouse_mode: Option<bool>,
    ) -> App {
        use std::os::fd::AsFd;
        use wayland_client::protocol::wl_shm::{Format, WlShm};
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
        let seat: WlSeat = globals.bind(&handle, 1..=5, ()).unwrap();
        let _pointer = seat.get_pointer(&handle, ());
        let _keyboard = seat.get_keyboard(&handle, ());
        let surface = compositor.create_surface(&handle, ());
        let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg_surface.get_toplevel(&handle, ());
        toplevel.set_title("Test window".into());
        toplevel.set_app_id("pointer-test".into());
        surface.commit();
        let mut app = App::default();
        let _configured = queue.roundtrip(&mut app).unwrap();
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
        let file = tempfile::tempfile().unwrap();
        file.set_len(1280 * 720 * 4).unwrap();
        let pool = shm.create_pool(file.as_fd(), 1280 * 720 * 4, &handle, ());
        let buffer = pool.create_buffer(0, 1280, 720, 1280 * 4, Format::Argb8888, &handle, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.commit();
        let _mapped = queue.roundtrip(&mut app).unwrap();
        let other_surface = compositor.create_surface(&handle, ());
        let other_xdg = wm_base.get_xdg_surface(&other_surface, &handle, ());
        let other_toplevel = other_xdg.get_toplevel(&handle, ());
        other_toplevel.set_title("Test window".into());
        other_toplevel.set_app_id("other-window".into());
        other_surface.commit();
        let _other_configured = queue.roundtrip(&mut app).unwrap();
        other_surface.attach(Some(&buffer), 0, 0);
        other_surface.commit();
        let _other_mapped = queue.roundtrip(&mut app).unwrap();
        assert_eq!(
            app.focused,
            Some(wayland_client::Proxy::id(&other_surface)),
            "new window starts focused"
        );
        ready.send(()).unwrap();
        while if scroll_mouse_mode.is_some() {
            app.axes.is_empty()
        } else {
            app.clicks.len() < 2
        } {
            let _events = queue.blocking_dispatch(&mut app).unwrap();
        }
        let _finished = queue.roundtrip(&mut app).unwrap();
        if let Some(mouse_mode) = scroll_mouse_mode {
            assert_pointer_scroll_target(&app, &surface, &other_surface, mouse_mode);
            return app;
        }
        assert_eq!(
            app.focused,
            Some(wayland_client::Proxy::id(&surface)),
            "click focuses the window under the pointer"
        );
        app
    }

    #[test]
    fn mouse_mode_click_reaches_the_surface_under_the_pointer() {
        use wayland_client::protocol::wl_pointer::ButtonState as PointerState;
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let (server, client) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || run_pointer_client(client, &sender, None));
        let mut sent = false;
        harness.serve_turns(&mut display, &mut compositor, |compositor| {
            if !sent && receiver.try_recv().is_ok() {
                let mut pad = SyntheticPad::default();
                pad.push(Event::Button {
                    name: ButtonName::Select,
                    state: ButtonState::Pressed,
                });
                pad.push(Event::Button {
                    name: ButtonName::Select,
                    state: ButtonState::Released,
                });
                pad.push(Event::Button {
                    name: ButtonName::Select,
                    state: ButtonState::Pressed,
                });
                pad.push(Event::Button {
                    name: ButtonName::Select,
                    state: ButtonState::Released,
                });
                for state in [ButtonState::Pressed, ButtonState::Released] {
                    pad.push(Event::Button {
                        name: ButtonName::South,
                        state,
                    });
                }
                route(compositor, &mut pad).unwrap();
                assert!(
                    compositor.cursor_location().is_some(),
                    "mouse mode draws a cursor"
                );
                assert_eq!(compositor.visible_notice_text().as_deref(), Some("🖱"));
                sent = true;
            }
            client.has_ended()
        });
        let app = client.join();
        assert_eq!(
            app.clicks,
            vec![(0x110, PointerState::Pressed), (0x110, PointerState::Released)]
        );
        assert!(app.keys.is_empty(), "A clicks instead of sending Enter");
    }

    #[test]
    fn restore_focus_expires_on_input_without_waiting_for_a_periodic_tick() {
        const PROBE: &str = "TEHUTI_RESTORE_FOCUS_PROBE";
        if std::env::var_os(PROBE).is_none() {
            restore_focus_probe();
            return;
        }
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let now = std::rc::Rc::new(core::cell::Cell::new(std::time::Instant::now()));
        let clock = std::rc::Rc::clone(&now);
        compositor.set_clock(std::rc::Rc::new(move || clock.get()));
        compositor.set_launch_socket("restore-test".into());
        let saved = tehuti::session_restore::Saved::parse(
            r#"{"version":1,"windows":[{"app_id":"org.example.Restore.desktop","workspace":0,"column":0},{"app_id":"org.example.Restore.desktop","workspace":0,"column":1}],"focused":0}"#,
        ).unwrap();
        compositor.begin_session_restore(&saved);
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (ready, receiver) = harness.channel();
        let (proceed, commands) = mpsc::channel();
        let client = harness.client(move || restore_focus_client(stream, &ready, &commands));
        let mut sent = false;
        harness.serve_turns(&mut display, &mut compositor, |compositor| {
            if !sent && receiver.try_recv().is_ok() {
                let mode = std::env::var("TEHUTI_RESTORE_FOCUS_MODE").unwrap();
                if mode == "pending" {
                    assert_pending_ticks_leave_focus_alone(compositor);
                } else {
                    now.set(now.get().checked_add(Duration::from_secs(61)).unwrap());
                }
                if matches!(mode.as_str(), "capture" | "unavailable") {
                    assert_captured_terminals(compositor);
                }
                if mode == "timer" {
                    compositor.advance_time();
                } else if !matches!(mode.as_str(), "capture" | "unavailable" | "pending") {
                    compositor.handle(&Event::Tick {
                        elapsed: Duration::ZERO,
                    });
                }
                proceed.send(()).unwrap();
                sent = true;
            }
            client.has_ended()
        });
        client.join();
    }

    fn assert_pending_ticks_leave_focus_alone(compositor: &mut Compositor) {
        let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
        let writer = LogWriter(Arc::clone(&logs));
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            for _ in 0..3 {
                compositor.advance_time();
            }
        });
        let output = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
        assert!(
            !output.contains("Focus unchanged"),
            "pending ticks repeated focus synchronization: {output}"
        );
    }

    fn assert_captured_terminals(compositor: &Compositor) {
        let saved: serde_json::Value = serde_json::from_str(&compositor.session_to_save().to_text()).unwrap();
        let windows = saved["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 2);
        for window in windows {
            if std::env::var("TEHUTI_RESTORE_FOCUS_MODE").unwrap() == "unavailable" {
                assert!(window["terminal"].is_object());
                assert!(window["terminal"]["target"].is_null());
            } else {
                assert_eq!(window["terminal"]["target"], "work");
                assert_eq!(window["terminal"]["socket"], "restore-tests");
            }
            assert_eq!(window["terminal"]["app_id"], "org.example.Restore");
        }
    }

    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn restore_focus_probe() {
        use std::os::unix::{fs::PermissionsExt as _, process::CommandExt as _};
        let root = tempfile::tempdir().unwrap();
        let applications = root.path().join("applications");
        std::fs::create_dir(&applications).unwrap();
        std::fs::write(
            applications.join("org.example.Restore.desktop"),
            "[Desktop Entry]\nType=Application\nName=Restore stub\nExec=true\n",
        )
        .unwrap();
        let launcher = root.path().join("gtk-launch");
        std::fs::write(&launcher, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
        let scope = root.path().join("systemd-run");
        std::fs::write(
            &scope,
            "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&scope, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut failures = Vec::new();
        for mode in ["capture", "unavailable", "pending", "input", "timer"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg0("foot")
                .args([
                    "--exact",
                    "synthetic_pad::restore_focus_expires_on_input_without_waiting_for_a_periodic_tick",
                    "--",
                    "tmux",
                    "-L",
                    "restore-tests",
                    "attach-session",
                    "-t",
                ])
                .arg(if mode == "unavailable" { "work:1" } else { "work" })
                .env("TEHUTI_RESTORE_FOCUS_PROBE", "1")
                .env("TEHUTI_RESTORE_FOCUS_MODE", mode)
                .env("XDG_DATA_HOME", root.path())
                .env("XDG_DATA_DIRS", root.path())
                .env("TEHUTI_TEST_DATA_ROOT", root.path())
                .env("PATH", root.path())
                .env(tehuti::session_restore::TOKEN_VARIABLE, "0")
                .status()
                .unwrap();
            if !status.success() {
                failures.push(mode);
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    fn restore_focus_client(
        stream: UnixStream,
        ready: &crate::harness::Notifier<()>,
        proceed: &mpsc::Receiver<()>,
    ) {
        use std::os::fd::AsFd;
        use wayland_client::protocol::wl_shm::{Format, WlShm};
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
        let seat: WlSeat = globals.bind(&handle, 1..=5, ()).unwrap();
        let _pointer = seat.get_pointer(&handle, ());
        let _keyboard = seat.get_keyboard(&handle, ());
        let surface = compositor.create_surface(&handle, ());
        let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg_surface.get_toplevel(&handle, ());
        toplevel.set_title("Test window".into());
        toplevel.set_app_id("org.example.Restore".into());
        surface.commit();
        let mut app = App::default();
        let _configured = queue.roundtrip(&mut app).unwrap();
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
        let file = tempfile::tempfile().unwrap();
        file.set_len(1280 * 720 * 4).unwrap();
        let pool = shm.create_pool(file.as_fd(), 1280 * 720 * 4, &handle, ());
        let buffer = pool.create_buffer(0, 1280, 720, 1280 * 4, Format::Argb8888, &handle, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.commit();
        let _mapped = queue.roundtrip(&mut app).unwrap();
        let other_surface = compositor.create_surface(&handle, ());
        let other_xdg = wm_base.get_xdg_surface(&other_surface, &handle, ());
        let other_toplevel = other_xdg.get_toplevel(&handle, ());
        other_toplevel.set_title("Test window".into());
        other_toplevel.set_app_id("org.example.Restore".into());
        other_surface.commit();
        let _other_configured = queue.roundtrip(&mut app).unwrap();
        other_surface.attach(Some(&buffer), 0, 0);
        other_surface.commit();
        let _other_mapped = queue.roundtrip(&mut app).unwrap();
        assert_eq!(
            app.focused,
            Some(wayland_client::Proxy::id(&other_surface)),
            "new window starts focused"
        );
        ready.send(()).unwrap();
        proceed.recv().unwrap();
        let _finished = queue.roundtrip(&mut app).unwrap();
        if matches!(
            std::env::var("TEHUTI_RESTORE_FOCUS_MODE").unwrap().as_str(),
            "input" | "timer"
        ) {
            assert_eq!(app.focused, Some(wayland_client::Proxy::id(&surface)));
        }
        assert!(app.keys.is_empty(), "restore must not type into the session");
    }

    fn enable_host_pointer_mode(compositor: &mut Compositor, mode: &str) {
        match mode {
            "pad" => toggle_pointer_mode(compositor),
            "voice" => compositor.say(tehuti_protocol::Text::new("mouse mode".into()).unwrap()),
            _ => {}
        }
    }

    fn assert_shared_pointer_position(compositor: &mut Compositor) {
        assert_eq!(compositor.cursor_location(), Some((112.5, 107.25)));
        compositor.sample_sticks(tehuti_core::dispatch::Sticks {
            left: (1000, 0),
            right: (0, 0),
        });
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(10),
        });
        assert_eq!(compositor.cursor_location(), Some((122.5, 107.25)));
        compositor.sample_sticks(tehuti_core::dispatch::Sticks::default());
        compositor.host_pointer_motion(-10.0, 0.0);
        assert_eq!(compositor.cursor_location(), Some((112.5, 107.25)));
    }

    #[test]
    fn host_relative_motion_and_left_button_reach_the_focused_client() {
        for mode in ["off", "pad", "voice"] {
            host_relative_motion_and_left_button_reach_the_focused_client_in_mode(mode);
        }
    }

    fn host_relative_motion_and_left_button_reach_the_focused_client_in_mode(mode: &str) {
        use tehuti_core::dispatch::PointerButton;
        use wayland_client::protocol::wl_pointer::ButtonState as PointerState;
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_contexts(
            ["pointer-test", "other-window"]
                .map(|app_id| {
                    tehuti_protocol::parse_context(&format!(
                        "app_id = '{app_id}'\n[buttons]\n[pointer]\nphysical = {}",
                        mode == "off"
                    ))
                    .unwrap()
                })
                .to_vec(),
        );
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || run_pointer_client(stream, &sender, None));
        let mut sent = false;
        harness.serve_turns(&mut display, &mut compositor, |compositor| {
            if !sent && receiver.try_recv().is_ok() {
                enable_host_pointer_mode(compositor, mode);
                compositor.apply_layout_command(tehuti_core::layout::Command::FocusColumnFirst);
                compositor.host_pointer_motion(10.0, 5.0);
                compositor.host_pointer_motion(2.5, 2.25);
                if mode != "off" {
                    assert_shared_pointer_position(compositor);
                }
                compositor.host_pointer_button(PointerButton::Left, true);
                compositor.host_pointer_button(PointerButton::Left, false);
                sent = true;
            }
            client.has_ended()
        });
        let app = client.join();
        // The pointer ends at (112.5, 107.25); the window sits 16 px in from the output corner.
        assert!(app.motions.contains(&(96.5, 91.25)));
        assert_eq!(
            app.clicks,
            vec![(0x110, PointerState::Pressed), (0x110, PointerState::Released)]
        );
        assert_eq!(app.pointer_focused, app.focused);
    }

    #[test]
    fn host_scroll_reaches_the_surface_under_the_pointer() {
        for mode in ["off", "pad", "voice"] {
            host_scroll_reaches_the_surface_under_the_pointer_in_mode(mode);
        }
    }

    fn host_scroll_reaches_the_surface_under_the_pointer_in_mode(mode: &str) {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_contexts(
            ["pointer-test", "other-window"]
                .map(|app_id| {
                    tehuti_protocol::parse_context(&format!(
                        "app_id = '{app_id}'\n[buttons]\n[pointer]\nphysical = {}",
                        mode == "off"
                    ))
                    .unwrap()
                })
                .to_vec(),
        );
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || run_pointer_client(stream, &sender, Some(true)));
        let mut sent = false;
        harness.serve_turns(&mut display, &mut compositor, |compositor| {
            if !sent && receiver.try_recv().is_ok() {
                enable_host_pointer_mode(compositor, mode);
                compositor.host_pointer_scroll(0.0, 7.5);
                sent = true;
            }
            client.has_ended()
        });
        let app = client.join();
        assert_eq!(app.axes.len(), 1, "one scroll reaches the client: {:?}", app.axes);
        let (target, axis, value) = &app.axes[0];
        assert_eq!(
            Some(target),
            app.pointer_focused.as_ref(),
            "scroll goes under the pointer"
        );
        assert_eq!(*axis, wayland_client::protocol::wl_pointer::Axis::VerticalScroll);
        assert_eq!(value.to_bits(), 7.5_f64.to_bits());
    }

    #[test]
    fn host_absolute_motion_and_right_button_reach_the_surface_under_the_pointer() {
        for mode in ["off", "pad", "voice"] {
            host_absolute_motion_and_right_button_reach_the_surface_under_the_pointer_in_mode(mode);
        }
    }

    #[expect(
        clippy::float_arithmetic,
        reason = "absolute coordinates scale with the output"
    )]
    fn host_absolute_motion_and_right_button_reach_the_surface_under_the_pointer_in_mode(mode: &str) {
        use tehuti_core::dispatch::PointerButton;
        use wayland_client::protocol::wl_pointer::ButtonState as PointerState;
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        compositor.set_contexts(
            ["pointer-test", "other-window"]
                .map(|app_id| {
                    tehuti_protocol::parse_context(&format!(
                        "app_id = '{app_id}'\n[buttons]\n[pointer]\nphysical = {}",
                        mode == "off"
                    ))
                    .unwrap()
                })
                .to_vec(),
        );
        let output_mode = compositor.output.as_ref().unwrap().current_mode().unwrap();
        let expected = (
            f64::from(output_mode.size.w) * 0.05,
            f64::from(output_mode.size.h) * 0.1,
        );
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || run_pointer_client(stream, &sender, None));
        let mut sent = false;
        harness.serve_turns(&mut display, &mut compositor, |compositor| {
            if !sent && receiver.try_recv().is_ok() {
                enable_host_pointer_mode(compositor, mode);
                compositor.apply_layout_command(tehuti_core::layout::Command::FocusColumnFirst);
                compositor.host_pointer_absolute(0.05, 0.1);
                assert_eq!(compositor.cursor_location(), Some(expected));
                compositor.host_pointer_absolute(-3.0, f64::NAN);
                assert_eq!(
                    compositor.cursor_location(),
                    Some(expected),
                    "non-finite input is ignored"
                );
                compositor.host_pointer_button(PointerButton::Right, true);
                compositor.host_pointer_button(PointerButton::Right, false);
                sent = true;
            }
            client.has_ended()
        });
        let app = client.join();
        assert!(!app.motions.is_empty(), "absolute motion reaches the client");
        assert_eq!(
            app.clicks,
            vec![(0x111, PointerState::Pressed), (0x111, PointerState::Released)]
        );
        assert_eq!(app.pointer_focused, app.focused);
    }

    #[test]
    fn physical_pointer_requires_an_own_context_and_excludes_games() {
        for (source, enabled) in [
            ("app_id = 'test'\n[buttons]", false),
            ("app_id = '*'\n[buttons]\n[pointer]\nphysical = true", false),
            ("app_id = 'test'\n[buttons]\n[pointer]\nphysical = true", true),
            (
                "app_id = 'test'\n[buttons]\n[pointer]\nphysical = true\n[pad]\npassthrough = true",
                false,
            ),
        ] {
            let display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = Compositor::new(&display.handle()).unwrap();
            compositor.set_contexts(vec![tehuti_protocol::parse_context(source).unwrap()]);
            compositor.handle(&Event::Focus {
                app_id: Some("test".into()),
                title: String::new(),
            });
            compositor.host_pointer_motion(12.5, 7.25);
            compositor.host_pointer_motion(f64::NAN, 0.0);
            assert_eq!(compositor.cursor_location(), enabled.then_some((112.5, 107.25)));
        }
    }

    fn toggle_pointer_mode(compositor: &mut Compositor) {
        let mut pad = SyntheticPad::default();
        pad.push(Event::Button {
            name: ButtonName::Select,
            state: ButtonState::Pressed,
        });
        pad.push(Event::Button {
            name: ButtonName::Select,
            state: ButtonState::Released,
        });
        pad.push(Event::Button {
            name: ButtonName::Select,
            state: ButtonState::Pressed,
        });
        pad.push(Event::Button {
            name: ButtonName::Select,
            state: ButtonState::Released,
        });
        route(compositor, &mut pad).unwrap();
    }

    proptest! {
        #[test]
        #[expect(clippy::float_arithmetic, reason = "compares Smithay pointer coordinates")]
        fn held_stick_moves_uniformly_at_frame_boundaries(
            frame_nanos in prop::sample::select(vec![16_666_667_u64, 6_944_444]),
            wakeups in prop::collection::vec(1_u64..900_000, 1..8),
            negative in prop::bool::ANY,
        ) {
            let display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            toggle_pointer_mode(&mut compositor);
            compositor.sample_sticks(tehuti_core::dispatch::Sticks {
                left: (if negative { -1000 } else { 1000 }, 0),
                right: (0, 0),
            });
            let sign = if negative { -1.0 } else { 1.0 };
            let expected = Duration::from_nanos(frame_nanos).as_secs_f64() * 1000.0 * sign;
            for frame in 0..6 {
                let before = compositor.cursor_location().unwrap();
                let mut elapsed = 0_u64;
                if frame % 2 == 0 {
                    for nanos in &wakeups {
                        compositor.handle(&Event::Tick { elapsed: Duration::from_nanos(*nanos) });
                        elapsed = elapsed.saturating_add(*nanos);
                    }
                }
                compositor.handle(&Event::Tick {
                    elapsed: Duration::from_nanos(frame_nanos.saturating_sub(elapsed)),
                });
                let after = compositor.cursor_location().unwrap();
                prop_assert!((after.0 - before.0 - expected).abs() < 0.000_001,
                    "each frame covers the same distance despite intervening input wakeups");
                prop_assert!((after.1 - before.1).abs() < f64::EPSILON, "horizontal motion keeps y fixed");
            }
        }
    }

    fn deflect_sticks_in_passthrough(compositor: &mut Compositor, pad: &mut SyntheticPad) {
        toggle_pointer_mode(compositor);
        compositor.sample_sticks(tehuti_core::dispatch::Sticks {
            left: (1000, 1000),
            right: (1000, 1000),
        });
        pad.push(Event::Focus {
            app_id: Some("org.example.Game".into()),
            title: String::new(),
        });
        route(compositor, pad).unwrap();
        assert!(compositor.pad_passthrough());
        compositor.sample_sticks(tehuti_core::dispatch::Sticks {
            left: (1000, 1000),
            right: (1000, 1000),
        });
        pad.push(Event::Tick {
            elapsed: Duration::from_millis(10),
        });
        route(compositor, pad).unwrap();
        assert_eq!(compositor.cursor_location(), None);
        pad.push(Event::Focus {
            app_id: Some("other-window".into()),
            title: String::new(),
        });
        route(compositor, pad).unwrap();
        assert!(!compositor.pad_passthrough());
    }

    #[derive(Clone, Default)]
    struct ApplicationPad {
        pending: std::rc::Rc<core::cell::RefCell<Vec<evdev::InputEvent>>>,
        delivered: std::rc::Rc<core::cell::RefCell<Vec<evdev::InputEvent>>>,
    }

    impl ApplicationPad {
        fn keys(&self) -> Vec<(u16, i32)> {
            self.delivered
                .borrow()
                .iter()
                .filter(|event| event.event_type() == evdev::EventType::KEY)
                .map(|event| (event.code(), event.value()))
                .collect()
        }

        fn mirror_button(
            &self,
            compositor: &mut Compositor,
            pad: &mut tehuti::controller::EvdevPad<Self>,
            key: evdev::KeyCode,
            value: i32,
        ) {
            use evdev::{EventType, InputEvent, SynchronizationCode};
            self.pending.borrow_mut().extend([
                InputEvent::new(EventType::KEY.0, key.code(), value),
                InputEvent::new(EventType::SYNCHRONIZATION.0, SynchronizationCode::SYN_REPORT.0, 0),
            ]);
            pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
                .unwrap();
            route(compositor, pad).unwrap();
        }

        fn north(&self) -> Vec<i32> {
            self.delivered
                .borrow()
                .iter()
                .filter(|event| {
                    event.event_type() == evdev::EventType::KEY
                        && event.code() == evdev::KeyCode::BTN_NORTH.code()
                })
                .map(evdev::InputEvent::value)
                .collect()
        }
    }

    impl tehuti::controller::MirrorSink for ApplicationPad {
        fn emit(&mut self, frame: &[evdev::InputEvent]) -> std::io::Result<()> {
            self.delivered.borrow_mut().extend_from_slice(frame);
            Ok(())
        }
    }

    impl tehuti::controller::PadDevice for ApplicationPad {
        fn grab(&mut self) -> std::io::Result<()> {
            Ok(())
        }

        fn ungrab(&mut self) -> std::io::Result<()> {
            Ok(())
        }

        fn get_key_state(&self) -> std::io::Result<Vec<u16>> {
            Ok(Vec::new())
        }

        fn get_absinfo(&self) -> std::io::Result<Vec<(evdev::AbsoluteAxisCode, evdev::AbsInfo)>> {
            Ok(Vec::new())
        }

        fn drain(&mut self, hat: &mut tehuti::controller::DpadHat) -> std::io::Result<Vec<Event>> {
            Ok(self
                .pending
                .borrow_mut()
                .drain(..)
                .flat_map(|event| hat.translate(&event.destructure()))
                .collect())
        }

        fn virtual_pad(&self) -> std::io::Result<Box<dyn tehuti::controller::MirrorSink>> {
            Ok(Box::new(self.clone()))
        }

        fn fetch_raw(&mut self) -> std::io::Result<Vec<evdev::InputEvent>> {
            Ok(self.pending.borrow_mut().drain(..).collect())
        }
    }

    fn mirror_guide_start_chord(
        application: &ApplicationPad,
        compositor: &mut Compositor,
        pad: &mut tehuti::controller::EvdevPad<ApplicationPad>,
    ) {
        use evdev::KeyCode;

        for (key, value) in [
            (KeyCode::BTN_MODE, 1),
            (KeyCode::BTN_START, 1),
            (KeyCode::BTN_MODE, 0),
            (KeyCode::BTN_START, 0),
        ] {
            application.mirror_button(compositor, pad, key, value);
        }
    }

    fn open_menu_with_synthetic_guide_hold(compositor: &mut Compositor, synthetic: &mut SyntheticPad) {
        synthetic.push(Event::Button {
            name: ButtonName::Guide,
            state: ButtonState::Pressed,
        });
        synthetic.push(Event::Tick {
            elapsed: Duration::from_millis(500),
        });
        route(compositor, synthetic).unwrap();
    }

    #[test]
    fn synthetic_pad_mirror_hides_guide_chord_start_and_only_winning_talk() {
        use evdev::KeyCode;
        use tehuti::controller::{DpadHat, EvdevPad};

        for (guide, menu_open) in [
            ("tehuti", false),
            ("both", false),
            ("app", false),
            ("tehuti", true),
            ("both", true),
        ] {
            let display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            compositor.set_contexts(vec![tehuti_protocol::parse_context(&format!(
                    "app_id = 'org.example.Pad'\nbuttons = {{}}\n[pad]\npassthrough = true\nvirtual = true\nguide = '{guide}'\npush_to_talk = ['select']"
                )).unwrap()]);
            let mut synthetic = SyntheticPad::default();
            synthetic.push(Event::Focus {
                app_id: Some("org.example.Pad".into()),
                title: String::new(),
            });
            route(&mut compositor, &mut synthetic).unwrap();
            let application = ApplicationPad::default();
            let mut pad = EvdevPad::new(application.clone(), application.clone(), DpadHat::default());
            assert!(
                pad.set_mirror(compositor.virtual_pad(), &|button| {
                    compositor.virtual_pad_consumed(button)
                })
                .unwrap()
            );
            mirror_guide_start_chord(&application, &mut compositor, &mut pad);
            if menu_open {
                open_menu_with_synthetic_guide_hold(&mut compositor, &mut synthetic);
                assert!(matches!(
                    compositor.visible_notice(),
                    Some((tehuti_core::overlay::Overlay::SystemMenu, _))
                ));
                assert!(
                    !pad.set_mirror(compositor.virtual_pad(), &|button| {
                        compositor.virtual_pad_consumed(button)
                    })
                    .unwrap(),
                    "the open menu keeps the pad from the application"
                );
            }
            for value in [1, 0] {
                application.mirror_button(&mut compositor, &mut pad, KeyCode::BTN_SELECT, value);
            }
            let mut expected = Vec::new();
            if guide != "tehuti" {
                expected.extend([(KeyCode::BTN_MODE.code(), 1), (KeyCode::BTN_MODE.code(), 0)]);
            }
            assert_eq!(
                application.keys(),
                expected,
                "guide={guide}, menu_open={menu_open}"
            );
        }
    }

    #[test]
    fn passthrough_y_reaches_the_application_at_app_level_and_opens_keyboard_only_at_column_level() {
        use evdev::{EventType, InputEvent, KeyCode, SynchronizationCode};
        use tehuti::controller::{DpadHat, EvdevPad};

        for keyboard in ["", "[keyboard]\non_text_field = 'off'\nbutton = 'west'\n"] {
            let display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = Compositor::new(&display.handle()).unwrap();
            compositor.set_contexts(vec![tehuti_protocol::parse_context(&format!(
                "app_id = 'org.example.Game'\nbuttons = {{}}\n{keyboard}[pad]\npassthrough = true\nvirtual = true"
            )).unwrap()]);
            let mut synthetic = SyntheticPad::default();
            synthetic.push(Event::Focus {
                app_id: Some("org.example.Game".into()),
                title: String::new(),
            });
            route(&mut compositor, &mut synthetic).unwrap();
            let application = ApplicationPad::default();
            let mut pad = EvdevPad::new(application.clone(), application.clone(), DpadHat::default());
            assert!(compositor.virtual_pad());
            assert!(
                pad.set_mirror(compositor.virtual_pad(), &|button| {
                    compositor.virtual_pad_consumed(button)
                })
                .unwrap()
            );
            for columns in [false, true] {
                if columns {
                    for state in [ButtonState::Pressed, ButtonState::Released] {
                        synthetic.push(Event::Button {
                            name: ButtonName::Guide,
                            state,
                        });
                    }
                    // Y inside the Guide preview window would be the microphone chord.
                    synthetic.push(Event::Tick {
                        elapsed: tehuti_core::guide_preview::GUIDE_PREVIEW_WINDOW,
                    });
                    route(&mut compositor, &mut synthetic).unwrap();
                    assert!(!compositor.pad_passthrough());
                    assert!(
                        !pad.set_mirror(compositor.virtual_pad(), &|button| {
                            compositor.virtual_pad_consumed(button)
                        })
                        .unwrap()
                    );
                }
                application.delivered.borrow_mut().clear();
                for value in [1, 0] {
                    application.pending.borrow_mut().extend([
                        InputEvent::new(EventType::KEY.0, KeyCode::BTN_NORTH.code(), value),
                        InputEvent::new(EventType::SYNCHRONIZATION.0, SynchronizationCode::SYN_REPORT.0, 0),
                    ]);
                    pad.pump_mirror(&mut |button, state| compositor.virtual_pad_button(button, state))
                        .unwrap();
                    route(&mut compositor, &mut pad).unwrap();
                    assert_eq!(compositor.on_screen_keyboard().is_open(), columns);
                }
                assert_eq!(application.north(), if columns { vec![] } else { vec![1, 0] });
            }
        }
    }

    #[test]
    fn right_stick_scrolls_only_outside_passthrough_and_targets_the_mode_focus() {
        for mouse_mode in [false, true] {
            let mut display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            compositor.set_contexts(vec![
                tehuti_protocol::parse_context(
                    "app_id = 'org.example.Game'\nbuttons = {}\n[pad]\npassthrough = true",
                )
                .unwrap(),
            ]);
            let (server, client) = UnixStream::pair().unwrap();
            let _client = display
                .handle()
                .insert_client(server, Arc::new(ClientState::default()))
                .unwrap();
            let mut harness = crate::harness::Harness::new();
            let (sender, receiver) = harness.channel();
            let client = harness.client(move || run_pointer_client(client, &sender, Some(mouse_mode)));
            let mut sent = false;
            harness.serve_turns(&mut display, &mut compositor, |compositor| {
                if !sent && receiver.try_recv().is_ok() {
                    let mut pad = SyntheticPad::default();
                    deflect_sticks_in_passthrough(compositor, &mut pad);
                    toggle_pointer_mode(compositor);
                    let cursor = compositor.cursor_location();
                    if !mouse_mode {
                        toggle_pointer_mode(compositor);
                    }
                    compositor.sample_sticks(tehuti_core::dispatch::Sticks {
                        left: (0, 0),
                        right: (0, 1000),
                    });
                    pad.push(Event::Tick {
                        elapsed: Duration::from_millis(10),
                    });
                    route(compositor, &mut pad).unwrap();
                    compositor.sample_sticks(tehuti_core::dispatch::Sticks::default());
                    if !mouse_mode {
                        assert_eq!(compositor.cursor_location(), None);
                        toggle_pointer_mode(compositor);
                    }
                    assert_eq!(
                        compositor.cursor_location(),
                        cursor,
                        "scroll preserves cursor position"
                    );
                    sent = true;
                }
                client.has_ended()
            });
            let _app = client.join();
        }
    }

    #[test]
    fn a_contextless_xdg_child_receives_its_parent_button_mapping() {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context("app_id = 'launcher'\n[buttons]\nwest = { key = 'escape' }")
                .unwrap(),
        ]);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || {
            run_client_with_parent(
                stream,
                "player",
                "player",
                ClientTextState::Absent,
                &sender,
                Some("launcher"),
            )
        });
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let mut pad = SyntheticPad::default();
        pad.push(Event::Button {
            name: ButtonName::West,
            state: ButtonState::Pressed,
        });
        route(&mut compositor, &mut pad).unwrap();
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        assert_eq!(
            client.join().keys,
            vec![(1, KeyState::Pressed), (1, KeyState::Released)]
        );
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn a_contextless_process_child_receives_its_launcher_button_mapping() {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("wayland");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let shell = std::fs::canonicalize("/bin/sh").unwrap();
        let launcher = shell.file_name().unwrap().to_str().unwrap();
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(&format!(
                "app_id = '{launcher}'\n[buttons]\nwest = {{ key = 'escape' }}"
            ))
            .unwrap(),
        ]);
        let process = std::process::Command::new(shell)
            .args(["-c", "\"$@\" & wait \"$!\"", "launcher"])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "synthetic_pad::process_child_client",
                "--test-threads=1",
            ])
            .env("TEHUTI_TEST_CONTEXT_SOCKET", &socket)
            .spawn()
            .unwrap();
        let mut process = KillOnDrop(process);
        let mut harness = crate::harness::Harness::new();
        let mut connected = false;
        let mut handle = display.handle();
        harness.serve_polled(&mut display, &mut compositor, |compositor| {
            if process.0.try_wait().unwrap().is_some() {
                return true;
            }
            if !connected && let Ok((stream, _)) = listener.accept() {
                let _client = handle
                    .insert_client(stream, Arc::new(ClientState::default()))
                    .unwrap();
                connected = true;
            }
            compositor.handle(&Event::Button {
                name: ButtonName::West,
                state: ButtonState::Pressed,
            });
            false
        });
        assert!(connected);
        assert!(process.0.wait().unwrap().success());
    }

    /// Kills the child process when a failed wait unwinds, so it never outlives the test.
    struct KillOnDrop(std::process::Child);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _killed = self.0.kill();
            let _waited = self.0.wait();
        }
    }

    #[test]
    fn process_child_client() {
        let Some(socket) = std::env::var_os("TEHUTI_TEST_CONTEXT_SOCKET") else {
            return;
        };
        let stream = UnixStream::connect(socket).unwrap();
        let (sender, _receiver) = crate::harness::silent_channel();
        let app = run_client_with_app_id(stream, "player", "player", ClientTextState::Absent, &sender);
        assert!(app.keys.contains(&(1, KeyState::Pressed)));
        assert!(app.keys.contains(&(1, KeyState::Released)));
    }

    /// Opens one toplevel and returns every key it receives once it has seen one full key tap.
    fn run_client(
        stream: UnixStream,
        app_id: &str,
        text_state: ClientTextState,
        ready: &crate::harness::Notifier<()>,
    ) -> App {
        let initial_app_id = if app_id == "test" { "other" } else { "test" };
        run_client_with_app_id(stream, app_id, initial_app_id, text_state, ready)
    }

    fn run_client_with_app_id(
        stream: UnixStream,
        app_id: &str,
        initial_app_id: &str,
        text_state: ClientTextState,
        ready: &crate::harness::Notifier<()>,
    ) -> App {
        run_client_with_parent(stream, app_id, initial_app_id, text_state, ready, None)
    }

    fn run_client_with_parent(
        stream: UnixStream,
        app_id: &str,
        initial_app_id: &str,
        text_state: ClientTextState,
        ready: &crate::harness::Notifier<()>,
        parent_app_id: Option<&str>,
    ) -> App {
        run_client_with_title(
            stream,
            app_id,
            initial_app_id,
            text_state,
            ready,
            parent_app_id,
            "Synthetic-window-title-1234567890",
        )
    }

    fn run_client_with_title(
        stream: UnixStream,
        app_id: &str,
        initial_app_id: &str,
        text_state: ClientTextState,
        ready: &crate::harness::Notifier<()>,
        parent_app_id: Option<&str>,
        title: &str,
    ) -> App {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
        let _keyboard = seat.get_keyboard(&handle, ());
        let manager: ZwpTextInputManagerV3 = globals.bind(&handle, 1..=1, ()).unwrap();
        let text_input = (!matches!(text_state, ClientTextState::Absent))
            .then(|| manager.get_text_input(&seat, &handle, ()));
        let parent = parent_app_id.map(|parent_id| {
            let surface = compositor.create_surface(&handle, ());
            let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
            let toplevel = xdg_surface.get_toplevel(&handle, ());
            toplevel.set_title("Test window".into());
            toplevel.set_app_id(parent_id.into());
            surface.commit();
            (surface, xdg_surface, toplevel)
        });
        let surface = compositor.create_surface(&handle, ());
        let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg_surface.get_toplevel(&handle, ());
        if let Some((_, _, parent)) = &parent {
            toplevel.set_parent(Some(parent));
        }
        toplevel.set_title(title.into());
        toplevel.set_app_id(initial_app_id.into());
        surface.commit();
        let mut app = text_state.app();
        let _initial_dispatch = queue.roundtrip(&mut app).unwrap();
        toplevel.set_app_id(app_id.into());
        let _focus_dispatch = queue.roundtrip(&mut app).unwrap();
        let _enabled_dispatch = queue.roundtrip(&mut app).unwrap();
        if matches!(text_state, ClientTextState::Disabled) {
            text_input.as_ref().unwrap().disable();
            text_input.as_ref().unwrap().commit();
            let _disabled_dispatch = queue.roundtrip(&mut app).unwrap();
        }
        if matches!(text_state, ClientTextState::FocusChanged) {
            app.suppress_enable = true;
            let next_surface = compositor.create_surface(&handle, ());
            let next_xdg_surface = wm_base.get_xdg_surface(&next_surface, &handle, ());
            let next_toplevel = next_xdg_surface.get_toplevel(&handle, ());
            next_toplevel.set_title("Test window".into());
            next_toplevel.set_app_id(app_id.into());
            next_surface.commit();
            let _changed_focus = queue.roundtrip(&mut app).unwrap();
        }
        ready.send(()).unwrap();
        while app.keys.len() < 2 && !app.close_requested {
            let _dispatched = queue.blocking_dispatch(&mut app).unwrap();
        }
        // Any further key the compositor sent arrives before this roundtrip completes.
        let _dispatched = queue.roundtrip(&mut app).unwrap();
        app
    }

    #[derive(Clone, Debug)]
    enum Command {
        Connect,
        Disconnect,
        Open,
        Close,
        Start,
        Crash,
        Hang(usize),
        Hold,
        Button,
        Text,
        Settle,
    }

    fn command() -> impl Strategy<Value = Command> {
        prop_oneof![
            Just(Command::Connect),
            Just(Command::Disconnect),
            Just(Command::Open),
            Just(Command::Close),
            Just(Command::Start),
            Just(Command::Crash),
            (1usize..4).prop_map(Command::Hang),
            Just(Command::Hold),
            Just(Command::Button),
            Just(Command::Text),
            Just(Command::Settle),
        ]
    }

    #[derive(Default)]
    struct ControllerReference {
        connected: bool,
        held: bool,
    }

    #[derive(Default)]
    struct Reference {
        controller: ControllerReference,
        windows: Vec<usize>,
        focus: Option<usize>,
        next_window: usize,
        taps: usize,
        misses: Vec<usize>,
        started: bool,
        backoff: Duration,
        /// The focused window as last announced to the plugin host, which only sees focus once started.
        plugin_focus: bool,
    }

    impl Reference {
        fn apply(&mut self, command: &Command) {
            match command {
                Command::Connect => self.controller.connected = true,
                Command::Disconnect => {
                    self.controller.connected = false;
                    self.controller.held = false;
                }
                Command::Open => {
                    self.windows.push(self.next_window);
                    self.focus = Some(self.next_window);
                    self.plugin_focus |= self.started;
                    self.next_window = self.next_window.saturating_add(1);
                }
                Command::Close => {
                    if let Some(closed) = self.windows.pop()
                        && self.focus == Some(closed)
                    {
                        // Closing the focused window hands focus to the most recently mapped one.
                        self.focus = self.windows.last().copied();
                        if self.started {
                            self.plugin_focus = self.focus.is_some();
                        }
                    }
                }
                Command::Button if self.controller.connected => {
                    self.taps = self
                        .taps
                        .saturating_add(usize::from(!self.controller.held && self.focus.is_some()));
                    self.controller.held = false;
                }
                Command::Hold if self.controller.connected && !self.controller.held => {
                    self.controller.held = true;
                    self.taps = self.taps.saturating_add(usize::from(self.focus.is_some()));
                }
                Command::Hang(batch) if self.focus.is_some() => self.taps = self.taps.saturating_add(*batch),
                Command::Text if self.focus.is_some() => {
                    self.taps = self.taps.saturating_add(1);
                }
                Command::Start => {
                    self.started = true;
                    if self.misses.is_empty() {
                        self.misses.push(0);
                    }
                    if self.backoff.is_zero() {
                        self.backoff = Duration::from_millis(100);
                    }
                }
                Command::Crash if self.started => {
                    if self.focus.is_some() {
                        self.taps = self.taps.saturating_add(1);
                    }
                }
                Command::Crash
                | Command::Hang(_)
                | Command::Hold
                | Command::Button
                | Command::Text
                | Command::Settle => {}
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]
        #[test]
        #[expect(clippy::disallowed_methods, reason = "test subprocess")]
        fn supervision_and_input_match_a_window_reference_model(
            commands in prop::collection::vec(command(), 1..20),
        ) {
            let directory = unresponsive_plugin("stalled");
            let mut display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            compositor.set_contexts(vec![tehuti_protocol::parse_context("app_id = 'test'\n[buttons.east]\nkey = 'enter'\n[speech]\nconfirm = { key = 'enter' }").unwrap()]);
            let mut event_loop = smithay::reexports::calloop::EventLoop::try_new().unwrap();
            let (server, client) = UnixStream::pair().unwrap();
            let _client = display.handle().insert_client(server, Arc::new(ClientState::default())).unwrap();
            let mut harness = crate::harness::Harness::new();
            let (send, receive) = mpsc::channel::<Command>();
            let (reports, snapshots) = mpsc::channel();
            let client = thread::spawn(move || {
                let connection = Connection::from_socket(client).unwrap();
                let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
                let handle = queue.handle();
                let wayland: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
                let shell: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
                let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
                let _keyboard = seat.get_keyboard(&handle, ());
                let mut app = App::default();
                let mut windows = Vec::new();
                let mut ids = Vec::new();
                for command in receive {
                    match command {
                        Command::Open => {
                            let surface = wayland.create_surface(&handle, ());
                            ids.push(wayland_client::Proxy::id(&surface));
                            let xdg = shell.get_xdg_surface(&surface, &handle, ());
                            let toplevel = xdg.get_toplevel(&handle, ());
                            toplevel.set_title("Test window".into());
                            toplevel.set_app_id("test".into());
                            surface.commit();
                            windows.push((surface, xdg, toplevel));
                        }
                        Command::Close => {
                            if let Some((surface, xdg, toplevel)) = windows.pop() {
                                toplevel.destroy();
                                xdg.destroy();
                                surface.destroy();
                            }
                        }
                        Command::Connect | Command::Disconnect | Command::Start | Command::Crash | Command::Hang(_) | Command::Hold | Command::Button | Command::Text | Command::Settle => {}
                    }
                    let _roundtrip = queue.roundtrip(&mut app).unwrap();
                    let focus = app.focused.as_ref().and_then(|surface_id| ids.iter().position(|candidate| candidate == surface_id));
                    reports.send((windows.len(), focus, app.keys.clone())).unwrap();
                }
            });
            let mut model = Reference::default();
            let mut pad = None;
            let mut installed = false;
            let mut session = 0_u64;
            let commands = [Command::Connect, Command::Open, Command::Hold, Command::Disconnect, Command::Start, Command::Open, Command::Hang(3), Command::Hang(2), Command::Hang(1)]
                .into_iter().chain(commands).chain([Command::Disconnect]);
            for command in commands {
                let requests = if model.started && model.plugin_focus && model.focus.is_some() {
                    match command {
                        Command::Hang(batch) => batch,
                        Command::Button if model.controller.connected => 1,
                        Command::Disconnect if model.controller.held => 1,
                        Command::Connect | Command::Disconnect | Command::Open | Command::Close | Command::Start | Command::Crash | Command::Hold | Command::Button | Command::Text | Command::Settle => 0,
                    }
                } else { 0 };
                model.apply(&command);
                match &command {
                    Command::Connect => {
                        compositor.controller_input(tehuti_core::controller::Input::Reconnected);
                        pad = Some(SyntheticPad::default());
                    },
                    Command::Disconnect => {
                        if let Some(mut source) = pad.take() {
                            tehuti::input::InputSource::release(&mut source).unwrap();
                            prop_assert!(source.is_released());
                        }
                        compositor.controller_input(tehuti_core::controller::Input::Disconnected);
                        compositor.speech_input(tehuti_core::speech::SpeechInput::Disconnected);
                    }
                    Command::Start if !installed => {
                        compositor.set_plugins(tehuti::plugins::install(&event_loop, directory.path(), |state| state).unwrap());
                        installed = true;
                        crate::harness::pump_until(&mut event_loop, &mut compositor, |compositor| compositor.initialized_plugins() != 0);
                    }
                    Command::Crash if installed => {
                        compositor.handle(&Event::Button {
                            name: ButtonName::East, state: ButtonState::Pressed,
                        });
                        let pid = std::fs::read_to_string(directory.path().join("pid")).unwrap();
                        let status = std::process::Command::new("kill").arg(pid.trim()).status().unwrap();
                        prop_assert!(status.success());
                        let pressed = compositor.pending_plugin_decisions();
                        crate::harness::pump_until(&mut event_loop, &mut compositor, |compositor| {
                            compositor.handle(&Event::Tick { elapsed: Duration::ZERO });
                            compositor.initialized_plugins() == 0
                        });
                        prop_assert_eq!(compositor.pending_plugin_decisions(), 0, "crash releases pending fallbacks");
                        prop_assert_eq!(pressed, usize::from(model.plugin_focus && model.focus.is_some()), "a focused press awaits the plugin");
                        // The plugin supervisor keeps real time, so the backoff is waited out for real.
                        let failed = crate::harness::Stopwatch::start();
                        crate::harness::pump_until(&mut event_loop, &mut compositor, |compositor| compositor.initialized_plugins() != 0);
                        prop_assert!(failed.elapsed() >= model.backoff.saturating_sub(Duration::from_millis(20)), "restart respects model backoff");
                        prop_assert_ne!(std::fs::read_to_string(directory.path().join("pid")).unwrap(), pid);
                        model.misses.fill(0);
                        model.backoff = model.backoff.saturating_mul(2).min(Duration::from_secs(30));
                    }
                    Command::Hang(batch) => {
                        for _ in 0..*batch {
                            compositor.handle(&Event::Button { name: ButtonName::East, state: ButtonState::Pressed });
                        }
                    }
                    Command::Hold => {
                        // Guide holds open a modal menu; this model tracks plugin delivery outside it.
                        if let Some(source) = &mut pad {
                            source.push(Event::Button {
                                name: ButtonName::South, state: ButtonState::Pressed,
                            });
                            route(&mut compositor, source).unwrap();
                        }
                    }
                    Command::Button => {
                        if let Some(source) = &mut pad {
                            for state in [ButtonState::Pressed, ButtonState::Released] {
                                source.push(Event::Button { name: ButtonName::South, state });
                            }
                            source.push(Event::Button { name: ButtonName::Guide, state: ButtonState::Released });
                            route(&mut compositor, source).unwrap();
                        }
                    }
                    Command::Text => {
                        use tehuti_core::speech::SpeechInput;
                        let pending = compositor.pending_plugin_decisions();
                        compositor.speech_input(SpeechInput::Available);
                        compositor.speech_input(SpeechInput::Press);
                        compositor.handle(&Event::Tick {
                            elapsed: Duration::from_millis(300),
                        });
                        compositor.speech_input(SpeechInput::Release);
                        compositor.speech_input(SpeechInput::Transcript {
                            session, text: tehuti_protocol::Text::new("confirm".into()).unwrap(),
                        });
                        compositor.speech_input(SpeechInput::Transcript {
                            session, text: tehuti_protocol::Text::new("confirm".into()).unwrap(),
                        });
                        session = session.saturating_add(1);
                        prop_assert_eq!(compositor.pending_plugin_decisions(), pending, "sidecar text issues no plugin request");
                    }
                    Command::Open | Command::Close | Command::Start | Command::Crash | Command::Settle => {}
                }
                prop_assert_eq!(compositor.initialized_plugins(), usize::from(model.started));
                prop_assert_eq!(compositor.pending_plugin_decisions(), requests, "requests remain pending before expiry");
                if requests > 0 {
                    let pid = std::fs::read_to_string(directory.path().join("pid")).unwrap();
                    crate::harness::pump_for(&mut event_loop, &mut compositor, tehuti_core::plugin::BUTTON_BUDGET.saturating_add(Duration::from_millis(10)), |_| {});
                    model.misses[0] = model.misses[0].saturating_add(requests);
                    compositor.handle(&Event::Tick { elapsed: tehuti_core::plugin::BUTTON_BUDGET.saturating_add(Duration::from_millis(10)) });
                    prop_assert_eq!(compositor.pending_plugin_decisions(), 0, "every decision settles");
                    if model.misses[0] >= 3 {
                        prop_assert_eq!(compositor.initialized_plugins(), 0, "three missed decisions stop the plugin");
                        crate::harness::pump_for(&mut event_loop, &mut compositor, model.backoff.saturating_sub(Duration::from_millis(20)), |compositor| {
                            assert_eq!(compositor.initialized_plugins(), 0, "restart waits for backoff");
                        });
                        crate::harness::pump_until(&mut event_loop, &mut compositor, |compositor| compositor.initialized_plugins() != 0);
                        prop_assert_ne!(std::fs::read_to_string(directory.path().join("pid")).unwrap(), pid);
                        model.misses[0] = 0;
                        model.backoff = model.backoff.saturating_mul(2).min(Duration::from_secs(30));
                    } else {
                        prop_assert_eq!(compositor.initialized_plugins(), 1, "fewer than three missed decisions keep the plugin alive");
                        prop_assert_eq!(std::fs::read_to_string(directory.path().join("pid")).unwrap(), pid);
                    }
                }
                if !model.controller.held {
                    compositor.handle(&Event::Tick { elapsed: Duration::from_secs(3) });
                    prop_assert!(!compositor.quit_requested(), "disconnect drains held Guide before its quit deadline");
                }
                send.send(command).unwrap();
                // The client replies on a plain channel and plugin timers fire without socket
                // traffic, so the harness waits in short bounded polls.
                let mut snapshot = None;
                harness.serve_polled(&mut display, &mut compositor, |compositor| {
                    event_loop.dispatch(Duration::ZERO, compositor).unwrap();
                    snapshot = snapshots.try_recv().ok();
                    snapshot.is_some()
                });
                let snapshot = snapshot.unwrap();
                prop_assert_eq!((snapshot.0, snapshot.1, snapshot.2.len()), (model.windows.len(), model.focus, model.taps.saturating_mul(2)));
                let mut held_keys = std::collections::HashSet::new();
                for (key, state) in snapshot.2 {
                    match state {
                        KeyState::Pressed => prop_assert!(held_keys.insert(key), "duplicate press"),
                        KeyState::Released => prop_assert!(held_keys.remove(&key), "release without press"),
                        KeyState::Repeated | _ => prop_assert!(false, "unexpected key state"),
                    }
                }
                prop_assert!(held_keys.is_empty(), "every forwarded press has exactly one release");
                prop_assert!(model.focus.is_none_or(|focus| model.windows.contains(&focus)));
            }
            drop(send);
            client.join().unwrap();
        }
    }

    #[test]
    fn notices_preserve_focus_and_close_transfers_it_to_the_remaining_client() {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![tehuti_protocol::parse_context(
            "app_id = 'test'\n[buttons]\n[speech]\nnotice = { notify = 'Ready' }\nunknown = { launch = 'tehuti-missing-entry-9.desktop' }\nclose = { close = 'focused' }"
        ).unwrap()]);
        let mut harness = crate::harness::Harness::new();
        let first = start_action_client(&mut harness, &mut display, &mut compositor);
        let second = start_action_client(&mut harness, &mut display, &mut compositor);
        for (phrase, notice) in [("notice", "Ready"), ("unknown", "APPLICATION UNAVAILABLE")] {
            compositor.handle(&Event::Speech {
                text: tehuti_protocol::Text::new(phrase.into()).unwrap(),
            });
            assert_eq!(compositor.visible_notice_text().as_deref(), Some(notice));
        }
        close_and_wait(&mut harness, &mut display, &mut compositor);
        compositor.handle(&Event::Button {
            name: ButtonName::South,
            state: ButtonState::Pressed,
        });
        harness.serve_until_ended(&mut display, &mut compositor, &[&first, &second]);
        let closed = second.join();
        assert!(closed.close_requested, "the focused client received close");
        assert!(closed.keys.is_empty(), "the closed client received no later key");
        let remaining = first.join();
        assert!(!remaining.close_requested, "the remaining client stayed open");
        assert_eq!(
            remaining.keys,
            vec![(KEY_ENTER, KeyState::Pressed), (KEY_ENTER, KeyState::Released)]
        );
    }

    /// Visible windows sit where the active workspace's tiles say, inside the border,
    /// to within the rounding to whole logical pixels.
    #[expect(clippy::float_arithmetic, reason = "layout geometry is in f64 logical pixels")]
    fn assert_geometry_matches_snapshot(compositor: &Compositor) {
        let snapshot = compositor.layout_snapshot();
        let mut expected: Vec<[f64; 4]> = snapshot
            .outputs
            .iter()
            .flat_map(|output| {
                output.workspaces[output.active_workspace]
                    .columns
                    .iter()
                    .flat_map(move |column| {
                        column.tiles.iter().map(move |tile| {
                            [
                                tile.tile.x + output.border,
                                tile.tile.y + output.border,
                                (-2.0_f64).mul_add(output.border, tile.tile.width),
                                (-2.0_f64).mul_add(output.border, tile.tile.height),
                            ]
                        })
                    })
            })
            .collect();
        let mut actual: Vec<[f64; 4]> = compositor
            .space
            .elements()
            .filter_map(|window| compositor.space.element_geometry(window))
            .map(|rect| [rect.loc.x, rect.loc.y, rect.size.w, rect.size.h].map(f64::from))
            .collect();
        expected.sort_by(|left, right| left.partial_cmp(right).unwrap());
        actual.sort_by(|left, right| left.partial_cmp(right).unwrap());
        assert_eq!(actual.len(), expected.len(), "{actual:?} != {expected:?}");
        for (placed, tile) in actual.iter().zip(&expected) {
            assert!(
                placed
                    .iter()
                    .zip(tile)
                    .all(|(placed, tile)| (placed - tile).abs() <= 1.0),
                "{actual:?} != {expected:?}"
            );
        }
    }

    fn focused_column(compositor: &Compositor) -> (Option<usize>, Option<tehuti_core::layout::WindowId>) {
        let snapshot = compositor.layout_snapshot();
        let output = &snapshot.outputs[0];
        let workspace = &output.workspaces[output.active_workspace];
        (workspace.focused_column, snapshot.focused_window)
    }

    #[test]
    fn windows_open_fullscreen_only_when_their_context_requests_it() {
        for (context_id, setting, expected) in [
            ("other", "open_fullscreen = true", true),
            ("other", "open_fullscreen = false", false),
            ("other", "", false),
            ("unmatched", "open_fullscreen = true", false),
            ("*", "open_fullscreen = true", false),
        ] {
            let mut display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            compositor.set_contexts(vec![
                tehuti_protocol::parse_context(&format!(
                    "app_id = '{context_id}'\nbuttons = {{}}\n[window]\n{setting}"
                ))
                .unwrap(),
            ]);
            let mut harness = crate::harness::Harness::new();
            let client = start_action_client(&mut harness, &mut display, &mut compositor);
            let snapshot = compositor.layout_snapshot();
            let output = &snapshot.outputs[0];
            let tile = &output.workspaces[output.active_workspace].columns[0].tiles[0];
            assert_eq!(tile.fullscreen_requested, expected, "{context_id}: {setting}");
            if expected {
                assert_eq!(tile.requested_client.width, output.geometry.usable.width);
            }
            compositor.handle(&Event::Button {
                name: ButtonName::South,
                state: ButtonState::Pressed,
            });
            harness.serve_until_ended(&mut display, &mut compositor, &[&client]);
            let app = client.join();
            assert_eq!(app.window_configures[0].2, expected);
            if expected {
                assert!(app.window_configures[0].0 > 0);
                assert!(app.window_configures[0].1 > 0);
            }
        }
    }

    #[test]
    fn layout_actions_place_windows_as_the_layout_model_does() {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(
                "app_id = 'test'\n[buttons]\neast = { layout = 'move-column-left' }\n[speech]\n\
             'focus left' = { layout = 'focus-column-left' }\nclose = { close = 'focused' }",
            )
            .unwrap(),
        ]);
        let mut harness = crate::harness::Harness::new();
        let clients: Vec<_> = (0..3)
            .map(|_| {
                let client = start_action_client(&mut harness, &mut display, &mut compositor);
                assert_geometry_matches_snapshot(&compositor);
                client
            })
            .collect();
        let (column, window) = focused_column(&compositor);
        assert_eq!(column, Some(2), "each new window opens a column right of focus");
        compositor.handle(&Event::Speech {
            text: tehuti_protocol::Text::new("focus left".into()).unwrap(),
        });
        let (left, moved) = focused_column(&compositor);
        assert_eq!(left, Some(1));
        assert_ne!(moved, window);
        assert_geometry_matches_snapshot(&compositor);
        compositor.handle(&Event::Button {
            name: ButtonName::East,
            state: ButtonState::Pressed,
        });
        assert_eq!(
            focused_column(&compositor),
            (Some(0), moved),
            "the focused column moved with its window"
        );
        let _moved = display.dispatch_clients(&mut compositor).unwrap();
        display.flush_clients().unwrap();
        assert_geometry_matches_snapshot(&compositor);
        for _ in 0..3 {
            close_and_wait(&mut harness, &mut display, &mut compositor);
            assert_geometry_matches_snapshot(&compositor);
        }
        harness.serve_until_ended(&mut display, &mut compositor, &clients.iter().collect::<Vec<_>>());
        let snapshot = compositor.layout_snapshot();
        assert!(
            snapshot.focused_window.is_none(),
            "unmapped windows leave the layout"
        );
        assert_geometry_matches_snapshot(&compositor);
    }

    /// Plays Guide with `button`, or a lone Guide tap, on the pad or as Meta with the matching arrow on the keyboard.
    fn play_chord(compositor: &mut Compositor, keyboard: bool, button: Option<ButtonName>) {
        use smithay::input::keyboard::Keycode;
        if keyboard {
            let meta = Keycode::new(125 + 8);
            compositor.host_key(meta, true);
            if let Some(button) = button {
                let arrows = [
                    (ButtonName::DpadUp, 103 + 8),
                    (ButtonName::DpadDown, 108 + 8),
                    (ButtonName::DpadLeft, 105 + 8),
                    (ButtonName::DpadRight, 106 + 8),
                ];
                let (_, code) = arrows.into_iter().find(|(name, _)| *name == button).unwrap();
                let arrow = Keycode::new(code);
                compositor.host_key(arrow, true);
                compositor.host_key(arrow, false);
            }
            compositor.host_key(meta, false);
            return;
        }
        let press = |name| Event::Button {
            name,
            state: ButtonState::Pressed,
        };
        let release = |name| Event::Button {
            name,
            state: ButtonState::Released,
        };
        compositor.handle(&press(ButtonName::Guide));
        if let Some(button) = button {
            compositor.handle(&press(button));
            compositor.handle(&release(button));
        }
        compositor.handle(&release(ButtonName::Guide));
    }

    /// Plays chords (`None` is a Guide tap) and records the active workspace, its focused column and how many columns
    /// the second workspace holds after each one.
    fn play_window_chords(
        keyboard: bool,
        chords: &[Option<ButtonName>],
    ) -> Vec<(usize, Option<usize>, usize)> {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(
                "app_id = 'test'\n[buttons]\n[speech]\nclose = { close = 'focused' }",
            )
            .unwrap(),
        ]);
        let mut harness = crate::harness::Harness::new();
        let clients: Vec<_> = (0..2)
            .map(|_| start_action_client(&mut harness, &mut display, &mut compositor))
            .collect();
        let mut trace = Vec::new();
        for chord in chords {
            play_chord(&mut compositor, keyboard, *chord);
            let snapshot = compositor.layout_snapshot();
            let window_workspace = snapshot.outputs[0].workspaces[1].columns.len();
            trace.push((
                snapshot.outputs[0].active_workspace,
                focused_column(&compositor).0,
                window_workspace,
            ));
        }
        for _ in 0..2 {
            close_and_wait(&mut harness, &mut display, &mut compositor);
        }
        harness.serve_until_ended(&mut display, &mut compositor, &clients.iter().collect::<Vec<_>>());
        trace
    }

    #[test]
    fn guide_dpad_and_meta_arrows_manage_windows_alike_at_both_levels() {
        let (upward, downward, leftward, rightward, tap) = (
            Some(ButtonName::DpadUp),
            Some(ButtonName::DpadDown),
            Some(ButtonName::DpadLeft),
            Some(ButtonName::DpadRight),
            None,
        );
        let chords = [
            leftward, rightward, leftward, downward, upward, tap, rightward, downward, upward, tap, downward,
            upward,
        ];
        let pad = play_window_chords(false, &chords);
        assert_eq!(
            pad,
            play_window_chords(true, &chords),
            "Meta+arrows are Guide+d-pad"
        );
        assert_eq!(
            pad,
            vec![
                (0, Some(0), 0),
                (0, Some(1), 0),
                (0, Some(0), 0),
                (1, None, 0),
                (0, Some(0), 0),
                (0, Some(0), 0),
                (0, Some(1), 0),
                (1, Some(0), 1),
                (0, Some(1), 0),
                (0, Some(1), 0),
                (1, None, 0),
                (0, Some(1), 0),
            ],
            "app level focuses and returns to the last focused window; columns level moves it and focus follows"
        );
    }

    fn close_and_wait(
        harness: &mut crate::harness::Harness,
        display: &mut Display<Compositor>,
        compositor: &mut Compositor,
    ) {
        let before = compositor.layout_snapshot().focused_window.unwrap();
        compositor.handle(&Event::Speech {
            text: tehuti_protocol::Text::new("close".into()).unwrap(),
        });
        assert_eq!(compositor.layout_snapshot().focused_window, Some(before));
        harness.serve_turns(display, compositor, |state| {
            state.layout_snapshot().focused_window != Some(before)
        });
    }

    fn start_action_client(
        harness: &mut crate::harness::Harness,
        display: &mut Display<Compositor>,
        compositor: &mut Compositor,
    ) -> crate::harness::Client<App> {
        let (server, client) = UnixStream::pair().unwrap();
        let _inserted = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (sender, receiver) = harness.channel();
        let worker = harness.client(move || run_client(client, "test", ClientTextState::Absent, &sender));
        harness.serve_until(display, compositor, || receiver.try_recv().is_ok());
        worker
    }

    fn run_committing_windows(
        client: UnixStream,
        receive: &mpsc::Receiver<(usize, bool)>,
        done: &crate::harness::Notifier<()>,
    ) {
        use std::os::fd::AsFd;
        use wayland_client::protocol::wl_shm::{Format, WlShm};

        let connection = Connection::from_socket(client).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
        let file = tempfile::tempfile().unwrap();
        file.set_len(640 * 480 * 4).unwrap();
        let pool = shm.create_pool(file.as_fd(), 640 * 480 * 4, &handle, ());
        let buffer = pool.create_buffer(0, 640, 480, 640 * 4, Format::Argb8888, &handle, ());
        let mut app = App::default();
        let windows: Vec<_> = (0..2)
            .map(|_| {
                let surface = compositor.create_surface(&handle, ());
                let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
                let toplevel = xdg.get_toplevel(&handle, ());
                toplevel.set_title("Test window".into());
                toplevel.set_app_id("test".into());
                surface.commit();
                let _configured = queue.roundtrip(&mut app).unwrap();
                surface.attach(Some(&buffer), 0, 0);
                surface.commit();
                let _mapped = queue.roundtrip(&mut app).unwrap();
                (surface, xdg, toplevel)
            })
            .collect();
        done.send(()).unwrap();
        while let Ok((index, geometry)) = receive.recv() {
            let (surface, xdg, _) = &windows[index];
            if geometry {
                xdg.set_window_geometry(0, 0, 320, 240);
            }
            surface.commit();
            let _committed = queue.roundtrip(&mut app).unwrap();
            done.send(()).unwrap();
        }
    }

    #[test]
    fn save_this_as_records_the_focused_window_and_keeps_live_routes() {
        let directory = tempfile::tempdir().unwrap();
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.configure_destinations(tehuti::destinations::Paths {
            config: directory.path().into(),
            projects: directory.path().join("projects"),
            data: Vec::new(),
        });
        let (server, client) = UnixStream::pair().unwrap();
        let _inserted = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (commands, receive) = mpsc::channel::<(usize, bool)>();
        let mut harness = crate::harness::Harness::new();
        let (done, completed) = harness.channel();
        let worker = harness.client(move || run_committing_windows(client, &receive, &done));
        harness.serve_until(&mut display, &mut compositor, || completed.try_recv().is_ok());
        assert!(
            compositor
                .destinations()
                .entries()
                .iter()
                .any(|entry| entry.source == tehuti::destinations::Source::Window)
        );
        let mut pad = SyntheticPad::default();
        pad.push(Event::Speech {
            text: tehuti_protocol::Text::new("Save this as Library.".into()).unwrap(),
        });
        route(&mut compositor, &mut pad).unwrap();
        assert_eq!(
            compositor.visible_notice_text().as_deref(),
            Some("DESTINATION SAVED")
        );
        compositor.reload_contexts(Ok(Vec::new()));
        let saved = compositor
            .destinations()
            .entries()
            .iter()
            .find(|entry| entry.name == "Library")
            .unwrap();
        assert_eq!(
            saved.routes[0].steps[0].target,
            tehuti::destinations::Target::Application("test".into())
        );
        drop(commands);
        worker.join();
    }

    #[test]
    fn window_commits_preserve_held_push_to_talk() {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let (server, client) = UnixStream::pair().unwrap();
        let _inserted = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (commands, receive) = mpsc::channel::<(usize, bool)>();
        let mut harness = crate::harness::Harness::new();
        let (done, completed) = harness.channel();
        let worker = harness.client(move || run_committing_windows(client, &receive, &done));
        let mut pump = |server_display: &mut Display<Compositor>, state: &mut Compositor| {
            harness.serve_until(server_display, state, || completed.try_recv().is_ok());
        };
        pump(&mut display, &mut compositor);
        compositor.speech_input(tehuti_core::speech::SpeechInput::Available);
        let mut pad = SyntheticPad::default();
        pad.push(Event::Button {
            name: ButtonName::Record,
            state: ButtonState::Pressed,
        });
        route(&mut compositor, &mut pad).unwrap();
        assert!(
            compositor
                .voice_bar()
                .segments()
                .iter()
                .any(|segment| segment.text == "Listening…")
        );
        for index in [1, 0] {
            for geometry in [false, true] {
                commands.send((index, geometry)).unwrap();
                pump(&mut display, &mut compositor);
                assert!(
                    compositor
                        .voice_bar()
                        .segments()
                        .iter()
                        .any(|segment| segment.text == "Listening…"),
                    "window {index} commit cancelled held push-to-talk (geometry={geometry})"
                );
            }
        }
        drop(commands);
        worker.join();
    }

    #[test]
    fn sidecar_transcript_reaches_client() {
        for passthrough in [false, true] {
            sidecar_transcript_in_context(passthrough);
        }
    }

    fn sidecar_transcript_in_context(passthrough: bool) {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(&format!("app_id = 'test'\n[buttons]\n[speech]\nconfirm = {{ key = 'tab' }}\n[pad]\npassthrough = {passthrough}"))
                .unwrap(),
        ]);
        let process = tehuti::speech::SpeechProcess::new(vec!["python3".into(), "-u".into(), "-c".into(),
            "import sys,json\nprint(json.dumps({'ready':True}),flush=True)\nfor line in sys.stdin:\n c=json.loads(line)\n if 'stop' in c and c['transcribe']: print(json.dumps({'session':c['stop'],'text':'confirm'}),flush=True)".into()]);
        compositor.set_speech(process);
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (ready_sender, ready_receiver) = harness.channel();
        let client =
            harness.client(move || run_client(client_end, "test", ClientTextState::Absent, &ready_sender));
        let mut ready = false;
        let mut spoken = false;
        let mut speech_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let mut pad = SyntheticPad::default();
        // The sidecar is a real subprocess whose output arrives through the event loop, so the
        // harness waits in short bounded polls instead of on a wake.
        harness.serve_polled(&mut display, &mut compositor, |compositor| {
            speech_loop.dispatch(Duration::ZERO, compositor).unwrap();
            ready |= ready_receiver.try_recv().is_ok();
            compositor.handle(&Event::Tick {
                elapsed: Duration::from_millis(10),
            });
            if ready && compositor.speech_ready() && !spoken {
                spoken = true;
                for state in [ButtonState::Pressed, ButtonState::Released] {
                    pad.push(Event::Button {
                        name: ButtonName::Record,
                        state,
                    });
                    pad.push(Event::Tick {
                        elapsed: Duration::from_millis(300),
                    });
                }
                route(compositor, &mut pad).unwrap();
            }
            client.has_ended()
        });
        assert_eq!(
            client.join().keys,
            vec![(15, KeyState::Pressed), (15, KeyState::Released)],
            "released speech executes focused mapping once"
        );
    }

    #[test]
    fn unmatched_speech_shows_no_speech_mapping_overlay() {
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.handle(&Event::Speech {
            text: tehuti_protocol::Text::new("unknown".into()).unwrap(),
        });
        assert!(
            compositor.speech_notice_visible(),
            "unmatched speech produces a visible notice"
        );
        assert_eq!(
            compositor.visible_notice_text().as_deref(),
            Some("NO SPEECH MAPPING")
        );
    }

    #[test]
    fn failed_transcription_shows_speech_failed_overlay() {
        use tehuti_core::speech::SpeechInput;
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.speech_input(SpeechInput::Available);
        compositor.speech_input(SpeechInput::Press);
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(300),
        });
        compositor.speech_input(SpeechInput::Release);
        compositor.speech_input(SpeechInput::Failed {
            session: 0,
            reason: tehuti_core::speech::SpeechFailure::Transcription,
        });
        assert_eq!(compositor.visible_notice_text().as_deref(), Some("SPEECH FAILED"));
    }

    #[test]
    fn silent_capture_shows_mic_silent_overlay() {
        use tehuti_core::speech::SpeechInput;
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.speech_input(SpeechInput::Available);
        compositor.speech_input(SpeechInput::Press);
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(300),
        });
        compositor.speech_input(SpeechInput::Release);
        compositor.speech_input(SpeechInput::Failed {
            session: 0,
            reason: tehuti_core::speech::SpeechFailure::Silent,
        });
        assert_eq!(compositor.visible_notice_text().as_deref(), Some("MIC SILENT"));
    }

    #[test]
    fn changing_to_an_unmatched_app_id_uses_global_and_fallback_routing() {
        check_routing("other", KEY_ENTER);
    }

    #[test]
    fn changing_to_a_matching_app_id_sends_tab_from_a_synthetic_pad() {
        check_routing("test", 15);
    }

    fn synthetic_button(name: ButtonName, state: ButtonState) -> Event {
        Event::Button { name, state }
    }

    #[test]
    fn synthetic_guide_taps_and_holds_route_in_every_mode() {
        for mode in 0..3 {
            let display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            let mut pad = SyntheticPad::default();
            if mode == 1 {
                for _ in 0..2 {
                    for state in [ButtonState::Pressed, ButtonState::Released] {
                        pad.push(synthetic_button(ButtonName::Select, state));
                    }
                }
            } else if mode == 2 {
                pad.push(Event::Speech {
                    text: tehuti_protocol::Text::new("keyboard".into()).unwrap(),
                });
            }
            route(&mut compositor, &mut pad).unwrap();
            assert_eq!(compositor.on_screen_keyboard().is_open(), mode == 2);
            for state in [ButtonState::Pressed, ButtonState::Released] {
                pad.push(synthetic_button(ButtonName::Guide, state));
            }
            route(&mut compositor, &mut pad).unwrap();
            let segments = compositor.voice_bar().segments();
            assert!(!segments.iter().any(|segment| segment.text == "Columns"));
            assert!(
                !compositor
                    .visible_notice_text()
                    .is_some_and(|text| text.contains("SYSTEM MENU"))
            );
            pad.push(synthetic_button(ButtonName::Guide, ButtonState::Pressed));
            pad.push(Event::Tick {
                elapsed: Duration::from_millis(500),
            });
            pad.push(synthetic_button(ButtonName::Guide, ButtonState::Released));
            route(&mut compositor, &mut pad).unwrap();
            assert!(
                compositor
                    .visible_notice_text()
                    .is_some_and(|text| text.contains("SYSTEM MENU"))
            );
            for state in [ButtonState::Pressed, ButtonState::Released] {
                pad.push(synthetic_button(ButtonName::Guide, state));
            }
            route(&mut compositor, &mut pad).unwrap();
            assert!(
                !compositor
                    .visible_notice_text()
                    .is_some_and(|text| text.contains("SYSTEM MENU"))
            );
            let after_menu = compositor.voice_bar().segments();
            assert!(!after_menu.iter().any(|segment| segment.text == "Columns"));
            assert_eq!(compositor.on_screen_keyboard().is_open(), mode == 2);
            assert!(!compositor.quit_requested());
        }
    }

    #[test]
    fn guide_hold_releases_the_synthetic_pad_and_exits_the_event_loop() {
        use smithay::reexports::calloop::EventLoop;
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut pad = SyntheticPad::default();
        pad.push(Event::Button {
            name: ButtonName::Guide,
            state: ButtonState::Pressed,
        });
        pad.push(Event::Button {
            name: ButtonName::Start,
            state: ButtonState::Pressed,
        });
        pad.push(Event::Tick {
            elapsed: Duration::from_millis(2999),
        });
        route(&mut compositor, &mut pad).unwrap();
        assert!(!compositor.quit_requested());
        assert!(!pad.is_released());

        let mut event_loop: EventLoop<()> = EventLoop::try_new().unwrap();
        let signal = event_loop.get_signal();
        pad.push(Event::Tick {
            elapsed: Duration::from_millis(1),
        });
        let mut iterations = 0;
        event_loop
            .run(Some(Duration::ZERO), &mut (), |()| {
                iterations += 1;
                assert_eq!(iterations, 1, "the quit action stops the loop");
                route(&mut compositor, &mut pad).unwrap();
                tehuti::input::finish_quit(&compositor, &mut pad, &signal).unwrap();
            })
            .unwrap();
        assert!(pad.is_released(), "the pad is released before the loop exits");
        assert!(compositor.quit_requested());
    }

    fn load_test_context(compositor: &mut Compositor, text: Option<&str>) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "tehuti-wayland-context-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("context.toml"),
            text.map_or_else(
                || "app_id = 'test'\n[buttons.east]\nkey = 'tab'".into(),
                |text| {
                    format!(
                        "app_id = 'test'\n[buttons.east]\ntext = {}",
                        toml::Value::String(text.into())
                    )
                },
            ),
        )
        .unwrap();
        compositor.set_contexts(tehuti::contexts::load(&directory));
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn trigger_layout_events(brake_gas: bool) -> SyntheticPad {
        use evdev::{AbsInfo, AbsoluteAxisCode as Axis, EventType, InputEvent};
        use tehuti::controller::DpadHat;

        let mut axes = if brake_gas {
            vec![
                (Axis::ABS_Z, AbsInfo::new(32768, 0, 65535, 0, 0, 0)),
                (Axis::ABS_RZ, AbsInfo::new(32768, 0, 65535, 0, 0, 0)),
                (Axis::ABS_BRAKE, AbsInfo::new(0, 0, 1023, 0, 0, 0)),
                (Axis::ABS_GAS, AbsInfo::new(0, 0, 1023, 0, 0, 0)),
            ]
        } else {
            vec![
                (Axis::ABS_Z, AbsInfo::new(-100, -100, 900, 0, 0, 0)),
                (Axis::ABS_RZ, AbsInfo::new(20, 20, 220, 0, 0, 0)),
            ]
        };
        // Capability order must not choose the trigger pair.
        if brake_gas {
            axes.reverse();
        }
        let mut translator = DpadHat::default();
        translator.set_trigger_axes(axes);
        let mut pad = SyntheticPad::default();
        if brake_gas {
            for axis in [Axis::ABS_Z, Axis::ABS_RZ] {
                for value in [32768, 65535, 0, 32768] {
                    assert_eq!(
                        translator
                            .translate(&InputEvent::new(EventType::ABSOLUTE.0, axis.0, value).destructure()),
                        []
                    );
                }
            }
        }
        let travels = if brake_gas {
            [(Axis::ABS_BRAKE, 0, 1023), (Axis::ABS_GAS, 0, 1023)]
        } else {
            [(Axis::ABS_Z, -100, 900), (Axis::ABS_RZ, 20, 220)]
        };
        for (axis, rest, pressed) in travels {
            for value in [rest, pressed, pressed, rest, rest] {
                for event in
                    translator.translate(&InputEvent::new(EventType::ABSOLUTE.0, axis.0, value).destructure())
                {
                    pad.push(event);
                }
            }
        }
        pad
    }

    #[test]
    fn trigger_axis_layouts_send_page_keys_to_the_context_client() {
        for brake_gas in [true, false] {
            let mut display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            compositor.set_contexts(vec![tehuti_protocol::parse_context(
                "app_id = 'test'\n[buttons]\nleft_trigger = { key = 'page_up' }\nright_trigger = { key = 'page_down' }",
            ).unwrap()]);
            let mut pad = trigger_layout_events(brake_gas);
            let (server, client) = UnixStream::pair().unwrap();
            let _client = display
                .handle()
                .insert_client(server, Arc::new(ClientState::default()))
                .unwrap();
            let mut harness = crate::harness::Harness::new();
            let (sender, receiver) = harness.channel();
            let client = harness.client(move || run_client(client, "test", ClientTextState::Absent, &sender));
            let mut sent = false;
            harness.serve_turns(&mut display, &mut compositor, |compositor| {
                if !sent && receiver.try_recv().is_ok() {
                    route(compositor, &mut pad).unwrap();
                    sent = true;
                }
                client.has_ended()
            });
            assert_eq!(
                client.join().keys,
                vec![
                    (104, KeyState::Pressed),
                    (104, KeyState::Released),
                    (109, KeyState::Pressed),
                    (109, KeyState::Released),
                ],
                "brake_gas={brake_gas}"
            );
        }
    }

    fn check_routing(app_id: &'static str, expected_key: u32) {
        let app = exchange(app_id, None);
        assert_eq!(
            app.keys,
            if expected_key == KEY_ENTER {
                vec![(KEY_ENTER, KeyState::Pressed), (KEY_ENTER, KeyState::Released)]
            } else {
                vec![
                    (expected_key, KeyState::Pressed),
                    (expected_key, KeyState::Released),
                    (KEY_ENTER, KeyState::Pressed),
                    (KEY_ENTER, KeyState::Released),
                ]
            }
        );
    }

    fn exchange(app_id: &'static str, text: Option<&str>) -> App {
        exchange_with_enablement(app_id, text, true)
    }

    fn exchange_with_enablement(app_id: &'static str, text: Option<&str>, enabled: bool) -> App {
        exchange_with_text_state(
            app_id,
            text,
            if enabled {
                ClientTextState::Enabled
            } else {
                ClientTextState::Disabled
            },
        )
    }

    #[derive(Clone, Copy)]
    enum ClientTextState {
        Surrounding(zwp_text_input_v3::ContentPurpose),
        Selected,
        ReversedSelection,
        UnicodeSurrounding,
        InvalidSurrounding,
        Purpose(zwp_text_input_v3::ContentPurpose),
        Multiline(zwp_text_input_v3::ContentPurpose),
        Enabled,
        Absent,
        Disabled,
        FocusChanged,
    }

    impl ClientTextState {
        fn app(self) -> App {
            App {
                surrounding: matches!(self, Self::Surrounding(_))
                    .then(|| ("hello world".into(), 5, 5))
                    .or_else(|| matches!(self, Self::UnicodeSurrounding).then(|| ("hé world".into(), 3, 3)))
                    .or_else(|| matches!(self, Self::ReversedSelection).then(|| ("hello world".into(), 0, 5)))
                    .or_else(|| matches!(self, Self::Selected).then(|| ("hello world".into(), 5, 0)))
                    .or_else(|| matches!(self, Self::InvalidSurrounding).then(|| ("é".into(), 1, 1))),
                multiline: matches!(self, Self::Multiline(_)),
                content_purpose: if let Self::Purpose(purpose)
                | Self::Surrounding(purpose)
                | Self::Multiline(purpose) = self
                {
                    Some(purpose)
                } else {
                    None
                },
                ..App::default()
            }
        }
    }

    fn exchange_with_text_state(
        app_id: &'static str,
        text: Option<&str>,
        text_state: ClientTextState,
    ) -> App {
        exchange_with_plugin(app_id, text, text_state, false)
    }

    #[test]
    fn documented_python_plugin_sends_tab_to_a_real_wayland_client() {
        let app = exchange_with_plugin("test", None, ClientTextState::Absent, true);
        assert_eq!(
            app.keys,
            vec![(15, KeyState::Pressed), (15, KeyState::Released)],
            "the child process remaps East through SyntheticPad and input::route"
        );
    }

    #[test]
    fn plugins_that_never_read_stall_or_flood_cannot_block_input_or_escape() {
        for mode in ["never_read", "stalled", "flood", "overlong_flood"] {
            let (sender, receiver) = crate::harness::silent_channel();
            let worker = thread::spawn(move || {
                exercise_unresponsive_plugin(mode);
                sender.send(()).unwrap();
            });
            receiver
                .recv_timeout(Duration::from_secs(12))
                .unwrap_or_else(|error| panic!("{mode} blocked compositor input or escape: {error}"));
            worker.join().unwrap();
        }
    }

    #[test]
    fn a_hanging_selected_plugin_releases_context_input_within_the_button_latency_budget() {
        check_hanging_plugin_deadline(false);
    }

    #[test]
    fn a_focus_notification_releases_overdue_plugin_fallback_once() {
        check_hanging_plugin_deadline(true);
    }

    fn check_hanging_plugin_deadline(change_focus: bool) {
        let directory = unresponsive_plugin("stalled");
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        load_test_context(&mut compositor, None);
        let mut event_loop = smithay::reexports::calloop::EventLoop::try_new().unwrap();
        compositor
            .set_plugins(tehuti::plugins::install(&event_loop, directory.path(), |state| state).unwrap());
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || run_client(client_end, "test", ClientTextState::Absent, &sender));
        wait_for_focused_plugin(
            &mut harness,
            &mut display,
            &mut compositor,
            &mut event_loop,
            &receiver,
        );
        // The plugin keeps its own real clock, so the settle time is real, spent in the event loop.
        crate::harness::pump_for(
            &mut event_loop,
            &mut compositor,
            Duration::from_millis(150),
            |_| {},
        );
        let started = crate::harness::Stopwatch::start();
        let mut pad = SyntheticPad::default();
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::East,
                state,
            });
        }
        route(&mut compositor, &mut pad).unwrap();
        if change_focus {
            change_focus_after_deadline(&mut event_loop, &mut compositor, &mut pad);
        }
        harness.serve_polled(&mut display, &mut compositor, |compositor| {
            assert!(
                started.elapsed() < tehuti_core::plugin::BUTTON_LATENCY_BUDGET,
                "selected hanging plugin exceeded the client delivery budget"
            );
            compositor.advance_time();
            event_loop.dispatch(Duration::ZERO, compositor).unwrap();
            client.has_ended()
        });
        let delivered = client.join();
        assert!(started.elapsed() < tehuti_core::plugin::BUTTON_LATENCY_BUDGET);
        assert!(started.elapsed() >= tehuti_core::plugin::BUTTON_BUDGET);
        let mut expected_keys = vec![(15, KeyState::Pressed), (15, KeyState::Released)];
        if change_focus {
            expected_keys.extend([(KEY_ENTER, KeyState::Pressed), (KEY_ENTER, KeyState::Released)]);
        }
        assert_eq!(delivered.keys, expected_keys);
    }

    fn change_focus_after_deadline(
        event_loop: &mut smithay::reexports::calloop::EventLoop<'static, Compositor>,
        compositor: &mut Compositor,
        pad: &mut SyntheticPad,
    ) {
        crate::harness::pump_for(event_loop, compositor, Duration::from_millis(150), |_| {});
        compositor.handle(&Event::Focus {
            app_id: Some("other".into()),
            title: String::new(),
        });
        pad.push(Event::Button {
            name: ButtonName::South,
            state: ButtonState::Pressed,
        });
        pad.push(Event::Button {
            name: ButtonName::South,
            state: ButtonState::Released,
        });
        route(compositor, pad).unwrap();
    }

    fn wait_for_focused_plugin(
        harness: &mut crate::harness::Harness,
        display: &mut Display<Compositor>,
        compositor: &mut Compositor,
        event_loop: &mut smithay::reexports::calloop::EventLoop<'static, Compositor>,
        receiver: &mpsc::Receiver<()>,
    ) {
        let mut focused = false;
        harness.serve_polled(display, compositor, |compositor| {
            event_loop.dispatch(Duration::ZERO, compositor).unwrap();
            focused |= receiver.try_recv().is_ok();
            focused && compositor.initialized_plugins() == 1
        });
    }

    fn unresponsive_plugin(mode: &str) -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let script = format!(
            r"#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path
Path(__file__).with_name('pid').write_text(str(os.getpid()))
if {mode:?} != 'never_read':
    request = json.loads(sys.stdin.readline())
    print(json.dumps({{'jsonrpc': '2.0', 'id': request['id'], 'result': {{'protocol_version': 0, 'encoding': 'json', 'events': ['button', 'focus']}}}}), flush=True)
Path(__file__).with_name('ready').touch()
if {mode:?} in ('never_read', 'stalled'):
    while True:
        time.sleep(60)
else:
    while not Path(__file__).with_name('flood').exists():
        time.sleep(0.001)
    line = b'x' * (70000 if {mode:?} == 'overlong_flood' else 100) + b'\n'
    while True:
        os.write(1, line)
"
        );
        let executable = directory.path().join("plugin.py");
        std::fs::write(&executable, script).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(directory.path().join("plugin.json"),
            r#"{"executable":"plugin.py","app_ids":["test"],"events":["button","focus"],"start":"always","permissions":[]}"#).unwrap();
        directory
    }

    fn exercise_unresponsive_plugin(mode: &str) {
        use smithay::reexports::calloop::EventLoop;
        let directory = unresponsive_plugin(mode);
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context("app_id = 'other'\n[buttons.east]\nkey = 'tab'").unwrap(),
            tehuti_protocol::parse_context("app_id = 'test'\n[buttons.east]\nkey = 'escape'").unwrap(),
        ]);
        let mut event_loop = EventLoop::try_new().unwrap();
        compositor
            .set_plugins(tehuti::plugins::install(&event_loop, directory.path(), |state| state).unwrap());
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (ready_sender, ready_receiver) = harness.channel();
        let client =
            harness.client(move || run_client(client_end, "test", ClientTextState::Absent, &ready_sender));
        let started = crate::harness::Stopwatch::start();
        let mut client_ready = false;
        // The plugin is a real subprocess that signals readiness through a file and the event
        // loop, so the harness waits in short bounded polls.
        harness.serve_polled(&mut display, &mut compositor, |compositor| {
            event_loop.dispatch(Duration::ZERO, compositor).unwrap();
            client_ready |= ready_receiver.try_recv().is_ok();
            client_ready
                && directory.path().join("ready").exists()
                && (mode == "never_read" || compositor.initialized_plugins() == 1)
        });

        std::fs::write(directory.path().join("flood"), "").unwrap();
        let mut pad = SyntheticPad::default();
        let delivery_started = overload_then_send_keys(mode, &mut compositor, &mut event_loop, &mut pad);
        harness.serve_polled(&mut display, &mut compositor, |compositor| {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "{mode} blocked key delivery"
            );
            event_loop.dispatch(Duration::ZERO, compositor).unwrap();
            client.has_ended()
        });
        let delivered = client.join();
        assert_unresponsive_delivery(&delivered, delivery_started.elapsed(), mode);
        assert_escape_deadline(mode, &mut compositor, &mut event_loop, &mut pad);
    }

    fn assert_unresponsive_delivery(delivered: &App, elapsed: Duration, mode: &str) {
        assert!(
            elapsed < tehuti_core::plugin::BUTTON_LATENCY_BUDGET,
            "client delivery took {elapsed:?}, exceeding the button latency budget during {mode}"
        );
        assert_eq!(
            delivered.keys,
            vec![
                (KEY_ENTER, KeyState::Pressed),
                (KEY_ENTER, KeyState::Released),
                (15, KeyState::Pressed),
                (15, KeyState::Released),
            ],
            "global and context layers receive input during {mode}"
        );
    }

    fn overload_then_send_keys(
        mode: &str,
        compositor: &mut Compositor,
        event_loop: &mut smithay::reexports::calloop::EventLoop<'static, Compositor>,
        pad: &mut SyntheticPad,
    ) -> crate::harness::Stopwatch {
        for _ in 0..2048 {
            pad.push(Event::Focus {
                app_id: Some("test".into()),
                title: "x".repeat(128),
            });
            if mode != "never_read" {
                pad.push(Event::Button {
                    name: ButtonName::East,
                    state: ButtonState::Released,
                });
            }
        }
        route(compositor, pad).unwrap();
        event_loop.dispatch(Duration::ZERO, compositor).unwrap();
        let delivery_started = crate::harness::Stopwatch::start();
        for name in [ButtonName::South, ButtonName::East] {
            if name == ButtonName::East {
                pad.push(Event::Focus {
                    app_id: Some("other".into()),
                    title: String::new(),
                });
            }
            for state in [ButtonState::Pressed, ButtonState::Released] {
                pad.push(Event::Button { name, state });
            }
        }
        route(compositor, pad).unwrap();
        delivery_started
    }

    fn assert_escape_deadline(
        mode: &str,
        compositor: &mut Compositor,
        event_loop: &mut smithay::reexports::calloop::EventLoop<'static, Compositor>,
        pad: &mut SyntheticPad,
    ) {
        pad.push(Event::Focus {
            app_id: Some("test".into()),
            title: String::new(),
        });
        pad.push(Event::Button {
            name: ButtonName::Guide,
            state: ButtonState::Pressed,
        });
        pad.push(Event::Button {
            name: ButtonName::Start,
            state: ButtonState::Pressed,
        });
        route(compositor, pad).unwrap();
        let mut escape_started = crate::harness::Stopwatch::start();
        let signal = event_loop.get_signal();
        event_loop
            .run(Some(Duration::from_millis(5)), compositor, |compositor| {
                assert!(
                    escape_started.elapsed() < Duration::from_secs(4),
                    "{mode} missed escape deadline"
                );
                pad.push(Event::Tick {
                    elapsed: escape_started.lap(),
                });
                route(compositor, pad).unwrap();
                tehuti::input::finish_quit(compositor, pad, &signal).unwrap();
            })
            .unwrap();
        assert!(compositor.quit_requested());
        assert!(pad.is_released());
        assert!(escape_started.elapsed() < Duration::from_secs(4));
    }

    fn exchange_with_plugin(
        app_id: &'static str,
        text: Option<&str>,
        text_state: ClientTextState,
        plugin: bool,
    ) -> App {
        exchange_with_plugin_directory(app_id, text, text_state, plugin, None)
    }

    fn exchange_with_plugin_directory(
        app_id: &'static str,
        text: Option<&str>,
        text_state: ClientTextState,
        plugin: bool,
        directory: Option<&std::path::Path>,
    ) -> App {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        if plugin {
            let default_directory =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins");
            compositor.set_plugins(
                tehuti::plugins::install(&event_loop, directory.unwrap_or(&default_directory), |state| {
                    state
                })
                .unwrap(),
            );
        }
        load_test_context(&mut compositor, text);
        if plugin {
            compositor.set_contexts(vec![
                tehuti_protocol::parse_context("app_id = 'test'\n[buttons.east]\nkey = 'escape'").unwrap(),
            ]);
        }
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (ready_sender, ready_receiver) = harness.channel();
        let client = harness.client(move || run_client(client_end, app_id, text_state, &ready_sender));

        let mut pad = SyntheticPad::default();
        for name in if plugin {
            vec![ButtonName::East]
        } else {
            vec![ButtonName::East, ButtonName::Start, ButtonName::South]
        } {
            pad.push(Event::Button {
                name,
                state: ButtonState::Pressed,
            });
            pad.push(Event::Button {
                name,
                state: ButtonState::Released,
            });
        }
        let mut pressed = false;
        let mut client_ready = false;
        // The plugin is a real subprocess that initializes through the event loop, so the harness
        // waits in short bounded polls instead of on a wake.
        harness.serve_polled(&mut display, &mut compositor, |compositor| {
            event_loop.dispatch(Duration::ZERO, compositor).unwrap();
            client_ready |= ready_receiver.try_recv().is_ok();
            if !pressed && client_ready && (!plugin || compositor.initialized_plugins() == 1) {
                route(compositor, &mut pad).unwrap();
                pressed = true;
            }
            client.has_ended()
        });

        client.join()
    }

    #[test]
    fn a_context_key_action_holds_the_key_for_the_tap_hold_time() {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let mut clock = crate::harness::FakeClock::install(&mut compositor);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context("app_id = 'test'\n[buttons.east]\nkey = 'escape'").unwrap(),
        ]);
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let worker = harness.client(move || run_client(client_end, "test", ClientTextState::Absent, &sender));
        let mut pad = SyntheticPad::default();
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(synthetic_button(ButtonName::East, state));
        }
        let mut sent = false;
        harness.serve_turns(&mut display, &mut compositor, |compositor| {
            if !sent && receiver.try_recv().is_ok() {
                sent = true;
                route(compositor, &mut pad).unwrap();
                clock.advance(compositor, tehuti_core::tap_hold::TAP_HOLD);
            }
            worker.has_ended()
        });
        let app = worker.join();
        assert_eq!(app.keys, vec![(1, KeyState::Pressed), (1, KeyState::Released)]);
        let held = app.key_times[1].saturating_sub(app.key_times[0]);
        assert!((40..100).contains(&held), "key was held for {held} ms");
    }

    fn exchange_shortcuts(
        context: tehuti_protocol::Context,
        buttons: &[ButtonName],
        phrases: &[&str],
    ) -> App {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![context]);
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let worker =
            harness.client(move || run_client(client_end, "firefox", ClientTextState::Absent, &sender));
        let mut sent = false;
        harness.serve_turns(&mut display, &mut compositor, |compositor| {
            if !sent && receiver.try_recv().is_ok() {
                sent = true;
                for &name in buttons {
                    for state in [ButtonState::Pressed, ButtonState::Released] {
                        compositor.handle(&Event::Button { name, state });
                    }
                }
                for &phrase in phrases {
                    compositor.handle(&Event::Speech {
                        text: tehuti_protocol::Text::new(phrase.into()).unwrap(),
                    });
                }
                compositor.handle(&Event::Button {
                    name: ButtonName::South,
                    state: ButtonState::Pressed,
                });
            }
            worker.has_ended()
        });
        worker.join()
    }

    fn neovim_input(input: Event) -> App {
        neovim_action(move |compositor| {
            if let Event::Speech { text } = input {
                use tehuti_core::speech::SpeechInput;
                compositor.speech_input(SpeechInput::Available);
                compositor.speech_input(SpeechInput::Press);
                compositor.handle(&Event::Tick {
                    elapsed: Duration::from_millis(300),
                });
                compositor.speech_input(SpeechInput::Release);
                compositor.speech_input(SpeechInput::Transcript { session: 0, text });
            } else {
                let mut pad = SyntheticPad::default();
                if let Event::Button { name, .. } = input {
                    pad.push(Event::Button {
                        name,
                        state: ButtonState::Pressed,
                    });
                    pad.push(Event::Button {
                        name,
                        state: ButtonState::Released,
                    });
                    if name == ButtonName::Select {
                        pad.push(Event::Tick {
                            elapsed: Duration::from_millis(301),
                        });
                    }
                }
                route(compositor, &mut pad).unwrap();
            }
        })
    }

    fn neovim_action(action: impl FnOnce(&mut Compositor)) -> App {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(include_str!("../../../examples/neovim/context.toml")).unwrap(),
        ]);
        let (server, client) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let worker = harness.client(move || {
            run_client_with_title(
                client,
                "foot",
                "foot",
                ClientTextState::Absent,
                &sender,
                None,
                "notes.md (~/docs) - Nvim",
            )
        });
        let mut action = Some(action);
        harness.serve_turns(&mut display, &mut compositor, |compositor| {
            if receiver.try_recv().is_ok() {
                action.take().unwrap()(compositor);
            }
            worker.has_ended()
        });
        worker.join()
    }

    #[test]
    fn neovim_save_phrase_returns_to_normal_mode_then_writes() {
        let app = neovim_input(Event::Speech {
            text: tehuti_protocol::Text::new("save".into()).unwrap(),
        });
        assert_eq!(app.keyboard_text, "\u{1b}:w\r");
        assert_eq!(app.keys.first(), Some(&(1, KeyState::Pressed)));
        assert_eq!(app.keys.last(), Some(&(28, KeyState::Released)));
        assert_eq!(app.modifiers, (0, 0, 0));
    }

    #[test]
    fn neovim_shoulder_cycles_buffers() {
        let app = neovim_input(Event::Button {
            name: ButtonName::RightBumper,
            state: ButtonState::Pressed,
        });
        assert_eq!(app.keyboard_text, "\u{1b}:bnext\r");
        assert_eq!(app.keys.first(), Some(&(1, KeyState::Pressed)));
        assert_eq!(app.keys.last(), Some(&(28, KeyState::Released)));
        assert_eq!(app.modifiers, (0, 0, 0));
    }

    #[test]
    fn neovim_destinations_return_to_normal_mode_before_their_commands() {
        for (phrase, expected) in [
            ("save and quit", "\u{1b}:wq\r"),
            ("find file", "\u{1b}:find "),
            ("go to line 40", "\u{1b}40G"),
            ("split right", "\u{1b}:rightbelow vsplit\r"),
            ("split below", "\u{1b}:belowright split\r"),
        ] {
            let app = neovim_input(Event::Speech {
                text: tehuti_protocol::Text::new(phrase.into()).unwrap(),
            });
            assert_eq!(app.keyboard_text, expected, "{phrase}");
            assert_eq!(app.modifiers, (0, 0, 0), "{phrase}");
        }
    }

    #[test]
    fn neovim_pad_steps_return_to_normal_mode_before_moving() {
        for (name, expected) in [
            (ButtonName::LeftBumper, "\u{1b}:bprevious\r"),
            (ButtonName::DpadUp, "\u{1b}\u{17}k"),
            (ButtonName::DpadDown, "\u{1b}\u{17}j"),
            (ButtonName::DpadLeft, "\u{1b}\u{17}h"),
            (ButtonName::DpadRight, "\u{1b}\u{17}l"),
            (ButtonName::South, "\u{1b}n"),
            (ButtonName::West, "\u{1b}N"),
            (ButtonName::East, "\u{1b}u"),
            (ButtonName::Select, "\u{1b}"),
        ] {
            let app = neovim_input(Event::Button {
                name,
                state: ButtonState::Pressed,
            });
            assert_eq!(app.keyboard_text, expected, "{name:?}");
            assert_eq!(app.modifiers, (0, 0, 0), "{name:?}");
        }
        for (y, expected) in [(-1000, "\u{1b}\u{19}"), (1000, "\u{1b}\u{5}")] {
            let app = neovim_action(|compositor| {
                compositor.sample_sticks(tehuti_core::dispatch::Sticks {
                    left: (0, 0),
                    right: (0, y),
                });
                compositor.handle(&Event::Tick {
                    elapsed: Duration::from_millis(10),
                });
                compositor.sample_sticks(tehuti_core::dispatch::Sticks::default());
            });
            assert_eq!(app.keyboard_text, expected);
            assert_eq!(app.modifiers, (0, 0, 0));
        }
    }

    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn run_shortcut_layout_variants() -> bool {
        if std::env::var_os("TEHUTI_SHORTCUT_LAYOUT_TEST").is_none() {
            for variant in ["", "dvorak"] {
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "synthetic_pad::firefox_shortcuts_hold_modifiers_during_keys_and_release_everything",
                        "--test-threads=1",
                    ])
                    .env("TEHUTI_SHORTCUT_LAYOUT_TEST", variant)
                    .env("XKB_DEFAULT_LAYOUT", "us")
                    .env("XKB_DEFAULT_VARIANT", variant)
                    .env(
                        "XKB_DEFAULT_OPTIONS",
                        if variant.is_empty() { "" } else { "ctrl:swapcaps" },
                    )
                    .status()
                    .unwrap();
                assert!(status.success(), "shortcut delivery failed for {variant}");
            }
            return true;
        }
        false
    }

    #[test]
    fn firefox_shortcuts_hold_modifiers_during_keys_and_release_everything() {
        if run_shortcut_layout_variants() {
            return;
        }
        let dvorak = std::env::var("TEHUTI_SHORTCUT_LAYOUT_TEST").unwrap() == "dvorak";
        let app = exchange_shortcuts(
            tehuti_protocol::parse_context(include_str!("../../../dist/contexts/firefox/context.toml"))
                .unwrap(),
            &[
                ButtonName::East,
                ButtonName::North,
                ButtonName::LeftBumper,
                ButtonName::RightBumper,
            ],
            &["new tab", "reload", "close tab"],
        );
        let targets: Vec<_> = app
            .key_modifiers
            .into_iter()
            .filter(|(key, _)| ![29, 42, 56, 58, 125].contains(key))
            .collect();
        assert_eq!(
            targets,
            vec![
                (105, 8),
                (if dvorak { 25 } else { 38 }, 4),
                (15, 5),
                (15, 4),
                (if dvorak { 37 } else { 20 }, 4),
                (63, 0),
                (if dvorak { 51 } else { 17 }, 4),
                (28, 0)
            ]
        );
        assert_eq!(app.modifiers, (0, 0, 0));
        let mut held = std::collections::HashSet::new();
        for (key, state) in app.keys {
            if state == KeyState::Pressed {
                assert!(held.insert(key));
            } else {
                assert!(held.remove(&key));
            }
        }
        assert!(held.is_empty());
    }

    #[test]
    fn ctrl_c_reaches_client_with_serialized_control_mask() {
        let context = tehuti_protocol::parse_context(
            "app_id = 'firefox'\n[buttons]\nnorth = { key = 'c', mods = ['ctrl'] }",
        )
        .unwrap();
        let app = exchange_shortcuts(context, &[ButtonName::North], &[]);
        let trace: Vec<_> = app
            .keyboard_trace
            .into_iter()
            .skip_while(|event| !matches!(event, Trace::Key(..)))
            .take_while(|event| *event != Trace::Key(28, KeyState::Pressed))
            .collect();
        assert_eq!(
            trace,
            vec![
                Trace::Key(29, KeyState::Pressed),
                Trace::Mods(1 << 2),
                Trace::Key(46, KeyState::Pressed),
                Trace::Key(46, KeyState::Released),
                Trace::Key(29, KeyState::Released),
                Trace::Mods(0),
            ]
        );
    }

    /// Moves the on-screen keyboard highlight to `key` with the D-pad, then presses South.
    fn select_osk_key(compositor: &mut Compositor, pad: &mut SyntheticPad, key: tehuti_core::keyboard::Key) {
        let (row, index) = compositor
            .on_screen_keyboard()
            .rows()
            .iter()
            .enumerate()
            .find_map(|(row, slots)| {
                slots
                    .iter()
                    .position(|slot| slot.key == key)
                    .map(|index| (row, index))
            })
            .unwrap();
        for (axis, target, forward, back) in [
            (0, row, ButtonName::DpadDown, ButtonName::DpadUp),
            (1, index, ButtonName::DpadRight, ButtonName::DpadLeft),
        ] {
            loop {
                let (current_row, current_index) = compositor.on_screen_keyboard().highlight();
                let current = if axis == 0 { current_row } else { current_index };
                let name = match current.cmp(&target) {
                    core::cmp::Ordering::Equal => break,
                    core::cmp::Ordering::Less => forward,
                    core::cmp::Ordering::Greater => back,
                };
                for state in [ButtonState::Pressed, ButtonState::Released] {
                    pad.push(Event::Button { name, state });
                }
                route(compositor, pad).unwrap();
            }
        }
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::South,
                state,
            });
        }
        route(compositor, pad).unwrap();
    }

    #[test]
    fn sticky_ctrl_then_c_from_the_on_screen_keyboard_presses_real_ctrl() {
        use tehuti_core::keyboard::{Key, Modifier};
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(
                "app_id = 'test'\n[buttons]\n[keyboard]\non_text_field = 'open'\nterminal = true",
            )
            .unwrap(),
        ]);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || {
            run_client_with_app_id(client_end, "test", "test", ClientTextState::Enabled, &sender)
        });
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let mut pad = SyntheticPad::default();
        compositor.handle(&Event::Speech {
            text: tehuti_protocol::Text::new("keyboard".into()).unwrap(),
        });
        assert!(compositor.on_screen_keyboard().is_open());
        assert!(compositor.on_screen_keyboard().terminal());
        for key in [Key::Modifier(Modifier::Control), Key::Char('c')] {
            select_osk_key(&mut compositor, &mut pad, key);
        }
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        let trace: Vec<_> = client
            .join()
            .keyboard_trace
            .into_iter()
            .skip_while(|event| !matches!(event, Trace::Key(..)))
            .collect();
        assert_eq!(
            trace,
            vec![
                Trace::Key(29, KeyState::Pressed),
                Trace::Mods(1 << 2),
                Trace::Key(46, KeyState::Pressed),
                Trace::Key(46, KeyState::Released),
                Trace::Key(29, KeyState::Released),
                Trace::Mods(0),
            ]
        );
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn clients_receive_configured_key_repeat_and_invalid_values_use_defaults() {
        const CHILD: &str = "TEHUTI_REPEAT_TEST_EXPECTED";
        if let Ok(expected) = std::env::var(CHILD) {
            let mut display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            let mut harness = crate::harness::Harness::new();
            let (server_end, client_end) = UnixStream::pair().unwrap();
            let _client = display
                .handle()
                .insert_client(server_end, Arc::new(ClientState::default()))
                .unwrap();
            let client = harness.client(move || {
                let connection = Connection::from_socket(client_end).unwrap();
                let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
                let handle = queue.handle();
                let seat: WlSeat = globals.bind(&handle, 4..=4, ()).unwrap();
                let _keyboard = seat.get_keyboard(&handle, ());
                let mut app = App::default();
                let _dispatched = queue.roundtrip(&mut app).unwrap();
                app.repeat_info
            });
            harness.serve_until_ended(&mut display, &mut compositor, &[&client]);
            let expected = match expected.as_str() {
                "disabled" => (0, 450),
                "custom" => (37, 310),
                "default" => (25, 200),
                _ => panic!("unknown repeat test case"),
            };
            assert_eq!(client.join(), Some(expected));
            return;
        }
        for (case, rate, delay) in [
            ("disabled", "0", "450"),
            ("custom", "37", "310"),
            ("default", "-1", "invalid"),
            ("default", "invalid", "-1"),
        ] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "synthetic_pad::clients_receive_configured_key_repeat_and_invalid_values_use_defaults",
                    "--test-threads=1",
                ])
                .env(CHILD, case)
                .env("TEHUTI_KEY_REPEAT_RATE", rate)
                .env("TEHUTI_KEY_REPEAT_DELAY", delay)
                .status()
                .unwrap();
            assert!(status.success(), "repeat case {case} failed");
        }
    }

    #[test]
    fn host_keyboard_reaches_the_focused_client_and_releases_on_focus_loss() {
        use smithay::input::keyboard::Keycode;
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || {
            run_client_with_app_id(client_end, "test", "test", ClientTextState::Enabled, &sender)
        });
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let shift = Keycode::new(42 + 8);
        let letter_a = Keycode::new(30 + 8);
        compositor.host_key(shift, true);
        compositor.host_key(letter_a, true);
        compositor.host_key(letter_a, false);
        compositor.release_host_keys();
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        let trace: Vec<_> = client
            .join()
            .keyboard_trace
            .into_iter()
            .skip_while(|event| !matches!(event, Trace::Key(..)))
            .collect();
        assert_eq!(
            trace,
            vec![
                Trace::Key(42, KeyState::Pressed),
                Trace::Mods(1),
                Trace::Key(30, KeyState::Pressed),
                Trace::Key(30, KeyState::Released),
                Trace::Key(42, KeyState::Released),
                Trace::Mods(0),
            ]
        );
    }

    fn assert_upward_workspace_feedback(compositor: &Compositor) {
        assert!(
            compositor
                .voice_bar()
                .segments()
                .iter()
                .any(|segment| segment.text == "UP · Workspace 1")
        );
    }

    #[test]
    fn workspace_feedback_does_not_delay_destination_focus_or_keys() {
        use smithay::input::keyboard::Keycode;
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || {
            run_client_with_app_id(client_end, "test", "test", ClientTextState::Enabled, &sender)
        });
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let destination = compositor.layout_snapshot().focused_window;
        assert!(destination.is_some());
        let meta = Keycode::new(125 + 8);
        let down = Keycode::new(108 + 8);
        let upward = Keycode::new(103 + 8);
        compositor.host_key(meta, true);
        compositor.host_key(down, true);
        compositor.host_key(down, false);
        assert_eq!(compositor.layout_snapshot().focused_window, None);
        compositor.host_key(upward, true);
        compositor.host_key(upward, false);
        compositor.host_key(meta, false);
        assert_eq!(compositor.layout_snapshot().focused_window, destination);
        assert_upward_workspace_feedback(&compositor);
        let letter_a = Keycode::new(30 + 8);
        compositor.host_key(letter_a, true);
        compositor.host_key(letter_a, false);
        harness.serve_until_ended(&mut display, &mut compositor, &[&client]);
        assert_upward_workspace_feedback(&compositor);
        let trace: Vec<_> = client
            .join()
            .keyboard_trace
            .into_iter()
            .skip_while(|event| !matches!(event, Trace::Key(..)))
            .filter(|event| matches!(event, Trace::Key(..)))
            .collect();
        assert_eq!(
            trace,
            vec![
                Trace::Key(30, KeyState::Pressed),
                Trace::Key(30, KeyState::Released),
            ]
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the client setup and the five-argument harness waits cannot shrink further"
    )]
    fn meta_and_arrows_move_focus_without_reaching_the_client() {
        use smithay::input::keyboard::Keycode;
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || {
            run_client_with_app_id(client_end, "test", "test", ClientTextState::Enabled, &sender)
        });
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let active = |state: &Compositor| state.layout_snapshot().outputs[0].active_workspace;
        let meta = Keycode::new(125 + 8);
        let up_arrow = Keycode::new(103 + 8);
        let down_arrow = Keycode::new(108 + 8);
        assert_eq!(active(&compositor), 0);
        compositor.host_key(down_arrow, true);
        compositor.host_key(down_arrow, false);
        assert_eq!(active(&compositor), 0, "arrow without Meta is not a chord");
        compositor.host_key(meta, true);
        compositor.host_key(down_arrow, true);
        compositor.host_key(down_arrow, false);
        assert_eq!(active(&compositor), 1);
        compositor.host_key(up_arrow, true);
        compositor.host_key(up_arrow, false);
        assert_eq!(active(&compositor), 0);
        for column_arrow in [Keycode::new(105 + 8), Keycode::new(106 + 8)] {
            compositor.host_key(column_arrow, true);
            compositor.host_key(column_arrow, false);
        }
        compositor.host_key(meta, false);
        compositor.release_host_keys();
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        let trace: Vec<_> = client
            .join()
            .keyboard_trace
            .into_iter()
            .skip_while(|event| !matches!(event, Trace::Key(..)))
            .filter(|event| matches!(event, Trace::Key(..)))
            .collect();
        assert_eq!(
            trace,
            vec![
                Trace::Key(108, KeyState::Pressed),
                Trace::Key(108, KeyState::Released),
            ]
        );
    }

    fn drive_function_key_holds(compositor: &mut Compositor) {
        use smithay::input::keyboard::Keycode;
        let focus_left = Keycode::new(59 + 8);
        let focus_right = Keycode::new(88 + 8);
        for key in [focus_left, focus_right] {
            host_tap(compositor, key);
        }
        compositor.host_key(focus_left, true);
        for state in [ButtonState::Pressed, ButtonState::Released] {
            compositor.handle(&Event::Button {
                name: ButtonName::Guide,
                state,
            });
        }
        compositor.host_key(focus_left, true);
        compositor.host_key(focus_left, false);
        for key in [focus_left, focus_right] {
            compositor.host_key(key, true);
            compositor.host_key(key, true);
        }
        for state in [ButtonState::Pressed, ButtonState::Released] {
            compositor.handle(&Event::Button {
                name: ButtonName::Guide,
                state,
            });
        }
        compositor.host_key(focus_left, false);
        compositor.release_host_keys();
        compositor.host_key(focus_right, false);
        host_tap(compositor, focus_right);
    }

    #[test]
    fn function_keys_follow_shoulders_and_only_consumed_holds_stay_out_of_the_client() {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || {
            run_client_with_app_id(client_end, "test", "test", ClientTextState::Enabled, &sender)
        });
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        drive_function_key_holds(&mut compositor);
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        let trace: Vec<_> = client
            .join()
            .keyboard_trace
            .into_iter()
            .skip_while(|event| !matches!(event, Trace::Key(..)))
            .filter(|event| matches!(event, Trace::Key(..)))
            .collect();
        assert_eq!(
            trace,
            vec![
                Trace::Key(59, KeyState::Pressed),
                Trace::Key(59, KeyState::Released),
                Trace::Key(88, KeyState::Pressed),
                Trace::Key(88, KeyState::Released),
                Trace::Key(59, KeyState::Pressed),
                Trace::Key(59, KeyState::Pressed),
                Trace::Key(59, KeyState::Released),
                Trace::Key(88, KeyState::Pressed),
                Trace::Key(88, KeyState::Released),
            ]
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the client setup and the five-argument harness waits cannot shrink further"
    )]
    fn meta_takes_only_arrows_the_client_never_saw_and_moves_once_per_hold() {
        use smithay::input::keyboard::Keycode;
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || {
            run_client_with_app_id(client_end, "test", "test", ClientTextState::Enabled, &sender)
        });
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let active = |state: &Compositor| state.layout_snapshot().outputs[0].active_workspace;
        let meta = Keycode::new(125 + 8);
        let down_arrow = Keycode::new(108 + 8);
        compositor.host_key(down_arrow, true);
        compositor.host_key(meta, true);
        host_tap(&mut compositor, down_arrow);
        compositor.host_key(meta, false);
        assert_eq!(active(&compositor), 0, "a held arrow stays the client's");
        compositor.host_key(meta, true);
        compositor.host_key(down_arrow, true);
        compositor.host_key(down_arrow, true);
        compositor.host_key(down_arrow, true);
        assert_eq!(
            active(&compositor),
            1,
            "a repeat is not a move, like a held d-pad"
        );
        compositor.host_key(meta, false);
        compositor.host_key(down_arrow, false);
        compositor.host_key(meta, true);
        host_tap(&mut compositor, Keycode::new(103 + 8));
        host_tap(&mut compositor, down_arrow);
        compositor.host_key(meta, false);
        assert_eq!(active(&compositor), 1, "a late release leaves the chord");
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        let trace: Vec<_> = client
            .join()
            .keyboard_trace
            .into_iter()
            .filter(|event| matches!(event, Trace::Key(..)))
            .collect();
        assert_eq!(
            trace,
            vec![
                Trace::Key(108, KeyState::Pressed),
                Trace::Key(108, KeyState::Pressed),
                Trace::Key(108, KeyState::Released),
            ],
            "the held arrow's repeat and release reach the client"
        );
    }

    fn host_tap(compositor: &mut Compositor, keycode: smithay::input::keyboard::Keycode) {
        compositor.host_key(keycode, true);
        compositor.host_key(keycode, false);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one client observes navigation across menu lifetimes"
    )]
    fn menu_host_keys_navigate_confirm_and_never_reach_the_client() {
        use smithay::input::keyboard::Keycode;
        use tehuti_core::dispatch::{Category, Page};
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.configure_display_modes(vec!["1920x1080@60".into(), "1920x1080@120".into()], 0);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || {
            run_client_with_app_id(client_end, "test", "test", ClientTextState::Enabled, &sender)
        });
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let tap = |target: &mut Compositor, code: u32| host_tap(target, Keycode::new(code + 8));
        tap(&mut compositor, 108);
        tap(&mut compositor, 28);
        compositor.handle(&Event::Speech {
            text: tehuti_protocol::Text::new("pop the hood".into()).unwrap(),
        });
        assert!(compositor.settings().open);
        tap(&mut compositor, 106);
        assert_eq!(compositor.settings().category, Category::Input);
        tap(&mut compositor, 105);
        assert_eq!(compositor.settings().category, Category::Display);
        tap(&mut compositor, 108);
        tap(&mut compositor, 103);
        tap(&mut compositor, 96);
        assert_eq!(compositor.settings().page, Page::Display);
        let before = compositor.settings().display_focus;
        tap(&mut compositor, 108);
        assert_ne!(compositor.settings().display_focus, before);
        let lower = compositor.settings().display_focus;
        tap(&mut compositor, 103);
        assert!(compositor.settings().display_focus.row < lower.row);
        tap(&mut compositor, 28);
        compositor.host_key(Keycode::new(29 + 8), true);
        tap(&mut compositor, 106);
        compositor.host_key(Keycode::new(29 + 8), false);
        compositor.handle(&Event::Speech {
            text: tehuti_protocol::Text::new("pop the hood".into()).unwrap(),
        });
        compositor.handle(&Event::Button {
            name: ButtonName::Guide,
            state: ButtonState::Pressed,
        });
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(500),
        });
        compositor.handle(&Event::Button {
            name: ButtonName::Guide,
            state: ButtonState::Released,
        });
        tap(&mut compositor, 108);
        assert!(
            compositor
                .visible_notice_text()
                .unwrap()
                .contains("RESTART TEHUTI")
        );
        compositor.host_key(Keycode::new(96 + 8), true);
        assert!(!compositor.quit_requested());
        compositor.host_key(Keycode::new(96 + 8), true);
        assert!(
            !compositor.quit_requested(),
            "repeat cannot approve a confirmation"
        );
        compositor.host_key(Keycode::new(96 + 8), false);
        tap(&mut compositor, 28);
        assert!(compositor.restart_requested());
        assert!(compositor.visible_notice_text().is_none());
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        let trace: Vec<_> = client
            .join()
            .keyboard_trace
            .into_iter()
            .skip_while(|event| !matches!(event, Trace::Key(..)))
            .collect();
        assert_eq!(
            trace,
            vec![
                Trace::Key(108, KeyState::Pressed),
                Trace::Key(108, KeyState::Released),
                Trace::Key(28, KeyState::Pressed),
                Trace::Key(28, KeyState::Released),
                Trace::Key(29, KeyState::Pressed),
                Trace::Mods(4),
                Trace::Key(106, KeyState::Pressed),
                Trace::Key(106, KeyState::Released),
                Trace::Key(29, KeyState::Released),
                Trace::Mods(0),
            ]
        );
    }

    #[test]
    fn tapping_meta_switches_arrows_from_focus_to_moving_the_column() {
        use smithay::input::keyboard::Keycode;
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || {
            run_client_with_app_id(client_end, "test", "test", ClientTextState::Enabled, &sender)
        });
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let window_workspace = |state: &Compositor| {
            let snapshot = state.layout_snapshot();
            snapshot.outputs[0]
                .workspaces
                .iter()
                .position(|workspace| !workspace.columns.is_empty())
                .unwrap()
        };
        let meta = Keycode::new(125 + 8);
        let down_arrow = Keycode::new(108 + 8);
        compositor.host_key(meta, true);
        compositor.host_key(meta, false);
        compositor.host_key(meta, true);
        compositor.host_key(down_arrow, true);
        compositor.host_key(down_arrow, false);
        compositor.host_key(meta, false);
        assert_eq!(
            window_workspace(&compositor),
            1,
            "column level moves the window down"
        );
        assert_eq!(
            compositor.layout_snapshot().outputs[0].active_workspace,
            1,
            "focus follows the window"
        );
        let plain_key = Keycode::new(30 + 8);
        compositor.host_key(plain_key, true);
        compositor.host_key(plain_key, false);
        compositor.release_host_keys();
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        drop(client.join());
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn shortcut_with_absent_keysym_sends_nothing_and_holds_no_modifier() {
        // A Cyrillic-only keymap has no Latin `c`, so the shortcut cannot resolve.
        if std::env::var_os("TEHUTI_ABSENT_KEYSYM_TEST").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "synthetic_pad::shortcut_with_absent_keysym_sends_nothing_and_holds_no_modifier",
                    "--test-threads=1",
                ])
                .env("TEHUTI_ABSENT_KEYSYM_TEST", "1")
                .env("XKB_DEFAULT_LAYOUT", "ru")
                .env("XKB_DEFAULT_VARIANT", "")
                .env("XKB_DEFAULT_OPTIONS", "")
                .status()
                .unwrap();
            assert!(status.success(), "absent keysym shortcut leaked events");
            return;
        }
        let context = tehuti_protocol::parse_context(
            "app_id = 'firefox'\n[buttons]\nnorth = { key = 'c', mods = ['ctrl', 'shift'] }",
        )
        .unwrap();
        let app = exchange_shortcuts(context, &[ButtonName::North], &[]);
        assert_eq!(app.keys, vec![(28, KeyState::Pressed), (28, KeyState::Released)]);
        assert_eq!(app.modifiers, (0, 0, 0));
    }

    #[test]
    fn a_held_key_stays_down_in_the_client_until_the_button_is_released() {
        /// `KEY_X` from linux/input-event-codes.h.
        const KEY_X: u32 = 45;
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut clock = crate::harness::FakeClock::install(&mut compositor);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(
                "app_id = 'mgba-qt'\n[buttons]\nsouth = { key = 'x', hold = true }",
            )
            .unwrap(),
        ]);
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let worker =
            harness.client(move || run_client(client_end, "mgba-qt", ClientTextState::Absent, &sender));
        let mut pressed = false;
        let mut released = false;
        // Polled so a later turn comes even when the client sends nothing back.
        harness.serve_polled(&mut display, &mut compositor, |compositor| {
            if !pressed {
                if receiver.try_recv().is_ok() {
                    compositor.handle(&Event::Button {
                        name: ButtonName::South,
                        state: ButtonState::Pressed,
                    });
                    pressed = true;
                    clock.advance(compositor, Duration::from_millis(101));
                }
                return false;
            }
            if !released {
                assert!(
                    !worker.has_ended(),
                    "the client saw only the press while South was held"
                );
                compositor.handle(&Event::Button {
                    name: ButtonName::South,
                    state: ButtonState::Released,
                });
                released = true;
            }
            worker.has_ended()
        });
        let app = worker.join();
        assert!(released);
        assert_eq!(
            app.keys,
            vec![(KEY_X, KeyState::Pressed), (KEY_X, KeyState::Released)]
        );
    }

    const SHORTCUTS: &[(&str, &[i32])] = &[
        (r#"{ key = "left", mods = ["alt"] }"#, &[56, 105, -105, -56]),
        (r#"{ key = "right", mods = ["alt"] }"#, &[56, 106, -106, -56]),
        (r#"{ key = "0", mods = ["ctrl"] }"#, &[29, 11, -11, -29]),
        (r#"{ key = "equal", mods = ["ctrl"] }"#, &[29, 13, -13, -29]),
        (r#"{ key = "minus", mods = ["ctrl"] }"#, &[29, 12, -12, -29]),
        (r#"{ key = "f", mods = ["ctrl"] }"#, &[29, 33, -33, -29]),
        (r#"{ key = "l", mods = ["ctrl"] }"#, &[29, 38, -38, -29]),
        (r#"{ key = "t", mods = ["ctrl"] }"#, &[29, 20, -20, -29]),
        (r#"{ key = "w", mods = ["ctrl"] }"#, &[29, 17, -17, -29]),
        (r#"{ key = "tab", mods = ["ctrl"] }"#, &[29, 15, -15, -29]),
        (
            r#"{ key = "tab", mods = ["ctrl", "shift"] }"#,
            &[29, 42, 15, -15, -42, -29],
        ),
        (r#"{ key = "tab", mods = ["shift"] }"#, &[42, 15, -15, -42]),
        (r#"{ key = "home" }"#, &[102, -102]),
        (r#"{ key = "end" }"#, &[107, -107]),
        (r#"{ key = "page_up" }"#, &[104, -104]),
        (r#"{ key = "page_down" }"#, &[109, -109]),
        (r#"{ key = "f5" }"#, &[63, -63]),
        (
            r#"{ key = "d", mods = ["ctrl", "alt", "shift"] }"#,
            &[29, 56, 42, 32, -32, -42, -56, -29],
        ),
        (r#"{ key = "a", mods = ["super"] }"#, &[125, 30, -30, -125]),
        (r#"{ key = "insert" }"#, &[110, -110]),
        (r#"{ key = "delete" }"#, &[111, -111]),
        (
            r#"{ key = "tab", mods = ["shift", "ctrl", "ctrl"] }"#,
            &[29, 42, 15, -15, -42, -29],
        ),
    ];

    #[test]
    fn native_shortcuts_parse_and_deliver_exact_press_release_sequences() {
        use core::fmt::Write as _;
        let mut source = String::from("app_id = 'firefox'\n[buttons]\n[speech]\n");
        let phrases: Vec<_> = SHORTCUTS
            .iter()
            .enumerate()
            .map(|(index, (mapping, _))| {
                let phrase = format!("shortcut {index}");
                writeln!(source, "{phrase:?} = {mapping}").unwrap();
                phrase
            })
            .collect();
        let phrases: Vec<_> = phrases.iter().map(String::as_str).collect();
        let app = exchange_shortcuts(tehuti_protocol::parse_context(&source).unwrap(), &[], &phrases);
        let expected: Vec<_> = SHORTCUTS
            .iter()
            .flat_map(|(_, events)| events.iter())
            .chain([&28, &-28])
            .map(|code| {
                (
                    code.unsigned_abs(),
                    if *code > 0 {
                        KeyState::Pressed
                    } else {
                        KeyState::Released
                    },
                )
            })
            .collect();
        assert_eq!(app.keys, expected);
        assert_eq!(app.modifiers, (0, 0, 0), "all modifiers are released");
    }

    proptest! {
        #[test]
        fn unicode_text_arrives_in_order_without_stuck_keys_or_modifiers(
            characters in prop::collection::vec(any::<char>().prop_filter("Wayland strings exclude NUL", |character| *character != '\0'), 0..1500),
        ) {
            let text: String = characters.into_iter().collect();
            assert_text(&text);
        }
    }

    proptest! {
        #[test]
        fn keymap_text_arrives_in_order_without_stuck_keys_or_modifiers(
            characters in prop::collection::vec(
                prop_oneof![Just('\n'), (0x20u8..=0x7e).prop_map(char::from)],
                0..80,
            ),
        ) {
            let text: String = characters.into_iter().collect();
            let app = exchange_with_text_state("test", Some(&text), ClientTextState::Absent);
            prop_assert_eq!(app.text, "");
            prop_assert_eq!(app.keyboard_text.replace('\r', "\n"), format!("{text}\n"));
            let mut pressed = std::collections::HashSet::new();
            for (key, state) in app.keys {
                match state {
                    KeyState::Pressed => prop_assert!(pressed.insert(key), "key already pressed: {key}"),
                    KeyState::Released => prop_assert!(pressed.remove(&key), "key released without press: {key}"),
                    KeyState::Repeated | _ => prop_assert!(false, "unexpected key state"),
                }
            }
            prop_assert!(pressed.is_empty());
            prop_assert_eq!(app.modifiers, (0, 0, 0));
            prop_assert_eq!(app.group, 0);
        }
    }

    #[test]
    fn keymap_newline_is_an_enter_tap() {
        let app = exchange_with_text_state("test", Some("\n"), ClientTextState::Absent);
        assert_eq!(app.keyboard_text, "\r\r");
        assert_eq!(
            app.keys,
            vec![
                (KEY_ENTER, KeyState::Pressed),
                (KEY_ENTER, KeyState::Released),
                (KEY_ENTER, KeyState::Pressed),
                (KEY_ENTER, KeyState::Released),
            ]
        );
        assert_eq!(app.modifiers, (0, 0, 0));
    }

    fn assert_text(text: &str) {
        let app = exchange("test", Some(text));
        assert_eq!(app.text, text);
        assert_eq!(app.pending_text, "");
        assert_eq!(
            app.keys,
            vec![(KEY_ENTER, KeyState::Pressed), (KEY_ENTER, KeyState::Released)]
        );
        assert_eq!(app.modifiers, (0, 0, 0));
    }

    #[test]
    fn clients_without_enabled_text_input_receive_ascii_key_taps() {
        for text_state in [
            ClientTextState::Absent,
            ClientTextState::Disabled,
            ClientTextState::FocusChanged,
        ] {
            let app = exchange_with_text_state("test", Some("aA!"), text_state);
            assert_eq!(app.text, "");
            assert_eq!(app.keyboard_text, "aA!\r");
            assert_eq!(
                app.keys,
                vec![
                    (30, KeyState::Pressed),
                    (30, KeyState::Released),
                    (KEY_LEFT_SHIFT, KeyState::Pressed),
                    (30, KeyState::Pressed),
                    (30, KeyState::Released),
                    (KEY_LEFT_SHIFT, KeyState::Released),
                    (KEY_LEFT_SHIFT, KeyState::Pressed),
                    (2, KeyState::Pressed),
                    (2, KeyState::Released),
                    (KEY_LEFT_SHIFT, KeyState::Released),
                    (KEY_ENTER, KeyState::Pressed),
                    (KEY_ENTER, KeyState::Released),
                ]
            );
            assert_eq!(app.modifiers, (0, 0, 0));
        }
    }

    #[test]
    fn osk_and_plugin_text_preserve_shift_in_real_key_events() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("text.py");
        std::fs::write(&executable, r"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    message = json.loads(line)
    if message.get('method') == 'initialize':
        result = {'protocol_version': 0, 'encoding': 'json', 'events': ['button']}
    elif message.get('method') == 'button':
        result = [{'type': 'text', 'text': '/g Hello! @Bob?'}, {'type': 'key', 'key': 'enter'}] if message['params']['state'] == 'pressed' else []
    else:
        continue
    print(json.dumps({'jsonrpc': '2.0', 'id': message['id'], 'result': result}), flush=True)
").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            directory.path().join("text.json"),
            r#"{
            "executable":"./text.py", "app_ids":["test"], "events":["button"],
            "start":"always", "permissions":["text", "key"]
        }"#,
        )
        .unwrap();

        for plugin in [false, true] {
            let app = exchange_with_plugin_directory(
                "test",
                Some("/g Hello! @Bob?"),
                ClientTextState::Absent,
                plugin,
                Some(directory.path()),
            );
            assert_real_key_text(app);
        }
    }

    fn assert_real_key_text(app: App) {
        use smithay::input::keyboard::xkb;

        assert_eq!(app.keyboard_text, "/g Hello! @Bob?\r");
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_string(
            &context,
            app.keymap_source.trim_end_matches('\0').into(),
            xkb::KEYMAP_FORMAT_TEXT_V1,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .unwrap();
        let mut state = xkb::State::new(&keymap);
        let mut text = String::new();
        let mut held = std::collections::HashSet::new();
        for (key, event) in app.keys {
            let code = xkb::Keycode::new(key.saturating_add(8));
            match event {
                KeyState::Pressed => {
                    assert!(held.insert(key), "duplicate press: {key}");
                    text.push_str(&state.key_get_utf8(code));
                    let _changed = state.update_key(code, xkb::KeyDirection::Down);
                }
                KeyState::Released => {
                    assert!(held.remove(&key), "unmatched release: {key}");
                    let _changed = state.update_key(code, xkb::KeyDirection::Up);
                }
                KeyState::Repeated | _ => panic!("unexpected key state"),
            }
        }
        assert_eq!(text, "/g Hello! @Bob?\r", "real key events preserve Shift");
        assert!(held.is_empty());
        assert_eq!(app.modifiers, (0, 0, 0));
    }

    #[derive(Clone)]
    struct LogWriter(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for LogWriter {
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
    fn unavailable_character_is_logged_and_skipped_without_stuck_keys() {
        let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
        let writer = LogWriter(logs.clone());
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_writer(move || writer.clone())
            .finish();
        let app = tracing::subscriber::with_default(subscriber, || {
            exchange_with_text_state("test", Some("a🦀b"), ClientTextState::Absent)
        });
        assert_eq!(app.text, "");
        assert_eq!(
            app.keys,
            vec![
                (30, KeyState::Pressed),
                (30, KeyState::Released),
                (48, KeyState::Pressed),
                (48, KeyState::Released),
                (KEY_ENTER, KeyState::Pressed),
                (KEY_ENTER, KeyState::Released),
            ]
        );
        assert_eq!(app.modifiers, (0, 0, 0));
        let output = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
        assert!(
            output.contains("WARN")
                && output.contains("test")
                && output.contains('🦀')
                && output.contains("skipped"),
            "{output}"
        );
    }

    #[test]
    fn text_without_a_focused_client_is_logged() {
        let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
        let writer = LogWriter(logs.clone());
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            load_test_context(&mut compositor, Some("hello"));
            compositor.handle(&Event::Focus {
                app_id: Some("test".into()),
                title: String::new(),
            });
            compositor.handle(&Event::Button {
                name: ButtonName::East,
                state: ButtonState::Pressed,
            });
        });
        let output = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
        assert!(
            output.contains("WARN") && output.contains("no focused client"),
            "{output}"
        );
    }

    #[test]
    fn unmatched_client_receives_only_the_global_key() {
        let app = exchange("other", Some("hello"));
        assert_eq!(app.text, "");
        assert_eq!(
            app.keys,
            vec![(KEY_ENTER, KeyState::Pressed), (KEY_ENTER, KeyState::Released)]
        );
    }

    #[derive(Debug)]
    struct FakeSecretProvider;

    impl tehuti_core::secret::SecretProvider for FakeSecretProvider {
        fn lookup(
            &mut self,
            _reference: &tehuti_protocol::SecretReference,
        ) -> Result<tehuti_core::secret::SecretValue, tehuti_core::secret::SecretProviderUnavailable>
        {
            Ok(tehuti_core::secret::SecretValue::new("s3ntinel".into()))
        }

        fn list_labels(&mut self) -> Result<Vec<String>, tehuti_core::secret::SecretProviderUnavailable> {
            Err(tehuti_core::secret::SecretProviderUnavailable)
        }

        fn unlock(&mut self) -> Result<(), tehuti_core::secret::SecretProviderUnavailable> {
            Err(tehuti_core::secret::SecretProviderUnavailable)
        }

        fn lock(&mut self) -> Result<(), tehuti_core::secret::SecretProviderUnavailable> {
            Err(tehuti_core::secret::SecretProviderUnavailable)
        }
    }

    fn await_ready(
        harness: &mut crate::harness::Harness,
        display: &mut Display<Compositor>,
        event_loop: &mut smithay::reexports::calloop::EventLoop<'static, Compositor>,
        compositor: &mut Compositor,
        ready: &mpsc::Receiver<()>,
    ) {
        harness.serve_turns(display, compositor, |compositor| {
            event_loop.dispatch(Duration::ZERO, compositor).unwrap();
            ready.try_recv().is_ok()
        });
    }

    fn await_finished(
        harness: &mut crate::harness::Harness,
        display: &mut Display<Compositor>,
        event_loop: &mut smithay::reexports::calloop::EventLoop<'static, Compositor>,
        compositor: &mut Compositor,
        client: &crate::harness::Client<App>,
    ) {
        harness.serve_turns(display, compositor, |compositor| {
            compositor.handle(&Event::Tick {
                elapsed: Duration::from_millis(1),
            });
            event_loop.dispatch(Duration::ZERO, compositor).unwrap();
            client.has_ended()
        });
    }

    fn assert_secret_confirmation_label(compositor: &Compositor) {
        assert_eq!(
            compositor.secret_confirmation_text().as_deref(),
            Some("CONFIRM SECRET: password-store/exampl...\nTARGET: Synthetic-window-title-123456...")
        );
        assert!(
            compositor
                .secret_confirmation_text()
                .unwrap()
                .lines()
                .all(|line| line.chars().count() <= 40),
            "both confirmation labels fit the rendered notice lines"
        );
    }

    proptest! {
        #[test]
        fn secret_store_values_stay_out_of_protocol_and_debug_records(suffix in "[A-Za-z0-9]{1,64}") {
            let value = format!("SENTINEL-UNIQUE-{suffix}");
            let secret = tehuti_core::secret::SecretValue::new(value.clone());
            let reference = tehuti_protocol::SecretReference { entry: "mail".into() };
            let action = tehuti_protocol::Action::SecretRequest { reference };
            let event = Event::Button { name: ButtonName::East, state: ButtonState::Pressed };
            let plugin_reply = tehuti_protocol::Message::Response(tehuti_protocol::Response {
                jsonrpc: tehuti_protocol::RpcVersion::Two,
                request_id: 1,
                result: tehuti_protocol::ResultValue::Actions(vec![action.clone()]),
            });
            let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
            let writer = LogWriter(logs.clone());
            let subscriber = tracing_subscriber::fmt()
                .with_ansi(false)
                .without_time()
                .with_writer(move || writer.clone())
                .finish();
            tracing::subscriber::with_default(subscriber, || {
                tracing::info!(secret = ?secret, "fake provider lookup");
            });
            let records = [
                serde_json::to_string(&event).unwrap(),
                serde_json::to_string(&action).unwrap(),
                serde_json::to_string(&plugin_reply).unwrap(),
                format!("{secret:?}"),
                String::from_utf8(logs.lock().unwrap().clone()).unwrap(),
            ];
            for record in records {
                prop_assert!(!record.contains(&value), "secret value escaped: {record}");
            }
        }
    }

    fn assert_driver_cannot_confirm(compositor: &mut Compositor) {
        let runtime = tempfile::tempdir().unwrap();
        let mut driver =
            tehuti::driver::Driver::bind(runtime.path(), tehuti::backend::Backend::Nested).unwrap();
        for request in [
            tehuti::driver::Request::Press {
                button: ButtonName::South,
            },
            tehuti::driver::Request::Hold {
                button: ButtonName::South,
            },
            tehuti::driver::Request::Release {
                button: ButtonName::South,
            },
            tehuti::driver::Request::Say { text: "yes".into() },
            tehuti::driver::Request::Advance { milliseconds: 1000 },
        ] {
            assert!(
                driver.execute(compositor, request).is_err(),
                "driver cannot answer an approval prompt"
            );
        }
        assert_secret_confirmation_label(compositor);
    }

    #[test]
    fn controller_confirmation_delivers_fake_secret_to_the_focused_wayland_client() {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_secret_provider(Box::new(FakeSecretProvider));
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(
                "app_id = 'test'\n[buttons.east]\nsecret = { entry = 'password-store/example-production-login' }",
            )
            .unwrap(),
        ]);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server_end, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (ready_sender, ready_receiver) = harness.channel();
        let client =
            harness.client(move || run_client(client_end, "test", ClientTextState::Enabled, &ready_sender));
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &ready_receiver,
        );

        let mut pad = SyntheticPad::default();
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::East,
                state,
            });
        }
        route(&mut compositor, &mut pad).unwrap();
        assert_secret_confirmation_label(&compositor);
        compositor.note_secret_confirmation_frame_submitted();
        assert_driver_cannot_confirm(&mut compositor);
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::South,
                state,
            });
        }
        route(&mut compositor, &mut pad).unwrap();

        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        let app = client.join();
        assert_eq!(app.keyboard_text, "s3ntinel");
        assert_eq!(
            app.keys.len(),
            16,
            "one press and release per character, with no Enter"
        );
        assert_eq!(app.text, "", "secret delivery bypasses text-input instances");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the client setup and the five-argument harness waits cannot shrink further"
    )]
    fn text_input_enablement_allows_y_without_automatically_opening_the_keyboard() {
        for mode in ["open", "button", "off"] {
            for text_state in [
                ClientTextState::Enabled,
                ClientTextState::Disabled,
                ClientTextState::Absent,
                ClientTextState::FocusChanged,
            ] {
                let mut display: Display<Compositor> = Display::new().unwrap();
                let mut compositor = instant_compositor(&display);
                compositor.set_contexts(vec![
                    tehuti_protocol::parse_context(&format!(
                        "app_id = 'test'\n[buttons]\n[keyboard]\non_text_field = '{mode}'"
                    ))
                    .unwrap(),
                ]);
                let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
                let (server_end, client_end) = UnixStream::pair().unwrap();
                let _client = display
                    .handle()
                    .insert_client(server_end, Arc::new(ClientState::default()))
                    .unwrap();
                let mut harness = crate::harness::Harness::new();
                let (sender, receiver) = harness.channel();
                let client = harness
                    .client(move || run_client_with_app_id(client_end, "test", "test", text_state, &sender));
                await_ready(
                    &mut harness,
                    &mut display,
                    &mut event_loop,
                    &mut compositor,
                    &receiver,
                );
                let active = matches!(text_state, ClientTextState::Enabled);
                assert!(!compositor.on_screen_keyboard().is_open());
                let mut pad = SyntheticPad::default();
                for name in [ButtonName::East, ButtonName::North] {
                    for state in [ButtonState::Pressed, ButtonState::Released] {
                        pad.push(Event::Button { name, state });
                    }
                }
                route(&mut compositor, &mut pad).unwrap();
                assert_eq!(
                    compositor.on_screen_keyboard().is_open(),
                    mode == "open" || (active && mode == "button")
                );
                for name in [ButtonName::East, ButtonName::South] {
                    for state in [ButtonState::Pressed, ButtonState::Released] {
                        pad.push(Event::Button { name, state });
                    }
                }
                route(&mut compositor, &mut pad).unwrap();
                await_finished(
                    &mut harness,
                    &mut display,
                    &mut event_loop,
                    &mut compositor,
                    &client,
                );
                let _app = client.join();
            }
        }
    }

    #[test]
    fn surrounding_text_drives_live_keyboard_edits_and_draft_fallback() {
        use zwp_text_input_v3::ContentPurpose;
        check_surrounding_keyboard(
            ClientTextState::Surrounding(ContentPurpose::Normal),
            ("llo wor", Some(3)),
            &[(1, 0), (0, 0)],
            Some(("hellq world", 5)),
        );
        check_surrounding_keyboard(
            ClientTextState::UnicodeSurrounding,
            ("hé worl", Some(2)),
            &[(2, 0), (0, 0)],
            Some(("hq world", 2)),
        );
        for text_state in [ClientTextState::Enabled, ClientTextState::InvalidSurrounding] {
            check_surrounding_keyboard(text_state, ("", Some(0)), &[], None);
        }
    }

    #[test]
    fn password_surrounding_text_is_never_mirrored() {
        check_surrounding_keyboard(
            ClientTextState::Surrounding(zwp_text_input_v3::ContentPurpose::Password),
            ("", Some(0)),
            &[],
            None,
        );
    }

    fn check_surrounding_keyboard(
        text_state: ClientTextState,
        row: (&str, Option<usize>),
        deletions: &[(u32, u32)],
        contents: Option<(&str, i32)>,
    ) {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server, client) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client =
            harness.client(move || run_client_with_app_id(client, "test", "test", text_state, &sender));
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let mut pad = SyntheticPad::default();
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::North,
                state,
            });
        }
        route(&mut compositor, &mut pad).unwrap();
        let keyboard = compositor.on_screen_keyboard();
        assert_eq!(
            keyboard.mode_label(),
            if contents.is_some() {
                "synced"
            } else {
                "draft · not synced"
            }
        );
        let draft = tehuti::osk::draft_row(keyboard, 7);
        assert_eq!((draft.text.as_str(), draft.caret), row);
        for name in [ButtonName::West, ButtonName::South, ButtonName::Start] {
            for state in [ButtonState::Pressed, ButtonState::Released] {
                pad.push(Event::Button { name, state });
            }
        }
        route(&mut compositor, &mut pad).unwrap();
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        let app = client.join();
        assert_eq!(app.deletions, deletions);
        if let Some((text, cursor)) = contents {
            assert_eq!(app.text, "q");
            assert_eq!(app.surrounding, Some((text.into(), cursor, cursor)));
        }
    }

    #[test]
    fn synced_dictation_fits_text_input_messages() {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server, client) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || {
            run_client_with_app_id(
                client,
                "test",
                "test",
                ClientTextState::Surrounding(zwp_text_input_v3::ContentPurpose::Normal),
                &sender,
            )
        });
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let mut pad = SyntheticPad::default();
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::North,
                state,
            });
        }
        pad.push(Event::Speech {
            text: tehuti_protocol::Text::new("é".repeat(2100)).unwrap(),
        });
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::Start,
                state,
            });
        }
        route(&mut compositor, &mut pad).unwrap();
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        let app = client.join();
        assert_eq!(app.commit_lengths, vec![3999, 202]);
        assert_eq!(app.text, format!(" {}", "é".repeat(2100)));
    }

    #[test]
    fn application_selection_is_replaced_without_deleting_adjacent_text() {
        for text_state in [ClientTextState::Selected, ClientTextState::ReversedSelection] {
            let mut display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
            let (server, client) = UnixStream::pair().unwrap();
            let _client = display
                .handle()
                .insert_client(server, Arc::new(ClientState::default()))
                .unwrap();
            let mut harness = crate::harness::Harness::new();
            let (sender, receiver) = harness.channel();
            let client =
                harness.client(move || run_client_with_app_id(client, "test", "test", text_state, &sender));
            await_ready(
                &mut harness,
                &mut display,
                &mut event_loop,
                &mut compositor,
                &receiver,
            );
            let mut pad = SyntheticPad::default();
            for state in [ButtonState::Pressed, ButtonState::Released] {
                pad.push(Event::Button {
                    name: ButtonName::North,
                    state,
                });
            }
            route(&mut compositor, &mut pad).unwrap();
            let keyboard = compositor.on_screen_keyboard();
            assert_eq!(keyboard.mode_label(), "synced");
            let row = tehuti::osk::draft_row(keyboard, 7);
            assert_eq!(row.text, "hello w");
            assert_eq!(row.picked, Some(0..5));
            for name in [ButtonName::South, ButtonName::Start] {
                for state in [ButtonState::Pressed, ButtonState::Released] {
                    pad.push(Event::Button { name, state });
                }
            }
            route(&mut compositor, &mut pad).unwrap();
            await_finished(
                &mut harness,
                &mut display,
                &mut event_loop,
                &mut compositor,
                &client,
            );
            let app = client.join();
            assert_eq!(app.deletions, vec![(0, 0)]);
            assert_eq!(app.text, "q");
            assert_eq!(app.surrounding, Some(("q world".into(), 1, 1)));
        }
    }

    #[test]
    fn committed_content_purpose_selects_the_keyboard_layout() {
        use tehuti_core::keyboard::Key;
        use zwp_text_input_v3::ContentPurpose;
        for (purpose, special) in [
            (ContentPurpose::Normal, Key::Char(',')),
            (ContentPurpose::Url, Key::Text(".com")),
            (ContentPurpose::Email, Key::Char('@')),
            (ContentPurpose::Password, Key::Char(',')),
            (ContentPurpose::Number, Key::Char(',')),
        ] {
            let mut display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = instant_compositor(&display);
            let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
            let (server, client) = UnixStream::pair().unwrap();
            let _client = display
                .handle()
                .insert_client(server, Arc::new(ClientState::default()))
                .unwrap();
            let mut harness = crate::harness::Harness::new();
            let (sender, receiver) = harness.channel();
            let client = harness.client(move || {
                run_client_with_app_id(client, "test", "test", ClientTextState::Purpose(purpose), &sender)
            });
            await_ready(
                &mut harness,
                &mut display,
                &mut event_loop,
                &mut compositor,
                &receiver,
            );
            assert!(
                compositor.on_screen_keyboard().rows()[2]
                    .iter()
                    .any(|slot| slot.key == special)
            );
            assert_eq!(
                compositor.on_screen_keyboard().password_field_active(),
                purpose == ContentPurpose::Password
            );
            let mut pad = SyntheticPad::default();
            for state in [ButtonState::Pressed, ButtonState::Released] {
                pad.push(Event::Button {
                    name: ButtonName::South,
                    state,
                });
            }
            route(&mut compositor, &mut pad).unwrap();
            await_finished(
                &mut harness,
                &mut display,
                &mut event_loop,
                &mut compositor,
                &client,
            );
            let _app = client.join();
            let _disconnected = display.dispatch_clients(&mut compositor).unwrap();
            assert!(!compositor.on_screen_keyboard().password_field_active());
        }
    }

    #[test]
    fn context_text_delivers_characters_outside_the_keymap() {
        assert_text("héllo ✓");
        assert_text(&"🦀é".repeat(2000));
    }

    #[test]
    fn text_input_commit_reaches_a_client_without_surrounding_text() {
        let app = exchange_with_text_state("test", Some("photos"), ClientTextState::Enabled);
        assert_eq!(app.text, "photos");
        assert_eq!(app.pending_text, "");
        assert_eq!(app.surrounding, None);
        assert_eq!(app.keyboard_text, "\r");
    }

    #[test]
    fn single_line_dictation_without_surrounding_text_has_no_trailing_space() {
        assert_dictation_without_surrounding_text(
            ClientTextState::Purpose(zwp_text_input_v3::ContentPurpose::Normal),
            "photos",
            "photos",
        );
    }

    #[test]
    fn normal_dictation_without_surrounding_text_keeps_final_punctuation() {
        assert_dictation_without_surrounding_text(
            ClientTextState::Purpose(zwp_text_input_v3::ContentPurpose::Normal),
            "Hello.",
            "Hello.",
        );
    }

    #[test]
    fn terminal_dictation_without_surrounding_text_keeps_final_punctuation() {
        assert_dictation_without_surrounding_text(
            ClientTextState::Purpose(zwp_text_input_v3::ContentPurpose::Terminal),
            "Hello.",
            "Hello. ",
        );
    }

    #[test]
    fn multiline_dictation_without_surrounding_text_keeps_final_punctuation() {
        for purpose in [
            zwp_text_input_v3::ContentPurpose::Normal,
            zwp_text_input_v3::ContentPurpose::Terminal,
            zwp_text_input_v3::ContentPurpose::Number,
        ] {
            assert_dictation_without_surrounding_text(
                ClientTextState::Multiline(purpose),
                "Hello.",
                "Hello. ",
            );
        }
    }

    fn assert_dictation_without_surrounding_text(
        text_state: ClientTextState,
        transcript: &str,
        expected: &str,
    ) {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = instant_compositor(&display);
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context("app_id = 'test'\nunmatched_speech = 'type'\n[buttons]").unwrap(),
        ]);
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        let (server, client) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let mut harness = crate::harness::Harness::new();
        let (sender, receiver) = harness.channel();
        let client = harness.client(move || run_client(client, "test", text_state, &sender));
        await_ready(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &receiver,
        );
        let mut pad = SyntheticPad::default();
        pad.push(Event::Speech {
            text: tehuti_protocol::Text::new(transcript.into()).unwrap(),
        });
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::South,
                state,
            });
        }
        route(&mut compositor, &mut pad).unwrap();
        await_finished(
            &mut harness,
            &mut display,
            &mut event_loop,
            &mut compositor,
            &client,
        );
        let app = client.join();
        assert_eq!(app.text, expected);
        assert_eq!(app.pending_text, "");
        assert_eq!(app.surrounding, None);
        assert_eq!(app.keyboard_text, "\r");
    }
}
