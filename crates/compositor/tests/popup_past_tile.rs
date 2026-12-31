#[cfg(test)]
pub mod support {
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
        utils::{Logical, Rectangle},
    };
    use tehuti::{
        scale,
        state::{ClientState, Compositor},
    };
    use wayland_client::{
        Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_buffer::WlBuffer,
            wl_compositor::WlCompositor,
            wl_output::WlOutput,
            wl_pointer::{self, WlPointer},
            wl_registry::WlRegistry,
            wl_seat::WlSeat,
            wl_shm::{self, WlShm},
            wl_shm_pool::WlShmPool,
            wl_surface::WlSurface,
        },
    };
    use wayland_protocols::xdg::shell::client::{
        xdg_popup::{self, XdgPopup},
        xdg_positioner::{Anchor, ConstraintAdjustment, Gravity, XdgPositioner},
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    };

    pub const OUTPUT_WIDTH: i32 = 800;
    pub const OUTPUT_HEIGHT: i32 = 600;
    pub const APP_ID: &str = "org.example.Dropdown";
    const NEIGHBOUR_APP_ID: &str = "org.example.Neighbour";
    pub const EXCESS: i32 = 150;
    const TOPLEVEL_PIXEL: [u8; 4] = [255, 0, 0, 255];
    const POPUP_PIXEL: [u8; 4] = [0, 255, 0, 255];
    const NEIGHBOUR_PIXEL: [u8; 4] = [255, 0, 0, 255];

    #[derive(Default)]
    struct App {
        toplevel_size: Option<(i32, i32)>,
        surface_configured: bool,
        popup_configure: Option<(i32, i32, i32, i32)>,
        pointer_focus: Option<wayland_client::backend::ObjectId>,
        presses: Vec<wayland_client::backend::ObjectId>,
    }

    impl Dispatch<WlRegistry, GlobalListContents> for App {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: <WlRegistry as Proxy>::Event,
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
                app.surface_configured = true;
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
            if let xdg_toplevel::Event::Configure { width, height, .. } = event
                && width > 0
                && height > 0
            {
                app.toplevel_size = Some((width, height));
            }
        }
    }
    impl Dispatch<XdgPopup, ()> for App {
        fn event(
            app: &mut Self,
            _: &XdgPopup,
            event: xdg_popup::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_popup::Event::Configure { x, y, width, height } = event {
                app.popup_configure = Some((x, y, width, height));
            }
        }
    }
    impl Dispatch<WlPointer, ()> for App {
        fn event(
            app: &mut Self,
            _: &WlPointer,
            event: wl_pointer::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_pointer::Event::Enter { surface, .. } = &event {
                app.pointer_focus = Some(surface.id());
            } else if matches!(event, wl_pointer::Event::Leave { .. }) {
                app.pointer_focus = None;
            } else if matches!(
                event,
                wl_pointer::Event::Button {
                    state: wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed),
                    ..
                }
            ) && let Some(focus) = app.pointer_focus.clone()
            {
                app.presses.push(focus);
            }
        }
    }
    delegate_noop!(App: ignore WlSurface);
    delegate_noop!(App: ignore WlCompositor);
    delegate_noop!(App: ignore WlOutput);
    delegate_noop!(App: ignore WlSeat);
    delegate_noop!(App: ignore WlShm);
    delegate_noop!(App: ignore WlShmPool);
    delegate_noop!(App: ignore WlBuffer);
    delegate_noop!(App: ignore XdgPositioner);

    #[expect(
        clippy::arithmetic_side_effects,
        reason = "buffer sizes are small test constants"
    )]
    fn fill(shm: &WlShm, surface: &WlSurface, handle: &QueueHandle<App>, size: (i32, i32), pixel: [u8; 4]) {
        let bytes = size.0 * size.1 * 4;
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&pixel.repeat(usize::try_from(size.0 * size.1).unwrap()))
            .unwrap();
        let pool = shm.create_pool(file.as_fd(), bytes, handle, ());
        let buffer = pool.create_buffer(
            0,
            size.0,
            size.1,
            size.0 * 4,
            wl_shm::Format::Argb8888,
            handle,
            (),
        );
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, size.0, size.1);
        surface.commit();
    }

    #[derive(Debug, Clone)]
    struct Drawn {
        popup: (i32, i32, i32, i32),
        popup_surface: wayland_client::backend::ObjectId,
    }

    #[expect(
        clippy::arithmetic_side_effects,
        reason = "positioner values are small test constants"
    )]
    fn dropdown_positioner(
        wm_base: &XdgWmBase,
        handle: &QueueHandle<App>,
        parent_width: i32,
    ) -> XdgPositioner {
        let positioner = wm_base.create_positioner(handle, ());
        positioner.set_size(OUTPUT_WIDTH * 3 / 4, 120);
        positioner.set_anchor_rect(parent_width - 40, 10, 40, 20);
        positioner.set_anchor(Anchor::BottomRight);
        positioner.set_gravity(Gravity::BottomRight);
        positioner.set_constraint_adjustment(ConstraintAdjustment::SlideX | ConstraintAdjustment::SlideY);
        positioner
    }

    #[expect(
        clippy::arithmetic_side_effects,
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "test helper: one client session driven by channels"
    )]
    fn client(
        stream: UnixStream,
        popup_mapped: bool,
        mapped: &mpsc::Sender<()>,
        settled: &mpsc::Receiver<()>,
        drawn: &mpsc::Sender<Drawn>,
        close: &mpsc::Receiver<()>,
        closed: &mpsc::Sender<()>,
        stop: &mpsc::Receiver<()>,
    ) -> App {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 3..=3, ()).unwrap();
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
        let seat: WlSeat = globals.bind(&handle, 1..=5, ()).unwrap();
        let _pointer = seat.get_pointer(&handle, ());
        let mut app = App::default();
        let surface = compositor.create_surface(&handle, ());
        let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg.get_toplevel(&handle, ());
        toplevel.set_app_id(APP_ID.into());
        surface.commit();
        while !app.surface_configured {
            let _configured = queue.roundtrip(&mut app).unwrap();
        }
        let draw = |state: &App| {
            let (width, height) = state.toplevel_size.unwrap_or((300, 300));
            fill(&shm, &surface, &handle, (width + EXCESS, height), TOPLEVEL_PIXEL);
            xdg.set_window_geometry(0, 0, width, height);
            surface.commit();
            width
        };
        let _first = draw(&app);
        let _mapped = queue.roundtrip(&mut app).unwrap();
        mapped.send(()).unwrap();
        while settled.try_recv().is_err() {
            let _dispatched = queue.roundtrip(&mut app).unwrap();
        }
        let width = draw(&app);
        let _redrawn = queue.roundtrip(&mut app).unwrap();
        let positioner = dropdown_positioner(&wm_base, &handle, width);
        let popup_surface = compositor.create_surface(&handle, ());
        let popup_xdg = wm_base.get_xdg_surface(&popup_surface, &handle, ());
        let popup = popup_xdg.get_popup(Some(&xdg), &positioner, &handle, ());
        popup_surface.commit();
        while app.popup_configure.is_none() {
            let _configured = queue.roundtrip(&mut app).unwrap();
        }
        let placed = app.popup_configure.unwrap();
        if popup_mapped {
            fill(&shm, &popup_surface, &handle, (placed.2, placed.3), POPUP_PIXEL);
        }
        let _drawn = queue.roundtrip(&mut app).unwrap();
        drawn
            .send(Drawn {
                popup: placed,
                popup_surface: popup_surface.id(),
            })
            .unwrap();
        while stop.try_recv().is_err() {
            if close.try_recv().is_ok() {
                popup.destroy();
                popup_xdg.destroy();
                popup_surface.destroy();
                let _closed = queue.roundtrip(&mut app).unwrap();
                closed.send(()).unwrap();
            }
            let _dispatched = queue.roundtrip(&mut app).unwrap();
        }
        app
    }

    fn neighbour(stream: UnixStream, mapped: &mpsc::Sender<()>, stop: &mpsc::Receiver<()>) {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 3..=3, ()).unwrap();
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
        let mut app = App::default();
        let surface = compositor.create_surface(&handle, ());
        let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg.get_toplevel(&handle, ());
        toplevel.set_app_id(NEIGHBOUR_APP_ID.into());
        surface.commit();
        while !app.surface_configured {
            let _configured = queue.roundtrip(&mut app).unwrap();
        }
        let mut drawn = None;
        let mut announced = false;
        while stop.try_recv().is_err() {
            let size = app.toplevel_size.unwrap_or((300, 300));
            if drawn != Some(size) {
                fill(&shm, &surface, &handle, size, NEIGHBOUR_PIXEL);
                drawn = Some(size);
            }
            let _dispatched = queue.roundtrip(&mut app).unwrap();
            if !announced {
                mapped.send(()).unwrap();
                announced = true;
            }
        }
    }

    fn pump(display: &mut Display<Compositor>, compositor: &mut Compositor) {
        let _dispatched = display.dispatch_clients(compositor).unwrap();
        compositor.space.refresh();
        display.flush_clients().unwrap();
        thread::sleep(Duration::from_millis(1));
    }

    fn headless() -> (Display<Compositor>, Compositor) {
        let display = Display::<Compositor>::new().unwrap();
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
        compositor.use_driver_clock();
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(&format!(
                "app_id = '{APP_ID}'\n[buttons]\n[pointer]\nphysical = true"
            ))
            .unwrap(),
        ]);
        (display, compositor)
    }

    type AfterClose = Box<dyn FnOnce(&Compositor)>;

    #[derive(Debug, Clone, Copy)]
    pub struct Scene {
        pub tile: Rectangle<i32, Logical>,
        pub popup: Rectangle<i32, Logical>,
    }

    #[derive(Debug)]
    pub struct Seen {
        pub presses_on_popup: Vec<bool>,
    }

    #[must_use]
    pub fn with_popup_past_its_tile(act: impl FnOnce(&mut Compositor, Scene)) -> Seen {
        run(false, true, act, None)
    }

    #[must_use]
    pub fn with_popup_over_a_later_neighbour(act: impl FnOnce(&mut Compositor, Scene)) -> Seen {
        run(true, true, act, None)
    }

    #[must_use]
    pub fn with_unmapped_popup_over_a_later_neighbour(act: impl FnOnce(&mut Compositor, Scene)) -> Seen {
        run(true, false, act, None)
    }

    #[must_use]
    pub fn with_popup_closed_over_a_later_neighbour(after: impl FnOnce(&Compositor) + 'static) -> Seen {
        run(true, true, |_, _| {}, Some(Box::new(after)))
    }

    #[must_use]
    pub fn stacked_app_ids(compositor: &Compositor) -> Vec<Option<String>> {
        compositor.space.elements().map(|window| app_id(window)).collect()
    }

    pub const DROPDOWN_APP_ID: &str = APP_ID;
    pub const LATER_NEIGHBOUR_APP_ID: &str = NEIGHBOUR_APP_ID;

    fn app_id(window: &smithay::desktop::Window) -> Option<String> {
        let toplevel = window.toplevel()?;
        smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()?
                .lock()
                .ok()?
                .app_id
                .clone()
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "test helper: one client session from start to stop"
    )]
    fn run(
        with_neighbour: bool,
        popup_mapped: bool,
        act: impl FnOnce(&mut Compositor, Scene),
        after_close: Option<AfterClose>,
    ) -> Seen {
        let (mut display, mut compositor) = headless();
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (mapped_sender, mapped) = mpsc::channel();
        let (settle, settled) = mpsc::channel();
        let (drawn_sender, drawn) = mpsc::channel();
        let (close, close_received) = mpsc::channel();
        let (closed_sender, closed) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let thread = thread::spawn(move || {
            client(
                stream,
                popup_mapped,
                &mapped_sender,
                &settled,
                &drawn_sender,
                &close_received,
                &closed_sender,
                &stopped,
            )
        });
        let started = Instant::now();
        while mapped.try_recv().is_err() {
            assert!(started.elapsed() < Duration::from_secs(5), "client timed out");
            pump(&mut display, &mut compositor);
        }
        let (stop_neighbour, neighbour_stopped) = mpsc::channel();
        let neighbour_thread = with_neighbour.then(|| {
            let (neighbour_server, neighbour_stream) = UnixStream::pair().unwrap();
            let _neighbour_client = display
                .handle()
                .insert_client(neighbour_server, Arc::new(ClientState::default()))
                .unwrap();
            let (neighbour_sender, neighbour_mapped) = mpsc::channel();
            let spawned =
                thread::spawn(move || neighbour(neighbour_stream, &neighbour_sender, &neighbour_stopped));
            while neighbour_mapped.try_recv().is_err() {
                assert!(started.elapsed() < Duration::from_secs(5), "neighbour timed out");
                pump(&mut display, &mut compositor);
            }
            compositor.apply_layout_command(tehuti_core::layout::Command::FocusColumnFirst);
            spawned
        });
        compositor.handle(&tehuti_protocol::Event::Tick {
            elapsed: Duration::from_secs(5),
        });
        pump(&mut display, &mut compositor);
        settle.send(()).unwrap();
        let drawn = loop {
            if let Ok(drawn) = drawn.try_recv() {
                break drawn;
            }
            assert!(started.elapsed() < Duration::from_secs(5), "client timed out");
            pump(&mut display, &mut compositor);
        };
        let window = compositor
            .space
            .elements()
            .find(|window| app_id(window).as_deref() == Some(APP_ID))
            .unwrap()
            .clone();
        let location = compositor.space.element_location(&window).unwrap();
        let tile = Rectangle::new(location, window.layout_size());
        let (x, y, width, height) = drawn.popup;
        let popup = Rectangle::new(
            smithay::utils::Point::from((location.x.saturating_add(x), location.y.saturating_add(y))),
            (width, height).into(),
        );
        let scene = Scene { tile, popup };
        assert!(
            tile.intersection(popup) != Some(popup),
            "the popup reaches past its tile: {scene:?}"
        );
        act(&mut compositor, scene);
        for _ in 0..20 {
            pump(&mut display, &mut compositor);
        }
        if let Some(after_close) = after_close {
            close.send(()).unwrap();
            while closed.try_recv().is_err() {
                assert!(started.elapsed() < Duration::from_secs(10), "client timed out");
                pump(&mut display, &mut compositor);
            }
            pump(&mut display, &mut compositor);
            after_close(&compositor);
        }
        stop.send(()).unwrap();
        stop_neighbour.send(()).unwrap_or_default();
        while !thread.is_finished()
            || neighbour_thread
                .as_ref()
                .is_some_and(|other| !other.is_finished())
        {
            pump(&mut display, &mut compositor);
        }
        if let Some(neighbour_thread) = neighbour_thread {
            neighbour_thread.join().unwrap();
        }
        let app = thread.join().unwrap();
        Seen {
            presses_on_popup: app
                .presses
                .iter()
                .map(|surface| *surface == drawn.popup_surface)
                .collect(),
        }
    }

    #[must_use]
    #[expect(
        clippy::missing_panics_doc,
        reason = "test helper: a panic is the failure report"
    )]
    pub fn drawn_rectangles(compositor: &Compositor) -> Vec<Rectangle<i32, Logical>> {
        use smithay::backend::renderer::{element::Element, pixman::PixmanRenderer};
        let mut renderer = PixmanRenderer::new().unwrap();
        let scale = smithay::utils::Scale::from(1.0);
        compositor
            .space
            .render_elements_for_region(
                &mut renderer,
                &Rectangle::from_size((OUTPUT_WIDTH, OUTPUT_HEIGHT).into()),
                scale,
                1.0,
            )
            .iter()
            .map(|element| {
                let geometry = element.geometry(scale);
                Rectangle::new(
                    (geometry.loc.x, geometry.loc.y).into(),
                    (geometry.size.w, geometry.size.h).into(),
                )
            })
            .collect()
    }
}

use smithay::utils::Rectangle;
use support::{
    DROPDOWN_APP_ID, LATER_NEIGHBOUR_APP_ID, OUTPUT_WIDTH, drawn_rectangles, stacked_app_ids,
    with_popup_closed_over_a_later_neighbour, with_popup_over_a_later_neighbour, with_popup_past_its_tile,
    with_unmapped_popup_over_a_later_neighbour,
};

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn a_popup_past_its_tile_renders_in_full() {
    let _seen = with_popup_past_its_tile(|compositor, scene| {
        assert_eq!(
            scene.popup.loc.x + scene.popup.size.w,
            OUTPUT_WIDTH,
            "the popup slid to the output edge: {scene:?}"
        );
        let drawn = drawn_rectangles(compositor);
        assert!(
            drawn.contains(&scene.popup),
            "the popup is drawn in full: {scene:?} drew {drawn:?}"
        );
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn a_press_on_a_popup_past_its_tile_reaches_the_popup() {
    let seen = with_popup_past_its_tile(|compositor, scene| {
        let tile_right = scene.tile.loc.x + scene.tile.size.w;
        let x = f64::from(tile_right.max(scene.popup.loc.x) + scene.popup.loc.x + scene.popup.size.w) / 2.0;
        let y = f64::from(scene.popup.loc.y) + f64::from(scene.popup.size.h) / 2.0;
        assert!(
            f64::from(tile_right) < x,
            "the press lands outside the tile: {scene:?}"
        );
        compositor.host_pointer_absolute(x / f64::from(OUTPUT_WIDTH), y / f64::from(support::OUTPUT_HEIGHT));
        compositor.host_pointer_button(tehuti_core::dispatch::PointerButton::Left, true);
        compositor.host_pointer_button(tehuti_core::dispatch::PointerButton::Left, false);
    });
    assert_eq!(seen.presses_on_popup, vec![true], "{seen:?}");
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn a_window_surface_stays_cropped_to_its_tile() {
    let _seen = with_popup_past_its_tile(|compositor, scene| {
        let drawn = drawn_rectangles(compositor);
        let (popups, surfaces): (Vec<&Rectangle<i32, smithay::utils::Logical>>, Vec<_>) =
            drawn.iter().partition(|rectangle| **rectangle == scene.popup);
        assert_eq!(
            popups.len(),
            1,
            "the popup is drawn past the tile: {scene:?} drew {drawn:?}"
        );
        assert!(!surfaces.is_empty(), "the window surface is drawn");
        for surface in surfaces {
            assert!(
                scene.tile.contains_rect(*surface),
                "the window surface, drawn {}px wider, stays in its tile: {scene:?} drew {surface:?}",
                support::EXCESS
            );
        }
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn a_screenshot_shows_a_popup_past_its_tile() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("popup.png");
    let shot = path.clone();
    let mut tile = Rectangle::default();
    let mut popup = Rectangle::default();
    let _seen = with_popup_past_its_tile(|compositor, scene| {
        tile = scene.tile;
        popup = scene.popup;
        let mut driver =
            tehuti::driver::Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let _captured = driver
            .execute(compositor, tehuti::driver::Request::Shot { path: shot })
            .unwrap();
    });
    let image = image::open(path).unwrap().to_rgba8();
    let y = u32::try_from(popup.loc.y + popup.size.h / 2).unwrap();
    let green = |x: i32| {
        let pixel = image.get_pixel(u32::try_from(x).unwrap(), y).0;
        pixel[1] > 200 && pixel[0] < 60 && pixel[2] < 60
    };
    let tile_right = tile.loc.x + tile.size.w;
    let outside: Vec<i32> = (tile_right.max(popup.loc.x)..popup.loc.x + popup.size.w).collect();
    let inside: Vec<i32> =
        (popup.loc.x..tile_right.min(popup.loc.x + popup.size.w).saturating_sub(8)).collect();
    assert!(!outside.is_empty(), "part of the popup lies outside the tile");
    let missing: Vec<i32> = outside
        .iter()
        .chain(&inside)
        .copied()
        .filter(|x: &i32| !green(*x))
        .collect();
    assert!(
        missing.is_empty(),
        "the screenshot shows the popup across its row; missing at x {missing:?}, tile {tile:?}, popup {popup:?}"
    );
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "named like the acceptance checks beside it"
)]
fn a_popup_over_a_later_neighbour_is_drawn_and_pressed_on_top() {
    let seen = with_popup_over_a_later_neighbour(|compositor, scene| {
        let tile_right = scene.tile.loc.x + scene.tile.size.w;
        let outside = Rectangle::new(
            (tile_right.max(scene.popup.loc.x), scene.popup.loc.y).into(),
            (
                scene.popup.loc.x + scene.popup.size.w - tile_right.max(scene.popup.loc.x),
                scene.popup.size.h,
            )
                .into(),
        );
        let drawn = drawn_rectangles(compositor);
        let front = drawn.iter().find(|rectangle| rectangle.overlaps(outside));
        assert_eq!(
            front,
            Some(&scene.popup),
            "the popup is drawn above the neighbour: {scene:?} drew {drawn:?}"
        );
        let x = f64::from(outside.loc.x) + f64::from(outside.size.w) / 2.0;
        let y = f64::from(outside.loc.y) + f64::from(outside.size.h) / 2.0;
        compositor.host_pointer_absolute(x / f64::from(OUTPUT_WIDTH), y / f64::from(support::OUTPUT_HEIGHT));
        compositor.host_pointer_button(tehuti_core::dispatch::PointerButton::Left, true);
        compositor.host_pointer_button(tehuti_core::dispatch::PointerButton::Left, false);
    });
    assert_eq!(seen.presses_on_popup, vec![true], "{seen:?}");
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "named like the acceptance checks beside it"
)]
fn a_closed_popup_leaves_its_window_in_layout_order() {
    let _seen = with_popup_closed_over_a_later_neighbour(|compositor| {
        assert_eq!(
            stacked_app_ids(compositor),
            vec![
                Some(DROPDOWN_APP_ID.to_owned()),
                Some(LATER_NEIGHBOUR_APP_ID.to_owned())
            ],
            "back to front, once the popup is gone"
        );
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "named like the acceptance checks beside it"
)]
fn an_unmapped_popup_leaves_its_window_in_layout_order() {
    let _seen = with_unmapped_popup_over_a_later_neighbour(|compositor, _| {
        assert_eq!(
            stacked_app_ids(compositor),
            vec![
                Some(DROPDOWN_APP_ID.to_owned()),
                Some(LATER_NEIGHBOUR_APP_ID.to_owned())
            ],
            "back to front, while the popup has no buffer"
        );
    });
}
