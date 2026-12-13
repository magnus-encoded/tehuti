//! `xdg_popup.reposition` through a real Wayland client: <https://wayland.app/protocols/xdg-shell#xdg_popup:request:reposition>

#[cfg(test)]
pub mod support {
    use core::time::Duration;
    use std::{
        os::unix::net::UnixStream,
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
            wl_compositor::WlCompositor, wl_output::WlOutput, wl_registry::WlRegistry, wl_surface::WlSurface,
        },
    };
    use wayland_protocols::xdg::shell::client::{
        xdg_popup::{self, XdgPopup},
        xdg_positioner::{ConstraintAdjustment, XdgPositioner},
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::XdgToplevel,
        xdg_wm_base::{self, XdgWmBase},
    };

    pub const OUTPUT_WIDTH: i32 = 800;
    pub const OUTPUT_HEIGHT: i32 = 600;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Seen {
        Repositioned(u32),
        PopupConfigure { x: i32, y: i32, width: i32, height: i32 },
        SurfaceConfigure,
    }

    #[derive(Default)]
    struct App {
        seen: Vec<Seen>,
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
                app.seen.push(Seen::SurfaceConfigure);
                surface.ack_configure(serial);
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
            match event {
                xdg_popup::Event::Repositioned { token } => app.seen.push(Seen::Repositioned(token)),
                xdg_popup::Event::Configure { x, y, width, height } => {
                    app.seen.push(Seen::PopupConfigure { x, y, width, height });
                }
                xdg_popup::Event::PopupDone | _ => {}
            }
        }
    }
    delegate_noop!(App: ignore WlSurface);
    delegate_noop!(App: ignore WlCompositor);
    delegate_noop!(App: ignore WlOutput);
    delegate_noop!(App: ignore XdgToplevel);
    delegate_noop!(App: ignore XdgPositioner);

    #[derive(Debug, Clone, Copy)]
    pub struct Placement {
        pub size: (i32, i32),
        pub anchor_rect: (i32, i32, i32, i32),
        pub offset: (i32, i32),
        pub adjustment: ConstraintAdjustment,
    }

    fn positioner(wm_base: &XdgWmBase, handle: &QueueHandle<App>, placement: &Placement) -> XdgPositioner {
        let positioner = wm_base.create_positioner(handle, ());
        positioner.set_size(placement.size.0, placement.size.1);
        let (x, y, width, height) = placement.anchor_rect;
        positioner.set_anchor_rect(x, y, width, height);
        positioner.set_offset(placement.offset.0, placement.offset.1);
        positioner.set_constraint_adjustment(placement.adjustment);
        positioner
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
        (display, compositor)
    }

    #[must_use]
    #[expect(
        clippy::missing_panics_doc,
        reason = "test helper: a panic is the failure report"
    )]
    pub fn reposition_events(first: &Placement, second: &Placement, token: u32) -> Reposition {
        let (mut display, mut compositor) = headless();
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (done, received) = mpsc::channel();
        let (first, second) = (*first, *second);
        let thread = thread::spawn(move || {
            let connection = Connection::from_socket(stream).unwrap();
            let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
            let handle = queue.handle();
            let wl_compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
            let wm_base: XdgWmBase = globals.bind(&handle, 3..=3, ()).unwrap();
            let mut app = App::default();
            let surface = wl_compositor.create_surface(&handle, ());
            let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
            let toplevel = xdg.get_toplevel(&handle, ());
            toplevel.set_app_id("org.example.Dropdown".into());
            surface.commit();
            let _configured = queue.roundtrip(&mut app).unwrap();
            let popup_surface = wl_compositor.create_surface(&handle, ());
            let popup_xdg = wm_base.get_xdg_surface(&popup_surface, &handle, ());
            let popup = popup_xdg.get_popup(Some(&xdg), &positioner(&wm_base, &handle, &first), &handle, ());
            popup_surface.commit();
            let _popup_configured = queue.roundtrip(&mut app).unwrap();
            app.seen.clear();
            popup.reposition(&positioner(&wm_base, &handle, &second), token);
            let _answered = queue.roundtrip(&mut app).unwrap();
            done.send(app.seen.clone()).unwrap();
            drop((popup, popup_xdg, popup_surface, toplevel, xdg, surface));
        });
        let started = Instant::now();
        let seen = loop {
            if let Ok(seen) = received.try_recv() {
                break seen;
            }
            assert!(started.elapsed() < Duration::from_secs(5), "client timed out");
            let _dispatched = display.dispatch_clients(&mut compositor).unwrap();
            compositor.space.refresh();
            display.flush_clients().unwrap();
            thread::sleep(Duration::from_millis(1));
        };
        thread.join().unwrap();
        let parent = compositor
            .space
            .elements()
            .next()
            .and_then(|window| compositor.space.element_location(window))
            .map(|location| (location.x, location.y));
        Reposition { seen, parent }
    }

    #[derive(Debug)]
    pub struct Reposition {
        pub seen: Vec<Seen>,
        pub parent: Option<(i32, i32)>,
    }

    pub const DROPDOWN: Placement = Placement {
        size: (120, 80),
        anchor_rect: (10, 10, 40, 20),
        offset: (0, 0),
        adjustment: ConstraintAdjustment::empty(),
    };
}

use support::{DROPDOWN, OUTPUT_HEIGHT, OUTPUT_WIDTH, Placement, Reposition, Seen, reposition_events};
use wayland_protocols::xdg::shell::client::xdg_positioner::ConstraintAdjustment;

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn a_repositioned_popup_receives_its_token_and_configures() {
    let moved = Placement {
        offset: (30, 40),
        ..DROPDOWN
    };
    let seen = reposition_events(&DROPDOWN, &moved, 7).seen;
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Repositioned(7),
                Seen::PopupConfigure { .. },
                Seen::SurfaceConfigure
            ]
        ),
        "{seen:?}"
    );
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn a_repositioned_popup_follows_the_new_positioner_within_the_output() {
    let past_the_bottom_right = Placement {
        size: (200, 150),
        anchor_rect: (OUTPUT_WIDTH - 100, OUTPUT_HEIGHT - 40, 50, 30),
        offset: (5, 7),
        adjustment: ConstraintAdjustment::SlideX | ConstraintAdjustment::SlideY,
    };
    let Reposition { seen, parent } = reposition_events(&DROPDOWN, &past_the_bottom_right, 1);
    let (parent_x, parent_y) = parent.expect("the parent window is placed");
    let configured = seen.iter().find_map(|event| match *event {
        Seen::PopupConfigure { x, y, width, height } => Some((parent_x + x, parent_y + y, width, height)),
        Seen::Repositioned(_) | Seen::SurfaceConfigure => None,
    });
    let slid_into_the_bottom_right_corner = (OUTPUT_WIDTH - 200, OUTPUT_HEIGHT - 150, 200, 150);
    assert_eq!(
        configured,
        Some(slid_into_the_bottom_right_corner),
        "{seen:?} parent {parent:?}"
    );
}
