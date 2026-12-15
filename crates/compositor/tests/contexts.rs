//! A broken context cannot prevent other contexts from loading.

#[cfg(test)]
mod contexts {
    use core::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn invalid_context_is_skipped_while_valid_context_loads() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "tehuti-contexts-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(directory.join("valid")).unwrap();
        std::fs::write(directory.join("context.toml"), "invalid toml").unwrap();
        std::fs::write(
            directory.join("valid/context.toml"),
            "app_id = 'test'\n[buttons.east]\nkey = 'tab'",
        )
        .unwrap();
        let loaded = tehuti::contexts::load(&directory);
        std::fs::remove_dir_all(directory).unwrap();
        assert_eq!(
            loaded.len(),
            1,
            "one broken file leaves the valid context available"
        );
        assert_eq!(
            loaded.first().unwrap().app_id(),
            "test",
            "the valid context loads"
        );
    }
    fn directory() -> std::path::PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "tehuti-context-boundary-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn unavailable_directory_loads_no_contexts() {
        let directory = directory();
        assert_eq!(tehuti::contexts::load(&directory), vec![]);
        std::fs::write(&directory, "not a directory").unwrap();
        assert_eq!(tehuti::contexts::load(&directory), vec![]);
        std::fs::remove_file(directory).unwrap();
    }

    #[test]
    fn oversized_and_non_regular_contexts_are_skipped() {
        use std::os::unix::fs::symlink;

        let directory = directory();
        for child in ["oversized", "directory", "symlink", "valid"] {
            std::fs::create_dir_all(directory.join(child)).unwrap();
        }
        let valid = "app_id = 'test'\n[buttons.east]\nkey = 'tab'";
        std::fs::write(directory.join("valid/context.toml"), valid).unwrap();
        std::fs::write(
            directory.join("oversized/context.toml"),
            format!("{valid}\n#{}", "x".repeat(64 * 1024)),
        )
        .unwrap();
        std::fs::create_dir_all(directory.join("directory/context.toml")).unwrap();
        symlink("/dev/zero", directory.join("symlink/context.toml")).unwrap();
        let loaded = tehuti::contexts::load(&directory);
        std::fs::remove_dir_all(directory).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].app_id(), "test");
    }
}

#[derive(Clone, Default)]
struct Logs(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| std::io::Error::other("log lock poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn loading_a_context_warns_for_every_phrase_the_core_takes_first() {
    let taken_first = [
        "start recording",
        "mute",
        "brightness maximum",
        "previous version",
    ];
    let directory = std::env::temp_dir().join(format!("tehuti-context-taken-first-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let speech = taken_first
        .iter()
        .chain(&["save file"])
        .map(|phrase| format!("'{phrase}' = {{ key = 'a' }}"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(
        directory.join("context.toml"),
        format!("app_id = 'editor'\n[buttons]\n[speech]\n{speech}"),
    )
    .unwrap();
    let logs = Logs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || writer.clone())
        .finish();
    let loaded = tracing::subscriber::with_default(subscriber, || tehuti::contexts::load(&directory));
    std::fs::remove_dir_all(&directory).unwrap();
    assert_eq!(loaded.len(), 1);
    let text = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    let warnings: Vec<_> = text
        .lines()
        .filter(|line| line.contains("never reaches a context"))
        .collect();
    assert_eq!(warnings.len(), taken_first.len(), "{text}");
    for phrase in taken_first {
        assert_eq!(
            warnings
                .iter()
                .filter(|line| line.contains(&format!("phrase=\"{phrase}\"")))
                .count(),
            1,
            "{phrase}: {text}"
        );
    }
    assert!(
        warnings.iter().all(|line| line.contains("before any context")),
        "{text}"
    );
}
