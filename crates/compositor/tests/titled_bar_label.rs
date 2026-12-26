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
    destinations::{Paths, Source},
    driver::headless_output,
    state::{ClientState, Compositor},
};
use tehuti_protocol::{ButtonName, ButtonState, Event, parse_context};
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

enum ClientCommand {
    SetTitle(String),
    Stop,
}

fn drive_window(
    stream: UnixStream,
    app_id: String,
    title: String,
    ready: &harness::Notifier<()>,
    commands: &mpsc::Receiver<ClientCommand>,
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

    while let Ok(command) = commands.recv() {
        match command {
            ClientCommand::SetTitle(next_title) => {
                toplevel.set_title(next_title);
                let _synced = queue.roundtrip(&mut app).unwrap();
                ready.send(()).unwrap();
            }
            ClientCommand::Stop => break,
        }
    }
    drop((toplevel, xdg, surface, buffer, pool));
}

struct WindowHandle {
    commands: mpsc::Sender<ClientCommand>,
    ready: mpsc::Receiver<()>,
    worker: harness::Client<()>,
}

struct Session {
    display: Display<Compositor>,
    compositor: Compositor,
    harness: harness::Harness,
}

impl Session {
    fn new(root: &Path) -> Self {
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        headless_output(&display.handle(), &mut compositor).unwrap();
        compositor.configure_destinations(Paths {
            config: root.join("config"),
            projects: root.join("projects"),
            data: vec![root.into()],
        });
        Self {
            display,
            compositor,
            harness: harness::Harness::new(),
        }
    }

    fn map_window(&mut self, app_id: &str, title: &str) -> WindowHandle {
        let (server, client) = UnixStream::pair().unwrap();
        let _inserted = self
            .display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (ready_tx, ready_rx) = self.harness.channel();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let app_id = app_id.to_owned();
        let title = title.to_owned();
        let worker = self
            .harness
            .client(move || drive_window(client, app_id, title, &ready_tx, &cmd_rx));
        self.harness
            .serve_until(&mut self.display, &mut self.compositor, || {
                ready_rx.try_recv().is_ok()
            });
        WindowHandle {
            commands: cmd_tx,
            ready: ready_rx,
            worker,
        }
    }

    fn set_title(&mut self, window: &WindowHandle, title: &str) {
        window
            .commands
            .send(ClientCommand::SetTitle(title.to_owned()))
            .unwrap();
        self.harness
            .serve_until(&mut self.display, &mut self.compositor, || {
                window.ready.try_recv().is_ok()
            });
    }

    fn close(mut self, windows: Vec<WindowHandle>) {
        for window in &windows {
            window.commands.send(ClientCommand::Stop).unwrap();
        }
        let workers: Vec<_> = windows.iter().map(|window| &window.worker).collect();
        self.harness
            .serve_until_ended(&mut self.display, &mut self.compositor, &workers);
        for window in windows {
            window.worker.join();
        }
    }
}

fn window_destination_names(compositor: &Compositor) -> Vec<&str> {
    compositor
        .destinations()
        .entries()
        .iter()
        .filter(|entry| entry.source == Source::Window)
        .map(|entry| entry.name.as_str())
        .collect()
}

fn toggle_level(compositor: &mut Compositor) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        compositor.handle(&Event::Button {
            name: ButtonName::Guide,
            state,
        });
    }
}

#[test]
fn the_desktop_bar_shows_a_titled_contexts_label() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new(root.path());
    session.compositor.set_contexts(vec![
        parse_context("app_id = 'org.example.Launcher'\nlabel = 'Store'\nbuttons = {}").unwrap(),
        parse_context("app_id = 'org.example.Launcher'\ntitle = 'Adventure'\nlabel = 'Game'\nbuttons = {}")
            .unwrap(),
    ]);
    let window = session.map_window("org.example.Launcher", "Adventure");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Game");
    assert_eq!(window_destination_names(&session.compositor), ["Game"]);

    toggle_level(&mut session.compositor);
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Game");

    session.close(vec![window]);
}

#[test]
fn the_desktop_bar_name_follows_the_window_title() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new(root.path());
    session.compositor.set_contexts(vec![
        parse_context("app_id = 'org.example.Launcher'\nlabel = 'Store'\nbuttons = {}").unwrap(),
        parse_context("app_id = 'org.example.Launcher'\ntitle = 'Adventure'\nlabel = 'Game'\nbuttons = {}")
            .unwrap(),
    ]);
    let window = session.map_window("org.example.Launcher", "Adventure");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Game");
    assert_eq!(window_destination_names(&session.compositor), ["Game"]);

    session.set_title(&window, "Storefront");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Store");
    assert_eq!(window_destination_names(&session.compositor), ["Store"]);

    session.set_title(&window, "Adventure");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Game");
    assert_eq!(window_destination_names(&session.compositor), ["Game"]);

    session.close(vec![window]);
}

#[test]
fn a_titled_context_without_a_label_keeps_the_untitled_label_on_the_desktop_bar() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new(root.path());
    session.compositor.set_contexts(vec![
        parse_context("app_id = 'org.example.Launcher'\nlabel = 'Store'\nbuttons = {}").unwrap(),
        parse_context("app_id = 'org.example.Launcher'\ntitle = 'Adventure'\nlabel = 'Game'\nbuttons = {}")
            .unwrap(),
    ]);
    let window = session.map_window("org.example.Launcher", "Adventure");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Game");

    session.compositor.reload_contexts(Ok(vec![
        parse_context("app_id = 'org.example.Launcher'\nlabel = 'Store'\nbuttons = {}").unwrap(),
        parse_context("app_id = 'org.example.Launcher'\ntitle = 'Adventure'\nbuttons = {}").unwrap(),
    ]));
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Store");
    assert_eq!(window_destination_names(&session.compositor), ["Store"]);

    session.compositor.reload_contexts(Ok(vec![
        parse_context("app_id = 'org.example.Launcher'\nlabel = 'Store'\nbuttons = {}").unwrap(),
        parse_context("app_id = 'org.example.Launcher'\ntitle = '*Adv*'\nlabel = 'Wild'\nbuttons = {}")
            .unwrap(),
        parse_context("app_id = 'org.example.Launcher'\ntitle = 'Adventure'\nbuttons = {}").unwrap(),
    ]));
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Store");
    assert_eq!(window_destination_names(&session.compositor), ["Store"]);

    session.close(vec![window]);
}

#[test]
fn a_titled_context_without_a_label_falls_back_to_desktop_entry_name_and_app_id() {
    let root = tempfile::tempdir().unwrap();
    let applications = root.path().join("applications");
    std::fs::create_dir_all(&applications).unwrap();
    std::fs::write(
        applications.join("org.example.Launcher.desktop"),
        "[Desktop Entry]\nType=Application\nName=LauncherApp\nExec=launcher\n",
    )
    .unwrap();
    let mut session = Session::new(root.path());
    session.compositor.set_contexts(vec![
        parse_context("app_id = 'org.example.Launcher'\ntitle = 'Adventure'\nlabel = 'Game'\nbuttons = {}")
            .unwrap(),
    ]);
    let window = session.map_window("org.example.Launcher", "Adventure");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Game");

    session.compositor.reload_contexts(Ok(vec![
        parse_context("app_id = 'org.example.Launcher'\ntitle = 'Adventure'\nbuttons = {}").unwrap(),
    ]));
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "LauncherApp");
    assert_eq!(window_destination_names(&session.compositor), ["LauncherApp"]);

    std::fs::remove_file(applications.join("org.example.Launcher.desktop")).unwrap();
    session.compositor.refresh_destinations();
    assert_eq!(
        session.compositor.voice_bar().segments()[0].text,
        "org.example.Launcher"
    );
    assert_eq!(
        window_destination_names(&session.compositor),
        ["org.example.Launcher"]
    );

    session.close(vec![window]);
}

#[test]
fn an_agent_launcher_title_keeps_its_name_over_a_titled_context_label() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new(root.path());
    session.compositor.reload_contexts(Ok(vec![
        parse_context("app_id = 'kitty'\nlabel = 'Terminal'\nbuttons = {}").unwrap(),
        parse_context("app_id = 'kitty'\ntitle = 'Claude: atlas'\nlabel = 'Custom'\nbuttons = {}").unwrap(),
    ]));
    let window = session.map_window("kitty", "Claude: atlas");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "atlas");
    assert_eq!(window_destination_names(&session.compositor), ["atlas"]);

    session.set_title(&window, "Claude");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Claude");
    assert_eq!(window_destination_names(&session.compositor), ["Claude"]);

    session.set_title(&window, "shell");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Terminal");
    assert_eq!(window_destination_names(&session.compositor), ["Terminal"]);

    session.close(vec![window]);
}

#[test]
fn an_unfocused_window_retitle_updates_destinations_and_columns_without_focus_change() {
    let root = tempfile::tempdir().unwrap();
    let mut session = Session::new(root.path());
    session.compositor.set_contexts(vec![
        parse_context("app_id = 'org.example.Launcher'\nlabel = 'Store'\nbuttons = {}").unwrap(),
        parse_context("app_id = 'org.example.Launcher'\ntitle = 'Adventure'\nlabel = 'Game'\nbuttons = {}")
            .unwrap(),
        parse_context("app_id = 'org.example.Notes'\nlabel = 'Notes'\nbuttons = {}").unwrap(),
    ]);
    let launcher = session.map_window("org.example.Launcher", "Adventure");
    let notes = session.map_window("org.example.Notes", "Scratch");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Notes");
    assert_eq!(window_destination_names(&session.compositor), ["Game", "Notes"]);

    session.set_title(&launcher, "Storefront");
    assert_eq!(session.compositor.voice_bar().segments()[0].text, "Notes");
    assert_eq!(window_destination_names(&session.compositor), ["Store", "Notes"]);

    toggle_level(&mut session.compositor);
    let columns: Vec<_> = session
        .compositor
        .voice_bar()
        .segments()
        .into_iter()
        .map(|segment| segment.text)
        .collect();
    assert_eq!(columns, ["Store", "Notes"]);

    session.close(vec![launcher, notes]);
}
