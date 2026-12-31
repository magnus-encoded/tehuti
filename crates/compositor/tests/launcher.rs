#[cfg(test)]
mod tests {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        destinations::{Destination, Paths, Route, Source, Step, Target},
        state::Compositor,
    };
    use tehuti_core::unit_verbs::DestinationKind;
    use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn launcher_artwork_keeps_icons_with_ranked_routes_at_both_screen_sizes()
    -> Result<(), Box<dyn core::error::Error>> {
        const PROBE: &str = "TEHUTI_LAUNCHER_ICON_PROBE";
        if std::env::var_os(PROBE).is_none() {
            for size in ["1024x600", "1920x1080"] {
                let status = std::process::Command::new(std::env::current_exe()?)
                    .args([
                        "--exact",
                        "tests::launcher_artwork_keeps_icons_with_ranked_routes_at_both_screen_sizes",
                        "--nocapture",
                    ])
                    .env(PROBE, "1")
                    .env("TEHUTI_TEST_SIZE", size)
                    .status()?;
                assert!(status.success(), "icon artwork failed at {size}");
            }
            return Ok(());
        }
        let root = tempfile::tempdir()?;
        icon_destinations(root.path())?;
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        tehuti::driver::headless_output(&display.handle(), &mut compositor)?;
        compositor.configure_destinations(Paths {
            config: root.path().into(),
            projects: root.path().join("projects"),
            data: Vec::new(),
        });
        let mut driver = tehuti::driver::Driver::bind(root.path(), tehuti::backend::Backend::Nested)?;
        for query in ["open Browser Zulu", "open Browser Alpha"] {
            let _scene = driver.execute(
                &mut compositor,
                tehuti::driver::Request::Say { text: query.into() },
            )?;
            let path = root.path().join("shot.png");
            // Icons decode off the render thread, so poll until they land.
            let mut attempts = 0_u32;
            loop {
                let _shot = driver.execute(
                    &mut compositor,
                    tehuti::driver::Request::Shot { path: path.clone() },
                )?;
                let pixels = image::open(&path)?.to_rgba8();
                attempts = attempts.saturating_add(1);
                match assert_ranked_icons(&pixels, query) {
                    Ok(()) => break,
                    Err(_) if attempts < 100 => std::thread::sleep(core::time::Duration::from_millis(50)),
                    Err(error) => return Err(error),
                }
            }
            if let Ok(copy) = std::env::var("TEHUTI_SHOT_COPY") {
                let _bytes = std::fs::copy(
                    &path,
                    format!("{copy}-{}.png", std::env::var("TEHUTI_TEST_SIZE")?),
                )?;
            }
        }
        Ok(())
    }

    fn assert_ranked_icons(
        pixels: &image::RgbaImage,
        query: &str,
    ) -> Result<(), Box<dyn core::error::Error>> {
        let red_top = pixels
            .enumerate_pixels()
            .filter(|(_, _, pixel)| pixel.0 == [255, 0, 0, 255])
            .map(|(_, y, _)| y)
            .min()
            .ok_or("red icon absent")?;
        let blue_top = pixels
            .enumerate_pixels()
            .filter(|(_, _, pixel)| pixel.0 == [0, 0, 255, 255])
            .map(|(_, y, _)| y)
            .min()
            .ok_or("blue icon absent")?;
        if !pixels.pixels().any(|pixel| pixel.0 == [0, 200, 0, 255]) {
            return Err("svg icon absent".into());
        }
        assert_eq!(
            blue_top < red_top,
            query == "open Browser Zulu",
            "icons must follow ranked routes"
        );
        Ok(())
    }

    fn icon_destinations(root: &std::path::Path) -> Result<(), Box<dyn core::error::Error>> {
        let red = root.join("red.png");
        let blue = root.join("blue.png");
        image::RgbaImage::from_pixel(48, 48, image::Rgba([255, 0, 0, 255])).save(&red)?;
        image::RgbaImage::from_pixel(48, 24, image::Rgba([0, 0, 255, 255])).save(&blue)?;
        let green = root.join("green.svg");
        std::fs::write(
            &green,
            "<svg xmlns='http://www.w3.org/2000/svg' width='64' height='64'><circle cx='32' cy='32' r='30' fill='#00c800'/></svg>",
        )?;
        std::fs::write(
            root.join("destinations.toml"),
            format!(
                r#"
[[destinations]]
name = "Browser Alpha"
routes = [{{steps = [{{icon = '{}', target = {{kind = 'action', value = {{type = 'notice', text = 'Alpha'}}}}}}]}}]
[[destinations]]
name = "Browser Zulu"
routes = [{{steps = [{{icon = '{}', target = {{kind = 'action', value = {{type = 'notice', text = 'Zulu'}}}}}}]}}]
[[destinations]]
name = "Browser Vector"
routes = [{{steps = [{{icon = '{}', target = {{kind = 'action', value = {{type = 'notice', text = 'Vector'}}}}}}]}}]
[[destinations]]
name = "Browser missing icon"
routes = [{{steps = [{{icon = 'missing-icon-for-547', target = {{kind = 'action', value = {{type = 'notice', text = 'Missing'}}}}}}]}}]
"#,
                red.display(),
                blue.display(),
                green.display()
            ),
        )?;
        Ok(())
    }

    #[test]
    fn desktop_and_executable_routes_offer_one_application() {
        use tehuti::destinations::{Destination, Route, Source, Step, Target};
        let entry = |target, source| Destination {
            name: "kitty".into(),
            extra_names: Vec::new(),
            routes: vec![Route {
                context: None,
                steps: vec![Step {
                    icon: "terminal".into(),
                    target,
                }],
            }],
            source,
            settings: false,
        };
        let entries = [
            entry(Target::Application("kitty".into()), Source::Custom),
            entry(Target::Desktop("kitty.desktop".into()), Source::Desktop),
        ];
        let (rows, routes) = tehuti::launcher::destinations(
            &entries,
            tehuti_core::unit_verbs::DestinationKind::Application,
            None,
        );
        let mut duplicate = entries[1].clone();
        duplicate.routes.push(duplicate.routes[0].clone());
        let (desktop_rows, _) = tehuti::launcher::destinations(
            &[duplicate],
            tehuti_core::unit_verbs::DestinationKind::Application,
            None,
        );
        assert_eq!(desktop_rows.len(), 1);
        assert_eq!(rows.len(), 1);
        assert_eq!(routes[0].steps[0].target, Target::Desktop("kitty.desktop".into()));
    }

    fn step(icon: &str, target: Target) -> Step {
        Step {
            icon: icon.into(),
            target,
        }
    }

    fn entry(name: &str, source: Source, steps: Vec<Step>) -> Destination {
        Destination {
            name: name.into(),
            extra_names: Vec::new(),
            routes: vec![Route { context: None, steps }],
            source,
            settings: false,
        }
    }

    fn row_texts(entries: &[Destination]) -> Vec<String> {
        let (rows, _) = tehuti::launcher::destinations(entries, DestinationKind::Application, None);
        rows.into_iter().map(|row| row.route).collect()
    }

    #[test]
    fn a_launcher_row_never_shows_an_icon_name() {
        let generic = "application-x-executable";
        let entries = [
            entry("Editor", Source::Window, vec![step(generic, Target::Window(42))]),
            entry(
                "Editor",
                Source::Desktop,
                vec![step(
                    "accessories-editor",
                    Target::Desktop("org.example.Editor.desktop".into()),
                )],
            ),
            entry(
                "Atlas",
                Source::Desktop,
                vec![step(generic, Target::Desktop("org.example.Atlas.desktop".into()))],
            ),
            entry(
                "Reading",
                Source::Custom,
                vec![
                    step("user-desktop", Target::Workspace(2)),
                    step("book", Target::Url("https://example.org/library".into())),
                ],
            ),
        ];
        assert_eq!(
            row_texts(&entries),
            [
                "open window",
                "start org.example.Editor",
                "start org.example.Atlas",
                "workspace → https://example.org/library",
            ]
        );
    }

    #[test]
    fn an_open_window_and_its_application_read_differently() {
        let texts = row_texts(&[
            entry("Editor", Source::Window, vec![step("editor", Target::Window(42))]),
            entry(
                "Editor",
                Source::Desktop,
                vec![step("editor", Target::Desktop("editor.desktop".into()))],
            ),
        ]);
        assert_eq!(texts, ["open window", "start editor"]);
    }

    #[test]
    fn guide_item_names_rank_their_destination_first() {
        let root = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.configure_destinations(Paths {
            config: root.path().into(),
            projects: root.path().join("projects"),
            data: Vec::new(),
        });
        let menu = tehuti_core::menu::Menu::default().text();
        assert!(menu.lines().all(|line| line.chars().count() <= 40));
        for (verb, name) in [
            ("open", "LOG OUT"),
            ("open", "RESTART TEHUTI"),
            ("open", "SWITCH TO PLASMA"),
            ("open", "TASK MONITOR"),
            ("åpne", "SETTINGS"),
        ] {
            assert_eq!(
                menu.lines()
                    .filter(|line| line.trim_start_matches(['>', ' ']) == name)
                    .count(),
                1
            );
            compositor.handle(&Event::Speech {
                text: Text::new(format!("{verb} {name}")).unwrap(),
            });
            assert_eq!(
                compositor.choice_list().unwrap().candidates()[0].candidate.name,
                name
            );
        }
        compositor.say(Text::new("open SETTINGS".into()).unwrap());
        assert!(compositor.settings().open);
    }

    #[test]
    fn a_menu_destination_keeps_power_commands_behind_confirmation() {
        let root = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.configure_destinations(Paths {
            config: root.path().into(),
            projects: root.path().join("projects"),
            data: Vec::new(),
        });
        compositor.say(Text::new("open RESTART TEHUTI".into()).unwrap());
        for expected in [false, false, true] {
            for state in [ButtonState::Pressed, ButtonState::Released] {
                compositor.handle(&Event::Button {
                    name: ButtonName::South,
                    state,
                });
            }
            assert_eq!(compositor.restart_requested(), expected);
        }
    }

    #[test]
    fn spoken_unit_shows_a_route_and_confirm_carries_it_out() -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        std::fs::write(
            root.path().join("destinations.toml"),
            r#"
[[destinations]]
name = "Library"
[[destinations.routes]]
steps = [{ icon = "book", target = { kind = "action", value = { type = "notice", text = "Route reached" } } }]
"#,
        )?;
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.configure_destinations(Paths {
            config: root.path().into(),
            projects: root.path().join("projects"),
            data: Vec::new(),
        });
        compositor.handle(&Event::Speech {
            text: Text::new("open library".into())?,
        });
        let list = compositor.choice_list().ok_or("launcher missing")?;
        assert_eq!(
            list.candidates().first().map(|row| row.candidate.name.as_str()),
            Some("Library")
        );
        assert_eq!(
            list.candidates()
                .first()
                .and_then(|row| row.candidate.meta.as_deref()),
            Some("Library")
        );
        compositor.handle(&Event::Button {
            name: ButtonName::South,
            state: ButtonState::Pressed,
        });
        assert_eq!(compositor.visible_notice_text().as_deref(), Some("Route reached"));
        Ok(())
    }

    #[test]
    fn an_empty_session_starts_on_the_invitation_and_cancel_brings_it_back()
    -> Result<(), Box<dyn core::error::Error>> {
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.enable_invitation();
        compositor.advance_time();
        let title = |shown: &Compositor| {
            shown
                .choice_list()
                .filter(|list| list.is_open())
                .map(|list| list.slots().title.clone())
        };
        assert_eq!(title(&compositor).as_deref(), Some("No controller connected"));
        compositor.handle(&Event::Button {
            name: ButtonName::East,
            state: ButtonState::Pressed,
        });
        compositor.handle(&Event::Button {
            name: ButtonName::East,
            state: ButtonState::Released,
        });
        compositor.handle(&Event::Tick {
            elapsed: core::time::Duration::from_millis(16),
        });
        assert_eq!(title(&compositor).as_deref(), Some("No controller connected"));
        Ok(())
    }

    #[test]
    fn volume_on_the_empty_session_opens_the_gauge_instead_of_the_invitation()
    -> Result<(), Box<dyn core::error::Error>> {
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.set_volume_backend(tehuti::volume::Backend::with_command(|_| {
            Ok("Volume: 0.50\n".into())
        })?);
        compositor.enable_invitation();
        compositor.advance_time();
        assert!(
            compositor.choice_list().is_some(),
            "the invitation starts the session"
        );
        compositor.say(Text::new("volume".into())?);
        let deadline = std::time::Instant::now() + core::time::Duration::from_secs(2);
        while compositor.adjuster().is_none() && std::time::Instant::now() < deadline {
            compositor.handle(&Event::Tick {
                elapsed: core::time::Duration::from_millis(16),
            });
            std::thread::yield_now();
        }
        assert_eq!(
            compositor.adjuster().map(tehuti_core::adjuster::Gauge::value),
            Some(50)
        );
        assert!(
            compositor.choice_list().is_none_or(|list| !list.is_open()),
            "the invitation stays away while the gauge is open"
        );
        Ok(())
    }

    #[test]
    fn an_open_instance_outranks_launching_another() {
        use tehuti::destinations::{Destination, Route, Source, Step, Target};
        let route = |target| Route {
            context: None,
            steps: vec![Step {
                icon: "terminal".into(),
                target,
            }],
        };
        let entries = [
            Destination {
                name: "kitty".into(),
                extra_names: Vec::new(),
                routes: vec![route(Target::Desktop("kitty.desktop".into()))],
                source: Source::Desktop,
                settings: false,
            },
            Destination {
                name: "~: fish".into(),
                extra_names: vec!["Terminal".into(), "kitty".into()],
                routes: vec![route(Target::Window(3))],
                source: Source::Window,
                settings: false,
            },
        ];
        let (rows, routes) = tehuti::launcher::destinations(
            &entries,
            tehuti_core::unit_verbs::DestinationKind::Application,
            None,
        );
        let mut launcher = tehuti_core::launcher::Launcher::new("kitty", rows, None);
        let picked = launcher.confirm().and_then(|index| routes.get(index));
        assert_eq!(
            picked.map(|chosen| &chosen.steps[0].target),
            Some(&Target::Window(3))
        );
    }
}

#[cfg(test)]
mod hardware_keyboard {
    use smithay::{input::keyboard::Keycode, reexports::wayland_server::Display};
    use tehuti::{destinations::Paths, state::Compositor};
    use tehuti_protocol::Text;

    const KEY_ESC: u32 = 1;
    const KEY_BACKSPACE: u32 = 14;
    const KEY_ENTER: u32 = 28;
    const KEY_K: u32 = 37;
    const KEY_I: u32 = 23;
    const KEY_T: u32 = 20;
    const KEY_O: u32 = 24;
    const KEY_UP: u32 = 103;
    const KEY_DOWN: u32 = 108;

    fn tap(compositor: &mut Compositor, code: u32) {
        for pressed in [true, false] {
            compositor.host_key(Keycode::new(code.saturating_add(8)), pressed);
        }
    }

    fn session(
        root: &std::path::Path,
    ) -> Result<(Display<Compositor>, Compositor), Box<dyn core::error::Error>> {
        std::fs::write(
            root.join("destinations.toml"),
            r#"
[[destinations]]
name = "Kitty"
[[destinations.routes]]
steps = [{ icon = "terminal", target = { kind = "action", value = { type = "notice", text = "Kitty opened" } } }]
[[destinations]]
name = "Orbit"
[[destinations.routes]]
steps = [{ icon = "globe", target = { kind = "action", value = { type = "notice", text = "Orbit opened" } } }]
"#,
        )?;
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.configure_destinations(Paths {
            config: root.into(),
            projects: root.join("projects"),
            data: Vec::new(),
        });
        // A pad is connected by default; speech opens the launcher on an unrelated query.
        compositor.say(Text::new("open zzz".into())?);
        Ok((display, compositor))
    }

    fn first_row(compositor: &Compositor) -> Option<String> {
        compositor
            .choice_list()
            .filter(|list| list.is_open())
            .and_then(|list| list.candidates().first().map(|row| row.candidate.name.clone()))
    }

    #[test]
    fn typing_kit_and_enter_launches_kitty_with_a_pad_connected() -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        let (_display, mut compositor) = session(root.path())?;
        assert!(
            compositor
                .choice_list()
                .is_some_and(tehuti_core::choice_list::List::is_open),
            "open after speech"
        );
        for code in [KEY_BACKSPACE, KEY_BACKSPACE, KEY_BACKSPACE] {
            tap(&mut compositor, code);
        }
        assert!(
            compositor
                .choice_list()
                .is_some_and(tehuti_core::choice_list::List::is_open),
            "open after erase"
        );
        for code in [KEY_K, KEY_I, KEY_T] {
            tap(&mut compositor, code);
        }
        assert_eq!(first_row(&compositor).as_deref(), Some("Kitty"));
        let footer = compositor.choice_list().map(|list| list.footer().to_owned());
        assert_eq!(footer.as_deref(), Some("Enter to open"));
        tap(&mut compositor, KEY_ENTER);
        assert_eq!(compositor.visible_notice_text().as_deref(), Some("Kitty opened"));
        Ok(())
    }

    #[test]
    fn releasing_host_keys_releases_a_held_meta_guide() -> Result<(), Box<dyn core::error::Error>> {
        const KEY_LEFTMETA: u32 = 125;
        let root = tempfile::tempdir()?;
        let (_display, mut compositor) = session(root.path())?;
        compositor.host_key(Keycode::new(KEY_LEFTMETA + 8), true);
        compositor.release_host_keys();
        // A Start held alone must not read as the Guide+Start escape chord.
        compositor.handle(&tehuti_protocol::Event::Button {
            name: tehuti_protocol::ButtonName::Start,
            state: tehuti_protocol::ButtonState::Pressed,
        });
        compositor.handle(&tehuti_protocol::Event::Tick {
            elapsed: core::time::Duration::from_secs(4),
        });
        assert!(
            !compositor.quit_requested(),
            "a device removal must not leave Guide held"
        );
        Ok(())
    }

    #[test]
    fn meta_space_opens_the_launcher_and_typing_then_filters() -> Result<(), Box<dyn core::error::Error>> {
        const KEY_LEFTMETA: u32 = 125;
        const KEY_SPACE: u32 = 57;
        let root = tempfile::tempdir()?;
        let (_display, mut compositor) = session(root.path())?;
        tap(&mut compositor, KEY_ESC);
        assert_eq!(first_row(&compositor), None, "closed before the chord");
        compositor.host_key(Keycode::new(KEY_LEFTMETA + 8), true);
        tap(&mut compositor, KEY_SPACE);
        compositor.host_key(Keycode::new(KEY_LEFTMETA + 8), false);
        assert!(
            compositor
                .choice_list()
                .is_some_and(tehuti_core::choice_list::List::is_open),
            "Meta+Space shows the launcher"
        );
        for code in [KEY_K, KEY_I, KEY_T] {
            tap(&mut compositor, code);
        }
        assert_eq!(first_row(&compositor).as_deref(), Some("Kitty"));
        Ok(())
    }

    #[test]
    fn backspace_widens_the_filter_and_escape_closes_the_launcher() -> Result<(), Box<dyn core::error::Error>>
    {
        let root = tempfile::tempdir()?;
        let (_display, mut compositor) = session(root.path())?;
        for code in [KEY_BACKSPACE, KEY_BACKSPACE, KEY_BACKSPACE, KEY_O] {
            tap(&mut compositor, code);
        }
        assert_eq!(first_row(&compositor).as_deref(), Some("Orbit"));
        tap(&mut compositor, KEY_ESC);
        assert_eq!(first_row(&compositor), None);
        assert_eq!(compositor.visible_notice_text(), None);
        Ok(())
    }

    #[test]
    fn down_arrow_moves_the_selection_and_enter_opens_the_third_hit()
    -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        let (_display, mut compositor) = session_with_three(root.path())?;
        for code in [KEY_BACKSPACE, KEY_BACKSPACE, KEY_BACKSPACE, KEY_O] {
            tap(&mut compositor, code);
        }
        for code in [KEY_DOWN, KEY_DOWN, KEY_UP, KEY_DOWN, KEY_ENTER] {
            tap(&mut compositor, code);
        }
        assert_eq!(compositor.visible_notice_text().as_deref(), Some("Orchid opened"));
        Ok(())
    }

    fn session_with_three(
        root: &std::path::Path,
    ) -> Result<(Display<Compositor>, Compositor), Box<dyn core::error::Error>> {
        let text = ["Orbit", "Orchard", "Orchid"]
            .into_iter()
            .map(|name| {
                format!(
                    "[[destinations]]\nname = \"{name}\"\n[[destinations.routes]]\nsteps = [{{ icon = \"globe\", target = {{ kind = \"action\", value = {{ type = \"notice\", text = \"{name} opened\" }} }} }}]\n"
                )
            })
            .collect::<Vec<_>>()
            .concat();
        std::fs::write(root.join("destinations.toml"), text)?;
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.configure_destinations(Paths {
            config: root.into(),
            projects: root.join("projects"),
            data: Vec::new(),
        });
        compositor.say(Text::new("open zzz".into())?);
        Ok((display, compositor))
    }

    /// Four desktop entries as an Xfce session lists them; typing "Termin" must put Terminal Emulator first.
    /// Renders the list to the path in `TEHUTI_SHOT_COPY` when it is set.
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "four desktop entries and an optional render"
    )]
    fn typing_termin_ranks_terminal_emulator_first_and_settings_last()
    -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        let applications = root.path().join("data/applications");
        std::fs::create_dir_all(&applications)?;
        for (file, name, generic, extra) in [
            (
                "default.desktop",
                "Default Applications",
                "Preferred Applications",
                "Keywords=terminal;\nCategories=Settings;\n",
            ),
            (
                "emulator.desktop",
                "Terminal Emulator",
                "Terminal",
                "Categories=System;\n",
            ),
            (
                "xterm.desktop",
                "Xfce Terminal",
                "Terminal Emulator",
                "Categories=System;\n",
            ),
            (
                "xterm-settings.desktop",
                "Xfce Terminal settings",
                "Terminal Emulator",
                "Categories=Settings;\n",
            ),
        ] {
            std::fs::write(
                applications.join(file),
                format!(
                    "[Desktop Entry]\nType=Application\nName={name}\nGenericName={generic}\nExec=true\n{extra}"
                ),
            )?;
        }
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.configure_destinations(Paths {
            config: root.path().into(),
            projects: root.path().join("projects"),
            data: vec![root.path().join("data")],
        });
        if std::env::var("TEHUTI_SHOT_COPY").is_ok() {
            tehuti::driver::headless_output(&display.handle(), &mut compositor)?;
        }
        compositor.say(Text::new("open zzz".into())?);
        for code in [
            KEY_BACKSPACE,
            KEY_BACKSPACE,
            KEY_BACKSPACE,
            20,
            18,
            19,
            50,
            23,
            49,
        ] {
            tap(&mut compositor, code);
        }
        let names: Vec<_> = compositor.choice_list().map_or_default(|list| {
            list.candidates()
                .iter()
                .map(|row| row.candidate.name.clone())
                .collect()
        });
        assert_eq!(
            names,
            [
                "Terminal Emulator",
                "Xfce Terminal",
                "Xfce Terminal settings",
                "Default Applications"
            ]
        );
        if let Ok(copy) = std::env::var("TEHUTI_SHOT_COPY") {
            let mut driver = tehuti::driver::Driver::bind(root.path(), tehuti::backend::Backend::Nested)?;
            let _scene = driver.execute(
                &mut compositor,
                tehuti::driver::Request::Shot { path: copy.into() },
            )?;
        }
        Ok(())
    }

    /// Renders the filtered list to the path in `TEHUTI_SHOT_COPY`; a no-op otherwise.
    #[test]
    fn typed_filter_renders_for_review() -> Result<(), Box<dyn core::error::Error>> {
        let Ok(copy) = std::env::var("TEHUTI_SHOT_COPY") else {
            return Ok(());
        };
        let root = tempfile::tempdir()?;
        let (display, mut compositor) = session(root.path())?;
        tehuti::driver::headless_output(&display.handle(), &mut compositor)?;
        let mut driver = tehuti::driver::Driver::bind(root.path(), tehuti::backend::Backend::Nested)?;
        for code in [KEY_BACKSPACE, KEY_BACKSPACE, KEY_BACKSPACE] {
            tap(&mut compositor, code);
        }
        let _scene = driver.execute(
            &mut compositor,
            tehuti::driver::Request::Shot {
                path: format!("{copy}.before.png").into(),
            },
        )?;
        for code in [KEY_K, KEY_I] {
            tap(&mut compositor, code);
        }
        let _filtered = driver.execute(
            &mut compositor,
            tehuti::driver::Request::Shot { path: copy.into() },
        )?;
        Ok(())
    }
}
