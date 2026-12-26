use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
};

use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::ObjectId,
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat},
};

use super::run;

const TEXT: &str = "text/plain";

#[derive(Default)]
struct Events {
    clipboard: Option<Offer>,
    primary: Option<Offer>,
    types: HashMap<ObjectId, Vec<String>>,
    cancelled: Vec<ObjectId>,
}

impl Dispatch<WlRegistry, GlobalListContents> for Events {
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

delegate_noop!(Events: ignore Manager);
delegate_noop!(Events: ignore WlSeat);

impl Dispatch<Device, ()> for Events {
    fn event(
        events: &mut Self,
        _: &Device,
        event: device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            device::Event::Selection { id: selection } => events.clipboard = selection,
            device::Event::PrimarySelection { id: selection } => events.primary = selection,
            device::Event::Finished => panic!("data control device unexpectedly finished"),
            device::Event::DataOffer { id: announced } => {
                let _previous = events.types.insert(announced.id(), Vec::new());
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(Events, Device, [
        device::EVT_DATA_OFFER_OPCODE => (Offer, ())
    ]);
}

impl Dispatch<Offer, ()> for Events {
    fn event(
        events: &mut Self,
        offer: &Offer,
        event: offer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let offer::Event::Offer { mime_type } = event {
            events
                .types
                .get_mut(&offer.id())
                .expect("device announced offer")
                .push(mime_type);
        }
    }
}

impl Dispatch<Source, &'static str> for Events {
    fn event(
        events: &mut Self,
        source: &Source,
        event: source::Event,
        payload: &&'static str,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            source::Event::Send {
                mime_type,
                fd: descriptor,
            } => {
                assert_eq!(mime_type, TEXT, "requested text");
                File::from(descriptor).write_all(payload.as_bytes()).unwrap();
            }
            source::Event::Cancelled => events.cancelled.push(source.id()),
            _ => {}
        }
    }
}

struct Control {
    queue: EventQueue<Events>,
    events: Events,
    seat: WlSeat,
    manager: Manager,
    device: Device,
}

impl Control {
    fn connect(stream: UnixStream) -> Self {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, queue) = registry_queue_init::<Events>(&connection).unwrap();
        let handle = queue.handle();
        let seat: WlSeat = globals.bind(&handle, 1..=5, ()).unwrap();
        let manager: Manager = globals.bind(&handle, VERSION..=VERSION, ()).unwrap();
        let device = manager.get_data_device(&seat, &handle, ());
        let mut control = Self {
            queue,
            events: Events::default(),
            seat,
            manager,
            device,
        };
        control.roundtrip();
        control
    }

    fn roundtrip(&mut self) {
        let _dispatched = self.queue.roundtrip(&mut self.events).unwrap();
    }

    fn source(&self, payload: &'static str) -> Source {
        let source = self.manager.create_data_source(&self.queue.handle(), payload);
        source.offer(TEXT.into());
        source
    }

    fn receive(&mut self, offer: &Offer, owner: &mut super::ConnectedClient) -> String {
        assert_eq!(self.events.types[&offer.id()], [TEXT], "offered text");
        let (reader, writer) = rustix::pipe::pipe().unwrap();
        offer.receive(TEXT.into(), writer.as_fd());
        drop(writer);
        self.roundtrip();
        owner.roundtrip();
        let mut text = String::new();
        let _bytes = File::from(reader).read_to_string(&mut text).unwrap();
        text
    }
}

pub(crate) fn read_clipboard() {
    run(|focused, stream| {
        let _source = focused.set_clipboard(TEXT, "copied before binding");
        let mut control = Control::connect(stream);
        let offer = control.events.clipboard.take().expect("initial clipboard offer");
        assert_eq!(
            control.receive(&offer, focused),
            "copied before binding",
            "clipboard bytes"
        );
    });
}

pub(crate) fn set_clipboard() {
    run(|focused, stream| {
        let mut control = Control::connect(stream);
        let source = control.source("copied without a window");
        control.device.set_selection(Some(&source));
        control.roundtrip();
        focused.roundtrip();
        assert_eq!(focused.app.current_clipboard_types(), [TEXT], "clipboard offer");
        assert_eq!(
            focused.read_clipboard_with_owner(TEXT, || control.roundtrip()),
            "copied without a window",
            "pasted bytes"
        );
    });
}

pub(crate) fn exchange_primary() {
    run(|focused, stream| {
        let mut control = Control::connect(stream);
        let first = focused.set_primary(TEXT, "highlighted");
        control.roundtrip();
        let offer = control.events.primary.take().expect("new primary offer");
        assert_eq!(control.receive(&offer, focused), "highlighted", "primary bytes");
        let source = control.source("selected without a window");
        control.device.set_primary_selection(Some(&source));
        control.roundtrip();
        focused.roundtrip();
        assert_eq!(focused.app.primary_cancelled, 1, "previous source cancelled");
        first.destroy();
        focused.roundtrip();
        assert_eq!(
            focused.app.current_primary_types(),
            [TEXT],
            "replacement primary offer"
        );
        assert_eq!(
            focused.read_primary_with_owner(TEXT, || control.roundtrip()),
            "selected without a window",
            "pasted primary bytes"
        );
        assert!(focused.app.clipboard_selection.is_none(), "clipboard unchanged");
    });
}

pub(crate) fn replace_selection() {
    run(|focused, stream| {
        let mut control = Control::connect(stream);
        let source = control.source("old text");
        control.device.set_selection(Some(&source));
        control.roundtrip();
        let old = control.events.clipboard.take().expect("first selection");
        let _replacement = focused.set_clipboard(TEXT, "new text");
        control.roundtrip();
        assert_eq!(
            control.events.cancelled,
            [source.id()],
            "old source cancelled once"
        );
        let offer = control.events.clipboard.take().expect("replacement selection");
        assert_ne!(offer, old, "fresh offer after replacement");
        assert_eq!(control.receive(&offer, focused), "new text", "replacement bytes");
    });
}

pub(super) fn destroy_manager() {
    run(|focused, stream| {
        let mut control = Control::connect(stream);
        let source = control.source("retained");
        control.manager.destroy();
        control.device.set_selection(Some(&source));
        control.roundtrip();
        focused.roundtrip();
        assert_eq!(
            focused.app.current_clipboard_types(),
            [TEXT],
            "device and source survive manager"
        );
    });
}

pub(super) fn destroy_device() {
    run(|focused, stream| {
        let mut control = Control::connect(stream);
        control.device.destroy();
        control.roundtrip();
        let _source = focused.set_clipboard(TEXT, "after device destruction");
        control.roundtrip();
        assert!(
            control.events.clipboard.is_none(),
            "destroyed device gets no updates"
        );
        assert!(control.events.types.is_empty(), "no orphaned offers");
    });
}

pub(super) fn destroy_offer() {
    run(|focused, stream| {
        let mut control = Control::connect(stream);
        let _first = focused.set_clipboard(TEXT, "first");
        control.roundtrip();
        control.events.clipboard.take().expect("first offer").destroy();
        control.roundtrip();
        let _second = focused.set_clipboard(TEXT, "second");
        control.roundtrip();
        let offer = control.events.clipboard.take().expect("next offer");
        assert_eq!(control.receive(&offer, focused), "second", "next offer works");
    });
}

pub(super) fn destroy_source() {
    run(|focused, stream| {
        let mut control = Control::connect(stream);
        let source = control.source("temporary");
        control.device.set_selection(Some(&source));
        control.roundtrip();
        focused.roundtrip();
        assert!(focused.app.clipboard_selection.is_some(), "live source offered");
        source.destroy();
        control.roundtrip();
        let handle = control.queue.handle();
        let _device = control.manager.get_data_device(&control.seat, &handle, ());
        control.roundtrip();
        focused.roundtrip();
        assert!(
            focused.app.clipboard_selection.is_none(),
            "dead source is not offered again"
        );
    });
}

pub(super) fn offer_types() {
    run(|focused, stream| {
        let mut control = Control::connect(stream);
        let source = control.source("formatted");
        source.offer("text/html".into());
        control.device.set_selection(Some(&source));
        control.roundtrip();
        focused.roundtrip();
        assert_eq!(
            focused.app.current_clipboard_types(),
            [TEXT, "text/html"],
            "all MIME types offered"
        );
    });
}

pub(super) fn clear_clipboard() {
    run(|focused, stream| {
        let mut control = Control::connect(stream);
        let source = control.source("temporary");
        control.device.set_selection(Some(&source));
        control.roundtrip();
        focused.roundtrip();
        assert!(focused.app.clipboard_selection.is_some(), "clipboard set");
        control.device.set_selection(None);
        control.roundtrip();
        focused.roundtrip();
        assert!(focused.app.clipboard_selection.is_none(), "clipboard cleared");
        assert_eq!(
            control.events.cancelled,
            [source.id()],
            "clearing cancels the source"
        );
    });
}
