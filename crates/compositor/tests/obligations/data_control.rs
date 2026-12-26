use std::os::unix::net::UnixStream;

use smithay::reexports::wayland_server::Display;
use tehuti::state::Compositor;

use super::{ConnectedClient, attach_client, harness::Harness};

fn run(body: impl FnOnce(&mut ConnectedClient, UnixStream) + Send + 'static) {
    let mut display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let mut harness = Harness::new();
    let window = attach_client(&display);
    let control = attach_client(&display);
    let clients = harness.client(move || {
        let mut focused = ConnectedClient::connect(window);
        let surface = focused.open_window("selection-owner");
        assert_eq!(
            focused.app.focused,
            Some(surface.clone()),
            "window has keyboard focus"
        );
        body(&mut focused, control);
        focused.roundtrip();
        assert_eq!(focused.app.focused, Some(surface), "focus stays with the window");
    });
    harness.serve_until_ended(&mut display, &mut compositor, &[&clients]);
    clients.join();
}

pub(super) mod ext {
    use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1::{self as device, ExtDataControlDeviceV1 as Device},
        ext_data_control_manager_v1::ExtDataControlManagerV1 as Manager,
        ext_data_control_offer_v1::{self as offer, ExtDataControlOfferV1 as Offer},
        ext_data_control_source_v1::{self as source, ExtDataControlSourceV1 as Source},
    };

    const VERSION: u32 = 1;
    include!("control_client.rs");
}

pub(super) mod wlr {
    use smithay::reexports::wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1::{self as device, ZwlrDataControlDeviceV1 as Device},
        zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 as Manager,
        zwlr_data_control_offer_v1::{self as offer, ZwlrDataControlOfferV1 as Offer},
        zwlr_data_control_source_v1::{self as source, ZwlrDataControlSourceV1 as Source},
    };

    const VERSION: u32 = 2;
    include!("control_client.rs");
}

#[test]
fn obligation_ext_data_control_manager_v1_create_data_source() {
    ext::set_clipboard();
}

#[test]
fn obligation_ext_data_control_manager_v1_get_data_device() {
    ext::read_clipboard();
}

#[test]
fn obligation_ext_data_control_manager_v1_destroy() {
    ext::destroy_manager();
}

#[test]
fn obligation_ext_data_control_device_v1_set_selection() {
    ext::clear_clipboard();
}

#[test]
fn obligation_ext_data_control_device_v1_set_primary_selection() {
    ext::exchange_primary();
}

#[test]
fn obligation_ext_data_control_device_v1_destroy() {
    ext::destroy_device();
}

#[test]
fn obligation_ext_data_control_source_v1_offer() {
    ext::offer_types();
}

#[test]
fn obligation_ext_data_control_source_v1_destroy() {
    ext::destroy_source();
}

#[test]
fn obligation_ext_data_control_offer_v1_receive() {
    ext::replace_selection();
}

#[test]
fn obligation_ext_data_control_offer_v1_destroy() {
    ext::destroy_offer();
}

#[test]
fn obligation_zwlr_data_control_manager_v1_create_data_source() {
    wlr::set_clipboard();
}

#[test]
fn obligation_zwlr_data_control_manager_v1_get_data_device() {
    wlr::read_clipboard();
}

#[test]
fn obligation_zwlr_data_control_manager_v1_destroy() {
    wlr::destroy_manager();
}

#[test]
fn obligation_zwlr_data_control_device_v1_set_selection() {
    wlr::clear_clipboard();
}

#[test]
fn obligation_zwlr_data_control_device_v1_set_primary_selection() {
    wlr::exchange_primary();
}

#[test]
fn obligation_zwlr_data_control_device_v1_destroy() {
    wlr::destroy_device();
}

#[test]
fn obligation_zwlr_data_control_source_v1_offer() {
    wlr::offer_types();
}

#[test]
fn obligation_zwlr_data_control_source_v1_destroy() {
    wlr::destroy_source();
}

#[test]
fn obligation_zwlr_data_control_offer_v1_receive() {
    wlr::replace_selection();
}

#[test]
fn obligation_zwlr_data_control_offer_v1_destroy() {
    wlr::destroy_offer();
}
