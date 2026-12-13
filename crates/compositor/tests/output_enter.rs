//! A toplevel learns its output (and so its scale) before its first configure.

#[cfg(test)]
mod output_enter {
    use core::time::Duration;
    use std::{os::unix::net::UnixStream, sync::Arc, thread, time::Instant};

    use smithay::{
        output::{Mode, Output, PhysicalProperties, Subpixel},
        reexports::wayland_server::Display,
    };
    use tehuti::{
        scale,
        state::{ClientState, Compositor},
    };
    use wayland_client::{
        Connection, Dispatch, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_compositor::WlCompositor,
            wl_output::{self, WlOutput},
            wl_registry::WlRegistry,
            wl_surface::{self, WlSurface},
        },
    };
    use wayland_protocols::wp::fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    };
    use wayland_protocols::xdg::shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    };

    #[derive(Default)]
    struct App {
        order: Vec<&'static str>,
        buffer_scale: Option<i32>,
        fractional: Option<u32>,
        output_scale: Option<i32>,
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
    impl Dispatch<XdgToplevel, ()> for App {
        fn event(
            app: &mut Self,
            _: &XdgToplevel,
            event: xdg_toplevel::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if matches!(event, xdg_toplevel::Event::Configure { .. }) {
                app.order.push("configure");
            }
        }
    }
    impl Dispatch<WlSurface, ()> for App {
        fn event(
            app: &mut Self,
            _: &WlSurface,
            event: wl_surface::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if matches!(event, wl_surface::Event::Enter { .. }) {
                app.order.push("enter");
            }
            if matches!(event, wl_surface::Event::Leave { .. }) {
                app.order.push("leave");
            }
            if let wl_surface::Event::PreferredBufferScale { factor } = event {
                app.buffer_scale = Some(factor);
                app.order.push("buffer_scale");
            }
        }
    }
    impl Dispatch<WpFractionalScaleV1, ()> for App {
        fn event(
            app: &mut Self,
            _: &WpFractionalScaleV1,
            event: wp_fractional_scale_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
                app.fractional = Some(scale);
                app.order.push("fractional_scale");
            }
        }
    }
    delegate_noop!(App: ignore WpFractionalScaleManagerV1);
    delegate_noop!(App: ignore WlCompositor);
    impl Dispatch<WlOutput, ()> for App {
        fn event(
            app: &mut Self,
            _: &WlOutput,
            event: wl_output::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_output::Event::Scale { factor } = event {
                app.output_scale = Some(factor);
                app.order.push("scale");
            }
            if matches!(event, wl_output::Event::Done) {
                app.order.push("done");
            }
        }
    }

    fn client(stream: UnixStream, version: u32, change: Option<std::sync::mpsc::Sender<()>>) -> App {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, version..=version, ()).unwrap();
        let manager: WpFractionalScaleManagerV1 = globals.bind(&handle, 1..=1, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
        let _output: WlOutput = globals.bind(&handle, 1..=4, ()).unwrap();
        let surface = compositor.create_surface(&handle, ());
        let _fractional = manager.get_fractional_scale(&surface, &handle, ());
        let xdg_surface = wm_base.get_xdg_surface(&surface, &handle, ());
        let _toplevel = xdg_surface.get_toplevel(&handle, ());
        surface.commit();
        let mut app = App::default();
        let _first = queue.roundtrip(&mut app).unwrap();
        let _second = queue.roundtrip(&mut app).unwrap();
        if let Some(change) = change {
            change.send(()).unwrap();
            while app.output_scale != Some(3) || app.fractional != Some(360) {
                let _dispatched = queue.blocking_dispatch(&mut app).unwrap();
            }
        }
        app
    }

    #[test]
    fn version_six_clients_receive_scale_then_done_then_enter_before_configure() {
        check_scale_delivery(6, false);
    }

    #[test]
    fn version_four_clients_receive_output_and_fractional_scale_before_configure() {
        check_scale_delivery(4, false);
    }

    #[test]
    fn running_clients_receive_changed_output_and_surface_scales() {
        check_scale_delivery(6, true);
        check_scale_delivery(4, true);
    }

    fn check_scale_delivery(version: u32, runtime_change: bool) {
        let mut display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let output = Output::new(
            "test".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Tehuti".into(),
                model: "Test".into(),
            },
        );
        let _global = tehuti::registry::create_output_global(&output, &display.handle());
        let mode = Mode {
            size: (3840, 2160).into(),
            refresh: 60_000,
        };
        scale::apply(&output, mode, 2);
        compositor.space.map_output(&output, (0, 0));
        compositor.output = Some(output);
        compositor.fill_output();
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let thread = thread::spawn(move || client(stream, version, runtime_change.then_some(sender)));
        let started = Instant::now();
        while !thread.is_finished() {
            assert!(started.elapsed() < Duration::from_secs(5), "client timed out");
            let _dispatched = display.dispatch_clients(&mut compositor).unwrap();
            compositor.space.refresh();
            if receiver.try_recv().is_ok() {
                compositor.change_display_scale(core::num::NonZeroU32::new(3).unwrap());
            }
            display.flush_clients().unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        let app = thread.join().unwrap();
        assert_scale_delivery(app, version, runtime_change);
    }

    fn assert_scale_delivery(app: App, version: u32, runtime_change: bool) {
        let order = app.order;
        let expected = if runtime_change { 3 } else { 2 };
        assert_eq!(app.output_scale, Some(expected));
        assert_eq!(app.buffer_scale, (version >= 6).then_some(expected));
        assert_eq!(app.fractional, Some(if runtime_change { 360 } else { 240 }));
        assert_eq!(order.first(), Some(&"scale"), "{order:?}");
        let scale = order.iter().position(|event| *event == "scale").unwrap();
        let done = order.iter().position(|event| *event == "done").unwrap();
        let enter = order.iter().position(|event| *event == "enter").unwrap();
        let configure = order.iter().position(|event| *event == "configure").unwrap();
        assert!(scale < done && done < enter && enter < configure, "{order:?}");
        let fractional = order
            .iter()
            .position(|event| *event == "fractional_scale")
            .unwrap();
        assert!(fractional < configure, "{order:?}");
        if version >= 6 {
            let preferred = order.iter().position(|event| *event == "buffer_scale").unwrap();
            assert!(preferred < configure, "{order:?}");
        }
        assert!(!order.contains(&"leave"), "{order:?}");
        assert!(order.contains(&"configure"), "{order:?}");
    }
}
