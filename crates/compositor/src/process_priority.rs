#[must_use]
pub fn warning(nice: i32) -> Option<String> {
    (nice > 0).then(|| {
        format!(
            "compositor is running at nice {nice}: held keys can repeat in clients under load (see dist/README.md)"
        )
    })
}

/// # Errors
/// Returns the operating system error when reading this process's nice value fails.
pub fn current_nice() -> std::io::Result<i32> {
    rustix::process::getpriority_process(None).map_err(std::io::Error::from)
}
