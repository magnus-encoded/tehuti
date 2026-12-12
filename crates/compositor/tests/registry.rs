//! The registry module creates every Wayland global, and a client sees exactly the globals it lists.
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
    registry::{Advertised, GLOBALS, create_output_global},
    state::{ClientState, Compositor},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry::WlRegistry,
};

/// Text that creates a global or a protocol state, which only the registry module may hold.
fn creates_a_global(line: &str) -> bool {
    let code = line.trim_start();
    if code.starts_with("//") {
        return false;
    }
    code.contains("create_global")
        || code.contains("new_wl_seat")
        || code.match_indices("State::new").any(|(start, _)| {
            code.get(..start)
                .and_then(|before| before.chars().last())
                .is_some_and(char::is_alphanumeric)
        })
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
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates)? {
        let source = entry?.path().join("src");
        if source.is_dir() {
            rust_files(&source, &mut files)?;
        }
    }
    let mut outside = Vec::new();
    for file in files.iter().filter(|file| **file != registry) {
        for (number, line) in std::fs::read_to_string(file)?.lines().enumerate() {
            if creates_a_global(line) {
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
        std::fs::read_to_string(&registry)?.lines().any(creates_a_global),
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
