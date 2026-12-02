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
    fn corrections_are_scoped_to_the_target_and_ten_seconds() -> Result<(), Box<dyn core::error::Error>> {
        for kind in [
            intent::CorrectionKind::Repeated,
            intent::CorrectionKind::Cancel,
            intent::CorrectionKind::Undo,
            intent::CorrectionKind::OskEdit,
            intent::CorrectionKind::PadAction,
        ] {
            let mut log = Recorder::start(Vec::<String>::new(), stamp(0));
            let mut recorded = take()?;
            if kind == intent::CorrectionKind::OskEdit {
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
            let takes = intent::takes(&parsed, None, 20_000);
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
        let lines = log.end(stamp(10_102));
        let parsed = lines
            .iter()
            .map(|line| serde_json::from_str::<Line>(line))
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(intent::takes(&parsed, None, 10_100), Vec::<intent::Take>::new());
        let takes = intent::takes(&parsed, None, 10_101);
        let report = intent::render(&takes);
        assert!(report.contains("1/1"), "{report}");
        assert!(
            report.contains("editor") && report.contains("phrase") && report.contains("20"),
            "{report}"
        );
        assert_eq!(
            intent::takes(&parsed, Some(101), 20_000),
            Vec::<intent::Take>::new()
        );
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
    fn scripted_takes_share_the_local_log_and_repetition_becomes_a_miss()
    -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.use_driver_clock();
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
        let takes = intent::takes(&lines, None, u64::MAX);
        assert!(takes.iter().any(|take| {
            take.correction
                .as_ref()
                .is_some_and(|correction| correction.kind == intent::CorrectionKind::Repeated)
        }));
        let report = intent::render(&takes);
        assert!(report.contains("1/2"), "{report}");
        assert_eq!(intent::export(&takes)?.lines().count(), 2);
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
            parse(["--intent-report", "--since", "2026-01-01"].map(OsString::from))?,
            Invocation::IntentReport(vec!["--since".into(), "2026-01-01".into()])
        );
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        std::fs::write(&path, "")?;
        for args in [
            vec!["--since".into(), "no-date".into()],
            vec!["unexpected".into()],
        ] {
            assert!(tehuti::modality_log::intent::command(&path, &args, false, 0).is_err());
        }
        assert!(
            tehuti::modality_log::intent::command(&path, &["--since".into(), "2026-01-01".into()], false, 0)?
                .contains("0/0")
        );
        Ok(())
    }
}

#[cfg(test)]
mod review_regressions {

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
            tehuti::modality_log::intent::takes(&lines, None, u64::MAX),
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
    fn transcripts_are_pruned_from_both_log_files_after_ninety_days()
    -> Result<(), Box<dyn core::error::Error>> {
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
