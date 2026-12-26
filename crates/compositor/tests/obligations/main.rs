#![cfg(test)]

pub mod quiet;
pub mod session;

use std::collections::{BTreeMap, BTreeSet};

use quiet::quietly;
use session::{Seen, run};
use tehuti::registry::{ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE, DISPLAY_PROTOCOL, GLOBALS};
use wayland_client::{
    backend::protocol::{Interface, ProtocolError},
    protocol::{wl_compositor::WlCompositor, wl_display, wl_pointer, wl_seat::WlSeat},
};
use wayland_protocols::xdg::shell::client::{xdg_popup, xdg_surface, xdg_wm_base};

fn advertised_requests() -> BTreeSet<String> {
    let mut versions: BTreeMap<&'static str, (&'static Interface, u32)> = BTreeMap::new();
    reach(DISPLAY_PROTOCOL, DISPLAY_PROTOCOL.version, &mut versions);
    for global in GLOBALS {
        if ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE
            .iter()
            .any(|exclusion| exclusion.interface == global.interface)
        {
            continue;
        }
        let protocol = global
            .protocol()
            .unwrap_or_else(|| panic!("the registry names no protocol for {}", global.interface));
        assert_eq!(
            protocol.name, global.interface,
            "the registry's protocol for {}",
            global.interface
        );
        reach(protocol, global.version, &mut versions);
    }
    versions
        .values()
        .flat_map(|&(interface, version)| {
            interface
                .requests
                .iter()
                .filter(move |request| request.since <= version)
                .map(move |request| format!("{}.{}", interface.name, request.name))
        })
        .collect()
}

fn reach(
    interface: &'static Interface,
    version: u32,
    versions: &mut BTreeMap<&'static str, (&'static Interface, u32)>,
) {
    let known = versions.get(interface.name).map_or(0, |&(_, known)| known);
    let version = version.min(interface.version);
    if version <= known {
        return;
    }
    let _previous = versions.insert(interface.name, (interface, version));
    for message in interface.requests.iter().chain(interface.events) {
        if let Some(child) = message.child_interface
            && message.since <= version
        {
            reach(child, version, versions);
        }
    }
}

fn cases(advertised: &BTreeSet<String>) -> (BTreeSet<String>, Vec<String>) {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/obligations");
    let by_name: BTreeMap<String, &String> = advertised
        .iter()
        .map(|request| (format!("obligation_{}", request.replace('.', "_")), request))
        .collect();
    let mut covered = BTreeSet::new();
    let mut stale = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for (start, _) in source.match_indices(&["fn ", "obligation_"].concat()) {
            let name: String = source
                .get(start.saturating_add(3)..)
                .unwrap_or_default()
                .chars()
                .take_while(|character| character.is_alphanumeric() || *character == '_')
                .collect();
            let case = match name.as_str() {
                "obligation_wl_pointer_set_cursor_role"
                | "obligation_wl_pointer_set_cursor_valid_serial"
                | "obligation_wl_pointer_set_cursor_null_surface" => "obligation_wl_pointer_set_cursor",
                other => other,
            };
            match by_name.get(case) {
                Some(request) => {
                    let _new = covered.insert((*request).clone());
                }
                None => stale.push(name),
            }
        }
    }
    (covered, stale)
}

fn gaps() -> Vec<String> {
    include_str!("gaps.txt")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

#[test]
#[expect(clippy::print_stdout, reason = "libtest captures the exclusions report")]
fn excluded_protocols() {
    for exclusion in ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE {
        println!("excluded: {} ({})", exclusion.interface, exclusion.reason);
    }
}

#[test]
fn advertised_requests_include_display_and_registry() {
    let advertised = advertised_requests();
    for request in ["wl_display.sync", "wl_display.get_registry", "wl_registry.bind"] {
        assert!(advertised.contains(request), "missing request: {request}");
    }
}

#[test]
fn data_control_globals_are_advertised_and_covered() {
    let globals = run(|shell| shell.globals.contents().clone_list());
    let advertised = advertised_requests();
    let (covered, _) = cases(&advertised);
    assert!(
        ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE.is_empty(),
        "no excluded globals"
    );
    for (prefix, version) in [("ext_data_control_", 1), ("zwlr_data_control_", 2)] {
        let manager = format!("{prefix}manager_v1");
        assert!(
            globals
                .iter()
                .any(|global| global.interface == manager && global.version == version),
            "missing {manager} version {version} on the wire"
        );
        assert!(
            advertised.contains(&format!("{manager}.get_data_device")),
            "missing {manager} in the registry"
        );
        for request in advertised.iter().filter(|name| name.starts_with(prefix)) {
            assert!(covered.contains(request), "no obligation for {request}");
        }
    }
}

#[test]
fn every_advertised_request_has_an_obligation_case() {
    let advertised = advertised_requests();
    let (covered, stale_cases) = cases(&advertised);
    let gaps = gaps();
    let listed: BTreeSet<&String> = gaps.iter().collect();
    let uncovered: Vec<&String> = advertised
        .iter()
        .filter(|request| !covered.contains(*request) && !listed.contains(request))
        .collect();
    let stale_gaps: Vec<&String> = gaps.iter().filter(|gap| !advertised.contains(*gap)).collect();
    let closed_gaps: Vec<&String> = gaps.iter().filter(|gap| covered.contains(*gap)).collect();
    assert!(
        uncovered.is_empty(),
        "advertised requests with no case and no gap entry: {uncovered:#?}"
    );
    assert!(
        stale_cases.is_empty(),
        "cases whose request is not advertised: {stale_cases:#?}"
    );
    assert!(
        stale_gaps.is_empty(),
        "gap entries whose request is not advertised: {stale_gaps:#?}"
    );
    assert!(
        closed_gaps.is_empty(),
        "gap entries that now have a case; remove them: {closed_gaps:#?}"
    );
    assert_eq!(listed.len(), gaps.len(), "gaps.txt names a request twice");
}

#[test]
fn obligation_wl_display_sync() {
    // https://wayland.app/protocols/wayland#wl_display:request:sync
    let done = run(|shell| {
        let display = shell.connection.display();
        let _first = display.sync(&shell.handle, 1);
        let _second = display.sync(&shell.handle, 2);
        shell.roundtrip().unwrap();
        shell.app.sync_done.clone()
    });
    assert_eq!(done, [1, 2], "each callback completes once in request order");
}

#[test]
fn obligation_wl_display_get_registry() {
    // https://wayland.app/protocols/wayland#wl_display:request:get_registry
    run(|shell| {
        let mut expected = shell.globals.contents().clone_list();
        let registry = shell.connection.display().get_registry(&shell.handle, ());
        shell.roundtrip().unwrap();
        expected.sort_by_key(|global| global.name);
        shell.app.announced.sort_by_key(|global| global.name);
        assert_eq!(
            shell.app.announced, expected,
            "a new registry announces every global"
        );
        let global = shell
            .app
            .announced
            .iter()
            .find(|global| global.interface == "wl_compositor")
            .unwrap();
        let compositor: WlCompositor = registry.bind(global.name, global.version, &shell.handle, ());
        let _surface = compositor.create_surface(&shell.handle, ());
        shell.roundtrip().expect("the newly bound compositor is usable");
    });
}

#[test]
fn obligation_wl_registry_bind() {
    // https://wayland.app/protocols/wayland#wl_registry:request:bind
    quietly("obligation_wl_registry_bind", || {
        let error = run(|shell| {
            shell.roundtrip().unwrap();
            let unknown = u32::MAX;
            assert!(
                shell
                    .globals
                    .contents()
                    .with_list(|globals| globals.iter().all(|global| global.name != unknown)),
                "the registry never announced {unknown}"
            );
            let _invalid: WlCompositor = shell.globals.registry().bind(unknown, 1, &shell.handle, ());
            shell
                .roundtrip()
                .expect_err("binding an unknown global raises a protocol error")
        });
        assert_eq!(
            error.code,
            u32::from(wl_display::Error::InvalidObject),
            "{error:?}"
        );
    });
}

#[test]
fn obligation_xdg_popup_reposition() {
    // https://wayland.app/protocols/xdg-shell#xdg_popup:request:reposition
    let seen = run(|shell| {
        let (_surface, parent, _toplevel) = shell.toplevel();
        let popup_surface = shell.compositor.create_surface(&shell.handle, ());
        let xdg = shell.wm_base.get_xdg_surface(&popup_surface, &shell.handle, ());
        let popup = xdg.get_popup(Some(&parent), &shell.positioner((0, 0)), &shell.handle, ());
        popup_surface.commit();
        shell.roundtrip().unwrap();
        shell.app.seen.clear();
        popup.reposition(&shell.positioner((30, 40)), 7);
        shell.roundtrip().unwrap();
        shell.app.seen.clone()
    });
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Repositioned(7),
                Seen::PopupConfigure,
                Seen::SurfaceConfigure { .. }
            ]
        ),
        "{seen:?}"
    );
}

#[test]
fn obligation_xdg_popup_grab() {
    // https://wayland.app/protocols/xdg-shell#xdg_popup:request:grab
    quietly("obligation_xdg_popup_grab", || {
        let (before_mapping, after_mapping) = run(|shell| {
            let seat: WlSeat = shell.globals.bind(&shell.handle, 1..=9, ()).unwrap();
            let (_surface, parent, _toplevel) = shell.toplevel();
            let popup_surface = shell.compositor.create_surface(&shell.handle, ());
            let xdg = shell.wm_base.get_xdg_surface(&popup_surface, &shell.handle, ());
            let popup = xdg.get_popup(Some(&parent), &shell.positioner((0, 0)), &shell.handle, ());
            popup.grab(&seat, 0);
            popup_surface.commit();
            let before = shell.roundtrip().map(|()| shell.app.seen.clone());
            popup.grab(&seat, 0);
            let after = shell.roundtrip().err();
            (before, after)
        });
        let seen = before_mapping.expect("a grab before the initial commit raises no error");
        assert!(
            !seen.contains(&Seen::PopupDone),
            "a grab with serial 0 leaves the popup open: {seen:?}"
        );
        let error = after_mapping.expect("a grab after the initial commit raises an error");
        assert_eq!(error.object_interface, "xdg_popup", "{error:?}");
        assert_eq!(error.code, u32::from(xdg_popup::Error::InvalidGrab), "{error:?}");
    });
}

#[test]
fn obligation_xdg_surface_ack_configure() {
    // https://wayland.app/protocols/xdg-shell#xdg_surface:request:ack_configure
    quietly("obligation_xdg_surface_ack_configure", || {
        let (accepted, never_sent) = run(|shell| {
            shell.app.manual_ack = true;
            let surface = shell.compositor.create_surface(&shell.handle, ());
            let xdg = shell.wm_base.get_xdg_surface(&surface, &shell.handle, ());
            let _toplevel = xdg.get_toplevel(&shell.handle, ());
            surface.commit();
            shell.roundtrip().unwrap();
            let sent = shell.app.seen.iter().find_map(|event| match *event {
                Seen::SurfaceConfigure { serial, .. } => Some(serial),
                Seen::PopupConfigure | Seen::Repositioned(_) | Seen::PopupDone => None,
            });
            let sent = sent.expect("the initial commit is answered with a configure");
            xdg.ack_configure(sent);
            surface.commit();
            let accepted = shell.roundtrip();
            xdg.ack_configure(sent.wrapping_add(1000));
            (accepted, shell.roundtrip().err())
        });
        accepted.expect("acking a sent configure raises no error");
        let error = never_sent.expect("acking a configure that was never sent raises an error");
        assert_eq!(error.object_interface, "xdg_surface", "{error:?}");
        assert_eq!(
            error.code,
            u32::from(xdg_surface::Error::InvalidSerial),
            "{error:?}"
        );
    });
}

#[test]
fn obligation_wl_pointer_set_cursor() {
    // https://wayland.app/protocols/wayland#wl_pointer:request:set_cursor
    let outcome = run(|shell| {
        let seat: WlSeat = shell.globals.bind(&shell.handle, 1..=9, ()).unwrap();
        let pointer = seat.get_pointer(&shell.handle, ());
        let surface = shell.compositor.create_surface(&shell.handle, ());
        pointer.set_cursor(0x7fff_0000, Some(&surface), 0, 0);
        shell.roundtrip()?;
        let xdg = shell.wm_base.get_xdg_surface(&surface, &shell.handle, ());
        let _toplevel = xdg.get_toplevel(&shell.handle, ());
        surface.commit();
        shell.roundtrip()?;
        Ok(shell.app.seen.clone())
    });
    let seen: Vec<Seen> =
        outcome.unwrap_or_else(|error: ProtocolError| panic!("the request is ignored: {error:?}"));
    assert!(
        seen.iter()
            .any(|event| matches!(event, Seen::SurfaceConfigure { .. })),
        "{seen:?}"
    );
}

#[test]
fn obligation_wl_pointer_set_cursor_role() {
    // https://wayland.app/protocols/wayland#wl_pointer:request:set_cursor
    quietly("obligation_wl_pointer_set_cursor_role", || {
        let error = run(|shell| {
            let (pointer, serial, toplevel) = shell.focused_pointer();
            pointer.set_cursor(serial, Some(&toplevel), 0, 0);
            shell.roundtrip().expect_err("a toplevel cannot become a cursor")
        });
        assert_eq!(error.object_interface, "wl_pointer", "{error:?}");
        assert_eq!(error.code, u32::from(wl_pointer::Error::Role), "{error:?}");
    });
}

#[test]
fn obligation_wl_pointer_set_cursor_valid_serial() {
    // https://wayland.app/protocols/wayland#wl_pointer:request:set_cursor
    quietly("obligation_wl_pointer_set_cursor_valid_serial", || {
        let error = run(|shell| {
            let (pointer, serial, _entered) = shell.focused_pointer();
            let cursor = shell.compositor.create_surface(&shell.handle, ());
            pointer.set_cursor(serial, Some(&cursor), 0, 0);
            shell.roundtrip().expect("the enter serial is accepted");
            cursor.commit();
            shell.roundtrip().expect("the cursor surface can be committed");

            let xdg = shell.wm_base.get_xdg_surface(&cursor, &shell.handle, ());
            let _toplevel = xdg.get_toplevel(&shell.handle, ());
            shell
                .roundtrip()
                .expect_err("the surface already has the cursor role")
        });
        assert_eq!(error.object_interface, "xdg_wm_base", "{error:?}");
        assert_eq!(error.code, u32::from(xdg_wm_base::Error::Role), "{error:?}");
    });
}

#[test]
fn obligation_wl_pointer_set_cursor_null_surface() {
    // https://wayland.app/protocols/wayland#wl_pointer:request:set_cursor
    run(|shell| {
        let (pointer, serial, _entered) = shell.focused_pointer();
        let cursor = shell.compositor.create_surface(&shell.handle, ());
        pointer.set_cursor(serial, Some(&cursor), 0, 0);
        shell.commit_buffer(&cursor, 16, 16);
        shell.roundtrip().unwrap();

        let window = shell.compositor.create_surface(&shell.handle, ());
        pointer.set_cursor(serial, None, 0, 0);
        shell.roundtrip().expect("a null cursor surface is accepted");
        let xdg = shell.wm_base.get_xdg_surface(&window, &shell.handle, ());
        let _toplevel = xdg.get_toplevel(&shell.handle, ());
        window.commit();
        shell
            .roundtrip()
            .expect("the unused surface can take the toplevel role");
        assert!(
            shell
                .app
                .seen
                .iter()
                .any(|event| matches!(event, Seen::SurfaceConfigure { surface, .. } if *surface == xdg)),
            "the toplevel receives a configure: {:?}",
            shell.app.seen
        );
    });
}

#[test]
fn obligation_zwp_primary_selection_device_manager_v1_create_source() {
    // https://wayland.app/protocols/primary-selection-unstable-v1#zwp_primary_selection_device_manager_v1:request:create_source
    run(|shell| {
        let (_seat, _keyboard, _window, manager, device, serial) = shell.focused_primary_selection();
        let source = manager.create_source(&shell.handle, ());
        source.offer("text/plain".into());
        device.set_selection(Some(&source), serial);
        shell.roundtrip().unwrap();
        assert_eq!(
            shell.app.current_primary_types(),
            ["text/plain"],
            "a created source advertises its offered mime type"
        );
    });
}

#[test]
fn obligation_zwp_primary_selection_device_manager_v1_get_device() {
    // https://wayland.app/protocols/primary-selection-unstable-v1#zwp_primary_selection_device_manager_v1:request:get_device
    run(|shell| {
        let (_seat, _keyboard, _window, manager, device, serial) = shell.focused_primary_selection();
        let source = manager.create_source(&shell.handle, ());
        source.offer("text/plain".into());
        device.set_selection(Some(&source), serial);
        shell.roundtrip().unwrap();
        assert!(
            shell.app.primary_selection.is_some(),
            "the seat device receives selection offers"
        );
    });
}

#[test]
fn obligation_zwp_primary_selection_device_manager_v1_destroy() {
    // https://wayland.app/protocols/primary-selection-unstable-v1#zwp_primary_selection_device_manager_v1:request:destroy
    run(|shell| {
        let (_seat, _keyboard, _window, manager, device, serial) = shell.focused_primary_selection();
        let source = manager.create_source(&shell.handle, ());
        manager.destroy();
        source.offer("text/plain".into());
        device.set_selection(Some(&source), serial);
        shell.roundtrip().unwrap();
        assert_eq!(
            shell.app.current_primary_types(),
            ["text/plain"],
            "destroying the manager keeps existing device and source usable"
        );
    });
}

#[test]
fn obligation_zwp_primary_selection_device_v1_set_selection() {
    // https://wayland.app/protocols/primary-selection-unstable-v1#zwp_primary_selection_device_v1:request:set_selection
    run(|shell| {
        let (_seat, _keyboard, _window, manager, device, serial) = shell.focused_primary_selection();
        let first = manager.create_source(&shell.handle, ());
        first.offer("text/plain".into());
        device.set_selection(Some(&first), serial);
        shell.roundtrip().unwrap();
        assert_eq!(
            shell.app.current_primary_types(),
            ["text/plain"],
            "initial primary selection is offered"
        );
        assert_eq!(shell.app.primary_cancelled, 0, "first source is still active");

        let second = manager.create_source(&shell.handle, ());
        second.offer("text/plain;charset=utf-8".into());
        device.set_selection(Some(&second), serial);
        shell.roundtrip().unwrap();
        assert_eq!(
            shell.app.primary_cancelled, 1,
            "replacing the primary selection cancels the previous source"
        );
        assert_eq!(
            shell.app.current_primary_types(),
            ["text/plain;charset=utf-8"],
            "replacement primary selection is offered"
        );

        device.set_selection(None, serial);
        shell.roundtrip().unwrap();
        assert_eq!(
            shell.app.primary_cancelled, 2,
            "unsetting the primary selection cancels the active source"
        );
        assert!(
            shell.app.primary_selection.is_none(),
            "unsetting the primary selection sends a null offer"
        );
    });
}

#[test]
fn obligation_zwp_primary_selection_device_v1_destroy() {
    // https://wayland.app/protocols/primary-selection-unstable-v1#zwp_primary_selection_device_v1:request:destroy
    run(|shell| {
        let (seat, _keyboard, _window, manager, device, serial) = shell.focused_primary_selection();
        device.destroy();
        shell.roundtrip().unwrap();
        let replacement = manager.get_device(&seat, &shell.handle, ());
        let source = manager.create_source(&shell.handle, ());
        source.offer("text/plain".into());
        replacement.set_selection(Some(&source), serial);
        shell.roundtrip().unwrap();
        assert_eq!(
            shell.app.current_primary_types(),
            ["text/plain"],
            "a replacement device works after destroying the first device"
        );
    });
}

#[test]
fn obligation_zwp_primary_selection_offer_v1_receive() {
    // https://wayland.app/protocols/primary-selection-unstable-v1#zwp_primary_selection_offer_v1:request:receive
    use std::{fs::File, io::Read, os::fd::AsFd};
    run(|shell| {
        let (_seat, _keyboard, _window, manager, device, serial) = shell.focused_primary_selection();
        shell.app.primary_payload = "primary bytes".into();
        let source = manager.create_source(&shell.handle, ());
        source.offer("text/plain".into());
        device.set_selection(Some(&source), serial);
        shell.roundtrip().unwrap();

        let offer = shell
            .app
            .primary_selection
            .take()
            .expect("primary selection offer present");
        let (read_end, write_end) = rustix::pipe::pipe().unwrap();
        offer.receive("text/plain".into(), write_end.as_fd());
        drop(write_end);
        shell.roundtrip().unwrap();
        let mut received = String::new();
        let _bytes = File::from(read_end).read_to_string(&mut received).unwrap();
        assert_eq!(received, "primary bytes", "receive transfers source bytes");
        assert_eq!(shell.app.primary_sent, ["text/plain"], "source received send");
    });
}

#[test]
fn obligation_zwp_primary_selection_offer_v1_destroy() {
    // https://wayland.app/protocols/primary-selection-unstable-v1#zwp_primary_selection_offer_v1:request:destroy
    run(|shell| {
        let (_seat, _keyboard, _window, manager, device, serial) = shell.focused_primary_selection();
        let source = manager.create_source(&shell.handle, ());
        source.offer("text/plain".into());
        device.set_selection(Some(&source), serial);
        shell.roundtrip().unwrap();
        let offer = shell
            .app
            .primary_selection
            .take()
            .expect("primary selection offer present");
        offer.destroy();
        shell.roundtrip().unwrap();
        let next = manager.create_source(&shell.handle, ());
        next.offer("text/html".into());
        device.set_selection(Some(&next), serial);
        shell.roundtrip().unwrap();
        assert_eq!(
            shell.app.current_primary_types(),
            ["text/html"],
            "the next selection arrives after the first offer is destroyed"
        );
    });
}

#[test]
fn obligation_zwp_primary_selection_source_v1_offer() {
    // https://wayland.app/protocols/primary-selection-unstable-v1#zwp_primary_selection_source_v1:request:offer
    run(|shell| {
        let (_seat, _keyboard, _window, manager, device, serial) = shell.focused_primary_selection();
        let source = manager.create_source(&shell.handle, ());
        source.offer("text/plain".into());
        source.offer("text/plain;charset=utf-8".into());
        device.set_selection(Some(&source), serial);
        shell.roundtrip().unwrap();
        assert_eq!(
            shell.app.current_primary_types(),
            ["text/plain", "text/plain;charset=utf-8"],
            "all offered mime types arrive on the offer"
        );
    });
}

#[test]
fn obligation_zwp_primary_selection_source_v1_destroy() {
    // https://wayland.app/protocols/primary-selection-unstable-v1#zwp_primary_selection_source_v1:request:destroy
    run(|shell| {
        let (_seat, _keyboard, _window, manager, device, serial) = shell.focused_primary_selection();
        let source = manager.create_source(&shell.handle, ());
        source.offer("text/plain".into());
        device.set_selection(Some(&source), serial);
        shell.roundtrip().unwrap();
        assert!(
            shell.app.primary_selection.is_some(),
            "selection is offered while source is alive"
        );
        source.destroy();
        shell.roundtrip().unwrap();
        assert!(
            shell.app.primary_selection.is_none(),
            "destroying the active source clears the primary selection"
        );
        assert_eq!(
            shell.app.primary_selection_events.last(),
            Some(&None),
            "focused client receives a null selection event"
        );
    });
}
