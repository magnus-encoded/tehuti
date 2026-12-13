//! A headless compositor and one plain Wayland client on its own thread.

#![expect(
    clippy::must_use_candidate,
    clippy::missing_panics_doc,
    clippy::missing_errors_doc,
    reason = "test helper: panics are the failure report and results are not optional"
)]

use core::time::Duration;
use std::{
    os::unix::net::UnixStream,
    process::{Command, Stdio},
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
    Connection, Dispatch, EventQueue, QueueHandle,
    backend::protocol::ProtocolError,
    delegate_noop,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_compositor::WlCompositor, wl_output::WlOutput, wl_pointer::WlPointer, wl_registry::WlRegistry,
        wl_seat::WlSeat, wl_surface::WlSurface,
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup::{self, XdgPopup},
    xdg_positioner::XdgPositioner,
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::XdgToplevel,
    xdg_wm_base::{self, XdgWmBase},
};

const CLIENT_LIMIT: Duration = Duration::from_secs(10);

/// An event the client received, in the order it arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    SurfaceConfigure(u32),
    PopupConfigure,
    Repositioned(u32),
    PopupDone,
}

/// The client's state: what it saw, and whether it acks each surface configure itself.
#[derive(Debug, Default)]
pub struct App {
    pub seen: Vec<Seen>,
    pub manual_ack: bool,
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
        base: &XdgWmBase,
        event: xdg_wm_base::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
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
            app.seen.push(Seen::SurfaceConfigure(serial));
            if !app.manual_ack {
                surface.ack_configure(serial);
            }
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
            xdg_popup::Event::Configure { .. } => app.seen.push(Seen::PopupConfigure),
            xdg_popup::Event::Repositioned { token } => app.seen.push(Seen::Repositioned(token)),
            xdg_popup::Event::PopupDone => app.seen.push(Seen::PopupDone),
            _ => {}
        }
    }
}
delegate_noop!(App: ignore WlSurface);
delegate_noop!(App: ignore WlCompositor);
delegate_noop!(App: ignore WlOutput);
delegate_noop!(App: ignore WlSeat);
delegate_noop!(App: ignore WlPointer);
delegate_noop!(App: ignore XdgToplevel);
delegate_noop!(App: ignore XdgPositioner);

/// The client's connection with the core and shell globals bound.
#[derive(Debug)]
pub struct Shell {
    pub connection: Connection,
    pub queue: EventQueue<App>,
    pub handle: QueueHandle<App>,
    pub globals: GlobalList,
    pub app: App,
    pub compositor: WlCompositor,
    pub wm_base: XdgWmBase,
}

impl Shell {
    fn connect(stream: UnixStream) -> Self {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let compositor = globals.bind(&handle, 1..=6, ()).unwrap();
        let wm_base = globals.bind(&handle, 1..=6, ()).unwrap();
        Self {
            connection,
            queue,
            handle,
            globals,
            app: App::default(),
            compositor,
            wm_base,
        }
    }

    /// Waits for the compositor to answer every request sent so far.
    pub fn roundtrip(&mut self) -> Result<(), ProtocolError> {
        self.queue.roundtrip(&mut self.app).map(|_| ()).map_err(|_| {
            self.connection
                .protocol_error()
                .expect("the connection ended without a protocol error")
        })
    }

    /// A mapped toplevel: committed, configured and acked.
    pub fn toplevel(&mut self) -> (WlSurface, XdgSurface, XdgToplevel) {
        let surface = self.compositor.create_surface(&self.handle, ());
        let xdg = self.wm_base.get_xdg_surface(&surface, &self.handle, ());
        let toplevel = xdg.get_toplevel(&self.handle, ());
        surface.commit();
        self.roundtrip().unwrap();
        (surface, xdg, toplevel)
    }

    pub fn positioner(&self, offset: (i32, i32)) -> XdgPositioner {
        let positioner = self.wm_base.create_positioner(&self.handle, ());
        positioner.set_size(120, 80);
        positioner.set_anchor_rect(10, 10, 40, 20);
        positioner.set_offset(offset.0, offset.1);
        positioner
    }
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
            size: (800, 600).into(),
            refresh: 60_000,
        },
        1,
    );
    compositor.space.map_output(&output, (0, 0));
    compositor.output = Some(output);
    compositor.fill_output();
    (display, compositor)
}

/// Runs `body` as a client of a fresh headless compositor and returns its result.
pub fn run<T: Send + 'static>(body: impl FnOnce(&mut Shell) -> T + Send + 'static) -> T {
    let (mut display, mut compositor) = headless();
    let (server, stream) = UnixStream::pair().unwrap();
    let _client = display
        .handle()
        .insert_client(server, Arc::new(ClientState::default()))
        .unwrap();
    let (done, received) = mpsc::channel();
    let thread = thread::spawn(move || {
        let mut shell = Shell::connect(stream);
        done.send(body(&mut shell)).unwrap();
    });
    let started = Instant::now();
    let result = loop {
        if let Ok(result) = received.try_recv() {
            break result;
        }
        assert!(started.elapsed() < CLIENT_LIMIT, "client timed out");
        let _dispatched = display.dispatch_clients(&mut compositor).unwrap();
        compositor.space.refresh();
        display.flush_clients().unwrap();
        thread::sleep(Duration::from_millis(1));
    };
    thread.join().unwrap();
    result
}

const QUIET: &str = "TEHUTI_OBLIGATION_QUIET";

/// Runs `body` in a child test process with stderr discarded.
///
/// libwayland's default log handler writes each protocol error to stderr, which splits the `test <case> ... ok` line:
/// <https://gitlab.freedesktop.org/wayland/wayland/-/blob/main/src/wayland-util.c>
pub fn quietly(case: &str, body: impl FnOnce()) {
    if std::env::var_os(QUIET).is_some() {
        body();
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([case, "--exact", "--test-threads=1"])
        .env(QUIET, "1")
        .stderr(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(&format!("test {case} ... ok")),
        "{stdout}"
    );
}
