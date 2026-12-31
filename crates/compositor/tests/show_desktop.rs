#![cfg(test)]

pub mod harness;
mod pad_handover;
mod window_closing;

use std::{
    io::Write as _,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{Arc, Mutex, mpsc},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        input::Keycode,
        renderer::{Bind, ExportMem, Offscreen, damage::OutputDamageTracker, pixman::PixmanRenderer},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::wayland_server::Display,
    utils::{Rectangle, Transform},
};
use tehuti::{
    scale,
    state::{ClientState, Compositor},
};
use tehuti_core::dispatch::PointerButton;
use tehuti_core::layout::{Command, PresetSize, SizeChange, Snapshot, WindowId, WorkspaceId};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text, parse_context};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_keyboard::{self, KeyState, WlKeyboard},
        wl_output::WlOutput,
        wl_pointer::{self, WlPointer},
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    wp::text_input::zv3::client::{
        zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        zwp_text_input_v3::{self, ZwpTextInputV3},
    },
    xdg::shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    },
};

const OUTPUT_WIDTH: i32 = 800;
const OUTPUT_HEIGHT: i32 = 600;
const KEY_A: u32 = 30;
const XKB_KEYCODE_OFFSET: u32 = 8;

enum ClientCommand {
    OpenWindow {
        app_id: String,
        title: String,
        colour: [u8; 4],
    },
    CloseWindow {
        app_id: String,
    },
    EnableTextInput,
    Snapshot,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClientSnapshot {
    keyboard_focus: Option<String>,
    pointer_focus: Option<String>,
    keys_pressed: Vec<u32>,
    pointer_buttons: Vec<u32>,
    pointer_motions: usize,
    text_commits: Vec<String>,
    close_requests: Vec<String>,
}

enum ClientReply {
    Done,
    Snapshot(ClientSnapshot),
}

struct OpenWindow {
    app_id: String,
    surface: WlSurface,
    xdg: XdgSurface,
    toplevel: XdgToplevel,
    colour: [u8; 4],
    configured: (i32, i32),
}

#[derive(Default)]
struct ClientApp {
    windows: Vec<OpenWindow>,
    acked: Vec<String>,
    keyboard_focus: Option<String>,
    pointer_focus: Option<String>,
    keys_pressed: Vec<u32>,
    pointer_buttons: Vec<u32>,
    pointer_motions: usize,
    pending_text: String,
    text_commits: Vec<String>,
    close_requests: Vec<String>,
}

impl ClientApp {
    fn app_id_for(&self, surface: &WlSurface) -> Option<String> {
        self.windows
            .iter()
            .find(|window| window.surface == *surface)
            .map(|window| window.app_id.clone())
    }

    fn snapshot(&self) -> ClientSnapshot {
        ClientSnapshot {
            keyboard_focus: self.keyboard_focus.clone(),
            pointer_focus: self.pointer_focus.clone(),
            keys_pressed: self.keys_pressed.clone(),
            pointer_buttons: self.pointer_buttons.clone(),
            pointer_motions: self.pointer_motions,
            text_commits: self.text_commits.clone(),
            close_requests: self.close_requests.clone(),
        }
    }
}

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

impl Dispatch<XdgSurface, String> for ClientApp {
    fn event(
        app: &mut Self,
        surface: &XdgSurface,
        event: xdg_surface::Event,
        app_id: &String,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            app.acked.push(app_id.clone());
        }
    }
}

impl Dispatch<XdgToplevel, String> for ClientApp {
    fn event(
        app: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        app_id: &String,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                if let Some(window) = app.windows.iter_mut().find(|window| window.app_id == *app_id) {
                    window.configured = (
                        if width > 0 { width } else { 200 },
                        if height > 0 { height } else { 200 },
                    );
                }
            }
            xdg_toplevel::Event::Close => {
                app.close_requests.push(app_id.clone());
            }
            xdg_toplevel::Event::ConfigureBounds { .. } | xdg_toplevel::Event::WmCapabilities { .. } | _ => {}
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
            wl_keyboard::Event::Enter { surface, .. } => {
                app.keyboard_focus = app.app_id_for(&surface);
            }
            wl_keyboard::Event::Leave { .. } => {
                app.keyboard_focus = None;
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(KeyState::Pressed),
                ..
            } => {
                app.keys_pressed.push(key);
            }
            wl_keyboard::Event::Key { .. }
            | wl_keyboard::Event::Keymap { .. }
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
                app.pointer_focus = app.app_id_for(&surface);
            }
            wl_pointer::Event::Leave { .. } => {
                app.pointer_focus = None;
            }
            wl_pointer::Event::Motion { .. } => {
                app.pointer_motions = app.pointer_motions.saturating_add(1);
            }
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => {
                app.pointer_buttons.push(button);
            }
            wl_pointer::Event::Button { .. }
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

impl Dispatch<ZwpTextInputV3, ()> for ClientApp {
    fn event(
        app: &mut Self,
        _: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::CommitString { text: Some(text) } => {
                app.pending_text.push_str(&text);
            }
            zwp_text_input_v3::Event::Done { .. } if !app.pending_text.is_empty() => {
                app.text_commits.push(core::mem::take(&mut app.pending_text));
            }
            zwp_text_input_v3::Event::Enter { .. }
            | zwp_text_input_v3::Event::Leave { .. }
            | zwp_text_input_v3::Event::PreeditString { .. }
            | zwp_text_input_v3::Event::CommitString { .. }
            | zwp_text_input_v3::Event::DeleteSurroundingText { .. }
            | zwp_text_input_v3::Event::Done { .. }
            | _ => {}
        }
    }
}

delegate_noop!(ClientApp: ignore WlSurface);
delegate_noop!(ClientApp: ignore WlCompositor);
delegate_noop!(ClientApp: ignore WlOutput);
delegate_noop!(ClientApp: ignore WlSeat);
delegate_noop!(ClientApp: ignore WlShm);
delegate_noop!(ClientApp: ignore WlShmPool);
delegate_noop!(ClientApp: ignore WlBuffer);
delegate_noop!(ClientApp: ignore ZwpTextInputManagerV3);

#[expect(
    clippy::arithmetic_side_effects,
    reason = "buffer sizes are small positive test dimensions"
)]
fn draw_solid(
    shm: &WlShm,
    surface: &WlSurface,
    handle: &QueueHandle<ClientApp>,
    size: (i32, i32),
    colour: [u8; 4],
) {
    let (width, height) = size;
    let pixels = usize::try_from(width * height).unwrap();
    let bytes = width * height * 4;
    let mut file = tempfile::tempfile().unwrap();
    let mut raw = Vec::with_capacity(pixels * 4);
    for _ in 0..pixels {
        raw.extend_from_slice(&colour);
    }
    file.write_all(&raw).unwrap();
    let pool = shm.create_pool(file.as_fd(), bytes, handle, ());
    let buffer = pool.create_buffer(0, width, height, width * 4, wl_shm::Format::Argb8888, handle, ());
    surface.attach(Some(&buffer), 0, 0);
    surface.damage_buffer(0, 0, width, height);
    surface.commit();
}

struct ClientGlobals {
    compositor: WlCompositor,
    wm_base: XdgWmBase,
    shm: WlShm,
    text_input: ZwpTextInputV3,
}

struct WindowSpec {
    app_id: String,
    title: String,
    colour: [u8; 4],
}

impl ClientGlobals {
    fn open_window(
        &self,
        queue: &mut wayland_client::EventQueue<ClientApp>,
        app: &mut ClientApp,
        spec: WindowSpec,
    ) {
        let handle = queue.handle();
        let surface = self.compositor.create_surface(&handle, ());
        let xdg = self
            .wm_base
            .get_xdg_surface(&surface, &handle, spec.app_id.clone());
        let toplevel = xdg.get_toplevel(&handle, spec.app_id.clone());
        if let Some(parent) = app
            .windows
            .iter()
            .find(|window| app.close_requests.contains(&window.app_id))
        {
            toplevel.set_parent(Some(&parent.toplevel));
        }
        toplevel.set_app_id(spec.app_id.clone());
        toplevel.set_title(spec.title);
        surface.commit();
        app.windows.push(OpenWindow {
            app_id: spec.app_id,
            surface,
            xdg,
            toplevel,
            colour: spec.colour,
            configured: (200, 200),
        });
        let _configured = queue.roundtrip(app).unwrap();
        for acked in core::mem::take(&mut app.acked) {
            if let Some(window) = app.windows.iter().find(|window| window.app_id == acked) {
                draw_solid(
                    &self.shm,
                    &window.surface,
                    &handle,
                    window.configured,
                    window.colour,
                );
            }
        }
        let _mapped = queue.roundtrip(app).unwrap();
    }

    fn handle_command(
        &self,
        command: ClientCommand,
        queue: &mut wayland_client::EventQueue<ClientApp>,
        app: &mut ClientApp,
        replies: &harness::Notifier<ClientReply>,
    ) -> bool {
        match command {
            ClientCommand::OpenWindow {
                app_id,
                title,
                colour,
            } => {
                self.open_window(
                    queue,
                    app,
                    WindowSpec {
                        app_id,
                        title,
                        colour,
                    },
                );
                replies.send(ClientReply::Done).unwrap();
            }
            ClientCommand::CloseWindow { app_id } => {
                if let Some(index) = app.windows.iter().position(|window| window.app_id == app_id) {
                    let removed = app.windows.remove(index);
                    removed.toplevel.destroy();
                    removed.xdg.destroy();
                    removed.surface.destroy();
                }
                let _closed = queue.roundtrip(app).unwrap();
                replies.send(ClientReply::Done).unwrap();
            }
            ClientCommand::EnableTextInput => {
                self.text_input.enable();
                self.text_input.commit();
                let _enabled = queue.roundtrip(app).unwrap();
                replies.send(ClientReply::Done).unwrap();
            }
            ClientCommand::Snapshot => {
                let _synced = queue.roundtrip(app).unwrap();
                replies.send(ClientReply::Snapshot(app.snapshot())).unwrap();
            }
            ClientCommand::Quit => {
                for window in app.windows.drain(..) {
                    window.toplevel.destroy();
                    window.xdg.destroy();
                    window.surface.destroy();
                }
                let _done = queue.roundtrip(app);
                return false;
            }
        }
        true
    }
}

fn run_client(
    stream: UnixStream,
    commands: &mpsc::Receiver<ClientCommand>,
    replies: &harness::Notifier<ClientReply>,
) {
    let connection = Connection::from_socket(stream).unwrap();
    let (globals, mut queue) = registry_queue_init::<ClientApp>(&connection).unwrap();
    let handle = queue.handle();
    let seat: WlSeat = globals.bind(&handle, 1..=7, ()).unwrap();
    let text_manager: ZwpTextInputManagerV3 = globals.bind(&handle, 1..=1, ()).unwrap();
    let _keyboard = seat.get_keyboard(&handle, ());
    let _pointer = seat.get_pointer(&handle, ());
    let client = ClientGlobals {
        compositor: globals.bind(&handle, 1..=4, ()).unwrap(),
        wm_base: globals.bind(&handle, 1..=1, ()).unwrap(),
        shm: globals.bind(&handle, 1..=1, ()).unwrap(),
        text_input: text_manager.get_text_input(&seat, &handle, ()),
    };
    let mut app = ClientApp::default();
    let _initial = queue.roundtrip(&mut app).unwrap();
    replies.send(ClientReply::Done).unwrap();

    while let Ok(command) = commands.recv() {
        if !client.handle_command(command, &mut queue, &mut app, replies) {
            break;
        }
    }
}

struct Session {
    display: Display<Compositor>,
    compositor: Compositor,
    output: Output,
    harness: harness::Harness,
    commands: mpsc::Sender<ClientCommand>,
    replies: mpsc::Receiver<ClientReply>,
    client: Option<harness::Client<()>>,
}

impl Session {
    fn start() -> Self {
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let _clock = harness::FakeClock::install(&mut compositor);
        compositor.instant_taps();
        let output = Output::new(
            "test".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Example".into(),
                model: "Test".into(),
            },
        );
        let _global = tehuti::registry::create_output_global(&output, &display.handle());
        scale::apply(
            &output,
            Mode {
                size: (OUTPUT_WIDTH, OUTPUT_HEIGHT).into(),
                refresh: 60_000,
            },
            1,
        );
        compositor.space.map_output(&output, (0, 0));
        compositor.output = Some(output.clone());
        compositor.fill_output();

        let (server, stream) = UnixStream::pair().unwrap();
        let _handle = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let harness = harness::Harness::new();
        let (commands, client_commands) = mpsc::channel();
        let (reply_tx, replies) = harness.channel();
        let client = harness.client(move || run_client(stream, &client_commands, &reply_tx));
        let mut session = Self {
            display,
            compositor,
            output,
            harness,
            commands,
            replies,
            client: Some(client),
        };
        let _ready = session.wait_reply();
        session
    }

    fn wait_reply(&mut self) -> ClientReply {
        let mut received = None;
        self.harness
            .serve_turns(&mut self.display, &mut self.compositor, |compositor| {
                compositor.space.refresh();
                self.replies.try_recv().is_ok_and(|reply| {
                    received = Some(reply);
                    true
                })
            });
        received.unwrap()
    }

    fn open_window(&mut self, app_id: &str, title: &str, colour: [u8; 4]) {
        self.commands
            .send(ClientCommand::OpenWindow {
                app_id: app_id.into(),
                title: title.into(),
                colour,
            })
            .unwrap();
        let _done = self.wait_reply();
    }

    fn close_window(&mut self, app_id: &str) {
        self.commands
            .send(ClientCommand::CloseWindow {
                app_id: app_id.into(),
            })
            .unwrap();
        let _done = self.wait_reply();
    }

    fn enable_text_input(&mut self) {
        self.commands.send(ClientCommand::EnableTextInput).unwrap();
        let _done = self.wait_reply();
    }

    fn client_snapshot(&mut self) -> ClientSnapshot {
        self.commands.send(ClientCommand::Snapshot).unwrap();
        match self.wait_reply() {
            ClientReply::Snapshot(snapshot) => Some(snapshot),
            ClientReply::Done => None,
        }
        .unwrap()
    }

    fn say(&mut self, phrase: &str) {
        self.compositor.say(Text::new(phrase.into()).unwrap());
        self.compositor.space.refresh();
    }

    fn visible_window_count(&self) -> usize {
        self.compositor.space.elements().count()
    }

    fn total_open_windows(&self) -> usize {
        count_windows(&self.compositor.layout_snapshot())
    }

    fn render_pixels(&self) -> image::RgbaImage {
        let mut renderer = PixmanRenderer::new().unwrap();
        let mut damage = OutputDamageTracker::new((OUTPUT_WIDTH, OUTPUT_HEIGHT), 1.0, Transform::Normal);
        let cache = Mutex::new(tehuti::wallpaper::WallpaperCache::new(
            "/nonexistent/wallpaper.png".into(),
        ));
        let mut buffer = renderer
            .create_buffer(Fourcc::Abgr8888, (OUTPUT_WIDTH, OUTPUT_HEIGHT).into())
            .unwrap();
        let mut target = renderer.bind(&mut buffer).unwrap();
        tehuti::wallpaper::render_output_with_cache(
            &self.output,
            &mut renderer,
            &mut target,
            &self.compositor,
            &[],
            &mut damage,
            &cache,
        )
        .unwrap()
        .sync
        .wait()
        .unwrap();
        let mapping = renderer
            .copy_framebuffer(
                &target,
                Rectangle::from_size((OUTPUT_WIDTH, OUTPUT_HEIGHT).into()),
                Fourcc::Abgr8888,
            )
            .unwrap();
        let data = renderer.map_texture(&mapping).unwrap().to_vec();
        image::RgbaImage::from_raw(
            u32::try_from(OUTPUT_WIDTH).unwrap(),
            u32::try_from(OUTPUT_HEIGHT).unwrap(),
            data,
        )
        .unwrap()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _sent = self.commands.send(ClientCommand::Quit);
        if let Some(client) = self.client.take() {
            self.harness
                .serve_until(&mut self.display, &mut self.compositor, || client.has_ended());
            client.join();
        }
    }
}

fn count_windows(snapshot: &Snapshot) -> usize {
    snapshot
        .outputs
        .iter()
        .flat_map(|output| &output.workspaces)
        .map(|workspace| {
            workspace
                .columns
                .iter()
                .map(|column| column.tiles.len())
                .sum::<usize>()
                .saturating_add(workspace.helpers.len())
        })
        .sum()
}

type ColumnSummary = (Vec<WindowId>, Option<PresetSize>);
type WorkspaceSummary = (WorkspaceId, Vec<ColumnSummary>, Option<WindowId>);

fn active_workspace_summary(snapshot: &Snapshot) -> WorkspaceSummary {
    let output = snapshot.outputs.first().unwrap();
    let workspace = output.workspaces.get(output.active_workspace).unwrap();
    let columns = workspace
        .columns
        .iter()
        .map(|column| {
            let windows = column.tiles.iter().map(|tile| tile.window).collect();
            (windows, column.width)
        })
        .collect();
    (workspace.workspace, columns, snapshot.focused_window)
}

fn has_colour(image: &image::RgbaImage, rgba: [u8; 4]) -> bool {
    image.pixels().any(|pixel| pixel.0 == rgba)
}

#[test]
fn spoken_show_desktop_hides_every_application_window() {
    let mut session = Session::start();
    let bare_desktop = session.render_pixels();

    session.open_window("org.example.One", "One", [20, 40, 220, 255]);
    session.open_window("org.example.Two", "Two", [20, 200, 40, 255]);
    session.say("workspace two");
    session.open_window("org.example.Three", "Three", [220, 30, 30, 255]);
    assert_eq!(session.visible_window_count(), 1);
    assert_eq!(session.total_open_windows(), 3);
    assert!(has_colour(&session.render_pixels(), [30, 30, 220, 255]));

    session.say("show desktop");

    assert_eq!(
        session.visible_window_count(),
        0,
        "no application window remains visible while the desktop is shown"
    );
    assert!(
        session.compositor.focus_outline(&session.output).is_empty(),
        "no focus outline draws over the bare desktop"
    );
    assert!(
        session.render_pixels() == bare_desktop,
        "output frame shows only the bare wallpaper"
    );
    assert_eq!(
        session.total_open_windows(),
        3,
        "every window on both workspaces stays open"
    );
    let client = session.client_snapshot();
    assert_eq!(client.keyboard_focus, None);
    assert_eq!(client.close_requests, Vec::<String>::new());

    session.say("workspace one");
    assert_eq!(
        session.visible_window_count(),
        0,
        "desktop visibility applies across every workspace"
    );
}

#[test]
fn spoken_minimise_everything_shows_the_desktop() {
    let mut session = Session::start();
    session.open_window("org.example.Alpha", "Alpha", [20, 40, 220, 255]);
    session.open_window("org.example.Beta", "Beta", [20, 200, 40, 255]);
    assert_eq!(session.visible_window_count(), 2);

    session.say("minimise everything");
    assert_eq!(session.visible_window_count(), 0);
    assert_eq!(session.total_open_windows(), 2);
    assert_eq!(session.client_snapshot().keyboard_focus, None);
    assert_eq!(session.compositor.visible_notice_text(), None);

    let layout_during = active_workspace_summary(&session.compositor.layout_snapshot());
    session.say("minimize everything");
    assert_eq!(session.visible_window_count(), 0);
    assert_eq!(session.client_snapshot().keyboard_focus, None);
    assert_eq!(
        active_workspace_summary(&session.compositor.layout_snapshot()),
        layout_during
    );
    assert_eq!(session.compositor.visible_notice_text(), None);

    session.say("hide desktop");
    assert_eq!(session.visible_window_count(), 2);
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.Beta")
    );

    session.say("minimize everything");
    assert_eq!(session.visible_window_count(), 0);
    assert_eq!(session.client_snapshot().keyboard_focus, None);

    session.say("minimise everything");
    assert_eq!(session.visible_window_count(), 0);
    assert_eq!(session.client_snapshot().keyboard_focus, None);
    assert_eq!(session.compositor.visible_notice_text(), None);
}

#[test]
fn spoken_hide_desktop_restores_windows_and_focus() {
    let mut session = Session::start();
    session.open_window("org.example.First", "First", [20, 40, 220, 255]);
    session.open_window("org.example.Second", "Second", [20, 200, 40, 255]);
    session
        .compositor
        .apply_layout_command(Command::SetColumnWidth(SizeChange::SetProportion(0.75)));
    session.compositor.apply_layout_command(Command::FocusColumnLeft);
    session.say("workspace two");
    session.open_window("org.example.Other", "Other", [220, 30, 30, 255]);
    session.say("workspace one");

    let before = active_workspace_summary(&session.compositor.layout_snapshot());
    assert_eq!(session.visible_window_count(), 2);
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.First")
    );

    session.say("hide desktop");
    assert_eq!(session.visible_window_count(), 2);
    assert_eq!(
        active_workspace_summary(&session.compositor.layout_snapshot()),
        before,
        "hide desktop does nothing when the desktop is not shown"
    );
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.First")
    );
    assert_eq!(session.compositor.visible_notice_text(), None);

    session.say("show desktop");
    assert_eq!(session.visible_window_count(), 0);
    assert_eq!(session.client_snapshot().keyboard_focus, None);

    session.say("hide desktop");
    assert_eq!(session.visible_window_count(), 2);
    assert_eq!(
        active_workspace_summary(&session.compositor.layout_snapshot()),
        before,
        "workspace, column order, column widths and focused window match before"
    );
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.First")
    );
}

#[test]
fn spoken_toggle_desktop_twice_restores_the_view() {
    let mut session = Session::start();
    let bare_desktop = session.render_pixels();
    session.open_window("org.example.Left", "Left", [20, 40, 220, 255]);
    session.open_window("org.example.Right", "Right", [20, 200, 40, 255]);
    let before_frame = session.render_pixels();
    let before_layout = active_workspace_summary(&session.compositor.layout_snapshot());
    assert_eq!(session.visible_window_count(), 2);
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.Right")
    );

    session.say("toggle desktop");
    assert_eq!(session.visible_window_count(), 0);
    assert!(
        session.render_pixels() == bare_desktop,
        "first toggle shows bare wallpaper"
    );
    assert_eq!(session.client_snapshot().keyboard_focus, None);

    session.say("toggle desktop");
    assert_eq!(session.visible_window_count(), 2);
    assert!(
        session.render_pixels() == before_frame,
        "second toggle restores the prior rendered view"
    );
    assert_eq!(
        active_workspace_summary(&session.compositor.layout_snapshot()),
        before_layout
    );
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.Right")
    );
}

#[test]
fn desktop_toggle_works_without_a_focused_window() {
    let mut session = Session::start();
    assert_eq!(session.visible_window_count(), 0);
    assert_eq!(session.compositor.layout_snapshot().focused_window, None);

    for phrase in ["show desktop", "hide desktop", "toggle desktop", "toggle desktop"] {
        session.say(phrase);
        assert_eq!(session.visible_window_count(), 0, "{phrase}");
        assert_eq!(
            session.compositor.layout_snapshot().focused_window,
            None,
            "{phrase}"
        );
        assert_eq!(session.client_snapshot().keyboard_focus, None, "{phrase}");
        assert_eq!(session.compositor.visible_notice_text(), None, "{phrase}");
    }

    session.open_window("org.example.Elsewhere", "Elsewhere", [20, 40, 220, 255]);
    session.say("workspace two");
    assert_eq!(session.visible_window_count(), 0);
    assert_eq!(session.compositor.layout_snapshot().focused_window, None);

    session.say("toggle desktop");
    assert_eq!(session.visible_window_count(), 0);
    assert_eq!(session.client_snapshot().keyboard_focus, None);
    assert_eq!(session.compositor.visible_notice_text(), None);

    session.say("toggle desktop");
    assert_eq!(session.visible_window_count(), 0);
    assert_eq!(session.client_snapshot().keyboard_focus, None);
    assert_eq!(session.compositor.visible_notice_text(), None);
}

#[test]
fn a_window_closed_while_the_desktop_shows_stays_closed() {
    let mut session = Session::start();
    session.open_window("org.example.Keep", "Keep", [20, 40, 220, 255]);
    session.open_window("org.example.Closing", "Closing", [20, 200, 40, 255]);
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.Closing")
    );

    session.say("show desktop");
    assert_eq!(session.visible_window_count(), 0);

    session.close_window("org.example.Closing");
    assert_eq!(
        session.visible_window_count(),
        0,
        "closing a hidden window keeps the desktop shown"
    );
    assert_eq!(session.total_open_windows(), 1);

    session.say("hide desktop");
    assert_eq!(session.visible_window_count(), 1);
    assert_eq!(session.total_open_windows(), 1);
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.Keep"),
        "focus falls to where closing the focused window normally sends it"
    );
}

#[test]
fn a_window_opened_while_the_desktop_shows_restores_the_view() {
    let mut session = Session::start();
    session.open_window("org.example.First", "First", [20, 40, 220, 255]);
    session.open_window("org.example.Second", "Second", [20, 200, 40, 255]);

    session.say("show desktop");
    assert_eq!(session.visible_window_count(), 0);
    assert_eq!(session.client_snapshot().keyboard_focus, None);

    session.open_window("org.example.Third", "Third", [220, 30, 30, 255]);

    assert_eq!(
        session.visible_window_count(),
        3,
        "opening a new window ends the desktop view and restores the other windows"
    );
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.Third"),
        "the newly opened window takes focus as normal"
    );
    let keys_before = session.client_snapshot().keys_pressed.len();
    let keycode = Keycode::new(KEY_A.saturating_add(XKB_KEYCODE_OFFSET));
    session.compositor.host_key(keycode, true);
    session.compositor.host_key(keycode, false);
    assert_eq!(
        session.client_snapshot().keys_pressed.len(),
        keys_before.saturating_add(1),
        "the newly opened window receives keyboard input"
    );
}

mod desktop_visibility {
    use super::*;

    #[test]
    fn hidden_windows_receive_no_key_text_or_pointer_input() {
        let mut session = Session::start();
        let context = parse_context(
            "app_id = 'org.example.Editor'\nunmatched_speech = 'type'\n[speech]\n'ping' = { text = 'hello' }\n",
        )
        .unwrap();
        session.compositor.set_contexts(vec![context]);
        session.open_window("org.example.Editor", "Editor", [20, 40, 220, 255]);
        session.enable_text_input();
        session.say("ping");
        assert_eq!(
            session.client_snapshot().text_commits,
            vec!["hello".to_owned()],
            "text input delivers while the window is visible"
        );
        session.say("mouse mode");
        session.compositor.host_pointer_absolute(0.25, 0.5);
        let visible = session.client_snapshot();
        assert_eq!(visible.keyboard_focus.as_deref(), Some("org.example.Editor"));
        assert_eq!(visible.pointer_focus.as_deref(), Some("org.example.Editor"));

        session.say("show desktop");
        let hidden = session.client_snapshot();
        assert_eq!(hidden.keyboard_focus, None);
        assert_eq!(hidden.pointer_focus, None);

        let keycode = Keycode::new(KEY_A.saturating_add(XKB_KEYCODE_OFFSET));
        session.compositor.host_key(keycode, true);
        session.compositor.host_key(keycode, false);
        session.say("type hidden");
        session.compositor.host_pointer_motion(10.0, 10.0);
        session.compositor.host_pointer_button(PointerButton::Left, true);
        session.compositor.host_pointer_button(PointerButton::Left, false);

        let after_input = session.client_snapshot();
        assert_eq!(after_input.keys_pressed, hidden.keys_pressed);
        assert_eq!(after_input.text_commits, hidden.text_commits);
        assert_eq!(after_input.pointer_buttons, hidden.pointer_buttons);
        assert_eq!(after_input.pointer_motions, hidden.pointer_motions);

        session.say("hide desktop");
        session.compositor.host_key(keycode, true);
        session.compositor.host_key(keycode, false);
        assert_eq!(
            session.client_snapshot().keys_pressed.len(),
            hidden.keys_pressed.len().saturating_add(1),
            "restoring windows resumes key delivery"
        );
    }

    #[test]
    fn control_requests_name_no_focused_window() {
        use tehuti::ctl::Command as Control;
        let mut session = Session::start();
        session.open_window("org.example.Kept", "Kept", [20, 40, 220, 255]);
        let directory = std::path::Path::new("/nonexistent");

        session.say("show desktop");
        let status = session
            .compositor
            .control(Control::Status, directory)
            .unwrap()
            .ready()
            .unwrap();
        assert_eq!(status["focused"], false);
        let windows = session
            .compositor
            .control(Control::Windows, directory)
            .unwrap()
            .ready()
            .unwrap();
        assert_eq!(windows[0]["focused"], false);
        let _refused = session
            .compositor
            .control(Control::Close { identity: None }, directory)
            .unwrap_err();
        assert_eq!(session.total_open_windows(), 1);

        session.say("hide desktop");
        let restored = session
            .compositor
            .control(Control::Status, directory)
            .unwrap()
            .ready()
            .unwrap();
        assert_eq!(restored["focused"], true);
    }

    #[test]
    fn desktop_phrases_take_precedence_over_context_phrases() {
        for passthrough in [false, true] {
            let mut session = Session::start();
            let context = parse_context(&format!(
                "app_id = 'org.example.Game'\n[pad]\npassthrough = {passthrough}\n[speech]\n\
                 'show desktop' = {{ notify = 'context show' }}\n\
                 'hide desktop' = {{ notify = 'context hide' }}\n\
                 'toggle desktop' = {{ notify = 'context toggle' }}\n\
                 'minimise everything' = {{ notify = 'context minimise' }}\n"
            ))
            .unwrap();
            session.compositor.set_contexts(vec![context]);
            session.open_window("org.example.Game", "Game", [20, 40, 220, 255]);

            session.say("show desktop");
            assert_eq!(session.visible_window_count(), 0, "passthrough={passthrough}");
            assert_eq!(session.compositor.visible_notice_text(), None);

            session.say("hide desktop");
            assert_eq!(session.visible_window_count(), 1, "passthrough={passthrough}");
            assert_eq!(session.compositor.visible_notice_text(), None);

            session.say("toggle desktop");
            assert_eq!(session.visible_window_count(), 0, "passthrough={passthrough}");
            assert_eq!(session.compositor.visible_notice_text(), None);

            session.say("toggle desktop");
            assert_eq!(session.visible_window_count(), 1, "passthrough={passthrough}");
            assert_eq!(session.compositor.visible_notice_text(), None);
        }
    }
}

fn closing_session() -> Session {
    let mut session = Session::start();
    session.compositor.set_contexts(vec![
        parse_context("app_id = 'org.example.Document'\n[buttons]\nwest = { close = 'focused' }\n").unwrap(),
        parse_context("app_id = 'org.example.Question'\n[buttons]\nsouth = { key = 'enter' }\n").unwrap(),
    ]);
    session
}

impl Session {
    fn tap(&mut self, name: ButtonName) {
        let mut pad = tehuti::input::SyntheticPad::default();
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button { name, state });
        }
        tehuti::input::route(&mut self.compositor, &mut pad).unwrap();
    }

    fn advance(&mut self, millis: u64) {
        self.compositor.handle(&Event::Tick {
            elapsed: core::time::Duration::from_millis(millis),
        });
    }

    fn answers(&self) -> Vec<&str> {
        self.compositor
            .choice()
            .filter(|open| open.is_open())
            .map_or_default(|open| {
                open.choice()
                    .entries()
                    .iter()
                    .map(|entry| entry.label.as_str())
                    .collect()
            })
    }
}

#[test]
fn a_closing_window_stays_until_its_application_closes_it() {
    let mut session = closing_session();
    session.open_window("org.example.Other", "Other", [20, 200, 40, 255]);
    session.open_window("org.example.Document", "Draft", [20, 40, 220, 255]);
    let before = session.compositor.layout_snapshot();
    session.tap(ButtonName::West);
    assert_eq!(session.client_snapshot().close_requests, ["org.example.Document"]);
    session.advance(9999);
    assert_eq!(session.compositor.layout_snapshot(), before);
    assert!(has_colour(&session.render_pixels(), [220, 40, 20, 255]));
    assert_eq!(
        session.compositor.visible_notice_text().as_deref(),
        Some("Closing Draft")
    );
    session.close_window("org.example.Document");
    assert_eq!(session.total_open_windows(), 1);
    assert!(session.compositor.visible_notice_text().is_none());
    session.advance(10000);
    assert_eq!(session.answers(), Vec::<&str>::new());
}

#[test]
fn a_question_asked_on_close_can_be_answered() {
    let mut session = closing_session();
    session.open_window("org.example.Document", "Draft", [20, 40, 220, 255]);
    session.tap(ButtonName::West);
    assert_eq!(session.client_snapshot().close_requests, ["org.example.Document"]);
    session.open_window("org.example.Question", "Save changes?", [20, 200, 40, 255]);
    assert_eq!(session.total_open_windows(), 2);
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.Question")
    );
    session.tap(ButtonName::South);
    let answer = session.client_snapshot();
    assert_eq!(answer.keyboard_focus.as_deref(), Some("org.example.Question"));
    assert_eq!(answer.keys_pressed, [28]);
}

#[test]
fn a_cancelled_close_is_not_asked_about_again() {
    let mut session = closing_session();
    session.open_window("org.example.Document", "Draft", [20, 40, 220, 255]);
    session.tap(ButtonName::West);
    assert_eq!(session.client_snapshot().close_requests, ["org.example.Document"]);
    session.open_window("org.example.Question", "Save changes?", [20, 200, 40, 255]);
    session.advance(30000);
    assert_eq!(session.answers(), Vec::<&str>::new(), "the application is asking");
    session.close_window("org.example.Question");
    session.advance(1);
    assert!(session.compositor.visible_notice_text().is_none());
    session.advance(10000);
    assert_eq!(session.answers(), Vec::<&str>::new());
    assert_eq!(session.total_open_windows(), 1);
}

#[test]
fn a_question_that_replaces_an_open_dialog_counts_as_asking() {
    let mut session = closing_session();
    session.compositor.set_contexts(vec![
        parse_context(
            "app_id = 'org.example.Document'\n[buttons]\nwest = { close = 'focused' }\nsouth = { key = 'enter' }\n",
        )
        .unwrap(),
    ]);
    session.open_window("org.example.Document", "Draft", [20, 40, 220, 255]);
    session.tap(ButtonName::West);
    assert_eq!(session.client_snapshot().close_requests, ["org.example.Document"]);
    session.open_window("org.example.Options", "Options", [20, 200, 40, 255]);
    session.advance(10000);
    assert_eq!(
        session.answers(),
        Vec::<&str>::new(),
        "the dialog belongs to the window"
    );
    session.compositor.apply_layout_command(Command::FocusColumnLeft);
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.Document")
    );
    session.tap(ButtonName::South);
    assert!(session.compositor.visible_notice_text().is_none());
    session.tap(ButtonName::West);
    assert_eq!(
        session.client_snapshot().close_requests,
        ["org.example.Document", "org.example.Document"]
    );
    session.close_window("org.example.Options");
    session.advance(1);
    session.open_window("org.example.Question", "Save changes?", [20, 200, 40, 255]);
    session.advance(10000);
    assert_eq!(session.answers(), Vec::<&str>::new(), "the application is asking");
    session.close_window("org.example.Question");
    session.advance(1);
    assert!(session.compositor.visible_notice_text().is_none());
}

#[test]
fn using_a_closing_window_ends_the_close() {
    for passthrough in [false, true] {
        let mut session = closing_session();
        let source = format!(
            "app_id = 'org.example.Document'\n[pad]\npassthrough = {passthrough}\n[buttons]\nsouth = {{ key = 'enter' }}\n"
        );
        session
            .compositor
            .set_contexts(vec![parse_context(&source).unwrap()]);
        session.open_window("org.example.Document", "Draft", [20, 40, 220, 255]);
        session.say("close");
        assert!(session.compositor.visible_notice_text().is_some());
        session.tap(ButtonName::South);
        assert!(session.compositor.visible_notice_text().is_none());
        session.advance(10000);
        assert_eq!(session.answers(), Vec::<&str>::new());
    }
}

struct StalledClient(std::process::Child);

impl StalledClient {
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn start(session: &mut Session) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("display");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let child = Self(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "force_quit_ends_the_program"])
                .env("TEHUTI_STALLED_CLIENT", &path)
                .spawn()
                .unwrap(),
        );
        let (server, _) = listener.accept().unwrap();
        let peer = rustix::net::sockopt::socket_peercred(&server).unwrap();
        assert_eq!(u32::try_from(peer.pid.as_raw_pid()).unwrap(), child.0.id());
        let _handle = session
            .display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let before = session.total_open_windows();
        session
            .harness
            .serve_turns(&mut session.display, &mut session.compositor, |state| {
                state.space.elements().filter(|window| window.mapped()).count() == before.saturating_add(2)
            });
        child
    }
}

impl Drop for StalledClient {
    fn drop(&mut self) {
        let _killed = self.0.kill();
        let _waited = self.0.wait();
    }
}

fn stall_on_close(path: std::ffi::OsString) {
    let stream = UnixStream::connect(path).unwrap();
    let (send, commands) = mpsc::channel();
    let (reply, _replies) = harness::silent_channel();
    for (application, title) in [
        ("org.example.Sibling", "Sibling"),
        ("org.example.Document", "Draft"),
    ] {
        send.send(ClientCommand::OpenWindow {
            app_id: application.into(),
            title: title.into(),
            colour: [20, 40, 220, 255],
        })
        .unwrap();
    }
    run_client(stream, &commands, &reply);
}

#[test]
fn a_window_that_does_not_close_offers_force_quit() {
    let mut session = closing_session();
    let _client = StalledClient::start(&mut session);
    session.tap(ButtonName::West);
    for _ in 0..2 {
        session.advance(9999);
        assert_eq!(session.answers(), Vec::<&str>::new());
        session.advance(1);
        assert_eq!(session.answers(), ["Wait", "Force quit"]);
        assert!(
            session
                .compositor
                .choice()
                .unwrap()
                .choice()
                .question()
                .contains("all windows")
        );
        session.tap(ButtonName::South);
        assert_eq!(session.answers(), Vec::<&str>::new());
        assert_eq!(session.total_open_windows(), 2);
    }
}

#[test]
fn force_quit_ends_the_program() {
    use std::os::unix::process::ExitStatusExt as _;
    if let Some(path) = std::env::var_os("TEHUTI_STALLED_CLIENT") {
        stall_on_close(path);
        return;
    }
    let mut session = closing_session();
    let mut client = StalledClient::start(&mut session);
    session.tap(ButtonName::West);
    session.open_window("org.example.Other", "Other", [20, 200, 40, 255]);
    session.advance(10000);
    assert_eq!(session.answers(), ["Wait", "Force quit"]);
    session.tap(ButtonName::West);
    session.advance(1);
    assert_eq!(
        session.answers(),
        ["Wait", "Force quit"],
        "a press as the question appears is not an answer"
    );
    assert!(client.0.try_wait().unwrap().is_none());
    session.advance(500);
    session.tap(ButtonName::West);
    session
        .harness
        .serve_turns(&mut session.display, &mut session.compositor, |state| {
            count_windows(&state.layout_snapshot()) == 1
        });
    assert_eq!(client.0.wait().unwrap().signal(), Some(libc::SIGKILL));
    assert_eq!(
        session.client_snapshot().keyboard_focus.as_deref(),
        Some("org.example.Other")
    );
    assert!(session.compositor.visible_notice_text().is_none());
}

#[test]
fn a_spoken_close_cannot_force_quit_the_compositor() {
    let mut session = closing_session();
    session.open_window("org.example.Document", "Draft", [20, 40, 220, 255]);
    session.say("close");
    assert_eq!(session.client_snapshot().close_requests, ["org.example.Document"]);
    assert_eq!(
        session.compositor.visible_notice_text().as_deref(),
        Some("Closing Draft")
    );
    session.advance(10000);
    assert_eq!(session.answers(), ["Wait"]);
    session.tap(ButtonName::South);
    session.advance(10000);
    assert_eq!(session.answers(), Vec::<&str>::new());
    assert!(session.compositor.visible_notice_text().is_none());
    session.close_window("org.example.Document");
    assert_eq!(session.answers(), Vec::<&str>::new());
}
