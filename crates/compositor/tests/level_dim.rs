//! Level dimming through real Wayland surfaces and the production output renderer.

#[cfg(test)]
mod level_dim {
    use core::time::Duration;
    use std::{
        io::Write,
        os::{fd::AsFd, unix::net::UnixStream},
        sync::Arc,
        sync::mpsc,
        thread,
        time::Instant,
    };

    use smithay::{
        output::{Mode, Output, PhysicalProperties, Subpixel},
        reexports::wayland_server::Display,
    };
    use tehuti::{
        scale,
        state::{ClientState, Compositor},
    };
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
    struct App {
        sizes: Vec<(i32, i32)>,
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
    impl Dispatch<XdgWmBase, ()> for App {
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
    impl Dispatch<XdgToplevel, ()> for App {
        fn event(
            app: &mut Self,
            _: &XdgToplevel,
            event: xdg_toplevel::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_toplevel::Event::Configure { width, height, .. } = event {
                app.sizes.push((width, height));
            }
        }
    }
    delegate_noop!(App: ignore WlSurface);
    delegate_noop!(App: ignore WlCompositor);
    delegate_noop!(App: ignore WlOutput);
    delegate_noop!(App: ignore WlShm);
    delegate_noop!(App: ignore WlShmPool);
    delegate_noop!(App: ignore WlBuffer);
    delegate_noop!(App: ignore wayland_protocols::xdg::shell::client::xdg_popup::XdgPopup);
    delegate_noop!(App: ignore wayland_protocols::xdg::shell::client::xdg_positioner::XdgPositioner);

    use smithay::backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            element::{Kind, memory::MemoryRenderBufferRenderElement},
            pixman::PixmanRenderer,
        },
    };
    use smithay::utils::{Rectangle, Transform};
    use tehuti_protocol::{ButtonName, ButtonState, Event};

    fn client(
        stream: UnixStream,
        count: usize,
        ready: &mpsc::Sender<()>,
        stop: &mpsc::Receiver<()>,
        terminal: bool,
    ) {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
        let mut app = App::default();
        let mut held = Vec::new();
        for index in 0..count {
            let surface = compositor.create_surface(&handle, ());
            let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
            let toplevel = xdg.get_toplevel(&handle, ());
            toplevel.set_app_id(if terminal {
                "kitty".into()
            } else {
                format!("org.example.Window{index}")
            });
            toplevel.set_title(if terminal {
                "kitty".into()
            } else {
                format!("Document {index}")
            });
            surface.commit();
            let _configured = queue.roundtrip(&mut app).unwrap();
            attach(&shm, &surface, &handle, [50, 100, 200, 255], 128);
            let _mapped = queue.roundtrip(&mut app).unwrap();
            if index == 0 {
                let popup_surface = compositor.create_surface(&handle, ());
                let popup_xdg = wm_base.get_xdg_surface(&popup_surface, &handle, ());
                let positioner = wm_base.create_positioner(&handle, ());
                positioner.set_size(20, 20);
                positioner.set_anchor_rect(0, 0, 1, 1);
                positioner.set_offset(30, 30);
                let popup = popup_xdg.get_popup(Some(&xdg), &positioner, &handle, ());
                popup_surface.commit();
                let _popup_configured = queue.roundtrip(&mut app).unwrap();
                attach(&shm, &popup_surface, &handle, [60, 120, 240, 255], 20);
                let _popup_mapped = queue.roundtrip(&mut app).unwrap();
                held.push((popup_surface, popup_xdg, Some(popup), None));
            }
            held.push((surface, xdg, None, Some(toplevel)));
        }
        let _settled = queue.roundtrip(&mut app).unwrap();
        ready.send(()).unwrap();
        stop.recv().unwrap();
        drop(held);
    }

    fn attach(shm: &WlShm, surface: &WlSurface, handle: &QueueHandle<App>, colour: [u8; 4], size: i32) {
        let mut file = tempfile::tempfile().unwrap();
        for _ in 0..size.checked_mul(size).unwrap() {
            file.write_all(&colour).unwrap();
        }
        let pool = shm.create_pool(
            file.as_fd(),
            size.checked_mul(size).unwrap().checked_mul(4).unwrap(),
            handle,
            (),
        );
        let buffer = pool.create_buffer(
            0,
            size,
            size,
            size.checked_mul(4).unwrap(),
            wl_shm::Format::Argb8888,
            handle,
            (),
        );
        surface.attach(Some(&buffer), 0, 0);
        surface.commit();
    }

    fn scene(count: usize, check: impl FnOnce(&mut Compositor, &Output)) {
        scene_scaled(count, 1, check);
    }

    fn scene_scaled(count: usize, scale: i32, check: impl FnOnce(&mut Compositor, &Output)) {
        scene_with_app(count, scale, false, check);
    }

    fn scene_with_app(
        count: usize,
        scale: i32,
        terminal: bool,
        check: impl FnOnce(&mut Compositor, &Output),
    ) {
        let mut display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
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
                size: (800, 600).into(),
                refresh: 60_000,
            },
            scale,
        );
        compositor.space.map_output(&output, (0, 0));
        compositor.output = Some(output.clone());
        compositor.fill_output();
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (ready, received) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let thread = thread::spawn(move || client(stream, count, &ready, &stopped, terminal));
        let started = Instant::now();
        while received.try_recv().is_err() {
            assert!(started.elapsed() < Duration::from_secs(5), "client timed out");
            let _dispatched = display.dispatch_clients(&mut compositor).unwrap();
            compositor.space.refresh();
            display.flush_clients().unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        tick(&mut compositor, 0);
        check(&mut compositor, &output);
        stop.send(()).unwrap();
        thread.join().unwrap();
    }

    #[test]
    fn driver_launcher_keeps_the_terminal_mapped_and_a_focuses_it() {
        use tehuti::driver::{Driver, Request};
        let root = tempfile::tempdir().unwrap();
        let mut display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        compositor.configure_destinations(tehuti::destinations::Paths {
            config: root.path().into(),
            projects: root.path().join("projects"),
            data: vec![],
        });
        let mut driver = Driver::bind(root.path(), tehuti::backend::Backend::Nested).unwrap();
        let empty = driver.execute(&mut compositor, Request::Scene).unwrap();
        assert_eq!(empty["windows"], serde_json::json!([]));
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (ready, received) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let thread = thread::spawn(move || client(stream, 1, &ready, &stopped, true));
        let started = Instant::now();
        while received.try_recv().is_err() {
            assert!(started.elapsed() < Duration::from_secs(5), "client timed out");
            let _dispatched = display.dispatch_clients(&mut compositor).unwrap();
            compositor.space.refresh();
            display.flush_clients().unwrap();
            thread::yield_now();
        }
        let _said = driver
            .execute(
                &mut compositor,
                Request::Say {
                    text: "open kitty".into(),
                },
            )
            .unwrap();
        let scene = driver.execute(&mut compositor, Request::Scene).unwrap();
        assert_eq!(scene["windows"][0]["app_id"], "kitty");
        assert_eq!(scene["windows"][0]["mapped"], true);
        assert!(
            scene["launcher"]["rows"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty())
        );
        let _pressed = driver
            .execute(
                &mut compositor,
                Request::Press {
                    button: ButtonName::South,
                },
            )
            .unwrap();
        let confirmed = driver.execute(&mut compositor, Request::Scene).unwrap();
        assert_eq!(confirmed["windows"][0]["mapped"], true);
        assert_eq!(confirmed["windows"][0]["focused"], true);
        assert!(confirmed["launcher"].is_null());
        stop.send(()).unwrap();
        thread.join().unwrap();
    }

    fn tap(compositor: &mut Compositor) {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            compositor.handle(&Event::Button {
                name: ButtonName::Guide,
                state,
            });
        }
    }
    fn tick(compositor: &mut Compositor, millis: u64) {
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(millis),
        });
    }

    struct Capture {
        renderer: PixmanRenderer,
        damage: OutputDamageTracker,
        cache: std::sync::Mutex<tehuti::wallpaper::WallpaperCache>,
    }
    impl Capture {
        fn new() -> Self {
            Self {
                renderer: PixmanRenderer::new().unwrap(),
                damage: OutputDamageTracker::new((800, 600), 1.0, Transform::Normal),
                cache: std::sync::Mutex::new(tehuti::wallpaper::WallpaperCache::new(
                    "/nonexistent/wallpaper.png".into(),
                )),
            }
        }
        fn expect(&mut self, compositor: &Compositor, output: &Output, point: (u32, u32), expected: [u8; 4]) {
            assert_colour(pixel(&self.pixels(compositor, output), point), expected);
        }
        fn pixels(&mut self, compositor: &Compositor, output: &Output) -> image::RgbaImage {
            let mut buffer = self
                .renderer
                .create_buffer(Fourcc::Abgr8888, (800, 600).into())
                .unwrap();
            let mut target = self.renderer.bind(&mut buffer).unwrap();
            let notice = tehuti::notice::notice_buffer("notice");
            let mut overlays = vec![
                MemoryRenderBufferRenderElement::from_buffer(
                    &mut self.renderer,
                    (16.0, 480.0),
                    &notice,
                    None,
                    None,
                    None,
                    Kind::Unspecified,
                )
                .unwrap(),
            ];
            let mut bar = tehuti::bar::Buffer::default();
            overlays.push(
                bar.element(&mut self.renderer, output, &compositor.voice_bar(), "12:00")
                    .unwrap()
                    .unwrap(),
            );
            tehuti::wallpaper::render_output_with_cache(
                output,
                &mut self.renderer,
                &mut target,
                compositor,
                &overlays,
                &mut self.damage,
                &self.cache,
            )
            .unwrap()
            .sync
            .wait()
            .unwrap();
            let mapping = self
                .renderer
                .copy_framebuffer(&target, Rectangle::from_size((800, 600).into()), Fourcc::Abgr8888)
                .unwrap();
            image::RgbaImage::from_raw(800, 600, self.renderer.map_texture(&mapping).unwrap().to_vec())
                .unwrap()
        }
    }
    fn title(window: &smithay::desktop::Window) -> Option<String> {
        let toplevel = window.toplevel()?;
        smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()?
                .lock()
                .ok()?
                .title
                .clone()
        })
    }
    fn open_order<'space, W>(windows: impl Iterator<Item = &'space W>) -> Vec<&'space W>
    where
        W: core::ops::Deref<Target = smithay::desktop::Window> + 'space,
    {
        let mut windows = windows.collect::<Vec<_>>();
        windows.sort_by_cached_key(|window| title(window));
        windows
    }
    fn window_points(compositor: &Compositor) -> Vec<(u32, u32)> {
        open_order(compositor.space.elements())
            .into_iter()
            .map(|window| {
                let location = compositor.space.element_location(window).unwrap();
                (
                    u32::try_from(location.x.checked_add(100).unwrap()).unwrap(),
                    u32::try_from(location.y.checked_add(100).unwrap()).unwrap(),
                )
            })
            .collect()
    }
    fn pixel(image: &image::RgbaImage, point: (u32, u32)) -> [u8; 4] {
        image.get_pixel(point.0, point.1).0
    }
    fn assert_colour(actual: [u8; 4], expected: [u8; 4]) {
        for (channel, target) in actual.into_iter().zip(expected) {
            assert!(channel.abs_diff(target) <= 1, "{channel} differs from {target}");
        }
    }

    #[test]
    fn choice_list_keeps_the_application_visible_until_and_after_closing() {
        scene(1, |compositor, output| {
            let mut capture = Capture::new();
            let point = window_points(compositor)[0];
            let before = pixel(&capture.pixels(compositor, output), point);
            assert_ne!(before, [0, 0, 0, 255]);
            compositor.open_choice_list(tehuti_core::choice_list::Slots {
                title: "Choose".into(),
                ..tehuti_core::choice_list::Slots::default()
            });
            capture.expect(compositor, output, point, before);
            let mut pad = tehuti::input::SyntheticPad::default();
            for state in [ButtonState::Pressed, ButtonState::Released] {
                pad.push(Event::Button {
                    name: ButtonName::East,
                    state,
                });
            }
            tehuti::input::route(compositor, &mut pad).unwrap();
            capture.expect(compositor, output, point, before);
            assert_eq!(compositor.space.elements().count(), 1);
        });
    }

    #[test]
    fn focus_outline_is_two_logical_pixels_on_only_the_focused_window_at_both_levels() {
        for scale in [1, 2] {
            scene_scaled(2, scale, |compositor, output| {
                let mut capture = Capture::new();
                capture.damage = OutputDamageTracker::new((800, 600), f64::from(scale), Transform::Normal);
                for _ in 0..2 {
                    let image = capture.pixels(compositor, output);
                    let windows = open_order(compositor.space.elements());
                    for (index, window) in windows.iter().enumerate() {
                        let location = compositor.space.element_location(window).unwrap();
                        let bounds = Rectangle::new(location, window.client_geometry().size)
                            .to_physical_precise_round::<f64, i32>(f64::from(scale));
                        let x = u32::try_from(bounds.loc.x).unwrap();
                        let y = u32::try_from(bounds.loc.y).unwrap();
                        let right = x + u32::try_from(bounds.size.w).unwrap() - 1;
                        let bottom = y + u32::try_from(bounds.size.h).unwrap() - 1;
                        let width = u32::try_from(2 * scale).unwrap();
                        let expected = if index == 1 { [255; 4] } else { [134, 67, 34, 255] };
                        for offset in 0..width {
                            if index == 1 {
                                assert_colour(pixel(&image, (x + offset, y + 10)), expected);
                                assert_colour(pixel(&image, (x + 10, y + offset)), expected);
                                assert_colour(pixel(&image, (right - offset, y + 10)), expected);
                                assert_colour(pixel(&image, (x + 10, bottom - offset)), expected);
                            } else {
                                assert_ne!(pixel(&image, (x + offset, y + 10)), [255; 4]);
                            }
                        }
                        assert_ne!(pixel(&image, (x + width, y + 10)), [255; 4]);
                    }
                    tap(compositor);
                }
            });
        }
    }

    #[test]
    fn long_terminal_and_codex_columns_keep_the_ticker_visible() {
        scene(5, |compositor, output| {
            let mut contexts = vec![
                tehuti_protocol::parse_context("app_id = '*'\n[buttons]\n[ticker]\nenabled = true").unwrap(),
            ];
            contexts.extend((0..5).map(|index| {
                let label = if index == 4 { "Codex" } else { "Terminal" };
                tehuti_protocol::parse_context(&format!(
                    "app_id = 'org.example.Window{index}'\nlabel = '{label}: long project and workspace label'\nbuttons = {{}}"
                ))
                .unwrap()
            }));
            compositor.set_contexts(contexts);
            tap(compositor);
            tick(compositor, 4000);
            let mut capture = Capture::new();
            let before = capture.pixels(compositor, output);
            tick(compositor, 250);
            let after = capture.pixels(compositor, output);
            assert_ne!(
                image::imageops::crop_imm(&before, 656, 568, 32, 32).to_image(),
                image::imageops::crop_imm(&after, 656, 568, 32, 32).to_image(),
                "the ticker scrolls beside five long column labels"
            );
            if let Some(destination) = std::env::var_os("SHOT_DIR") {
                let destination = std::path::PathBuf::from(destination);
                std::fs::create_dir_all(&destination).unwrap();
                after
                    .save(destination.join("issue-1004-columns-ticker.png"))
                    .unwrap();
            }
        });
    }

    #[test]
    fn shoulders_transfer_the_title_highlight_and_outline_at_columns_level() {
        use tehuti_core::bar::{Segment, Tone};
        scene(2, |compositor, output| {
            tap(compositor);
            let mut capture = Capture::new();
            for focused in [1, 0] {
                assert_eq!(
                    compositor.voice_bar().segments(),
                    vec![
                        Segment {
                            text: "org.example.Window0".into(),
                            tone: if focused == 0 {
                                Tone::Context
                            } else {
                                Tone::Unfocused
                            }
                        },
                        Segment {
                            text: "org.example.Window1".into(),
                            tone: if focused == 1 {
                                Tone::Context
                            } else {
                                Tone::Unfocused
                            }
                        },
                    ]
                );
                let image = capture.pixels(compositor, output);
                for (index, window) in open_order(compositor.space.elements()).into_iter().enumerate() {
                    let location = compositor.space.element_location(window).unwrap();
                    let point = (
                        u32::try_from(location.x + 1).unwrap(),
                        u32::try_from(location.y + 10).unwrap(),
                    );
                    assert_eq!(pixel(&image, point) == [255; 4], index == focused);
                }
                for state in [ButtonState::Pressed, ButtonState::Released] {
                    compositor.handle(&Event::Button {
                        name: ButtonName::LeftBumper,
                        state,
                    });
                }
            }
        });
    }

    #[test]
    fn empty_workspace_signpost_names_a_destination_that_voice_ranks_first() {
        scene(1, |compositor, _| {
            compositor.apply_layout_command(tehuti_core::layout::Command::FocusWorkspaceDown);
            assert_eq!(compositor.voice_bar().segments()[0].text, "Workspace 2");
            compositor.say(tehuti_protocol::Text::new("open 2".into()).unwrap());
            assert_eq!(
                compositor.choice_list().unwrap().candidates()[0].candidate.name,
                "Workspace 2"
            );
            compositor.apply_layout_command(tehuti_core::layout::Command::FocusWorkspaceUp);
            compositor.handle(&Event::Button {
                name: ButtonName::South,
                state: ButtonState::Pressed,
            });
            assert_eq!(compositor.layout_snapshot().outputs[0].active_workspace, 1);
        });
    }

    fn say_phrase(compositor: &mut Compositor, phrase: &str) {
        compositor.say(tehuti_protocol::Text::new(phrase.into()).unwrap());
    }

    fn press_button(compositor: &mut Compositor, name: ButtonName) {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            compositor.handle(&Event::Button { name, state });
        }
    }

    fn focused_column(compositor: &Compositor) -> tehuti_core::layout::ColumnView {
        let snapshot = compositor.layout_snapshot();
        let output = &snapshot.outputs[0];
        let workspace = &output.workspaces[output.active_workspace];
        workspace.columns[workspace.focused_column.unwrap()].clone()
    }

    #[test]
    fn default_layout_phrases_drive_workspaces_columns_and_fullscreen() {
        scene(2, |compositor, _| {
            let initial = compositor.layout_snapshot().focused_window.unwrap();
            say_phrase(compositor, "Move left.");
            assert_eq!(
                compositor.layout_snapshot().outputs[0].workspaces[0].focused_column,
                Some(0)
            );
            say_phrase(compositor, "Full width.");
            assert_eq!(
                focused_column(compositor).width,
                Some(tehuti_core::layout::PresetSize::Proportion(1.0))
            );
            say_phrase(compositor, "Full screen.");
            assert_eq!(
                focused_column(compositor).tiles[0].mode,
                tehuti_core::layout::TileMode::Fullscreen
            );
            say_phrase(compositor, "Full screen.");
            assert_eq!(
                focused_column(compositor).tiles[0].mode,
                tehuti_core::layout::TileMode::Normal
            );
            say_phrase(compositor, "Send to workspace two and stay.");
            let after_stay = compositor.layout_snapshot();
            assert_eq!(after_stay.outputs[0].active_workspace, 0);
            assert_eq!(after_stay.outputs[0].workspaces[0].columns.len(), 1);
            assert_eq!(
                after_stay.outputs[0].workspaces[1].columns[0].tiles[0].window,
                initial
            );
            say_phrase(compositor, "Workspace two.");
            assert_eq!(compositor.layout_snapshot().outputs[0].active_workspace, 1);
            assert_eq!(compositor.layout_snapshot().focused_window, Some(initial));
            say_phrase(compositor, "Send to workspace one.");
            let after_send = compositor.layout_snapshot();
            assert_eq!(after_send.outputs[0].active_workspace, 0);
            assert_eq!(after_send.outputs[0].workspaces[0].columns.len(), 2);
        });
    }

    #[test]
    fn columns_level_triggers_and_stick_clicks_drive_workspaces_and_fullscreen() {
        scene(2, |compositor, _| {
            tap(compositor);
            press_button(compositor, ButtonName::RightTrigger);
            assert_eq!(compositor.layout_snapshot().outputs[0].active_workspace, 1);
            assert_eq!(compositor.voice_bar().segments()[0].text, "Workspace 2");
            press_button(compositor, ButtonName::LeftTrigger);
            assert_eq!(compositor.layout_snapshot().outputs[0].active_workspace, 0);
            let full_width = Some(tehuti_core::layout::PresetSize::Proportion(1.0));
            say_phrase(compositor, "Full width.");
            assert_eq!(focused_column(compositor).width, full_width);
            press_button(compositor, ButtonName::LeftStick);
            assert_ne!(focused_column(compositor).width, full_width);
            press_button(compositor, ButtonName::RightStick);
            assert_eq!(
                focused_column(compositor).tiles[0].mode,
                tehuti_core::layout::TileMode::Fullscreen
            );
        });
    }

    #[test]
    fn identical_kitty_windows_have_plain_column_labels() {
        scene_with_app(2, 1, true, |compositor, _| {
            tap(compositor);
            let labels: Vec<_> = compositor
                .voice_bar()
                .segments()
                .into_iter()
                .map(|segment| segment.text)
                .collect();
            assert_eq!(labels, ["kitty", "kitty"]);
        });
    }

    #[test]
    fn windows_with_the_same_chip_keep_plain_labels_and_distinct_spoken_signposts() {
        scene(2, |compositor, _| {
            compositor.set_contexts(
                (0..2)
                    .map(|index| {
                        tehuti_protocol::parse_context(&format!(
                            "app_id = 'org.example.Window{index}'\nlabel = 'Editor'\nbuttons = {{}}"
                        ))
                        .unwrap()
                    })
                    .collect(),
            );
            tap(compositor);
            let names: Vec<_> = compositor
                .voice_bar()
                .segments()
                .into_iter()
                .map(|segment| segment.text)
                .collect();
            assert_eq!(names, ["Editor", "Editor"]);
            for name in ["Editor: Document 0", "Editor: Document 1"] {
                compositor.say(tehuti_protocol::Text::new(format!("open {name}")).unwrap());
                assert_eq!(
                    compositor.choice_list().unwrap().candidates()[0].candidate.name,
                    name
                );
            }
        });
    }

    #[test]
    fn the_visible_window_title_matches_its_destination() {
        scene(1, |compositor, _| {
            compositor.set_contexts(vec![
                tehuti_protocol::parse_context(
                    "app_id = 'org.example.Window0'\nlabel = 'Editor'\nbuttons = {}",
                )
                .unwrap(),
            ]);
            assert_eq!(compositor.voice_bar().segments()[1].text, "Document 0");
            compositor.say(tehuti_protocol::Text::new("open Document 0".into()).unwrap());
            assert_eq!(
                compositor.choice_list().unwrap().candidates()[0].candidate.name,
                "Editor"
            );
        });
    }

    #[test]
    fn context_labels_follow_windows_and_reload_at_both_levels() {
        use tehuti_core::bar::Tone;
        scene(2, |compositor, _| {
            let contexts = || {
                vec![
                    tehuti_protocol::parse_context(
                        "app_id = 'org.example.Window1'\nlabel = 'Editor'\nbuttons = {}",
                    )
                    .unwrap(),
                ]
            };
            compositor.set_contexts(contexts());
            compositor.handle(&Event::Focus {
                app_id: Some("org.example.Window1".into()),
                title: "Document 1".into(),
            });
            assert_eq!(compositor.voice_bar().segments()[0].text, "Editor");
            tap(compositor);
            let bar = compositor.voice_bar();
            assert_eq!(bar.focused_window_segment(), Some(1));
            assert_eq!(
                bar.segments()
                    .iter()
                    .map(|segment| (segment.text.as_str(), segment.tone))
                    .collect::<Vec<_>>(),
                vec![
                    ("org.example.Window0", Tone::Unfocused),
                    ("Editor", Tone::Context)
                ],
            );
            compositor.reload_contexts(Ok(Vec::new()));
            assert_eq!(compositor.voice_bar().segments()[1].text, "org.example.Window1");
            compositor.reload_contexts(Ok(contexts()));
            assert_eq!(compositor.voice_bar().segments()[1].text, "Editor");
            tap(compositor);
            assert_eq!(compositor.voice_bar().segments()[0].text, "Editor");
            compositor.reload_contexts(Ok(Vec::new()));
            assert_eq!(compositor.voice_bar().segments()[0].text, "org.example.Window1");
        });
    }

    #[test]
    fn columns_chips_follow_layout_order_after_a_column_moves() {
        use tehuti_core::bar::Tone;
        scene(3, |compositor, _| {
            compositor.set_contexts(vec![
                tehuti_protocol::parse_context(
                    "app_id = '*'\n[buttons]\nX = { layout = 'move-column-left' }",
                )
                .unwrap(),
            ]);
            tap(compositor);
            // West inside the Guide preview window would be the mute chord.
            tick(compositor, 4000);
            for state in [ButtonState::Pressed, ButtonState::Released] {
                compositor.handle(&Event::Button {
                    name: ButtonName::West,
                    state,
                });
            }
            let segments = compositor.voice_bar().segments();
            let windows: Vec<_> = segments
                .iter()
                .filter(|segment| matches!(segment.tone, Tone::Context | Tone::Unfocused))
                .map(|segment| (segment.text.as_str(), segment.tone))
                .collect();
            assert_eq!(
                windows,
                vec![
                    ("org.example.Window0", Tone::Unfocused),
                    ("org.example.Window2", Tone::Context),
                    ("org.example.Window1", Tone::Unfocused),
                ]
            );
            tap(compositor);
            assert_eq!(
                compositor
                    .voice_bar()
                    .segments()
                    .iter()
                    .filter(|segment| matches!(segment.tone, Tone::Context | Tone::Unfocused))
                    .count(),
                2
            );
        });
    }

    #[test]
    fn stacked_windows_stay_grouped_in_column_order() {
        use tehuti_core::{
            bar::{Segment, Tone},
            layout::Command,
        };
        scene(4, |compositor, _| {
            compositor.apply_layout_command(Command::FocusColumnLeft);
            compositor.apply_layout_command(Command::FocusColumnLeft);
            compositor.apply_layout_command(Command::ConsumeWindowIntoColumn);
            compositor.apply_layout_command(Command::MoveColumnRight);
            tap(compositor);
            assert_eq!(
                compositor.voice_bar().segments(),
                vec![
                    Segment {
                        text: "org.example.Window0".into(),
                        tone: Tone::Unfocused
                    },
                    Segment {
                        text: "org.example.Window3".into(),
                        tone: Tone::Unfocused
                    },
                    Segment {
                        text: "org.example.Window1".into(),
                        tone: Tone::Context
                    },
                    Segment {
                        text: "org.example.Window2".into(),
                        tone: Tone::Unfocused
                    },
                ]
            );
        });
    }

    #[test]
    fn app_level_adds_the_title_and_columns_show_only_short_names() {
        scene(2, |compositor, _| {
            for _ in 0..2 {
                assert_eq!(
                    compositor
                        .voice_bar()
                        .segments()
                        .iter()
                        .map(|segment| segment.text.as_str())
                        .collect::<Vec<_>>(),
                    vec!["org.example.Window1", "Document 1"]
                );
                tap(compositor);
                assert_eq!(
                    compositor
                        .voice_bar()
                        .segments()
                        .iter()
                        .map(|segment| segment.text.as_str())
                        .collect::<Vec<_>>(),
                    vec!["org.example.Window0", "org.example.Window1"]
                );
                tap(compositor);
            }
        });
    }

    #[test]
    fn no_focus_has_no_outline() {
        scene(0, |compositor, output| {
            for _ in 0..2 {
                assert!(compositor.focus_outline(output).is_empty());
                tap(compositor);
            }
        });
    }

    #[test]
    fn guide_to_app_level_fades_other_windows_and_popups_but_keeps_overlays_bright() {
        scene(2, |compositor, output| {
            tap(compositor);
            let points = window_points(compositor);
            let mut capture = Capture::new();
            let baseline = capture.pixels(compositor, output);
            for point in &points {
                assert_colour(pixel(&baseline, *point), [200, 100, 50, 255]);
            }
            tap(compositor);
            let initial = capture.pixels(compositor, output);
            tick(compositor, 50);
            let halfway = capture.pixels(compositor, output);
            tick(compositor, 100);
            let dimmed = capture.pixels(compositor, output);
            assert_colour(pixel(&dimmed, points[0]), [134, 67, 34, 255]);
            assert_eq!(pixel(&dimmed, points[1]), pixel(&baseline, points[1]));
            assert!(pixel(&initial, points[0])[0] > pixel(&halfway, points[0])[0]);
            assert!(pixel(&halfway, points[0])[0] > pixel(&dimmed, points[0])[0]);
            let popup = (points[0].0 - 70, points[0].1 - 70);
            assert_colour(pixel(&baseline, popup), [240, 120, 60, 255]);
            assert_colour(pixel(&dimmed, popup), [161, 80, 40, 255]);
            for point in [(16, 480), (799, 599)] {
                assert_eq!(pixel(&dimmed, point), pixel(&baseline, point));
            }
            tick(compositor, 10_000);
            capture.expect(compositor, output, points[0], [134, 67, 34, 255]);
            tap(compositor);
            let columns = capture.pixels(compositor, output);
            for point in &points {
                assert_eq!(pixel(&columns, *point), pixel(&baseline, *point));
            }
        });
    }

    #[test]
    fn unfocused_fade_preserves_linear_brightness_at_each_quarter() {
        scene(2, |compositor, output| {
            let directory = tempfile::tempdir().unwrap();
            std::fs::create_dir(directory.path().join("global")).unwrap();
            std::fs::write(
                directory.path().join("global/context.toml"),
                "app_id = '*'\n[buttons]\n[dim]\nstrength = 0.2\nfade_ms = 200\n",
            )
            .unwrap();
            compositor.reload_contexts(tehuti::contexts::try_load(directory.path()));
            tap(compositor);
            tap(compositor);
            let points = window_points(compositor);
            let mut capture = Capture::new();
            capture.expect(compositor, output, points[0], [200, 100, 50, 255]);
            for expected in [
                [160, 80, 40, 255],
                [120, 60, 30, 255],
                [80, 40, 20, 255],
                [40, 20, 10, 255],
            ] {
                tick(compositor, 50);
                capture.expect(compositor, output, points[0], expected);
                capture.expect(compositor, output, points[1], [200, 100, 50, 255]);
            }
        });
    }

    #[test]
    fn one_visible_window_including_fullscreen_stays_bright() {
        scene(2, |compositor, output| {
            tick(compositor, 150);
            let points = window_points(compositor);
            assert_colour(
                pixel(&Capture::new().pixels(compositor, output), points[0]),
                [134, 67, 34, 255],
            );
        });
        scene(1, |compositor, output| {
            let mut capture = Capture::new();
            tap(compositor);
            tap(compositor);
            tick(compositor, 150);
            let point = window_points(compositor)[0];
            capture.expect(compositor, output, point, [200, 100, 50, 255]);
            compositor.set_contexts(vec![
                tehuti_protocol::parse_context(
                    "app_id = '*'\n[buttons]\nX = { layout = 'toggle-fullscreen' }",
                )
                .unwrap(),
            ]);
            for state in [ButtonState::Pressed, ButtonState::Released] {
                compositor.handle(&Event::Button {
                    name: ButtonName::West,
                    state,
                });
            }
            tick(compositor, 150);
            assert!(
                compositor
                    .layout_snapshot()
                    .outputs
                    .iter()
                    .flat_map(|snapshot_output| &snapshot_output.workspaces)
                    .flat_map(|workspace| &workspace.columns)
                    .flat_map(|column| &column.tiles)
                    .any(|tile| tile.mode == tehuti_core::layout::TileMode::Fullscreen)
            );
            assert!(compositor.focus_outline(output).is_empty());
            let fullscreen_point = window_points(compositor)[0];
            capture.expect(compositor, output, fullscreen_point, [200, 100, 50, 255]);
        });
    }

    #[test]
    fn toml_strength_hot_reloads_and_context_override_can_disable_dimming() {
        scene(2, |compositor, output| {
            let directory = tempfile::tempdir().unwrap();
            std::fs::create_dir(directory.path().join("global")).unwrap();
            let path = directory.path().join("global/context.toml");
            std::fs::write(&path, "app_id = '*'\n[buttons]\n[dim]\nstrength = 0.5\n").unwrap();
            compositor.reload_contexts(tehuti::contexts::try_load(directory.path()));
            tick(compositor, 150);
            let points = window_points(compositor);
            let mut capture = Capture::new();
            capture.expect(compositor, output, points[0], [100, 50, 25, 255]);
            std::fs::write(&path, "app_id = '*'\n[buttons]\n[dim]\nstrength = 0.8\n").unwrap();
            compositor.reload_contexts(tehuti::contexts::try_load(directory.path()));
            capture.expect(compositor, output, points[0], [160, 80, 40, 255]);
            std::fs::write(
                &path,
                "app_id = '*'\n[buttons]\n[dim]\nstrength = 0.8\nfade_ms = 200\n",
            )
            .unwrap();
            compositor.reload_contexts(tehuti::contexts::try_load(directory.path()));
            tap(compositor);
            tap(compositor);
            tick(compositor, 100);
            capture.expect(compositor, output, points[0], [180, 90, 45, 255]);
            tick(compositor, 100);
            capture.expect(compositor, output, points[0], [160, 80, 40, 255]);
            std::fs::create_dir(directory.path().join("app")).unwrap();
            std::fs::write(
                directory.path().join("app/context.toml"),
                "app_id = 'org.example.Window1'\n[buttons]\n[dim]\nenabled = false\n",
            )
            .unwrap();
            compositor.reload_contexts(tehuti::contexts::try_load(directory.path()));
            tick(compositor, 150);
            for point in &points {
                capture.expect(compositor, output, *point, [200, 100, 50, 255]);
            }
            std::fs::remove_file(directory.path().join("app/context.toml")).unwrap();
            std::fs::write(
                &path,
                "app_id = '*'\n[buttons]\n[dim]\nenabled = false\nstrength = 0.8\n",
            )
            .unwrap();
            compositor.reload_contexts(tehuti::contexts::try_load(directory.path()));
            capture.expect(compositor, output, points[0], [200, 100, 50, 255]);
            std::fs::write(
                directory.path().join("app/context.toml"),
                "app_id = 'org.example.Window1'\n[buttons]\n[dim]\nenabled = true\n",
            )
            .unwrap();
            compositor.reload_contexts(tehuti::contexts::try_load(directory.path()));
            capture.expect(compositor, output, points[0], [160, 80, 40, 255]);
        });
    }

    #[test]
    fn stack_mode_moves_focused_window_into_left_stack_with_stick_or_dpad() {
        use tehuti_core::dispatch::Sticks;
        scene(2, |compositor, _| {
            let columns = |shown: &Compositor| shown.layout_snapshot().outputs[0].workspaces[0].columns.len();
            assert_eq!(columns(compositor), 2, "two windows start in two columns");
            compositor.say(tehuti_protocol::Text::new("stack".into()).expect("valid phrase"));
            assert!(
                compositor
                    .adjuster()
                    .is_some_and(tehuti_core::adjuster::Gauge::is_stack),
                "saying stack enters stack mode"
            );
            compositor.sample_sticks(Sticks {
                left: (-800, 0),
                right: (0, 0),
            });
            assert_eq!(
                columns(compositor),
                1,
                "left stick left merges into the left column"
            );
            assert_eq!(
                compositor.layout_snapshot().outputs[0].workspaces[0].columns[0]
                    .tiles
                    .len(),
                2,
                "both windows now share one column"
            );
            compositor.sample_sticks(Sticks::default());
            compositor.handle(&Event::Button {
                name: ButtonName::DpadLeft,
                state: ButtonState::Pressed,
            });
            assert_eq!(columns(compositor), 2, "dpad left expels a stacked window");
            compositor.sample_sticks(Sticks {
                left: (0, 0),
                right: (-800, 0),
            });
            assert_eq!(
                columns(compositor),
                1,
                "right stick left pulls the right neighbour into the focused column"
            );
            compositor.handle(&Event::Button {
                name: ButtonName::South,
                state: ButtonState::Pressed,
            });
            assert!(compositor.adjuster().is_none(), "confirm exits stack mode");
        });
    }
}
