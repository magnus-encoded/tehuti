//! Fixed-size clients retain their geometry without repeated configures.

#[cfg(test)]
mod fixed_size_client {
    use core::time::Duration;
    use std::{
        io::Write,
        os::{fd::AsFd, unix::net::UnixStream},
        sync::{Arc, mpsc},
        thread,
        time::Instant,
    };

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
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    };

    const OUTPUT_WIDTH: i32 = 1920;
    const OUTPUT_HEIGHT: i32 = 1080;

    #[derive(Default)]
    struct App {
        /// Every toplevel configure as (width, height, states).
        configures: Vec<(i32, i32, Vec<u32>)>,
        acked: bool,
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
            surface: &XdgSurface,
            event: xdg_surface::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure { serial } = event {
                surface.ack_configure(serial);
                app.acked = true;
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
            if let xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } = event
            {
                let states = states
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|bytes| u32::from_ne_bytes(*bytes))
                    .collect();
                app.configures.push((width, height, states));
            }
        }
    }
    delegate_noop!(App: ignore WlSurface);
    delegate_noop!(App: ignore WlCompositor);
    delegate_noop!(App: ignore WlOutput);
    delegate_noop!(App: ignore WlShm);
    delegate_noop!(App: ignore WlShmPool);
    delegate_noop!(App: ignore WlBuffer);

    /// Draws a buffer of the given size.
    fn draw(shm: &WlShm, surface: &WlSurface, handle: &QueueHandle<App>, size: (i32, i32)) {
        let (width, height) = (size.0.max(1), size.1.max(1));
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

    fn pump(display: &mut Display<Compositor>, compositor: &mut Compositor, duration: Duration) {
        let started = Instant::now();
        while started.elapsed() < duration {
            let _dispatched = display.dispatch_clients(compositor).unwrap();
            compositor.space.refresh();
            display.flush_clients().unwrap();
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn attach_output(display: &Display<Compositor>, compositor: &mut Compositor) {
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
        scale::apply(
            &output,
            Mode {
                size: (OUTPUT_WIDTH, OUTPUT_HEIGHT).into(),
                refresh: 60_000,
            },
            1,
        );
        compositor.space.map_output(&output, (0, 0));
        compositor.output = Some(output.clone());
        compositor.fill_output();
    }

    fn client(
        stream: UnixStream,
        ready: &mpsc::Sender<()>,
        stop: &mpsc::Receiver<()>,
    ) -> Vec<(i32, i32, Vec<u32>)> {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 2..=6, ()).unwrap();
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
        let surface = compositor.create_surface(&handle, ());
        let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg.get_toplevel(&handle, ());
        toplevel.set_title("Fixed size test".into());
        toplevel.set_app_id("org.example.FixedSize".into());
        toplevel.set_min_size(320, 240);
        toplevel.set_max_size(320, 240);
        surface.commit();
        let mut app = App::default();
        for _ in 0..20 {
            let _events = queue.roundtrip(&mut app).unwrap();
            if core::mem::take(&mut app.acked) {
                let &(width, height, _) = app.configures.last().unwrap();
                // The bridge applies the configure before the fixed-size client restores its geometry.
                draw(&shm, &surface, &handle, (width, height));
                let _resized = queue.roundtrip(&mut app).unwrap();
                draw(&shm, &surface, &handle, (320, 240));
            }
        }
        ready.send(()).unwrap();
        stop.recv().unwrap();
        app.configures
    }

    #[test]
    fn fixed_size_client_keeps_its_size_without_a_configure_loop() {
        let mut display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        attach_output(&display, &mut compositor);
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
            pump(&mut display, &mut compositor, Duration::from_millis(1));
        }
        let snapshot = compositor.layout_snapshot();
        let tile = &snapshot.outputs[0].workspaces[0].columns[0].tiles[0];
        assert_eq!(
            tile.requested_client.width, 0.0,
            "the client chooses its column width"
        );
        assert!(tile.tile.width >= 320.0 && tile.tile.width < 400.0, "{tile:?}");
        let window = compositor.space.elements().next().unwrap();
        assert_eq!(window.client_geometry().size, (320, 240).into());
        let location = compositor.space.element_location(window).unwrap();
        assert!(
            location.y > 300 && location.y < 500,
            "the client is vertically centred: {location:?}"
        );
        stop.send(()).unwrap();
        let configures = thread.join().unwrap();
        assert!(
            configures.len() <= 2,
            "configure loop: {} configures: {configures:?}",
            configures.len()
        );
        assert!(
            configures
                .iter()
                .all(|(width, height, _)| (*width == 0 || *width == 320) && *height == 240),
            "{configures:?}"
        );
    }
}
