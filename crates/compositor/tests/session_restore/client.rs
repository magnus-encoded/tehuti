use std::{
    env, fs,
    io::{Read as _, Write as _},
    os::{fd::AsFd as _, unix::net::UnixStream},
    path::Path,
    time::Instant,
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::XdgToplevel,
    xdg_wm_base::XdgWmBase,
};

#[derive(Default)]
struct App {
    focused: bool,
}

impl Dispatch<WlRegistry, GlobalListContents> for App {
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

impl Dispatch<XdgSurface, ()> for App {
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

impl Dispatch<WlKeyboard, ()> for App {
    fn event(
        app: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Enter { keys, .. } = event {
            app.focused = true;
            if !keys.is_empty() {
                record("input", &format!("held keys {keys:?}"));
            }
        } else if let wl_keyboard::Event::Leave { .. } = event {
            app.focused = false;
        } else if let wl_keyboard::Event::Key { key, .. } = event {
            record("input", &format!("key {key}"));
        }
    }
}

delegate_noop!(App: ignore WlSeat);
delegate_noop!(App: ignore WlSurface);
delegate_noop!(App: ignore WlCompositor);
delegate_noop!(App: ignore WlShm);
delegate_noop!(App: ignore WlShmPool);
delegate_noop!(App: ignore WlBuffer);
delegate_noop!(App: ignore XdgWmBase);
delegate_noop!(App: ignore XdgToplevel);

fn record(path: &str, line: &str) {
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap()
        .write_all(format!("{line}\n").as_bytes())
        .unwrap();
}

#[test]
#[ignore = "the restart fixture launches this client on a private socket"]
fn stub() {
    let Ok(token) = env::var("STUB_WINDOW").or_else(|_| env::var(tehuti::session_restore::TOKEN_VARIABLE))
    else {
        return;
    };
    let display = env::var("WAYLAND_DISPLAY").unwrap();
    let arguments: Vec<_> = env::args().skip_while(|word| word != "--").skip(1).collect();
    let mut input = Vec::new();
    let _count = std::io::stdin().read_to_end(&mut input).unwrap();
    if !input.is_empty() {
        record("input", &format!("{token} stdin {input:?}"));
    }
    record(
        &format!("{display}-starts"),
        &format!("{token} {}", arguments.join(" ")),
    );
    let app_id = if arguments[0] == "--app-id" {
        &arguments[1]
    } else {
        &arguments[0]
    };
    if display == "after" && app_id == super::FAILED {
        record("failed", app_id);
        panic!("simulated startup failure");
    }
    open_window(&format!("{display}-{token}"), app_id);
}

fn open_window(name: &str, app_id: &str) {
    let connection = Connection::from_socket(UnixStream::connect(name).unwrap()).unwrap();
    let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
    let handle = queue.handle();
    let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
    let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
    let seat: WlSeat = globals.bind(&handle, 1..=5, ()).unwrap();
    let _keyboard = seat.get_keyboard(&handle, ());
    let surface = compositor.create_surface(&handle, ());
    let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg.get_toplevel(&handle, ());
    toplevel.set_title(name.to_owned());
    toplevel.set_app_id(app_id.to_owned());
    surface.commit();
    let mut app = App::default();
    let _configured = queue.roundtrip(&mut app).unwrap();
    let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
    let file = tempfile::tempfile().unwrap();
    file.set_len(320 * 240 * 4).unwrap();
    let pool = shm.create_pool(file.as_fd(), 320 * 240 * 4, &handle, ());
    let buffer = pool.create_buffer(0, 320, 240, 320 * 4, Format::Argb8888, &handle, ());
    surface.attach(Some(&buffer), 0, 0);
    surface.commit();
    let _mapped = queue.roundtrip(&mut app).unwrap();
    fs::write(format!("{name}-mapped"), []).unwrap();
    let started = Instant::now();
    let mut answered = false;
    loop {
        let settled = Path::new("settled").exists();
        if queue.roundtrip(&mut app).is_err() {
            return;
        }
        if settled && !answered {
            record("alive", &format!("{name} {}", app.focused));
            answered = true;
        }
        assert!(
            started.elapsed() < super::harness::SUBPROCESS_LIMIT,
            "client {name} timed out"
        );
    }
}
