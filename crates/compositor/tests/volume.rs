#[cfg(test)]
mod tests {
    use core::time::Duration;
    use std::sync::mpsc;
    use tehuti::volume::{Backend, Reply, Request};

    #[test]
    fn volume_worker_reads_current_value_and_applies_absolute_percentages() {
        let (sent, received) = mpsc::channel();
        let backend = Backend::with_command(move |args| {
            sent.send(args.to_vec()).map_err(|error| error.to_string())?;
            Ok("Volume: 0.42 [MUTED]\n".into())
        })
        .unwrap();
        backend.request(Request::Read).unwrap();
        assert_eq!(
            received.recv_timeout(Duration::from_secs(2)).unwrap(),
            ["get-volume", "@DEFAULT_AUDIO_SINK@"]
        );
        backend.request(Request::Set(47)).unwrap();
        assert_eq!(
            received.recv_timeout(Duration::from_secs(2)).unwrap(),
            ["set-volume", "@DEFAULT_AUDIO_SINK@", "47%"]
        );
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_secs(2))
            .unwrap();
        let mut replies = Vec::new();
        while replies.len() < 2 && std::time::Instant::now() < deadline {
            replies.extend(backend.poll());
            std::thread::yield_now();
        }
        assert_eq!(replies, [Reply::Read(Ok(42)), Reply::Set(Ok(()))]);
    }

    #[test]
    fn audio_errors_are_reported_without_stopping_the_worker() {
        let backend = Backend::with_command(|_| Err("unavailable".into())).unwrap();
        backend.request(Request::Read).unwrap();
        backend.request(Request::Set(30)).unwrap();
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_secs(2))
            .unwrap();
        let mut replies = Vec::new();
        while replies.len() < 2 && std::time::Instant::now() < deadline {
            replies.extend(backend.poll());
            std::thread::yield_now();
        }
        assert_eq!(
            replies,
            [
                Reply::Read(Err("unavailable".into())),
                Reply::Set(Err("unavailable".into()))
            ]
        );
    }
    #[test]
    fn spoken_volume_previews_through_the_audio_adapter_and_draws_a_gauge() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{adjuster::raster, state::Compositor};
        use tehuti_core::dispatch::Sticks;
        use tehuti_protocol::{ButtonName, ButtonState, Event, Text};
        let (sent, received) = mpsc::channel();
        let backend = Backend::with_command(move |args| {
            sent.send(args.to_vec()).map_err(|error| error.to_string())?;
            Ok("Volume: 0.40".into())
        })
        .unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_volume_backend(backend);
        compositor.handle(&Event::Speech {
            text: Text::new("volume".into()).unwrap(),
        });
        assert_eq!(
            received.recv_timeout(Duration::from_secs(2)).unwrap()[0],
            "get-volume"
        );
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_secs(2))
            .unwrap();
        while compositor.adjuster().is_none() && std::time::Instant::now() < deadline {
            compositor.handle(&Event::Tick {
                elapsed: Duration::ZERO,
            });
            std::thread::yield_now();
        }
        let before = raster(compositor.adjuster().unwrap()).unwrap();
        compositor.sample_sticks(Sticks {
            left: (0, -1000),
            right: (0, 0),
        });
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(100),
        });
        assert_eq!(compositor.adjuster().unwrap().value(), 45);
        let after = raster(compositor.adjuster().unwrap()).unwrap();
        assert_ne!(before, after);
        assert_eq!(after.len(), 280 * 224 * 4);
        assert_eq!(received.recv_timeout(Duration::from_secs(2)).unwrap()[2], "45%");
        compositor.handle(&Event::Button {
            name: ButtonName::East,
            state: ButtonState::Pressed,
        });
        assert!(compositor.adjuster().is_none());
        assert_eq!(received.recv_timeout(Duration::from_secs(2)).unwrap()[2], "40%");
    }

    const SAMPLE_STATUS: &str = "\
PipeWire 'pipewire-0' [1.2.0, user@host, cookie:1]
 └─ Clients:
        31. WirePlumber                         [1.2.0]

Audio
 ├─ Devices:
 │      40. Built-in Audio                      [alsa]
 │
 ├─ Sinks:
 │  *   47. Built-in Speakers                   [vol: 0.50]
 │      51. Headphones                          [vol: 0.80 MUTED]
 │
 ├─ Sources:
 │  *   52. USB Microphone                      [vol: 1.00]
 │
 └─ Streams:

Video
 ├─ Sinks:
 │      99. Virtual Camera
";

    #[test]
    fn parse_sinks_reads_only_audio_sinks_and_their_default_marker() {
        let sinks = tehuti::volume::parse_sinks(SAMPLE_STATUS);
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[0].node_id, 47);
        assert_eq!(sinks[0].name, "Built-in Speakers");
        assert!(sinks[0].default, "starred sink must be marked default");
        assert_eq!(sinks[1].node_id, 51);
        assert_eq!(sinks[1].name, "Headphones");
        assert!(!sinks[1].default, "unstarred sink must not be default");
    }

    struct FakeAudio {
        sink_muted: std::sync::Arc<core::sync::atomic::AtomicBool>,
        mic_muted: std::sync::Arc<core::sync::atomic::AtomicBool>,
        default_sink: std::sync::Arc<core::sync::atomic::AtomicU32>,
        received: mpsc::Receiver<Vec<String>>,
    }

    fn fake_audio_backend() -> (Backend, FakeAudio) {
        use core::sync::atomic::{AtomicBool, AtomicU32};
        use std::sync::Arc;
        let sink_muted = Arc::new(AtomicBool::new(false));
        let mic_muted = Arc::new(AtomicBool::new(false));
        let default_sink = Arc::new(AtomicU32::new(47));
        let sink_flag = Arc::clone(&sink_muted);
        let mic_flag = Arc::clone(&mic_muted);
        let sink_id = Arc::clone(&default_sink);
        let (sent, received) = mpsc::channel();
        let backend = Backend::with_command(move |args| {
            sent.send(args.to_vec()).map_err(|error| error.to_string())?;
            fake_wpctl(args, &sink_flag, &mic_flag, &sink_id)
        })
        .unwrap();
        (
            backend,
            FakeAudio {
                sink_muted,
                mic_muted,
                default_sink,
                received,
            },
        )
    }

    fn fake_wpctl(
        args: &[String],
        sink_flag: &core::sync::atomic::AtomicBool,
        mic_flag: &core::sync::atomic::AtomicBool,
        sink_id: &core::sync::atomic::AtomicU32,
    ) -> Result<String, String> {
        use core::sync::atomic::Ordering;
        let is_source = args.get(1).map(String::as_str) == Some("@DEFAULT_AUDIO_SOURCE@");
        let flag = if is_source { mic_flag } else { sink_flag };
        match args.first().map(String::as_str) {
            Some("set-mute") => {
                match args.get(2).map(String::as_str) {
                    Some("1") => flag.store(true, Ordering::SeqCst),
                    Some("0") => flag.store(false, Ordering::SeqCst),
                    Some("toggle") => {
                        let previous = flag.load(Ordering::SeqCst);
                        flag.store(!previous, Ordering::SeqCst);
                    }
                    _ => return Err("unexpected mode".into()),
                }
                Ok(String::new())
            }
            Some("get-volume") => Ok(if flag.load(Ordering::SeqCst) {
                "Volume: 0.50 [MUTED]\n".into()
            } else {
                "Volume: 0.50\n".into()
            }),
            Some("status") => {
                let current = sink_id.load(Ordering::SeqCst);
                let first = if current == 47 { "*" } else { " " };
                let second = if current == 51 { "*" } else { " " };
                Ok(format!(
                    "Audio\n ├─ Sinks:\n │  {first}  47. Built-in Speakers [vol: 0.50]\n \
                     │  {second}  51. Headphones [vol: 0.80]\n"
                ))
            }
            Some("set-default") => {
                let chosen: u32 = args.get(1).and_then(|value| value.parse().ok()).ok_or("bad id")?;
                sink_id.store(chosen, Ordering::SeqCst);
                Ok(String::new())
            }
            _ => Err("unexpected command".into()),
        }
    }

    fn wait_bar(compositor: &mut tehuti::state::Compositor, expected: &str) {
        use tehuti_protocol::Event;
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_secs(2))
            .unwrap();
        while std::time::Instant::now() < deadline {
            compositor.handle(&Event::Tick {
                elapsed: Duration::ZERO,
            });
            if compositor
                .voice_bar()
                .segments()
                .iter()
                .any(|segment| segment.text == expected)
            {
                return;
            }
            std::thread::yield_now();
        }
        let shown: Vec<_> = compositor
            .voice_bar()
            .segments()
            .into_iter()
            .map(|segment| segment.text)
            .collect();
        panic!("expected {expected:?} on bar, saw {shown:?}");
    }

    fn tap_guide_chord(compositor: &mut tehuti::state::Compositor, button: tehuti_protocol::ButtonName) {
        use tehuti_protocol::{ButtonName, ButtonState, Event};
        for (name, state) in [
            (ButtonName::Guide, ButtonState::Pressed),
            (button, ButtonState::Pressed),
            (button, ButtonState::Released),
            (ButtonName::Guide, ButtonState::Released),
        ] {
            compositor.handle(&Event::Button { name, state });
        }
    }

    #[test]
    fn mute_and_unmute_work_by_voice_and_pad_toggle_on_the_bar() {
        use core::sync::atomic::Ordering;
        use smithay::reexports::wayland_server::Display;
        use tehuti::state::Compositor;
        use tehuti_protocol::{ButtonName, Event, Text};

        let (backend, audio) = fake_audio_backend();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_volume_backend(backend);

        compositor.handle(&Event::Speech {
            text: Text::new("mute".into()).unwrap(),
        });
        wait_bar(&mut compositor, "Mute");
        assert!(
            audio.sink_muted.load(Ordering::SeqCst),
            "voice mute sets sink muted"
        );

        compositor.handle(&Event::Speech {
            text: Text::new("unmute".into()).unwrap(),
        });
        wait_bar(&mut compositor, "Unmute");
        assert!(
            !audio.sink_muted.load(Ordering::SeqCst),
            "voice unmute clears sink muted"
        );

        tap_guide_chord(&mut compositor, ButtonName::West);
        wait_bar(&mut compositor, "Mute");
        assert!(
            audio.sink_muted.load(Ordering::SeqCst),
            "pad chord toggles sink mute"
        );

        let commands: Vec<_> = audio.received.try_iter().collect();
        for expected in [
            ["set-mute", "@DEFAULT_AUDIO_SINK@", "1"],
            ["set-mute", "@DEFAULT_AUDIO_SINK@", "0"],
            ["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"],
        ] {
            assert!(
                commands.iter().any(|command| command == &expected),
                "missing wpctl call {expected:?}: {commands:?}"
            );
        }
    }

    #[test]
    fn microphone_mute_works_by_voice_and_pad_toggle_on_the_bar() {
        use core::sync::atomic::Ordering;
        use smithay::reexports::wayland_server::Display;
        use tehuti::state::Compositor;
        use tehuti_protocol::{ButtonName, Event, Text};

        let (backend, audio) = fake_audio_backend();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_volume_backend(backend);

        compositor.handle(&Event::Speech {
            text: Text::new("microphone mute".into()).unwrap(),
        });
        wait_bar(&mut compositor, "Microphone mute");
        assert!(
            audio.mic_muted.load(Ordering::SeqCst),
            "voice microphone mute sets source muted"
        );

        compositor.handle(&Event::Speech {
            text: Text::new("microphone on".into()).unwrap(),
        });
        wait_bar(&mut compositor, "Microphone on");
        assert!(
            !audio.mic_muted.load(Ordering::SeqCst),
            "voice microphone on clears source muted"
        );

        tap_guide_chord(&mut compositor, ButtonName::North);
        wait_bar(&mut compositor, "Microphone mute");
        assert!(
            audio.mic_muted.load(Ordering::SeqCst),
            "pad chord toggles mic mute"
        );

        let commands: Vec<_> = audio.received.try_iter().collect();
        for expected in [
            ["set-mute", "@DEFAULT_AUDIO_SOURCE@", "1"],
            ["set-mute", "@DEFAULT_AUDIO_SOURCE@", "0"],
            ["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"],
        ] {
            assert!(
                commands.iter().any(|command| command == &expected),
                "missing wpctl call {expected:?}: {commands:?}"
            );
        }
    }

    fn tap(compositor: &mut tehuti::state::Compositor, name: tehuti_protocol::ButtonName) {
        use tehuti_protocol::{ButtonState, Event};
        for state in [ButtonState::Pressed, ButtonState::Released] {
            compositor.handle(&Event::Button { name, state });
        }
    }

    fn wait_output_choice(compositor: &mut tehuti::state::Compositor) {
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_secs(2))
            .unwrap();
        while std::time::Instant::now() < deadline {
            compositor.handle(&tehuti_protocol::Event::Tick {
                elapsed: Duration::ZERO,
            });
            if compositor
                .choice()
                .is_some_and(tehuti_core::choice::Open::is_open)
            {
                return;
            }
            std::thread::yield_now();
        }
        panic!("speaker choice did not open");
    }

    #[test]
    fn unavailable_or_single_outputs_show_a_notice_without_a_choice() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::state::Compositor;
        use tehuti_protocol::{Event, Text};
        for (status, notice) in [
            (Err("offline".to_owned()), "Sound unavailable"),
            (Ok("Audio\n ├─ Sinks:\n".to_owned()), "No audio output"),
            (
                Ok("Audio\n ├─ Sinks:\n │ * 47. Speakers [vol: 0.50]\n".to_owned()),
                "Only one audio output",
            ),
        ] {
            let backend = Backend::with_command(move |args| {
                assert_eq!(args, &["status"]);
                status.clone()
            })
            .unwrap();
            let display = Display::<Compositor>::new().unwrap();
            let mut compositor = Compositor::new(&display.handle()).unwrap();
            compositor.set_volume_backend(backend);
            compositor.handle(&Event::Speech {
                text: Text::new("speaker".into()).unwrap(),
            });
            wait_bar(&mut compositor, notice);
            assert!(compositor.choice().is_none());
        }
    }

    #[test]
    fn output_choice_stays_visible_until_the_backend_applies_the_sink() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::state::Compositor;
        use tehuti_protocol::{ButtonName, Event, Text};
        let (selected, selection) = mpsc::channel();
        let (release, permission) = mpsc::channel();
        let backend = Backend::with_command(move |args| {
            if args.first().map(String::as_str) == Some("set-default") {
                selected.send(args.to_vec()).map_err(|error| error.to_string())?;
                permission
                    .recv_timeout(Duration::from_secs(5))
                    .map_err(|error| error.to_string())?;
                return Ok(String::new());
            }
            Ok(SAMPLE_STATUS.into())
        })
        .unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_volume_backend(backend);
        compositor.handle(&Event::Speech {
            text: Text::new("speaker".into()).unwrap(),
        });
        wait_output_choice(&mut compositor);
        tap(&mut compositor, ButtonName::DpadDown);
        tap(&mut compositor, ButtonName::South);
        assert_eq!(
            selection.recv_timeout(Duration::from_secs(2)).unwrap(),
            ["set-default", "51"]
        );
        assert!(compositor.choice().unwrap().is_open());
        tap(&mut compositor, ButtonName::South);
        release.send(()).unwrap();
        wait_bar(&mut compositor, "Speaker headphones");
        assert!(!compositor.choice().unwrap().is_open());
        assert!(
            selection.try_recv().is_err(),
            "confirm must not repeat a pending switch"
        );
    }

    #[test]
    fn headless_screenshot_shows_two_audio_outputs() -> Result<(), Box<dyn core::error::Error>> {
        use smithay::reexports::wayland_server::Display;
        use tehuti::state::Compositor;
        use tehuti_protocol::{Event, Text};
        let root = tempfile::tempdir()?;
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        let (backend, _audio) = fake_audio_backend();
        compositor.set_volume_backend(backend);
        tehuti::driver::headless_output(&display.handle(), &mut compositor)?;
        let mut driver = tehuti::driver::Driver::bind(root.path(), tehuti::backend::Backend::Nested)?;
        let before = root.path().join("before.png");
        let _before = driver.execute(
            &mut compositor,
            tehuti::driver::Request::Shot { path: before.clone() },
        )?;
        compositor.handle(&Event::Speech {
            text: Text::new("speaker".into())?,
        });
        wait_output_choice(&mut compositor);
        let path = root.path().join("audio-outputs.png");
        let _shot = driver.execute(
            &mut compositor,
            tehuti::driver::Request::Shot { path: path.clone() },
        )?;
        let without = image::open(before)?.to_rgba8();
        let with = image::open(&path)?.to_rgba8();
        assert!(
            without
                .pixels()
                .zip(with.pixels())
                .filter(|(left, right)| left != right)
                .count()
                > 20_000
        );
        if let Ok(directory) = std::env::var("SHOT_DIR") {
            std::fs::create_dir_all(&directory)?;
            let _copied = std::fs::copy(path, std::path::Path::new(&directory).join("audio-outputs.png"))?;
        }
        Ok(())
    }

    #[test]
    fn output_choice_on_pad_and_named_output_by_voice_show_voice_names() {
        use core::sync::atomic::Ordering;
        use smithay::reexports::wayland_server::Display;
        use tehuti::state::Compositor;
        use tehuti_protocol::{ButtonName, Event, Text};

        let (backend, audio) = fake_audio_backend();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_volume_backend(backend);

        tap_guide_chord(&mut compositor, ButtonName::East);
        wait_output_choice(&mut compositor);
        let choice = compositor.choice().unwrap();
        assert_eq!(choice.layout(), tehuti_core::choice::Layout::List);
        assert_eq!(choice.choice().entries()[0].label, "Built-in Speakers");
        assert_eq!(choice.choice().entries()[0].state.as_deref(), Some("Current"));
        assert_eq!(choice.choice().entries()[1].label, "Headphones");
        assert!(
            choice
                .choice()
                .entries()
                .iter()
                .all(|entry| entry.symbol.is_some())
        );
        assert_eq!(audio.default_sink.load(Ordering::SeqCst), 47);
        tap(&mut compositor, ButtonName::East);
        assert!(
            !compositor
                .choice()
                .is_some_and(tehuti_core::choice::Open::is_open)
        );
        assert_eq!(audio.default_sink.load(Ordering::SeqCst), 47);

        compositor.handle(&Event::Speech {
            text: Text::new("speaker".into()).unwrap(),
        });
        wait_output_choice(&mut compositor);
        tap(&mut compositor, ButtonName::DpadDown);
        assert_eq!(compositor.choice().unwrap().selected(), Some(1));
        assert_eq!(audio.default_sink.load(Ordering::SeqCst), 47);
        tap(&mut compositor, ButtonName::South);
        wait_bar(&mut compositor, "Speaker headphones");
        assert_eq!(audio.default_sink.load(Ordering::SeqCst), 51);
        assert!(
            !compositor
                .choice()
                .is_some_and(tehuti_core::choice::Open::is_open)
        );

        compositor.handle(&Event::Speech {
            text: Text::new("speaker built in speakers".into()).unwrap(),
        });
        wait_bar(&mut compositor, "Speaker built in speakers");
        assert_eq!(audio.default_sink.load(Ordering::SeqCst), 47);

        let commands: Vec<_> = audio.received.try_iter().collect();
        assert!(
            commands.iter().any(|command| command == &["set-default", "51"]),
            "pad choice must set default sink 51: {commands:?}"
        );
        assert!(
            commands.iter().any(|command| command == &["set-default", "47"]),
            "voice speaker must set default sink 47: {commands:?}"
        );
    }
}
