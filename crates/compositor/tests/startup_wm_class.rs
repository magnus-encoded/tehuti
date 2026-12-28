#![cfg(test)]

pub mod harness;

use std::{
    io::Write as _,
    os::{fd::AsFd, unix::net::UnixStream},
    path::Path,
    sync::{Arc, mpsc},
};

use smithay::reexports::wayland_server::Display;
use tehuti::{
    destinations::{Paths, Table},
    driver::headless_output,
    state::{ClientState, Compositor},
};
use tehuti_protocol::parse_context;
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_output::WlOutput,
        wl_registry::WlRegistry,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};

#[derive(Default)]
struct ClientApp;

impl Dispatch<WlRegistry, GlobalListContents> for ClientApp {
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

impl Dispatch<XdgToplevel, ()> for ClientApp {
    fn event(
        _: &mut Self,
        _: &XdgToplevel,
        _: xdg_toplevel::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(ClientApp: ignore WlSurface);
delegate_noop!(ClientApp: ignore WlCompositor);
delegate_noop!(ClientApp: ignore WlOutput);
delegate_noop!(ClientApp: ignore WlShm);
delegate_noop!(ClientApp: ignore WlShmPool);
delegate_noop!(ClientApp: ignore WlBuffer);

fn write_desktop(root: &Path, filename: &str, body: &str) {
    let applications = root.join("applications");
    std::fs::create_dir_all(&applications).unwrap();
    std::fs::write(applications.join(filename), body).unwrap();
}

fn read_app_names(root: &Path) -> Vec<(String, String)> {
    let table = Table::read(
        &root.join("config"),
        &root.join("projects"),
        &[root.into()],
        &[],
        &[],
    )
    .unwrap();
    let mut names = table.app_names();
    names.sort();
    names
}

fn map_window(
    stream: UnixStream,
    app_id: String,
    title: String,
    ready: &harness::Notifier<()>,
    stop: &mpsc::Receiver<()>,
) {
    let connection = Connection::from_socket(stream).unwrap();
    let (globals, mut queue) = registry_queue_init::<ClientApp>(&connection).unwrap();
    let handle = queue.handle();
    let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
    let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
    let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
    let mut app = ClientApp;

    let surface = compositor.create_surface(&handle, ());
    let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg.get_toplevel(&handle, ());
    toplevel.set_app_id(app_id);
    toplevel.set_title(title);
    surface.commit();
    let _configured = queue.roundtrip(&mut app).unwrap();

    let mut backing = tempfile::tempfile().unwrap();
    backing.write_all(&[0_u8; 4 * 16 * 16]).unwrap();
    let pool = shm.create_pool(backing.as_fd(), 4 * 16 * 16, &handle, ());
    let buffer = pool.create_buffer(0, 16, 16, 4 * 16, wl_shm::Format::Argb8888, &handle, ());
    surface.attach(Some(&buffer), 0, 0);
    surface.commit();
    let _mapped = queue.roundtrip(&mut app).unwrap();

    ready.send(()).unwrap();
    let _done = stop.recv();
    drop((toplevel, xdg, surface, buffer, pool));
}

fn with_focused_window(root: &Path, app_id: &str, title: &str, check: impl FnOnce(&mut Compositor)) {
    let mut display: Display<Compositor> = Display::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    headless_output(&display.handle(), &mut compositor).unwrap();
    compositor.configure_destinations(Paths {
        config: root.join("config"),
        projects: root.join("projects"),
        data: vec![root.into()],
    });
    let (server, client) = UnixStream::pair().unwrap();
    let _inserted = display
        .handle()
        .insert_client(server, Arc::new(ClientState::default()))
        .unwrap();
    let mut harness = harness::Harness::new();
    let (ready, mapped) = harness.channel();
    let (stop_tx, stop_rx) = mpsc::channel();
    let app_id = app_id.to_owned();
    let title = title.to_owned();
    let worker = harness.client(move || map_window(client, app_id, title, &ready, &stop_rx));
    harness.serve_until(&mut display, &mut compositor, || mapped.try_recv().is_ok());
    check(&mut compositor);
    stop_tx.send(()).unwrap();
    harness.serve_until_ended(&mut display, &mut compositor, &[&worker]);
    worker.join();
}

#[test]
fn a_window_with_a_desktop_ending_uses_the_entry_name() {
    let root = tempfile::tempdir().unwrap();
    write_desktop(
        root.path(),
        "org.example.App.desktop",
        "[Desktop Entry]\nType=Application\nName=Reader\nExec=reader\n",
    );
    with_focused_window(root.path(), "org.example.App.desktop", "Chapter", |compositor| {
        assert_eq!(compositor.voice_bar().segments()[0].text, "Reader");
    });
}

#[test]
fn startup_wm_class_names_a_window_with_another_app_id() {
    let root = tempfile::tempdir().unwrap();
    write_desktop(
        root.path(),
        "player.desktop",
        "[Desktop Entry]\nType=Application\nName=Player\nStartupWMClass=com-example-player-MainKt\nExec=player\n",
    );
    assert_eq!(
        read_app_names(root.path()),
        [
            ("com-example-player-MainKt".into(), "Player".into()),
            ("player".into(), "Player".into()),
        ],
    );
}

#[test]
fn an_entry_file_name_wins_over_another_entrys_startup_wm_class() {
    let root = tempfile::tempdir().unwrap();
    write_desktop(
        root.path(),
        "alpha.desktop",
        "[Desktop Entry]\nType=Application\nName=Alpha\nStartupWMClass=beta\nExec=alpha\n",
    );
    write_desktop(
        root.path(),
        "omega.desktop",
        "[Desktop Entry]\nType=Application\nName=Omega\nStartupWMClass=gamma\nExec=omega\n",
    );
    assert_eq!(
        read_app_names(root.path()),
        [
            ("alpha".into(), "Alpha".into()),
            ("beta".into(), "Alpha".into()),
            ("gamma".into(), "Omega".into()),
            ("omega".into(), "Omega".into()),
        ],
    );
    write_desktop(
        root.path(),
        "beta.desktop",
        "[Desktop Entry]\nType=Application\nName=Beta\nExec=beta\n",
    );
    write_desktop(
        root.path(),
        "gamma.desktop",
        "[Desktop Entry]\nType=Application\nName=Gamma\nExec=gamma\n",
    );
    assert_eq!(
        read_app_names(root.path()),
        [
            ("alpha".into(), "Alpha".into()),
            ("beta".into(), "Beta".into()),
            ("gamma".into(), "Gamma".into()),
            ("omega".into(), "Omega".into()),
        ],
    );
}

#[test]
fn entries_that_share_a_startup_wm_class_name_no_window() {
    let root = tempfile::tempdir().unwrap();
    write_desktop(
        root.path(),
        "first.desktop",
        "[Desktop Entry]\nType=Application\nName=First\nStartupWMClass=com-example-shared-MainKt\nExec=first\n",
    );
    assert_eq!(
        read_app_names(root.path()),
        [
            ("com-example-shared-MainKt".into(), "First".into()),
            ("first".into(), "First".into()),
        ],
    );
    write_desktop(
        root.path(),
        "second.desktop",
        "[Desktop Entry]\nType=Application\nName=Second\nStartupWMClass=com-example-shared-MainKt\nExec=second\n",
    );
    assert_eq!(
        read_app_names(root.path()),
        [
            ("first".into(), "First".into()),
            ("second".into(), "Second".into()),
        ],
    );
    write_desktop(
        root.path(),
        "third.desktop",
        "[Desktop Entry]\nType=Application\nName=First\nStartupWMClass=com-example-shared-MainKt\nExec=third\n",
    );
    assert_eq!(
        read_app_names(root.path()),
        [
            ("first".into(), "First".into()),
            ("second".into(), "Second".into()),
            ("third".into(), "First".into()),
        ],
    );
}

#[test]
fn the_bar_shows_the_name_from_startup_wm_class() {
    let root = tempfile::tempdir().unwrap();
    write_desktop(
        root.path(),
        "player.desktop",
        "[Desktop Entry]\nType=Application\nName=Player\nStartupWMClass=com-example-player-MainKt\nExec=player\n",
    );
    with_focused_window(
        root.path(),
        "com-example-player-MainKt",
        "Now Playing",
        |compositor| {
            assert_eq!(compositor.voice_bar().segments()[0].text, "Player");
        },
    );
}

#[test]
fn startup_wm_class_compares_the_whole_value_with_exact_case() {
    let root = tempfile::tempdir().unwrap();
    write_desktop(
        root.path(),
        "player.desktop",
        "[Desktop Entry]\nType=Application\nName=Player\nStartupWMClass=com-example-player-MainKt\nExec=player\n",
    );
    write_desktop(
        root.path(),
        "upper.desktop",
        "[Desktop Entry]\nType=Application\nName=Upper\nStartupWMClass=Shared\nExec=upper\n",
    );
    write_desktop(
        root.path(),
        "lower.desktop",
        "[Desktop Entry]\nType=Application\nName=Lower\nStartupWMClass=shared\nExec=lower\n",
    );
    assert_eq!(
        read_app_names(root.path()),
        [
            ("Shared".into(), "Upper".into()),
            ("com-example-player-MainKt".into(), "Player".into()),
            ("lower".into(), "Lower".into()),
            ("player".into(), "Player".into()),
            ("shared".into(), "Lower".into()),
            ("upper".into(), "Upper".into()),
        ],
    );
    with_focused_window(
        root.path(),
        "com-example-player-mainkt",
        "Now Playing",
        |compositor| {
            assert_eq!(
                compositor.voice_bar().segments()[0].text,
                "com-example-player-mainkt"
            );
        },
    );
    with_focused_window(root.path(), "MainKt", "Now Playing", |compositor| {
        assert_eq!(compositor.voice_bar().segments()[0].text, "MainKt");
    });
}

#[test]
fn an_entry_without_a_class_of_its_own_names_only_its_file_name() {
    let root = tempfile::tempdir().unwrap();
    write_desktop(
        root.path(),
        "empty.desktop",
        "[Desktop Entry]\nType=Application\nName=Empty\nStartupWMClass=\nExec=empty\n",
    );
    write_desktop(
        root.path(),
        "spaces.desktop",
        "[Desktop Entry]\nType=Application\nName=Spaces\nStartupWMClass=   \nExec=spaces\n",
    );
    write_desktop(
        root.path(),
        "same.desktop",
        "[Desktop Entry]\nType=Application\nName=Same\nStartupWMClass=same\nExec=same\n",
    );
    write_desktop(
        root.path(),
        "action.desktop",
        "[Desktop Entry]\nType=Application\nName=Action\nExec=action\n[Desktop Action New]\nStartupWMClass=action-window\n",
    );
    assert_eq!(
        read_app_names(root.path()),
        [
            ("action".into(), "Action".into()),
            ("empty".into(), "Empty".into()),
            ("same".into(), "Same".into()),
            ("spaces".into(), "Spaces".into()),
        ],
    );
}

#[test]
fn entries_with_the_same_name_and_startup_wm_class_name_the_window() {
    let root = tempfile::tempdir().unwrap();
    write_desktop(
        root.path(),
        "first.desktop",
        "[Desktop Entry]\nType=Application\nName=Player\nStartupWMClass = com-example-player-MainKt\nExec=first\n",
    );
    write_desktop(
        root.path(),
        "second.desktop",
        "[Desktop Entry]\nType=Application\nName=Player\nStartupWMClass=com-example-player-MainKt\nExec=second\n",
    );
    assert_eq!(
        read_app_names(root.path()),
        [
            ("com-example-player-MainKt".into(), "Player".into()),
            ("first".into(), "Player".into()),
            ("second".into(), "Player".into()),
        ],
    );
}

#[test]
fn context_label_wins_over_startup_wm_class_and_reload_restores_it() {
    let root = tempfile::tempdir().unwrap();
    write_desktop(
        root.path(),
        "player.desktop",
        "[Desktop Entry]\nType=Application\nName=Player\nStartupWMClass=com-example-player-MainKt\nExec=player\n",
    );
    with_focused_window(
        root.path(),
        "com-example-player-MainKt",
        "Now Playing",
        |compositor| {
            assert_eq!(compositor.voice_bar().segments()[0].text, "Player");
            compositor.set_contexts(vec![
                parse_context("app_id = 'com-example-player-MainKt'\nlabel = 'Music'\nbuttons = {}").unwrap(),
            ]);
            assert_eq!(compositor.voice_bar().segments()[0].text, "Music");
            compositor.reload_contexts(Ok(Vec::new()));
            assert_eq!(compositor.voice_bar().segments()[0].text, "Player");
        },
    );
}

#[test]
fn an_entry_left_out_of_menus_keeps_its_app_id_from_other_entries() {
    let root = tempfile::tempdir().unwrap();
    write_desktop(
        root.path(),
        "alpha.desktop",
        "[Desktop Entry]\nType=Application\nName=Alpha\nStartupWMClass=beta\nExec=alpha\n",
    );
    write_desktop(
        root.path(),
        "beta.desktop",
        "[Desktop Entry]\nType=Application\nName=Beta\nNoDisplay=true\nExec=beta\n",
    );
    assert_eq!(read_app_names(root.path()), [("alpha".into(), "Alpha".into())]);
    write_desktop(
        root.path(),
        "beta.desktop",
        "[Desktop Entry]\nType=Application\nName=Beta\nHidden=true\nExec=beta\n",
    );
    assert_eq!(
        read_app_names(root.path()),
        [("alpha".into(), "Alpha".into()), ("beta".into(), "Alpha".into())],
    );
}

#[test]
fn an_open_window_takes_the_name_of_a_newly_installed_entry() {
    let root = tempfile::tempdir().unwrap();
    with_focused_window(
        root.path(),
        "com-example-player-MainKt",
        "Now Playing",
        |compositor| {
            assert_eq!(
                compositor.voice_bar().segments()[0].text,
                "com-example-player-MainKt"
            );
            write_desktop(
                root.path(),
                "player.desktop",
                "[Desktop Entry]\nType=Application\nName=Player\nStartupWMClass=com-example-player-MainKt\nExec=player\n",
            );
            compositor.refresh_destinations();
            assert_eq!(compositor.voice_bar().segments()[0].text, "Player");
        },
    );
}
