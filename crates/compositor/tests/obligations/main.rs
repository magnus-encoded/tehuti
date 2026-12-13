#![cfg(test)]

pub mod day_one_gaps;
pub mod session;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;

use day_one_gaps::DAY_ONE_GAPS;
use session::{Seen, quietly, run};
use tehuti::registry::{ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE, GLOBALS};
use wayland_client::{
    backend::protocol::{Interface, ProtocolError},
    protocol::wl_seat::WlSeat,
};
use wayland_protocols::xdg::shell::client::{xdg_popup, xdg_surface};

fn advertised_requests() -> BTreeSet<String> {
    let mut versions: BTreeMap<&'static str, (&'static Interface, u32)> = BTreeMap::new();
    for global in GLOBALS {
        if let Some(exclusion) = ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE
            .iter()
            .find(|exclusion| exclusion.interface == global.interface)
        {
            // libtest captures only the print macros, so a direct write shows on a passing run: <https://doc.rust-lang.org/cargo/commands/cargo-test.html#display-options>
            writeln!(
                std::io::stderr().lock(),
                "excluded: {} ({})",
                exclusion.interface,
                exclusion.reason
            )
            .unwrap();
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
    let added_gaps: Vec<&String> = gaps
        .iter()
        .filter(|gap| !DAY_ONE_GAPS.contains(&gap.as_str()))
        .collect();
    assert!(
        added_gaps.is_empty(),
        "gap entries added after day one; add a case instead: {added_gaps:#?}"
    );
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
                Seen::SurfaceConfigure(_)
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
            seen.contains(&Seen::PopupDone),
            "a grab with serial 0 answers no input event, so it is denied: {seen:?}"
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
            .any(|event| matches!(event, Seen::SurfaceConfigure(_))),
        "{seen:?}"
    );
}
