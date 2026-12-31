#![expect(clippy::disallowed_methods, reason = "test harness starts isolated processes")]
#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    #[test]
    fn snapshot_diff_reports_added_lost_and_renamed() -> Result<(), Box<dyn core::error::Error>> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output = Command::new("python3")
            .current_dir(&root)
            .args([
                "scripts/catalogue-gold/action_snapshot.py",
                "diff",
                "scripts/catalogue-gold/snapshots/before.json",
                "scripts/catalogue-gold/snapshots/after.json",
            ])
            .output()?;
        assert!(
            output.status.success(),
            "snapshot diff command failed: {output:?}"
        );
        let expected = std::fs::read(root.join("scripts/catalogue-gold/snapshots/diff.json"))?;
        assert_eq!(
            output.stdout, expected,
            "diff must report both rename forms, additions and losses"
        );
        Ok(())
    }
}
