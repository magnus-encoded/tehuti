#![expect(
    clippy::must_use_candidate,
    clippy::missing_panics_doc,
    clippy::missing_errors_doc,
    reason = "test helper: panics are the failure report and results are not optional"
)]

use core::time::Duration;
use std::{
    collections::HashMap,
    fs::File,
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
    input::{SyntheticPad, route},
    scale,
    state::{ClientState, Compositor},
};
use tehuti_protocol::{ButtonName, ButtonState, Event};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::{ObjectId, protocol::ProtocolError},
    delegate_noop,
    globals::{Global, GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_output::WlOutput,
        wl_pointer::{self, WlPointer},
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    wp::primary_selection::zv1::client::{
        zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1,
        zwp_primary_selection_device_v1::{self, ZwpPrimarySelectionDeviceV1},
        zwp_primary_selection_offer_v1::{self, ZwpPrimarySelectionOfferV1},
        zwp_primary_selection_source_v1::{self, ZwpPrimarySelectionSourceV1},
    },
    xdg::shell::client::{
        xdg_popup::{self, XdgPopup},
        xdg_positioner::XdgPositioner,
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::XdgToplevel,
        xdg_wm_base::{self, XdgWmBase},
    },
};

const CLIENT_LIMIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    SurfaceConfigure { surface: XdgSurface, serial: u32 },
    PopupConfigure,
    Repositioned(u32),
    PopupDone,
}

#[derive(Debug, Default)]
pub struct App {
    pub seen: Vec<Seen>,
    pub manual_ack: bool,
    pub sync_done: Vec<u32>,
    pub announced: Vec<Global>,
    pointer_enter: Option<(WlSurface, u32)>,
    pub focus_serial: Option<u32>,
    pub primary_selection: Option<ZwpPrimarySelectionOfferV1>,
    pub primary_selection_events: Vec<Option<ObjectId>>,
    pub primary_offer_types: HashMap<ObjectId, Vec<String>>,
    pub primary_payload: String,
    pub primary_sent: Vec<String>,
    pub primary_cancelled: usize,
}

impl App {
    pub fn current_primary_types(&self) -> Vec<String> {
        self.primary_selection
            .as_ref()
            .and_then(|offer| self.primary_offer_types.get(&offer.id()))
            .cloned()
            .unwrap_or_default()
    }
}

impl Dispatch<WlCallback, u32> for App {
    fn event(
        app: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        tag: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            app.sync_done.push(*tag);
        }
    }
}

impl Dispatch<WlRegistry, ()> for App {
    fn event(
        app: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            app.announced.push(Global {
                name,
                interface,
                version,
            });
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
        if let wl_pointer::Event::Enter { surface, serial, .. } = event {
            app.pointer_enter = Some((surface, serial));
        } else if matches!(event, wl_pointer::Event::Leave { .. }) {
            app.pointer_enter = None;
        }
    }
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
            app.seen.push(Seen::SurfaceConfigure {
                surface: surface.clone(),
                serial,
            });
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
impl Dispatch<WlKeyboard, ()> for App {
    fn event(
        app: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Enter { serial, .. } = event {
            app.focus_serial = Some(serial);
        }
    }
}

impl Dispatch<ZwpPrimarySelectionDeviceV1, ()> for App {
    fn event(
        app: &mut Self,
        _: &ZwpPrimarySelectionDeviceV1,
        event: zwp_primary_selection_device_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_primary_selection_device_v1::Event::DataOffer { offer } => {
                let _previous = app.primary_offer_types.insert(offer.id(), Vec::new());
            }
            zwp_primary_selection_device_v1::Event::Selection { id: selection } => {
                app.primary_selection_events
                    .push(selection.as_ref().map(Proxy::id));
                app.primary_selection = selection;
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(App, ZwpPrimarySelectionDeviceV1, [
        zwp_primary_selection_device_v1::EVT_DATA_OFFER_OPCODE => (ZwpPrimarySelectionOfferV1, ())
    ]);
}

impl Dispatch<ZwpPrimarySelectionOfferV1, ()> for App {
    fn event(
        app: &mut Self,
        offer: &ZwpPrimarySelectionOfferV1,
        event: zwp_primary_selection_offer_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_primary_selection_offer_v1::Event::Offer { mime_type } = event {
            app.primary_offer_types
                .entry(offer.id())
                .or_default()
                .push(mime_type);
        }
    }
}

impl Dispatch<ZwpPrimarySelectionSourceV1, ()> for App {
    fn event(
        app: &mut Self,
        _: &ZwpPrimarySelectionSourceV1,
        event: zwp_primary_selection_source_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_primary_selection_source_v1::Event::Send {
                mime_type,
                fd: descriptor,
            } => {
                let mut writer = File::from(descriptor);
                writer.write_all(app.primary_payload.as_bytes()).unwrap();
                app.primary_sent.push(mime_type);
            }
            zwp_primary_selection_source_v1::Event::Cancelled => {
                app.primary_cancelled = app.primary_cancelled.saturating_add(1);
            }
            _ => {}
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
delegate_noop!(App: ignore XdgToplevel);
delegate_noop!(App: ignore XdgPositioner);
delegate_noop!(App: ignore ZwpPrimarySelectionDeviceManagerV1);

#[derive(Debug)]
pub struct Shell {
    pub connection: Connection,
    pub queue: EventQueue<App>,
    pub handle: QueueHandle<App>,
    pub globals: GlobalList,
    pub app: App,
    pub compositor: WlCompositor,
    pub wm_base: XdgWmBase,
    move_pointer: mpsc::Sender<()>,
}

impl Shell {
    fn connect(stream: UnixStream, move_pointer: mpsc::Sender<()>) -> Self {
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
            move_pointer,
        }
    }

    pub fn roundtrip(&mut self) -> Result<(), ProtocolError> {
        self.queue.roundtrip(&mut self.app).map(|_| ()).map_err(|_| {
            self.connection
                .protocol_error()
                .expect("the connection ended without a protocol error")
        })
    }

    pub fn toplevel(&mut self) -> (WlSurface, XdgSurface, XdgToplevel) {
        let surface = self.compositor.create_surface(&self.handle, ());
        let xdg = self.wm_base.get_xdg_surface(&surface, &self.handle, ());
        let toplevel = xdg.get_toplevel(&self.handle, ());
        surface.commit();
        self.roundtrip().unwrap();
        (surface, xdg, toplevel)
    }

    pub fn commit_buffer(&self, surface: &WlSurface, width: i32, height: i32) {
        let shm: WlShm = self.globals.bind(&self.handle, 1..=1, ()).unwrap();
        let stride = width.checked_mul(4).unwrap();
        let bytes = stride.checked_mul(height).unwrap();
        let file = tempfile::tempfile().unwrap();
        file.set_len(u64::try_from(bytes).unwrap()).unwrap();
        let pool = shm.create_pool(file.as_fd(), bytes, &self.handle, ());
        let buffer = pool.create_buffer(
            0,
            width,
            height,
            stride,
            wl_shm::Format::Xrgb8888,
            &self.handle,
            (),
        );
        surface.attach(Some(&buffer), 0, 0);
        surface.commit();
    }

    pub fn focused_pointer(&mut self) -> (WlPointer, u32, WlSurface) {
        let seat: WlSeat = self.globals.bind(&self.handle, 1..=9, ()).unwrap();
        let pointer = seat.get_pointer(&self.handle, ());
        let (surface, _xdg, _toplevel) = self.toplevel();
        self.commit_buffer(&surface, 800, 600);
        self.roundtrip().unwrap();
        self.move_pointer.send(()).unwrap();
        while self.app.pointer_enter.is_none() {
            let _events = self.queue.blocking_dispatch(&mut self.app).unwrap();
        }
        let (entered, serial) = self.app.pointer_enter.take().unwrap();
        assert_eq!(entered, surface, "the pointer entered the mapped toplevel");
        (pointer, serial, surface)
    }

    pub fn positioner(&self, offset: (i32, i32)) -> XdgPositioner {
        let positioner = self.wm_base.create_positioner(&self.handle, ());
        positioner.set_size(120, 80);
        positioner.set_anchor_rect(10, 10, 40, 20);
        positioner.set_offset(offset.0, offset.1);
        positioner
    }

    pub fn focused_primary_selection(
        &mut self,
    ) -> (
        WlSeat,
        WlKeyboard,
        (WlSurface, XdgSurface, XdgToplevel),
        ZwpPrimarySelectionDeviceManagerV1,
        ZwpPrimarySelectionDeviceV1,
        u32,
    ) {
        let seat: WlSeat = self.globals.bind(&self.handle, 1..=9, ()).unwrap();
        let keyboard = seat.get_keyboard(&self.handle, ());
        let manager: ZwpPrimarySelectionDeviceManagerV1 = self.globals.bind(&self.handle, 1..=1, ()).unwrap();
        let device = manager.get_device(&seat, &self.handle, ());
        let (surface, xdg, toplevel) = self.toplevel();
        self.commit_buffer(&surface, 800, 600);
        self.roundtrip().unwrap();
        let serial = self
            .app
            .focus_serial
            .expect("the mapped toplevel receives keyboard focus");
        (seat, keyboard, (surface, xdg, toplevel), manager, device, serial)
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

fn enter_window(compositor: &mut Compositor) {
    let mut pad = SyntheticPad::default();
    for _ in 0..2 {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::Select,
                state,
            });
        }
    }
    route(compositor, &mut pad).unwrap();
    compositor.host_pointer_absolute(0.25, 0.25);
}

pub fn run<T: Send + 'static>(body: impl FnOnce(&mut Shell) -> T + Send + 'static) -> T {
    let (mut display, mut compositor) = headless();
    let (server, stream) = UnixStream::pair().unwrap();
    let _client = display
        .handle()
        .insert_client(server, Arc::new(ClientState::default()))
        .unwrap();
    let (move_pointer, mapped) = mpsc::channel();
    let thread = thread::spawn(move || body(&mut Shell::connect(stream, move_pointer)));
    let started = Instant::now();
    while !thread.is_finished() {
        assert!(started.elapsed() < CLIENT_LIMIT, "client timed out");
        let _dispatched = display.dispatch_clients(&mut compositor).unwrap();
        compositor.space.refresh();
        if mapped.try_recv().is_ok() {
            enter_window(&mut compositor);
        }
        display.flush_clients().unwrap();
        thread::sleep(Duration::from_millis(1));
    }
    thread.join().unwrap()
}
