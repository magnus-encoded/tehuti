//! What each request the registry advertises owes the client, one case per request.
//!
//! A case is a top-level `obligation_<interface>_<request>` test. A request without one is named in
//! `gaps.txt`, which may only shrink.

#![cfg(test)]

pub mod session;

use std::collections::{BTreeMap, BTreeSet};

use session::{Seen, quietly, run};
use tehuti::registry::{ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE, GLOBALS};
use wayland_client::{
    backend::protocol::{Interface, ProtocolError},
    protocol::wl_seat::WlSeat,
};
use wayland_protocols::xdg::shell::client::xdg_popup;

/// The day-one size of `gaps.txt`. Lower it with each case that replaces a gap; never raise it.
const GAP_CEILING: usize = 133;

#[expect(
    clippy::print_stdout,
    reason = "the suite names each excluded protocol in its output"
)]
/// Each `interface.request` reachable from an advertised global, at the highest advertised version.
fn advertised_requests() -> BTreeSet<String> {
    let mut versions: BTreeMap<&'static str, (&'static Interface, u32)> = BTreeMap::new();
    for global in GLOBALS {
        if let Some(exclusion) = ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE
            .iter()
            .find(|exclusion| exclusion.interface == global.interface)
        {
            println!("excluded: {} ({})", exclusion.interface, exclusion.reason);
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

/// Objects a request or event creates share the version of the object that created them.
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

/// The `interface.request` each case in this folder covers, and each case that covers none.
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
            match by_name.get(&name) {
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
    assert!(
        gaps.len() <= GAP_CEILING,
        "gaps.txt grew to {} past {GAP_CEILING}; add a case instead",
        gaps.len()
    );
}

/// <https://wayland.app/protocols/xdg-shell#xdg_popup:request:reposition>: `repositioned` with the
/// token, then the popup's configure, then the surface configure that ends the sequence.
#[test]
fn obligation_xdg_popup_reposition() {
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
                Seen::SurfaceConfigure(_)
            ]
        ),
        "{seen:?}"
    );
}

/// <https://wayland.app/protocols/xdg-shell#xdg_popup:request:grab>: a grab taken before the
/// popup is mapped is kept or, when denied, answered with `popup_done`; a grab after the popup is
/// mapped raises `invalid_grab` on the popup.
#[test]
fn obligation_xdg_popup_grab() {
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
        let seen = before_mapping.expect("a grab before mapping raises no error");
        let configured = seen.contains(&Seen::PopupConfigure)
            && seen
                .iter()
                .any(|event| matches!(event, Seen::SurfaceConfigure(_)));
        let denied = seen.contains(&Seen::PopupDone);
        assert!(configured || denied, "{seen:?}");
        let error = after_mapping.expect("a grab after mapping raises an error");
        assert_eq!(error.object_interface, "xdg_popup", "{error:?}");
        assert_eq!(error.code, u32::from(xdg_popup::Error::InvalidGrab), "{error:?}");
    });
}

/// <https://wayland.app/protocols/xdg-shell#xdg_surface:request:ack_configure>: acking the serial of
/// a configure the compositor sent is accepted; acking one it never sent is a protocol error.
#[test]
fn obligation_xdg_surface_ack_configure() {
    quietly("obligation_xdg_surface_ack_configure", || {
        let (accepted, never_sent) = run(|shell| {
            shell.app.manual_ack = true;
            let surface = shell.compositor.create_surface(&shell.handle, ());
            let xdg = shell.wm_base.get_xdg_surface(&surface, &shell.handle, ());
            let _toplevel = xdg.get_toplevel(&shell.handle, ());
            surface.commit();
            shell.roundtrip().unwrap();
            let sent = shell.app.seen.iter().find_map(|event| match *event {
                Seen::SurfaceConfigure(serial) => Some(serial),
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
        assert_eq!(
            error.code, 4,
            "invalid_serial (xdg_surface) and invalid_surface_state (xdg_wm_base) are both 4: {error:?}"
        );
    });
}

/// <https://wayland.app/protocols/wayland#wl_pointer:request:set_cursor>: a serial that does not
/// match the latest `enter` makes the compositor ignore the request, so the surface takes no
/// cursor role and stays free for another.
#[test]
fn obligation_wl_pointer_set_cursor() {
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
            .any(|event| matches!(event, Seen::SurfaceConfigure(_))),
        "{seen:?}"
    );
}
