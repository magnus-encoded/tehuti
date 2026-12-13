#[cfg(test)]
mod intent_log {
    use core::time::Duration;
    use tehuti::modality_log::{Line, Record, Recorder, Stamp, intent};

    fn stamp(milliseconds: u64) -> Stamp {
        Stamp {
            elapsed: Duration::from_millis(milliseconds),
            unix_ms: milliseconds,
        }
    }

    fn take() -> Result<intent::Take, serde_json::Error> {
        serde_json::from_value(serde_json::json!({
            "at": 100, "app": "editor", "target": "window-1", "context": "editor",
            "pad_layer": "app", "locale": "en", "transcript": "save",
            "resolved_by": "phrase", "offered": [["save", null]], "chosen": "save",
            "outcome": "ran", "backend": "typed", "decode_ms": 20, "latency_ms": 25
        }))
    }

    #[test]
    fn corrected_transcripts_are_ranked_within_each_context() -> Result<(), Box<dyn core::error::Error>> {
        let mut log = Recorder::start(Vec::<String>::new(), stamp(0));
        for (index, context, transcript) in [
            (1, "editor", "zebra"),
            (2, "editor", "alpha"),
            (3, "editor", "zebra"),
            (4, "browser", "alpha"),
        ] {
            let mut recorded = take()?;
            recorded.context = Some(context.into());
            recorded.transcript = transcript.into();
            log.take(recorded, stamp(index * 100));
            log.correct(
                intent::CorrectionKind::Cancel,
                Some("window-1"),
                None,
                stamp(index * 100 + 1),
            );
        }
        let lines = log
            .end(stamp(1000))
            .iter()
            .map(|line| serde_json::from_str::<Line>(line))
            .collect::<Result<Vec<_>, _>>()?;
        let report = intent::render(&intent::takes(&lines, None));
        let editor = report
            .split("Context editor:")
            .nth(1)
            .ok_or("missing editor group")?;
        assert!(
            editor.find("2 \"zebra\"").ok_or("missing zebra")?
                < editor.find("1 \"alpha\"").ok_or("missing alpha")?
        );
        assert!(report.contains("Context browser:\n1 \"alpha\""));
        Ok(())
    }

    #[test]
    fn reopening_the_closed_app_corrects_its_take_only_within_the_window()
    -> Result<(), Box<dyn core::error::Error>> {
        for (reopened_at, corrected) in [(200, true), (10_101, false)] {
            let mut log = Recorder::start(Vec::<String>::new(), stamp(0));
            log.take(take()?, stamp(100));
            log.closed(Some("editor"), Some("window-1"));
            log.reopened(Some("browser"), stamp(150));
            log.reopened(Some("editor"), stamp(reopened_at));
            let lines = log
                .end(stamp(20_000))
                .iter()
                .map(|line| serde_json::from_str::<Line>(line))
                .collect::<Result<Vec<_>, _>>()?;
            let takes = intent::takes(&lines, None);
            assert_eq!(
                takes[0].correction.as_ref().map(|correction| correction.kind),
                corrected.then_some(intent::CorrectionKind::CloseReopen)
            );
        }
        Ok(())
    }

    #[test]
    fn corrections_are_scoped_to_the_target_and_ten_seconds() -> Result<(), Box<dyn core::error::Error>> {
        for kind in [
            intent::CorrectionKind::Repeated,
            intent::CorrectionKind::Cancel,
            intent::CorrectionKind::Undo,
            intent::CorrectionKind::OskCharacterEdit,
            intent::CorrectionKind::OskWordEdit,
            intent::CorrectionKind::CloseReopen,
            intent::CorrectionKind::PadAction,
        ] {
            let mut log = Recorder::start(Vec::<String>::new(), stamp(0));
            let mut recorded = take()?;
            if matches!(
                kind,
                intent::CorrectionKind::OskCharacterEdit | intent::CorrectionKind::OskWordEdit
            ) {
                recorded.resolved_by = intent::Resolver::Text;
            }
            log.take(recorded, stamp(100));
            log.correct(kind, Some("window-2"), Some("open"), stamp(200));
            log.correct(kind, Some("window-1"), Some("open"), stamp(10_100));
            let lines = log.end(stamp(10_101));
            let parsed = lines
                .iter()
                .map(|line| serde_json::from_str::<Line>(line))
                .collect::<Result<Vec<_>, _>>()?;
            let takes = intent::takes(&parsed, None);
            assert_eq!(takes.len(), 1);
            assert_eq!(
                takes
                    .first()
                    .and_then(|take| take.correction.as_ref())
                    .map(|correction| correction.kind),
                Some(kind)
            );
            assert!(intent::render(&takes).contains("0/1"));
            let export = intent::export(&takes)?;
            let case: serde_json::Value = serde_json::from_str(export.trim())?;
            assert_eq!(case["source"], "real");
            assert_eq!(case["expected_action"], "open");
            assert_eq!(case["difficulty"], "paraphrase");
        }
        Ok(())
    }

    #[test]
    fn completed_uncorrected_takes_are_confirmed_and_pending_takes_are_excluded()
    -> Result<(), Box<dyn core::error::Error>> {
        let mut log = Recorder::start(Vec::<String>::new(), stamp(0));
        log.take(take()?, stamp(100));
        log.correct(
            intent::CorrectionKind::Cancel,
            Some("window-1"),
            None,
            stamp(10_101),
        );
        log.confirm(stamp(10_101));
        let lines = log.end(stamp(10_102));
        let parsed = lines
            .iter()
            .map(|line| serde_json::from_str::<Line>(line))
            .collect::<Result<Vec<_>, _>>()?;
        assert!(intent::takes(&parsed, None)[0].confirmed);
        let takes = intent::takes(&parsed, None);
        let report = intent::render(&takes);
        assert!(report.contains("1/1"), "{report}");
        assert!(
            report.contains("editor") && report.contains("phrase") && report.contains("20"),
            "{report}"
        );
        assert_eq!(intent::takes(&parsed, Some(101)), Vec::<intent::Take>::new());
        assert!(matches!(
            parsed.get(1).map(|line| &line.record),
            Some(Record::Take { .. })
        ));
        Ok(())
    }
}

#[cfg(test)]
mod compositor_takes {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        modality_log::{self, Record, intent},
        state::Compositor,
    };
    use tehuti_protocol::{Event, Text};

    #[test]
    fn one_spoken_undo_marks_only_the_latest_pending_take() -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.use_driver_clock();
        compositor.set_contexts(vec![tehuti_protocol::parse_context(
            "app_id = 'editor'\n[buttons]\n[speech]\nundo = { undo_dictation = true }",
        )?]);
        std::fs::write(root.path().join("switch"), "on")?;
        compositor.load_modality_log(
            tehuti::display_mode_store::Store::new(root.path().join("switch")),
            path.clone(),
        );
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        compositor.say(Text::new("quiet meadow".into())?);
        compositor.say(Text::new("bright river".into())?);
        compositor.say(Text::new("undo".into())?);
        drop(compositor.end_modality_log());
        let (lines, skipped) = modality_log::report::parse(&std::fs::read_to_string(path)?);
        assert_eq!(skipped, 0);
        let takes = intent::takes(&lines, None);
        assert_eq!(takes.len(), 3);
        assert_eq!(
            takes
                .iter()
                .filter(|take| take
                    .correction
                    .as_ref()
                    .is_some_and(|correction| { correction.kind == intent::CorrectionKind::Undo }))
                .count(),
            1
        );
        assert!(takes[0].correction.is_none());
        assert_eq!(
            takes[1].correction.as_ref().map(|correction| correction.kind),
            Some(intent::CorrectionKind::Undo)
        );
        Ok(())
    }

    #[test]
    fn closing_by_speech_then_reopening_marks_the_closed_take() -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.use_driver_clock();
        compositor.set_contexts(vec![tehuti_protocol::parse_context(
            "app_id = 'editor'\n[buttons]\n[speech]\nclose = { close = 'focused' }",
        )?]);
        std::fs::write(root.path().join("switch"), "on")?;
        compositor.load_modality_log(
            tehuti::display_mode_store::Store::new(root.path().join("switch")),
            path.clone(),
        );
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        compositor.say(Text::new("close".into())?);
        compositor.handle(&Event::Focus {
            app_id: None,
            title: String::new(),
        });
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        drop(compositor.end_modality_log());
        let (lines, _) = modality_log::report::parse(&std::fs::read_to_string(path)?);
        let takes = intent::takes(&lines, None);
        assert_eq!(takes.len(), 1);
        assert_eq!(
            takes[0].correction.as_ref().map(|correction| correction.kind),
            Some(intent::CorrectionKind::CloseReopen)
        );
        Ok(())
    }

    #[test]
    fn scripted_takes_share_the_local_log_and_repetition_becomes_a_miss()
    -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.use_driver_clock();
        std::fs::write(root.path().join("switch"), "on")?;
        compositor.load_modality_log(
            tehuti::display_mode_store::Store::new(root.path().join("switch")),
            path.clone(),
        );
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        for _ in 0..2 {
            compositor.say(Text::new("quiet meadow".into())?);
        }
        drop(compositor.end_modality_log());
        let (lines, skipped) = modality_log::report::parse(&std::fs::read_to_string(path)?);
        assert_eq!(skipped, 0);
        assert_eq!(
            lines
                .iter()
                .filter(|line| matches!(line.record, Record::Take { .. }))
                .count(),
            2
        );
        let takes = intent::takes(&lines, None);
        assert!(takes.iter().any(|take| {
            take.correction
                .as_ref()
                .is_some_and(|correction| correction.kind == intent::CorrectionKind::Repeated)
        }));
        let report = intent::render(&takes);
        assert!(report.contains("0/1"), "{report}");
        assert_eq!(intent::export(&takes)?.lines().count(), 1);
        Ok(())
    }
}

#[cfg(test)]
mod commands {
    #[test]
    fn report_accepts_since_and_rejects_invalid_dates_and_extra_arguments()
    -> Result<(), Box<dyn core::error::Error>> {
        use std::ffi::OsString;
        use tehuti::cli::{Invocation, parse};
        assert_eq!(
            parse(["--speech-report", "--since", "2026-01-01"].map(OsString::from))?,
            Invocation::SpeechReport(vec!["--since".into(), "2026-01-01".into()])
        );
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        std::fs::write(&path, "")?;
        for args in [
            vec!["--since".into(), "no-date".into()],
            vec!["unexpected".into()],
        ] {
            assert!(tehuti::modality_log::intent::command(&path, &args, false).is_err());
        }
        assert!(
            tehuti::modality_log::intent::command(&path, &["--since".into(), "2026-01-01".into()], false)?
                .contains("0/0")
        );
        Ok(())
    }
}

#[cfg(test)]
mod completed_take_export_and_retention {

    #[test]
    fn export_ignores_unconfirmed_takes_even_after_restart() -> Result<(), Box<dyn core::error::Error>> {
        let take: tehuti::modality_log::intent::Take = serde_json::from_value(serde_json::json!({
            "at": 1, "app": "editor", "target": null, "context": null,
            "pad_layer": "app", "locale": "en", "transcript": "save", "resolved_by": "phrase",
            "offered": [], "chosen": "File > Save", "outcome": "ran", "backend": "local",
            "decode_ms": 12, "latency_ms": 100
        }))?;
        let lines = vec![tehuti::modality_log::Line {
            time_unix_ms: 1,
            record: tehuti::modality_log::Record::Take {
                take_id: 1,
                take: Box::new(take.clone()),
            },
        }];
        assert_eq!(
            tehuti::modality_log::intent::takes(&lines, None),
            Vec::<tehuti::modality_log::intent::Take>::new()
        );
        assert_eq!(tehuti::modality_log::intent::export(&[take])?, "");
        Ok(())
    }

    #[test]
    fn export_is_read_by_the_gold_scorer_parser() -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("cases.jsonl");
        let take = serde_json::from_value(serde_json::json!({
            "at": 1, "app": "editor", "target": null, "context": null,
            "pad_layer": "app", "locale": "en", "transcript": "save", "resolved_by": "phrase",
            "offered": [], "chosen": "File > Save", "outcome": "ran", "backend": "local",
            "decode_ms": 12, "latency_ms": 100, "confirmed": true
        }))?;
        std::fs::write(&path, tehuti::modality_log::intent::export(&[take])?)?;
        let scorer =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/catalogue-gold/score.py");
        let output = std::process::Command::new("python3").args(["-c",
        "import runpy,sys; m=runpy.run_path(sys.argv[1],run_name='parser_test'); c=m['load']([sys.argv[2]])[0]; assert c == {'app':'editor','transcript':'save','expected_action':'File > Save','difficulty':'paraphrase','source':'real'}"])
        .arg(scorer).arg(path).output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }

    #[test]
    fn expired_transcripts_are_pruned_from_both_log_files() -> Result<(), Box<dyn core::error::Error>> {
        use tehuti::modality_log::{FileSink, Sink};
        let root = tempfile::tempdir()?;
        let path = root.path().join("log.jsonl");
        let old = "{\"time_unix_ms\":1,\"name\":\"session_start\",\"transcript\":\"old words\"}\n";
        std::fs::write(&path, old)?;
        std::fs::write(FileSink::rotated(&path), old)?;
        let mut sink = FileSink::open(path.clone(), 10000)?;
        sink.append("{\"time_unix_ms\":9999999999999,\"name\":\"session_start\"}")?;
        drop(sink);
        assert!(!std::fs::read_to_string(&path)?.contains("old words"));
        assert!(!std::fs::read_to_string(FileSink::rotated(&path))?.contains("old words"));
        assert!(std::fs::read_to_string(path)?.contains("9999999999999"));
        Ok(())
    }
}

#[cfg(test)]
mod logging_consent {

    #[test]
    fn default_config_writes_nothing_and_explicit_opt_in_writes_text_only()
    -> Result<(), Box<dyn core::error::Error>> {
        use smithay::reexports::wayland_server::Display;
        use tehuti::{display_mode_store::Store, state::Compositor};
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        let switch = root.path().join("modality-log");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        assert!(!compositor.settings().modality_log);
        compositor.load_modality_log(Store::new(switch.clone()), path.clone());
        compositor.say(tehuti_protocol::Text::new("quiet meadow".into())?);
        drop(compositor.end_modality_log());
        assert!(!path.exists());
        assert!(!switch.exists());
        std::fs::write(&switch, "on")?;
        compositor.load_modality_log(Store::new(switch), path.clone());
        compositor.say(tehuti_protocol::Text::new("quiet meadow".into())?);
        drop(compositor.end_modality_log());
        let content = std::fs::read_to_string(path)?;
        let records = content
            .lines()
            .map(serde_json::from_str::<serde_json::Value>)
            .collect::<Result<Vec<_>, _>>()?;
        let take = records
            .iter()
            .find(|record| record["name"] == "take")
            .ok_or("missing take")?;
        assert_eq!(take["take"]["transcript"], "quiet meadow");
        for record in records {
            let line: tehuti::modality_log::Line = serde_json::from_value(record.clone())?;
            assert_eq!(serde_json::to_value(line)?, record);
            assert!(!record.to_string().contains("audio"));
        }
        assert_eq!(std::fs::read_dir(root.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn retention_is_a_local_config_value() -> Result<(), Box<dyn core::error::Error>> {
        use tehuti::{display_mode_store::Store, modality_log};
        let root = tempfile::tempdir()?;
        let switch = Store::new(root.path().join("modality-log"));
        assert_eq!(modality_log::retention_days(&switch), 7);
        std::fs::write(root.path().join("modality-log-retention-days"), "2")?;
        assert_eq!(modality_log::retention_days(&switch), 2);
        let path = root.path().join("log.jsonl");
        let now = modality_log::unix_ms_now();
        let line = format!(
            "{{\"time_unix_ms\":{},\"name\":\"session_start\"}}\n",
            now - 3 * 86_400_000
        );
        std::fs::write(&path, &line)?;
        drop(modality_log::FileSink::open_with_retention(
            path.clone(),
            10000,
            7,
        )?);
        assert_eq!(std::fs::read_to_string(&path)?, line);
        drop(modality_log::FileSink::open_with_retention(
            path.clone(),
            10000,
            modality_log::retention_days(&switch),
        )?);
        assert_eq!(std::fs::read_to_string(path)?, "");
        Ok(())
    }
}
