#![cfg(test)]

use core::time::Duration;
use std::{
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Instant,
};

use smithay::{
    backend::allocator::{Format, Fourcc, Modifier},
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::wayland_server::Display,
};
use tehuti::{
    decorations::Decorations,
    registry::{ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE, Advertised, GLOBALS, create_output_global},
    state::{ClientState, Compositor},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry::WlRegistry,
};

fn creates_a_global(line: &str, local_types: &[String]) -> bool {
    let code = line.trim_start();
    if code.starts_with("//") {
        return false;
    }
    code.contains("create_global")
        || code.contains("new_wl_seat")
        || code.match_indices("State::new").any(|(start, _)| {
            let before = code.get(..start).unwrap_or_default();
            let name_start = before
                .rfind(|character: char| !character.is_alphanumeric() && character != '_')
                .map_or(0, |index| index.saturating_add(1));
            let prefix = before.get(name_start..).unwrap_or_default();
            !prefix.is_empty() && !local_types.iter().any(|local| *local == format!("{prefix}State"))
        })
}

fn non_protocol_state_types(source: &str) -> Vec<String> {
    let renamed = source
        .match_indices("State as ")
        .filter(|(start, _)| {
            source
                .get(..*start)
                .and_then(|before| before.chars().last())
                .is_some_and(|character| !character.is_alphanumeric() && character != '_')
        })
        .filter_map(|(start, matched)| source.get(start.saturating_add(matched.len())..));
    source
        .lines()
        .filter_map(|line| {
            let code = line
                .trim_start()
                .trim_start_matches("pub ")
                .trim_start_matches("pub(crate) ");
            ["struct ", "enum ", "type "]
                .iter()
                .find_map(|keyword| code.strip_prefix(keyword))
        })
        .chain(renamed)
        .filter_map(|rest| {
            let name: String = rest
                .chars()
                .take_while(|character| character.is_alphanumeric() || *character == '_')
                .collect();
            (name.ends_with("State") && name != "State").then_some(name)
        })
        .collect()
}

fn rust_files(directory: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            rust_files(&path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

#[test]
fn every_global_is_created_in_the_registry() -> std::io::Result<()> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates directory");
    let registry = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/registry.rs");
    assert!(
        registry.is_file(),
        "registry module missing: {}",
        registry.display()
    );
    let this_test = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/registry.rs");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates)? {
        let crate_directory = entry?.path();
        for part in ["src", "tests", "examples", "benches"] {
            let directory = crate_directory.join(part);
            if directory.is_dir() {
                rust_files(&directory, &mut files)?;
            }
        }
    }
    let mut outside = Vec::new();
    for file in files
        .iter()
        .filter(|file| **file != registry && **file != this_test)
    {
        let source = std::fs::read_to_string(file)?;
        let local_types = non_protocol_state_types(&source);
        for (number, line) in source.lines().enumerate() {
            if creates_a_global(line, &local_types) {
                outside.push(format!(
                    "{}:{}: {}",
                    file.display(),
                    number.saturating_add(1),
                    line.trim()
                ));
            }
        }
    }
    assert!(
        outside.is_empty(),
        "globals created outside the registry:\n{}",
        outside.join("\n")
    );
    assert!(
        std::fs::read_to_string(&registry)?
            .lines()
            .any(|line| creates_a_global(line, &[])),
        "the registry creates no global"
    );
    Ok(())
}

struct Client;

impl Dispatch<WlRegistry, GlobalListContents> for Client {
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

fn announced(stream: UnixStream) -> Vec<(String, u32)> {
    let connection = Connection::from_socket(stream).expect("client connection");
    let (globals, _queue) = registry_queue_init::<Client>(&connection).expect("registry");
    let mut list: Vec<_> = globals
        .contents()
        .clone_list()
        .into_iter()
        .map(|global| (global.interface, global.version))
        .collect();
    list.sort();
    list
}

fn listed(advertised: &[Advertised]) -> Vec<(String, u32)> {
    let mut list: Vec<_> = GLOBALS
        .iter()
        .filter(|global| advertised.contains(&global.advertised))
        .map(|global| (global.interface.to_owned(), global.version))
        .collect();
    list.sort();
    list
}

fn add_output(display: &Display<Compositor>) {
    let output = Output::new(
        "test".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Tehuti".into(),
            model: "Test".into(),
        },
    );
    let _global = create_output_global(&output, &display.handle());
    output.change_current_state(
        Some(Mode {
            size: (800, 600).into(),
            refresh: 60_000,
        }),
        None,
        None,
        Some((0, 0).into()),
    );
}

fn client_sees(display: &mut Display<Compositor>, compositor: &mut Compositor) -> Vec<(String, u32)> {
    let (server, stream) = UnixStream::pair().expect("socket pair");
    let _client = display
        .handle()
        .insert_client(server, Arc::new(ClientState::default()))
        .expect("client inserted");
    let client = thread::spawn(move || announced(stream));
    let started = Instant::now();
    while !client.is_finished() {
        assert!(started.elapsed() < Duration::from_secs(5), "client timed out");
        let _dispatched = display.dispatch_clients(compositor).expect("dispatch");
        display.flush_clients().expect("flush");
        thread::sleep(Duration::from_millis(1));
    }
    client.join().expect("client thread")
}

#[test]
fn a_client_sees_exactly_the_registry_globals() {
    let mut display: Display<Compositor> = Display::new().expect("display");
    let mut compositor = Compositor::new(&display.handle()).expect("compositor");
    compositor.set_decorations(Decorations::Client);
    assert_eq!(
        client_sees(&mut display, &mut compositor),
        listed(&[Advertised::Always]),
        "startup globals"
    );

    compositor.set_decorations(Decorations::None);
    add_output(&display);
    compositor
        .enable_dmabuf(
            &display.handle(),
            [Format {
                code: Fourcc::Argb8888,
                modifier: Modifier::Linear,
            }],
            None,
            |_| true,
        )
        .expect("dmabuf global");
    assert_eq!(
        client_sees(&mut display, &mut compositor),
        listed(&[
            Advertised::Always,
            Advertised::PerOutput,
            Advertised::WithoutClientDecorations,
            Advertised::WithoutDmabufFeedback,
        ]),
        "globals with an output, server-side decorations and dmabuf without feedback"
    );
}

#[test]
fn every_compliance_exclusion_names_a_registry_global_and_a_reason() {
    for exclusion in ADVERTISED_WITHOUT_COMPLIANCE_GUARANTEE {
        assert!(
            GLOBALS
                .iter()
                .any(|global| global.interface == exclusion.interface),
            "excluded interface is not a registry global: {}",
            exclusion.interface
        );
        assert!(
            !exclusion.reason.trim().is_empty(),
            "exclusion gives no reason: {}",
            exclusion.interface
        );
    }
}
