//! Real speech children fail without blocking synthetic controller routing.

#[cfg(test)]
mod speech_process {
    use core::time::Duration;
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Instant;

    use tehuti::say::{FIFO_NAME, SayFifo};
    use tehuti::speech::SpeechProcess;
    use tehuti_core::{
        State,
        speech::{SpeechEffect, SpeechInput, SpeechState, speech_step},
        step,
    };
    use tehuti_protocol::{Action, ButtonName, ButtonState, Event, KeyName, Text};

    fn child(source: &str) -> SpeechProcess {
        SpeechProcess::new(vec!["python3".into(), "-u".into(), "-c".into(), source.into()])
    }

    fn hold_bumper(compositor: &mut tehuti::state::Compositor, state: ButtonState) {
        compositor.handle(&Event::Button {
            name: ButtonName::LeftBumper,
            state,
        });
    }

    fn record_take(compositor: &mut tehuti::state::Compositor) {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            compositor.handle(&Event::Button {
                name: ButtonName::Record,
                state,
            });
        }
    }

    #[test]
    fn spoken_take_logs_sidecar_metrics() -> Result<(), Box<dyn core::error::Error>> {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{
            modality_log::{self, Record},
            state::Compositor,
        };
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("modality.jsonl");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        std::fs::write(directory.path().join("switch"), "on")?;
        compositor.load_modality_log(
            tehuti::display_mode_store::Store::new(directory.path().join("switch")),
            path.clone(),
        );
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        let mut process = child(
            r#"import sys,json
print('{"ready":true}',flush=True)
for line in sys.stdin:
 c=json.loads(line)
 if 'stop' in c:
  print(json.dumps({'session':c['stop'],'text':'save','backend':'remote','decode_ms':37}),flush=True)
"#,
        );
        wait_for(&mut process, &SpeechInput::Available);
        compositor.set_speech(process);
        compositor.speech_input(SpeechInput::Available);
        hold_bumper(&mut compositor, ButtonState::Pressed);
        record_take(&mut compositor);
        hold_bumper(&mut compositor, ButtonState::Released);
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(3))
            .ok_or("clock overflow")?;
        loop {
            compositor.handle(&Event::Tick {
                elapsed: Duration::from_millis(20),
            });
            let (lines, _) = modality_log::report::parse(&std::fs::read_to_string(&path)?);
            if let Some(take) = lines.iter().find_map(|line| {
                if let Record::Take { take, .. } = &line.record {
                    Some(take)
                } else {
                    None
                }
            }) {
                assert_eq!(take.held_buttons, vec![ButtonName::LeftBumper]);
                assert_eq!(take.backend, "remote");
                assert_eq!(take.decode_ms, Some(37));
                break;
            }
            assert!(Instant::now() < deadline, "no spoken take recorded");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(compositor.end_modality_log());
        Ok(())
    }

    #[test]
    fn sidecar_decode_metrics_follow_the_transcript_session() {
        let mut process = child(
            "import sys,json,time\nprint('{\"ready\":true}',flush=True)\nc=json.loads(sys.stdin.readline())\nprint(json.dumps({'session':c['start'],'text':'save','backend':'remote','decode_ms':37}),flush=True)\ntime.sleep(60)",
        );
        wait_for(&mut process, &SpeechInput::Available);
        process
            .send_with_prompt(&SpeechEffect::Start { session: 7 }, "")
            .unwrap();
        wait_for(
            &mut process,
            &SpeechInput::Transcript {
                session: 7,
                text: Text::new("save".into()).unwrap(),
            },
        );
        let metrics = process.take_decode(7).unwrap();
        assert_eq!(metrics.backend, "remote");
        assert_eq!(metrics.decode_ms, 37);
        assert!(process.take_decode(8).is_none());
        assert!(process.take_decode(7).is_none());
    }

    #[test]
    fn capture_start_carries_the_context_prompt_to_the_sidecar() {
        let mut process = child(
            "import sys,json,time\nprint('{\"ready\":true}', flush=True)\nc=json.loads(sys.stdin.readline())\nprint(json.dumps({'session':c['start'],'text':c['prompt']}), flush=True)\ntime.sleep(60)",
        );
        wait_for(&mut process, &SpeechInput::Available);
        process
            .send_with_prompt(&SpeechEffect::Start { session: 7 }, "Chat with yell")
            .unwrap();
        wait_for(
            &mut process,
            &SpeechInput::Transcript {
                session: 7,
                text: Text::new("Chat with yell".into()).unwrap(),
            },
        );
    }

    #[test]
    fn stale_typed_speech_fifo_is_replaced_and_accepts_lines() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FIFO_NAME);
        rustix::fs::mkfifoat(rustix::fs::CWD, &path, rustix::fs::Mode::RUSR).unwrap();
        let fifo = SayFifo::create(directory.path()).unwrap();
        let mut writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        writer.write_all(b"ready\n").unwrap();
        assert_eq!(fifo.drain().unwrap(), vec![Text::new("ready".into()).unwrap()]);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn typed_speech_preserves_other_path_types() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FIFO_NAME);
        std::fs::write(&path, b"keep").unwrap();
        assert!(SayFifo::create(directory.path()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(SayFifo::create(directory.path()).is_err());
        assert!(path.is_dir());
        std::fs::remove_dir(&path).unwrap();
        let target = directory.path().join("target");
        rustix::fs::mkfifoat(rustix::fs::CWD, &target, rustix::fs::Mode::RUSR).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(SayFifo::create(directory.path()).is_err());
        assert_eq!(std::fs::read_link(&path).unwrap(), target);
    }

    #[test]
    fn typed_lines_arrive_without_a_speech_session_and_fifo_is_private() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::state::Compositor;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FIFO_NAME);
        let fifo = SayFifo::create(directory.path()).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fifo.drain().unwrap(), Vec::<Text>::new());

        let mut writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        writer.write_all(b"first\nsec").unwrap();
        assert_eq!(fifo.drain().unwrap(), vec![Text::new("first".into()).unwrap()]);
        writer.write_all(b"ond\nnotice\n").unwrap();
        let lines = fifo.drain().unwrap();
        assert_eq!(
            lines,
            vec![
                Text::new("second".into()).unwrap(),
                Text::new("notice".into()).unwrap()
            ]
        );

        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(
                "app_id = 'test'\n[buttons]\n[speech]\nnotice = { notify = 'Ready' }",
            )
            .unwrap(),
        ]);
        compositor.handle(&Event::Focus {
            app_id: Some("test".into()),
            title: String::new(),
        });
        for text in lines {
            compositor.say(text);
        }
        assert_eq!(compositor.visible_notice_text().as_deref(), Some("Ready"));
        drop(writer);
        drop(fifo);
        assert!(!path.exists());
    }

    #[test]
    fn invalid_and_overlong_lines_do_not_discard_the_next_phrase() {
        let directory = tempfile::tempdir().unwrap();
        let fifo = SayFifo::create(directory.path()).unwrap();
        let path = directory.path().join(FIFO_NAME);
        let mut writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        for _ in 0..17 {
            writer.write_all(&[b'x'; 4096]).unwrap();
            assert_eq!(fifo.drain().unwrap(), Vec::<Text>::new());
        }
        writer.write_all(b"\n\xff\n\nready\r\n").unwrap();
        assert_eq!(fifo.drain().unwrap(), vec![Text::new("ready".into()).unwrap()]);
        drop(writer);
        assert_eq!(fifo.drain().unwrap(), Vec::<Text>::new());
        let mut reconnected_writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        reconnected_writer.write_all(b"again\n").unwrap();
        assert_eq!(fifo.drain().unwrap(), vec![Text::new("again".into()).unwrap()]);
    }

    fn wait_for(process: &mut SpeechProcess, expected: &SpeechInput) {
        let deadline = Instant::now().checked_add(Duration::from_secs(3)).unwrap();
        loop {
            if process.poll(Duration::ZERO).contains(expected) {
                return;
            }
            assert!(Instant::now() < deadline, "child did not emit {expected:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn vocabulary_reaches_children_before_capture_and_refreshes_after_restart() {
        let mut process = child(
            r"import sys,json
print(json.dumps({'ready':True}),flush=True)
words=[]
for line in sys.stdin:
 c=json.loads(line)
 if 'vocabulary' in c: words=c['vocabulary']
 if 'start' in c:
  print(json.dumps({'session':c['start'],'text':','.join(words)}),flush=True)
 if 'stop' in c: raise SystemExit(1)
",
        );
        process.set_vocabulary(&["Orchid".into()]).unwrap();
        wait_for(&mut process, &SpeechInput::Available);
        for (session, word) in [(0, "Orchid"), (1, "Atlas"), (2, "Atlas")] {
            if session == 1 {
                process.set_vocabulary(&["Atlas".into()]).unwrap();
            }
            process.send(&SpeechEffect::Start { session }).unwrap();
            wait_for(
                &mut process,
                &SpeechInput::Transcript {
                    session,
                    text: Text::new(word.into()).unwrap(),
                },
            );
            if session == 1 {
                process
                    .send(&SpeechEffect::Stop {
                        session,
                        transcribe: false,
                    })
                    .unwrap();
                wait_for(&mut process, &SpeechInput::Unavailable);
                wait_for(&mut process, &SpeechInput::Available);
            }
        }
        assert!(process.set_vocabulary(&["x".repeat(65536)]).is_err());
    }

    #[test]
    fn context_reload_delivers_the_new_phrases_to_the_sidecar() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{contexts, state::Compositor};
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("words");
        let source = format!(
            r"import sys,json,pathlib
print(json.dumps({{'ready':True}}),flush=True)
for line in sys.stdin:
 c=json.loads(line)
 if 'vocabulary' in c:
  words=[w for w in c['vocabulary'] if w in ['First Signal','Second Signal']]
  pathlib.Path({:?}).write_text(','.join(words))
",
            marker.to_str().unwrap()
        );
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let path = directory.path().join("context.toml");
        std::fs::write(
            &path,
            "app_id = '*'\n[buttons]\n[speech]\n'First Signal' = { key = 'enter' }",
        )
        .unwrap();
        compositor.set_contexts(contexts::load(directory.path()));
        compositor.set_speech(child(&source));
        for expected in ["First Signal", "Second Signal"] {
            if expected == "Second Signal" {
                std::fs::write(
                    &path,
                    "app_id = '*'\n[buttons]\n[speech]\n'Second Signal' = { key = 'enter' }",
                )
                .unwrap();
                compositor.reload_contexts(contexts::try_load(directory.path()));
            }
            let deadline = Instant::now().checked_add(Duration::from_secs(3)).unwrap();
            while std::fs::read_to_string(&marker).unwrap_or_default() != expected {
                compositor.handle(&Event::Tick {
                    elapsed: Duration::from_millis(10),
                });
                assert!(Instant::now() < deadline, "vocabulary did not refresh");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    fn destination_names_reach_the_sidecar_on_reload_and_follow_focus() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{destinations::Paths, state::Compositor};
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("words");
        let source = format!(
            r"import sys,json,pathlib
print(json.dumps({{'ready':True}}),flush=True)
for line in sys.stdin:
 c=json.loads(line)
 if 'vocabulary' in c:
  words=[w for w in c['vocabulary'] if w in ['Library','Books']]
  pathlib.Path({:?}).write_text(','.join(words))
",
            marker.to_str().unwrap()
        );
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.configure_destinations(Paths {
            config: directory.path().into(),
            projects: directory.path().join("projects"),
            data: Vec::new(),
        });
        compositor.set_speech(child(&source));
        std::fs::write(directory.path().join("destinations.toml"), "[[destinations]]\nname = 'Library'\nextra_names = ['Books']\nroutes = [{context = 'reader', steps = [{icon = 'reader', target = {kind = 'application', value = 'reader'}}]}]").unwrap();
        compositor.reload_contexts(Ok(Vec::new()));
        for (app_id, expected) in [("reader", "Library,Books"), ("terminal", "")] {
            compositor.handle(&Event::Focus {
                app_id: Some(app_id.into()),
                title: String::new(),
            });
            let deadline = Instant::now().checked_add(Duration::from_secs(3)).unwrap();
            while std::fs::read_to_string(&marker).unwrap_or_else(|_| "pending".into()) != expected {
                compositor.handle(&Event::Tick {
                    elapsed: Duration::from_millis(10),
                });
                assert!(
                    Instant::now() < deadline,
                    "destination vocabulary did not refresh"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    fn release_reaches_source_tail_scheduler_without_transport_delay() {
        let mut process = child(
            r"import sys,json
print(json.dumps({'ready':True}),flush=True)
for line in sys.stdin:
 c=json.loads(line)
 if 'stop' in c:
  print(json.dumps({'session':c['stop'],'text':'released'}),flush=True)
",
        );
        wait_for(&mut process, &SpeechInput::Available);
        process.send(&SpeechEffect::Start { session: 0 }).unwrap();
        process
            .send(&SpeechEffect::Stop {
                session: 0,
                transcribe: true,
            })
            .unwrap();
        wait_for(
            &mut process,
            &SpeechInput::Transcript {
                session: 0,
                text: Text::new("released".into()).unwrap(),
            },
        );
    }

    #[test]
    fn hanging_child_leaves_button_and_escape_routing_available() {
        let mut process = child("import time\nprint('{\"ready\":true}', flush=True)\ntime.sleep(60)");
        wait_for(&mut process, &SpeechInput::Available);
        let began = Instant::now();
        let mut state = State::new();
        for _attempt in 0..100 {
            process.send(&SpeechEffect::Start { session: 0 }).unwrap();
            let _inputs = process.poll(Duration::ZERO);
            let (next, actions) = step(
                state,
                &Event::Button {
                    name: ButtonName::South,
                    state: ButtonState::Pressed,
                },
            );
            state = next;
            assert_eq!(
                actions,
                vec![Action::Key {
                    key: KeyName::Enter,
                    mods: Vec::new()
                }]
            );
        }
        let (state, _) = step(
            state,
            &Event::Button {
                name: ButtonName::Guide,
                state: ButtonState::Pressed,
            },
        );
        let (state, _) = step(
            state,
            &Event::Button {
                name: ButtonName::Start,
                state: ButtonState::Pressed,
            },
        );
        let (_, actions) = step(
            state,
            &Event::Tick {
                elapsed: Duration::from_secs(3),
            },
        );
        assert_eq!(actions, vec![Action::Quit]);
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "speech polling blocked controller input"
        );
    }

    #[test]
    fn crash_closes_capture_once_and_restarts_after_backoff() {
        let mut process = child(
            "import sys,time\nprint('{\"ready\":true}', flush=True)\nsys.stdin.readline()\ntime.sleep(0.02)\nsys.exit(1)",
        );
        wait_for(&mut process, &SpeechInput::Available);
        let (state, _) = speech_step(SpeechState::default(), SpeechInput::Available);
        let (state, start) = speech_step(state, SpeechInput::Press);
        for effect in start {
            process.send(&effect).unwrap();
        }
        wait_for(&mut process, &SpeechInput::Unavailable);
        let (state, effects) = speech_step(state, SpeechInput::Unavailable);
        assert_eq!(
            effects,
            vec![SpeechEffect::Stop {
                session: 0,
                transcribe: false
            }]
        );
        assert!(process.send(&SpeechEffect::Start { session: 1 }).is_err());
        assert_eq!(process.take_notice(), Some("Speech is down, restarting"));
        assert_eq!(process.take_notice(), None);
        wait_for(&mut process, &SpeechInput::Available);
        assert_eq!(process.take_notice(), Some("Speech is back"));
        assert_eq!(process.take_notice(), None);
        let (state, ready_effects) = speech_step(state, SpeechInput::Available);
        assert_eq!(ready_effects, vec![]);
        let (_, released_effects) = speech_step(state, SpeechInput::Release);
        assert_eq!(released_effects, vec![], "crash already closed this capture");
    }

    #[test]
    fn repeated_exits_back_off_and_a_minute_alive_resets_the_delay() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("starts");
        let release = directory.path().join("exit");
        let source = format!(
            "import pathlib,time\nmarker=pathlib.Path({:?})\nrelease=pathlib.Path({:?})\nwith marker.open('a') as output: output.write('start\\n')\nwhile not release.exists(): time.sleep(0.001)\nraise SystemExit(7)",
            marker.to_string_lossy(),
            release.to_string_lossy()
        );
        let mut process = child(&source);
        let _initial_inputs = process.poll(Duration::ZERO);
        wait_for_starts(&marker, 1);
        for (attempt, seconds) in [0_u64, 1, 2, 5, 10, 20, 30, 30].into_iter().enumerate() {
            std::fs::write(&release, "").unwrap();
            wait_for(&mut process, &SpeechInput::Unavailable);
            std::fs::remove_file(&release).unwrap();
            if attempt == 0 {
                assert_eq!(process.take_notice(), Some("Speech is down, restarting"));
            }
            assert_eq!(process.take_notice(), None, "one notice per outage");
            if seconds == 1 {
                assert_eq!(process.poll(Duration::from_millis(999)), vec![]);
                assert!(process.send(&SpeechEffect::Start { session: 1 }).is_err());
            } else if seconds > 0 {
                assert_eq!(
                    process.poll(Duration::from_millis(
                        seconds.saturating_mul(1000).saturating_sub(1)
                    )),
                    vec![]
                );
                assert_eq!(
                    std::fs::read_to_string(&marker).unwrap().lines().count(),
                    attempt.saturating_add(1),
                    "restart happened before its deadline"
                );
            }
            let _restart_inputs = if seconds == 1 {
                process.poll(Duration::from_millis(1))
            } else {
                process.poll(Duration::from_millis(u64::from(seconds > 0)))
            };
            wait_for_starts(&marker, attempt.saturating_add(2));
        }
        let _alive_inputs = process.poll(Duration::from_secs(60));
        std::fs::write(&release, "").unwrap();
        wait_for(&mut process, &SpeechInput::Unavailable);
        std::fs::remove_file(&release).unwrap();
        let _reset_inputs = process.poll(Duration::ZERO);
        wait_for_starts(&marker, 10);
    }

    fn wait_for_starts(marker: &std::path::Path, expected: usize) {
        let deadline = Instant::now().checked_add(Duration::from_secs(3)).unwrap();
        loop {
            let count = std::fs::read_to_string(marker).map_or(0, |contents| contents.lines().count());
            if count == expected {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "expected {expected} starts, got {count}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn malformed_output_is_dropped_and_stale_reply_does_not_deliver_speech() {
        let mut process = child(
            "import sys,time\nprint('{\"ready\":true}', flush=True)\nsys.stdin.readline()\nprint('bad json')\nprint('{\"session\":0,\"text\":\"bad\\\\u0000text\"}')\nprint('{\"session\":0,\"text\":\"valid\",\"extra\":true}')\nprint('{\"session\":0,\"text\":\"valid\"}', flush=True)\ntime.sleep(60)",
        );
        wait_for(&mut process, &SpeechInput::Available);
        process.send(&SpeechEffect::Start { session: 0 }).unwrap();
        let expected = SpeechInput::Transcript {
            session: 0,
            text: Text::new("valid".into()).unwrap(),
        };
        let deadline = Instant::now().checked_add(Duration::from_secs(3)).unwrap();
        let mut received = Vec::new();
        while received.is_empty() {
            received.extend(process.poll(Duration::ZERO));
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(received, vec![expected.clone()]);
        let (_, effects) = speech_step(SpeechState::default(), expected);
        assert_eq!(effects, vec![]);
    }
    #[test]
    fn closed_stdout_fails_even_while_the_child_is_alive() {
        let mut process = child("import os,time\nos.close(1)\ntime.sleep(60)");
        wait_for(&mut process, &SpeechInput::Unavailable);
        assert_eq!(process.take_notice(), Some("Speech is down, restarting"));
        assert!(process.send(&SpeechEffect::Start { session: 0 }).is_err());
    }

    #[test]
    fn silent_startup_times_out_without_waiting_on_the_child() {
        let mut process = child("import time\ntime.sleep(60)");
        assert_eq!(process.poll(Duration::ZERO), vec![]);
        assert_eq!(
            process.poll(Duration::from_secs(120)),
            vec![SpeechInput::Unavailable]
        );
        assert!(process.send(&SpeechEffect::Start { session: 0 }).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dropping_speech_process_kills_its_descendants() {
        let marker =
            std::env::temp_dir().join(format!("tehuti-speech-descendant-{}.pid", std::process::id()));
        let source = format!(
            "import subprocess,time\nchild=subprocess.Popen(['python3','-c','import time; time.sleep(60)'])\nopen({:?},'w').write(str(child.pid))\nprint('{{\"ready\":true}}',flush=True)\ntime.sleep(60)",
            marker.to_string_lossy()
        );
        let mut process = child(&source);
        wait_for(&mut process, &SpeechInput::Available);
        let descendant: i32 = std::fs::read_to_string(&marker).unwrap().parse().unwrap();

        drop(process);

        let deadline = Instant::now().checked_add(Duration::from_secs(2)).unwrap();
        loop {
            let status = std::fs::read_to_string(format!("/proc/{descendant}/stat"));
            let terminated = status.map_or(true, |status| {
                status
                    .rsplit_once(')')
                    .is_some_and(|(_, state)| state.trim_start().starts_with('Z'))
            });
            if terminated {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "speech descendant {descendant} survived"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::remove_file(marker).unwrap();
    }

    #[test]
    fn compositor_escape_works_while_speech_child_never_reads_commands() {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{
            input::{SyntheticPad, route},
            state::Compositor,
        };

        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_speech(child(
            "import time\nprint('{\"ready\":true}', flush=True)\ntime.sleep(60)",
        ));
        compositor.handle(&Event::Tick {
            elapsed: Duration::ZERO,
        });
        let mut pad = SyntheticPad::default();
        for event in [
            Event::Button {
                name: ButtonName::Record,
                state: ButtonState::Pressed,
            },
            Event::Focus {
                app_id: Some("test".into()),
                title: String::new(),
            },
            Event::Button {
                name: ButtonName::South,
                state: ButtonState::Pressed,
            },
            Event::Button {
                name: ButtonName::Guide,
                state: ButtonState::Pressed,
            },
            Event::Button {
                name: ButtonName::Start,
                state: ButtonState::Pressed,
            },
            Event::Tick {
                elapsed: Duration::from_secs(3),
            },
        ] {
            pad.push(event);
        }
        let began = Instant::now();
        route(&mut compositor, &mut pad).unwrap();
        assert!(compositor.quit_requested());
        assert!(began.elapsed() < Duration::from_secs(2));
    }
}
