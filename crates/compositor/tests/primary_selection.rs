#![cfg(test)]

#[path = "obligations/data_control.rs"]
pub mod data_control;
pub mod harness;

use data_control::{ext, wlr};

use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{Arc, mpsc},
};

use smithay::reexports::wayland_server::Display;
use tehuti::state::{ClientState, Compositor};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    backend::ObjectId,
    delegate_noop,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::WlDataDeviceManager,
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, ButtonState as PointerState, WlPointer},
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
        wl_shm::{Format, WlShm},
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
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::XdgToplevel,
        xdg_wm_base::{self, XdgWmBase},
    },
};

#[derive(Default)]
struct ClientApp {
    focused: Option<ObjectId>,
    focus_serial: u32,
    pointer_focused: Option<ObjectId>,
    clicks: Vec<(u32, PointerState)>,
    primary_selection: Option<ZwpPrimarySelectionOfferV1>,
    primary_selection_events: Vec<Option<ObjectId>>,
    primary_offer_types: HashMap<ObjectId, Vec<String>>,
    primary_payload: String,
    primary_sent: Vec<String>,
    primary_cancelled: usize,
    clipboard_selection: Option<WlDataOffer>,
    clipboard_offer_types: HashMap<ObjectId, Vec<String>>,
    clipboard_payload: String,
    clipboard_sent: Vec<String>,
    clipboard_cancelled: usize,
}

impl ClientApp {
    fn current_primary_types(&self) -> Vec<String> {
        self.primary_selection
            .as_ref()
            .and_then(|offer| self.primary_offer_types.get(&offer.id()))
            .cloned()
            .unwrap_or_default()
    }

    fn current_clipboard_types(&self) -> Vec<String> {
        self.clipboard_selection
            .as_ref()
            .and_then(|offer| self.clipboard_offer_types.get(&offer.id()))
            .cloned()
            .unwrap_or_default()
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for ClientApp {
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
        match event {
            wl_keyboard::Event::Enter { surface, serial, .. } => {
                app.focused = Some(surface.id());
                app.focus_serial = serial;
            }
            wl_keyboard::Event::Leave { .. } => {
                app.focused = None;
            }
            wl_keyboard::Event::Keymap { .. }
            | wl_keyboard::Event::Key { .. }
            | wl_keyboard::Event::Modifiers { .. }
            | wl_keyboard::Event::RepeatInfo { .. }
            | _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for ClientApp {
    fn event(
        app: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter { surface, .. } => {
                app.pointer_focused = Some(surface.id());
            }
            wl_pointer::Event::Leave { .. } => {
                app.pointer_focused = None;
            }
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(state),
                ..
            } => {
                app.clicks.push((button, state));
            }
            wl_pointer::Event::Motion { .. }
            | wl_pointer::Event::Button { .. }
            | wl_pointer::Event::Axis { .. }
            | wl_pointer::Event::Frame
            | wl_pointer::Event::AxisSource { .. }
            | wl_pointer::Event::AxisStop { .. }
            | wl_pointer::Event::AxisDiscrete { .. }
            | wl_pointer::Event::AxisValue120 { .. }
            | wl_pointer::Event::AxisRelativeDirection { .. }
            | _ => {}
        }
    }
}

impl Dispatch<ZwpPrimarySelectionDeviceV1, ()> for ClientApp {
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
                if let Some(previous) = core::mem::replace(&mut app.primary_selection, selection) {
                    previous.destroy();
                }
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(ClientApp, ZwpPrimarySelectionDeviceV1, [
        zwp_primary_selection_device_v1::EVT_DATA_OFFER_OPCODE => (ZwpPrimarySelectionOfferV1, ())
    ]);
}

impl Dispatch<ZwpPrimarySelectionOfferV1, ()> for ClientApp {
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

impl Dispatch<ZwpPrimarySelectionSourceV1, ()> for ClientApp {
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

impl Dispatch<WlDataDevice, ()> for ClientApp {
    fn event(
        app: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id: offer } => {
                let _previous = app.clipboard_offer_types.insert(offer.id(), Vec::new());
            }
            wl_data_device::Event::Selection { id: selection } => {
                if let Some(previous) = core::mem::replace(&mut app.clipboard_selection, selection) {
                    previous.destroy();
                }
            }
            wl_data_device::Event::Enter { .. }
            | wl_data_device::Event::Leave
            | wl_data_device::Event::Motion { .. }
            | wl_data_device::Event::Drop
            | _ => {}
        }
    }

    wayland_client::event_created_child!(ClientApp, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ())
    ]);
}

impl Dispatch<WlDataOffer, ()> for ClientApp {
    fn event(
        app: &mut Self,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            app.clipboard_offer_types
                .entry(offer.id())
                .or_default()
                .push(mime_type);
        }
    }
}

impl Dispatch<WlDataSource, ()> for ClientApp {
    fn event(
        app: &mut Self,
        _: &WlDataSource,
        event: wl_data_source::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send {
                mime_type,
                fd: descriptor,
            } => {
                let mut writer = File::from(descriptor);
                writer.write_all(app.clipboard_payload.as_bytes()).unwrap();
                app.clipboard_sent.push(mime_type);
            }
            wl_data_source::Event::Cancelled => {
                app.clipboard_cancelled = app.clipboard_cancelled.saturating_add(1);
            }
            wl_data_source::Event::Target { .. }
            | wl_data_source::Event::DndDropPerformed
            | wl_data_source::Event::DndFinished
            | wl_data_source::Event::Action { .. }
            | _ => {}
        }
    }
}

delegate_noop!(ClientApp: ignore WlCompositor);
delegate_noop!(ClientApp: ignore WlSurface);
delegate_noop!(ClientApp: ignore XdgToplevel);
delegate_noop!(ClientApp: ignore WlSeat);
delegate_noop!(ClientApp: ignore WlShm);
delegate_noop!(ClientApp: ignore WlShmPool);
delegate_noop!(ClientApp: ignore WlBuffer);
delegate_noop!(ClientApp: ignore ZwpPrimarySelectionDeviceManagerV1);
delegate_noop!(ClientApp: ignore WlDataDeviceManager);

struct ConnectedClient {
    _connection: Connection,
    globals: GlobalList,
    queue: EventQueue<ClientApp>,
    handle: QueueHandle<ClientApp>,
    compositor: WlCompositor,
    wm_base: XdgWmBase,
    seat: WlSeat,
    _keyboard: WlKeyboard,
    primary_manager: ZwpPrimarySelectionDeviceManagerV1,
    primary_device: ZwpPrimarySelectionDeviceV1,
    data_manager: WlDataDeviceManager,
    data_device: WlDataDevice,
    app: ClientApp,
    windows: Vec<(WlSurface, XdgSurface, XdgToplevel)>,
}

impl ConnectedClient {
    fn connect(stream: UnixStream) -> Self {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, queue) = registry_queue_init::<ClientApp>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
        let seat: WlSeat = globals.bind(&handle, 1..=5, ()).unwrap();
        let keyboard = seat.get_keyboard(&handle, ());
        let primary_manager: ZwpPrimarySelectionDeviceManagerV1 = globals.bind(&handle, 1..=1, ()).unwrap();
        let primary_device = primary_manager.get_device(&seat, &handle, ());
        let data_manager: WlDataDeviceManager = globals.bind(&handle, 3..=3, ()).unwrap();
        let data_device = data_manager.get_data_device(&seat, &handle, ());
        Self {
            _connection: connection,
            globals,
            queue,
            handle,
            compositor,
            wm_base,
            seat,
            _keyboard: keyboard,
            primary_manager,
            primary_device,
            data_manager,
            data_device,
            app: ClientApp::default(),
            windows: Vec::new(),
        }
    }

    fn roundtrip(&mut self) {
        let _dispatched = self.queue.roundtrip(&mut self.app).unwrap();
    }

    fn open_window(&mut self, app_id: &str) -> ObjectId {
        let surface = self.compositor.create_surface(&self.handle, ());
        let xdg = self.wm_base.get_xdg_surface(&surface, &self.handle, ());
        let toplevel = xdg.get_toplevel(&self.handle, ());
        toplevel.set_title("Test window".into());
        toplevel.set_app_id(app_id.into());
        surface.commit();
        self.roundtrip();
        self.roundtrip();
        let surface_id = surface.id();
        self.windows.push((surface, xdg, toplevel));
        surface_id
    }

    fn set_primary(&mut self, mime: &str, payload: &str) -> ZwpPrimarySelectionSourceV1 {
        self.app.primary_payload = payload.into();
        let source = self.primary_manager.create_source(&self.handle, ());
        source.offer(mime.into());
        self.primary_device
            .set_selection(Some(&source), self.app.focus_serial);
        self.roundtrip();
        source
    }

    fn set_clipboard(&mut self, mime: &str, payload: &str) -> WlDataSource {
        self.app.clipboard_payload = payload.into();
        let source = self.data_manager.create_data_source(&self.handle, ());
        source.offer(mime.into());
        self.data_device
            .set_selection(Some(&source), self.app.focus_serial);
        self.roundtrip();
        source
    }

    fn read_primary(&mut self, mime: &str) -> String {
        self.read_primary_with_owner(mime, || {})
    }

    fn read_primary_with_owner(&mut self, mime: &str, serve: impl FnOnce()) -> String {
        let offer = self
            .app
            .primary_selection
            .as_ref()
            .expect("primary selection offer present");
        let (read_end, write_end) = rustix::pipe::pipe().unwrap();
        offer.receive(mime.into(), write_end.as_fd());
        drop(write_end);
        self.roundtrip();
        serve();
        let mut text = String::new();
        let _bytes = File::from(read_end).read_to_string(&mut text).unwrap();
        text
    }

    fn read_clipboard(&mut self, mime: &str) -> String {
        self.read_clipboard_with_owner(mime, || {})
    }

    fn read_clipboard_with_owner(&mut self, mime: &str, serve: impl FnOnce()) -> String {
        let offer = self
            .app
            .clipboard_selection
            .as_ref()
            .expect("clipboard selection offer present");
        let (read_end, write_end) = rustix::pipe::pipe().unwrap();
        offer.receive(mime.into(), write_end.as_fd());
        drop(write_end);
        self.roundtrip();
        serve();
        let mut text = String::new();
        let _bytes = File::from(read_end).read_to_string(&mut text).unwrap();
        text
    }
}

fn attach_client(display: &Display<Compositor>) -> UnixStream {
    let (server, client) = UnixStream::pair().unwrap();
    let _inserted = display
        .handle()
        .insert_client(server, Arc::new(ClientState::default()))
        .unwrap();
    client
}

#[test]
fn a_client_without_focus_reads_the_clipboard_through_data_control() {
    ext::read_clipboard();
    wlr::read_clipboard();
}

#[test]
fn a_client_without_focus_sets_the_clipboard_through_data_control() {
    ext::set_clipboard();
    wlr::set_clipboard();
}

#[test]
fn data_control_reads_and_sets_the_primary_selection() {
    ext::exchange_primary();
    wlr::exchange_primary();
}

#[test]
fn data_control_reports_a_replaced_selection() {
    ext::replace_selection();
    wlr::replace_selection();
}

#[test]
fn primary_selection_reaches_the_newly_focused_window() {
    let mut display: Display<Compositor> = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let mut harness = harness::Harness::new();
    let first_stream = attach_client(&display);
    let second_stream = attach_client(&display);
    let (selected_tx, selected_rx) = mpsc::channel();

    let first = harness.client(move || {
        let mut client = ConnectedClient::connect(first_stream);
        let surface_id = client.open_window("primary-owner");
        assert_eq!(
            client.app.focused,
            Some(surface_id),
            "first window starts focused"
        );
        let _source = client.set_primary("text/plain", "selected text");
        selected_tx.send(()).unwrap();
        while client.app.primary_sent.is_empty() {
            let _dispatched = client.queue.blocking_dispatch(&mut client.app).unwrap();
        }
        assert_eq!(client.app.primary_sent, ["text/plain"], "owner served text/plain");
    });

    let second = harness.client(move || {
        let mut client = ConnectedClient::connect(second_stream);
        selected_rx.recv().unwrap();
        let surface_id = client.open_window("primary-reader");
        assert_eq!(
            client.app.focused,
            Some(surface_id),
            "second window receives focus"
        );
        assert_eq!(
            client.app.current_primary_types(),
            ["text/plain"],
            "newly focused client sees the primary selection offer"
        );
        assert_eq!(
            client.read_primary("text/plain"),
            "selected text",
            "newly focused client reads the exact selected bytes"
        );
    });

    harness.serve_until_ended(&mut display, &mut compositor, &[&first, &second]);
    first.join();
    second.join();
}

fn run_separate_first_client(
    stream: UnixStream,
    step_one_tx: &mpsc::Sender<()>,
    done_rx: &mpsc::Receiver<()>,
) {
    let mut client = ConnectedClient::connect(stream);
    let surface_id = client.open_window("first-client");
    assert_eq!(
        client.app.focused,
        Some(surface_id),
        "first window starts focused"
    );
    let _clipboard = client.set_clipboard("text/x-clip-one", "clipboard one");
    let _primary = client.set_primary("text/x-primary-one", "primary one");
    step_one_tx.send(()).unwrap();
    while client.app.primary_sent.len() < 2 || client.app.clipboard_sent.is_empty() {
        let _dispatched = client.queue.blocking_dispatch(&mut client.app).unwrap();
    }
    done_rx.recv().unwrap();
    client.roundtrip();
    assert_eq!(
        client.app.primary_cancelled, 0,
        "setting clipboard leaves the primary source active"
    );
    assert_eq!(
        client.app.clipboard_cancelled, 1,
        "replacing clipboard cancels the previous clipboard source"
    );
}

fn run_separate_second_client(
    stream: UnixStream,
    step_one_rx: &mpsc::Receiver<()>,
    step_two_tx: &mpsc::Sender<()>,
) {
    let mut client = ConnectedClient::connect(stream);
    step_one_rx.recv().unwrap();
    let surface_id = client.open_window("second-client");
    assert_eq!(client.app.focused, Some(surface_id), "second window gets focus");
    assert_eq!(
        client.app.current_clipboard_types(),
        ["text/x-clip-one"],
        "setting primary selection left the clipboard intact"
    );
    assert_eq!(
        client.read_clipboard("text/x-clip-one"),
        "clipboard one",
        "clipboard payload is unchanged after setting primary"
    );
    assert_eq!(
        client.app.current_primary_types(),
        ["text/x-primary-one"],
        "primary selection reached second client"
    );
    assert_eq!(
        client.read_primary("text/x-primary-one"),
        "primary one",
        "primary payload reached second client"
    );
    let _clipboard_two = client.set_clipboard("text/x-clip-two", "clipboard two");
    step_two_tx.send(()).unwrap();
    while client.app.clipboard_sent.is_empty() {
        let _dispatched = client.queue.blocking_dispatch(&mut client.app).unwrap();
    }
}

fn run_separate_third_client(
    stream: UnixStream,
    step_two_rx: &mpsc::Receiver<()>,
    done_tx: &mpsc::Sender<()>,
) {
    let mut client = ConnectedClient::connect(stream);
    step_two_rx.recv().unwrap();
    let surface_id = client.open_window("third-client");
    assert_eq!(client.app.focused, Some(surface_id), "third window gets focus");
    assert_eq!(
        client.app.current_clipboard_types(),
        ["text/x-clip-two"],
        "clipboard holds the new clipboard selection"
    );
    assert_eq!(
        client.read_clipboard("text/x-clip-two"),
        "clipboard two",
        "third client reads the new clipboard bytes"
    );
    assert_eq!(
        client.app.current_primary_types(),
        ["text/x-primary-one"],
        "setting clipboard left the primary selection intact"
    );
    assert_eq!(
        client.read_primary("text/x-primary-one"),
        "primary one",
        "third client still reads the original primary selection bytes"
    );
    done_tx.send(()).unwrap();
}

#[test]
fn primary_selection_and_clipboard_stay_separate() {
    let mut display: Display<Compositor> = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let mut harness = harness::Harness::new();
    let first_stream = attach_client(&display);
    let second_stream = attach_client(&display);
    let third_stream = attach_client(&display);
    let (step_one_tx, step_one_rx) = mpsc::channel();
    let (step_two_tx, step_two_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();

    let first = harness.client(move || run_separate_first_client(first_stream, &step_one_tx, &done_rx));
    let second =
        harness.client(move || run_separate_second_client(second_stream, &step_one_rx, &step_two_tx));
    let third = harness.client(move || run_separate_third_client(third_stream, &step_two_rx, &done_tx));

    harness.serve_until_ended(&mut display, &mut compositor, &[&first, &second, &third]);
    first.join();
    second.join();
    third.join();
}

fn run_unfocused_client(
    stream: UnixStream,
    unfocused_mapped_tx: &mpsc::Sender<()>,
    owner_selected_rx: &mpsc::Receiver<()>,
    unfocused_tried_tx: &mpsc::Sender<()>,
) {
    let mut client = ConnectedClient::connect(stream);
    let surface_id = client.open_window("unfocused-client");
    assert_eq!(client.app.focused, Some(surface_id), "initial focus recorded");
    unfocused_mapped_tx.send(()).unwrap();
    owner_selected_rx.recv().unwrap();
    client.roundtrip();
    assert!(client.app.focused.is_none(), "client lost keyboard focus");
    assert!(
        client.app.primary_selection.is_none(),
        "unfocused client gets no primary selection offer"
    );
    assert!(
        client.app.primary_offer_types.is_empty(),
        "unfocused client receives no primary data_offer"
    );
    let _ignored = client.set_primary("text/x-hijack", "from unfocused");
    assert!(
        client.app.primary_selection.is_none(),
        "unfocused set_selection sends no offer"
    );
    unfocused_tried_tx.send(()).unwrap();
}

#[test]
fn an_unfocused_client_gets_no_primary_selection() {
    let mut display: Display<Compositor> = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let mut harness = harness::Harness::new();
    let unfocused_stream = attach_client(&display);
    let owner_stream = attach_client(&display);
    let reader_stream = attach_client(&display);
    let (unfocused_mapped_tx, unfocused_mapped_rx) = mpsc::channel();
    let (owner_selected_tx, owner_selected_rx) = mpsc::channel();
    let (unfocused_tried_tx, unfocused_tried_rx) = mpsc::channel();

    let unfocused = harness.client(move || {
        run_unfocused_client(
            unfocused_stream,
            &unfocused_mapped_tx,
            &owner_selected_rx,
            &unfocused_tried_tx,
        );
    });

    let owner = harness.client(move || {
        let mut client = ConnectedClient::connect(owner_stream);
        unfocused_mapped_rx.recv().unwrap();
        let surface_id = client.open_window("owner-client");
        assert_eq!(client.app.focused, Some(surface_id), "owner took focus");
        let _source = client.set_primary("text/plain", "from focused");
        owner_selected_tx.send(()).unwrap();
        while client.app.primary_sent.is_empty() {
            let _dispatched = client.queue.blocking_dispatch(&mut client.app).unwrap();
        }
        assert_eq!(
            client.app.primary_cancelled, 0,
            "unfocused attempt did not replace the focused selection"
        );
    });

    let reader = harness.client(move || {
        let mut client = ConnectedClient::connect(reader_stream);
        unfocused_tried_rx.recv().unwrap();
        client.roundtrip();
        assert!(
            client.app.primary_selection.is_none(),
            "unmapped client gets no primary selection before focus"
        );
        let surface_id = client.open_window("reader-client");
        assert_eq!(client.app.focused, Some(surface_id), "reader got focus");
        assert_eq!(
            client.app.current_primary_types(),
            ["text/plain"],
            "primary selection still belongs to the focused owner"
        );
        assert_eq!(
            client.read_primary("text/plain"),
            "from focused",
            "reader receives bytes from the focused owner"
        );
    });

    harness.serve_until_ended(&mut display, &mut compositor, &[&unfocused, &owner, &reader]);
    unfocused.join();
    owner.join();
    reader.join();
}

#[test]
fn a_closed_client_clears_its_primary_selection() {
    let mut display: Display<Compositor> = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let mut harness = harness::Harness::new();
    let owner_stream = attach_client(&display);
    let reader_stream = attach_client(&display);
    let (selected_tx, selected_rx) = mpsc::channel();
    let (close_owner_tx, close_owner_rx) = mpsc::channel();

    let owner = harness.client(move || {
        let mut client = ConnectedClient::connect(owner_stream);
        let surface_id = client.open_window("closing-owner");
        assert_eq!(client.app.focused, Some(surface_id), "owner starts focused");
        let _replaced = client.set_primary("text/plain", "replaced");
        let _source = client.set_primary("text/plain", "temporary");
        selected_tx.send(()).unwrap();
        close_owner_rx.recv().unwrap();
    });

    let reader = harness.client(move || {
        let mut client = ConnectedClient::connect(reader_stream);
        selected_rx.recv().unwrap();
        let surface_id = client.open_window("focused-reader");
        assert_eq!(client.app.focused, Some(surface_id), "reader gets focus");
        assert!(
            client.app.primary_selection.is_some(),
            "reader receives the owner's primary selection before disconnect"
        );
        close_owner_tx.send(()).unwrap();
        while client.app.primary_selection.is_some() {
            let _dispatched = client.queue.blocking_dispatch(&mut client.app).unwrap();
        }
        assert_eq!(
            client.app.primary_selection_events.last(),
            Some(&None),
            "focused client was told the primary selection is empty"
        );
    });

    harness.serve_until_ended(&mut display, &mut compositor, &[&owner, &reader]);
    owner.join();
    reader.join();
}

fn attach_shm_buffer(client: &ConnectedClient, surface: &WlSurface, width: i32, height: i32) {
    let shm: WlShm = client.globals.bind(&client.handle, 1..=1, ()).unwrap();
    let stride = width.checked_mul(4).unwrap();
    let bytes = stride.checked_mul(height).unwrap();
    let file = tempfile::tempfile().unwrap();
    file.set_len(u64::try_from(bytes).unwrap()).unwrap();
    let pool = shm.create_pool(file.as_fd(), bytes, &client.handle, ());
    let buffer = pool.create_buffer(0, width, height, stride, Format::Argb8888, &client.handle, ());
    surface.attach(Some(&buffer), 0, 0);
    surface.commit();
}

struct MiddleClickOutcome {
    clicks: Vec<(u32, PointerState)>,
    pointer_focused: Option<ObjectId>,
    focused: Option<ObjectId>,
    target_id: ObjectId,
}

fn run_middle_click_client(stream: UnixStream, ready_tx: &harness::Notifier<()>) -> MiddleClickOutcome {
    let mut client = ConnectedClient::connect(stream);
    let _pointer = client.seat.get_pointer(&client.handle, ());
    let target_id = client.open_window("pointer-target");
    attach_shm_buffer(&client, &client.windows[0].0, 1280, 720);
    client.roundtrip();
    let second_id = client.open_window("other-window");
    attach_shm_buffer(&client, &client.windows[1].0, 1280, 720);
    client.roundtrip();
    assert_eq!(
        client.app.focused,
        Some(second_id),
        "second window starts focused"
    );
    ready_tx.send(()).unwrap();
    while client.app.clicks.len() < 2 {
        let _dispatched = client.queue.blocking_dispatch(&mut client.app).unwrap();
    }
    client.roundtrip();
    MiddleClickOutcome {
        clicks: client.app.clicks,
        pointer_focused: client.app.pointer_focused,
        focused: client.app.focused,
        target_id,
    }
}

#[test]
fn a_middle_click_reaches_the_window_under_the_pointer() {
    use tehuti_core::dispatch::PointerButton;

    let mut display: Display<Compositor> = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
    compositor.set_contexts(
        ["pointer-target", "other-window"]
            .map(|app_id| {
                tehuti_protocol::parse_context(&format!(
                    "app_id = '{app_id}'\n[buttons]\n[pointer]\nphysical = true"
                ))
                .unwrap()
            })
            .to_vec(),
    );
    let stream = attach_client(&display);
    let mut harness = harness::Harness::new();
    let (ready_tx, ready_rx) = harness.channel();
    let client = harness.client(move || run_middle_click_client(stream, &ready_tx));

    let mut sent = false;
    harness.serve_turns(&mut display, &mut compositor, |compositor| {
        if !sent && ready_rx.try_recv().is_ok() {
            compositor.apply_layout_command(tehuti_core::layout::Command::FocusColumnFirst);
            compositor.host_pointer_absolute(0.05, 0.1);
            compositor.host_pointer_button(PointerButton::Middle, true);
            compositor.host_pointer_button(PointerButton::Middle, false);
            sent = true;
        }
        client.has_ended()
    });

    let outcome = client.join();
    assert_eq!(
        outcome.clicks,
        vec![(0x112, PointerState::Pressed), (0x112, PointerState::Released)],
        "middle click press and release arrive as evdev code 0x112"
    );
    assert_eq!(
        outcome.pointer_focused,
        Some(outcome.target_id.clone()),
        "middle click reached the window under the pointer"
    );
    assert_eq!(
        outcome.focused,
        Some(outcome.target_id),
        "middle click focused the window under the pointer"
    );
}

#[test]
fn left_middle_and_right_mouse_buttons_map_and_others_are_dropped() {
    use tehuti::input::pointer_button;
    use tehuti_core::dispatch::PointerButton;

    assert_eq!(pointer_button(0x110), Some(PointerButton::Left), "left button");
    assert_eq!(pointer_button(0x111), Some(PointerButton::Right), "right button");
    assert_eq!(
        pointer_button(0x112),
        Some(PointerButton::Middle),
        "middle button"
    );
    for code in (0..=0x200).chain([u32::MAX]) {
        if matches!(code, 0x110..=0x112) {
            continue;
        }
        assert_eq!(
            pointer_button(code),
            None,
            "unexpected button code {code:#x} should be dropped"
        );
    }
}
