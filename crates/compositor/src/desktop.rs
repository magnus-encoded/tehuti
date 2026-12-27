//! Desktop entry launch boundary.

use std::path::{Path, PathBuf};

/// Launches an installed desktop entry through the desktop's launcher.
///
/// # Errors
/// The desktop entry id is invalid or the launcher is unavailable.
pub fn launch(entry_id: &str, socket: &std::ffi::OsStr) -> Result<std::process::Child, String> {
    launch_for(entry_id, socket)?
        .command()
        .spawn()
        .map_err(|error| error.to_string())
}

/// The launch of one desktop entry, labelled with the entry id.
///
/// # Errors
/// The desktop entry id is invalid.
pub fn launch_for(entry_id: &str, socket: &std::ffi::OsStr) -> Result<crate::launch::Launch, String> {
    if entry_id.is_empty() || entry_id.starts_with('-') || entry_id.contains('/') || entry_id.contains('\0') {
        return Err("invalid desktop entry id".into());
    }
    let launch = crate::launch::Launch::new("gtk-launch", entry_id)
        .arg(entry_id)
        .on_socket(socket);
    Ok(match std::env::join_paths(crate::data_dirs::directories()) {
        Ok(directories) => launch.with_env("XDG_DATA_DIRS", directories),
        Err(_) => launch,
    })
}

/// Discovers desktop entry ids in the XDG data directories.
#[must_use]
pub fn installed_entries() -> Vec<String> {
    entries_in(&crate::data_dirs::directories())
}

/// Discovers desktop entry ids beneath the supplied data directories.
#[must_use]
pub fn entries_in(directories: &[PathBuf]) -> Vec<String> {
    let mut entries = Vec::new();
    visit_entries(directories, |entry_id, _| entries.push(entry_id));
    entries
}

pub(crate) fn visit_entries(directories: &[PathBuf], mut visit: impl FnMut(String, &Path)) {
    let mut seen = std::collections::HashSet::new();
    for directory in directories {
        desktop_entries(&directory.join("applications"), "", 0, &mut seen, &mut visit);
    }
}

fn desktop_entries(
    directory: &Path,
    prefix: &str,
    depth: usize,
    seen: &mut std::collections::HashSet<String>,
    visit: &mut impl FnMut(String, &Path),
) {
    if depth >= 16 {
        return;
    }
    let mut children: Vec<_> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    children.sort_by_key(std::fs::DirEntry::file_name);
    for child in children {
        let Ok(kind) = child.file_type() else {
            continue;
        };
        let Some(filename) = child.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let entry_id = format!("{prefix}{filename}");
        if kind.is_dir() {
            desktop_entries(
                &child.path(),
                &format!("{entry_id}-"),
                depth.saturating_add(1),
                seen,
                visit,
            );
        } else if filename.ends_with(".desktop") && child.path().is_file() && seen.insert(entry_id.clone()) {
            visit(entry_id, &child.path());
        }
    }
}

/// Desktop entries discovered at startup and refreshed by a worker.
#[derive(Debug)]
pub struct EntryCache {
    entries: Vec<String>,
    updates: std::sync::mpsc::Receiver<Vec<String>>,
    _stop: std::sync::mpsc::Sender<()>,
}

impl EntryCache {
    /// Scans once and starts a worker that refreshes every thirty seconds.
    ///
    /// # Errors
    /// The refresh worker cannot be started.
    pub fn new() -> std::io::Result<Self> {
        let entries = installed_entries();
        let (sender, updates) = std::sync::mpsc::sync_channel(1);
        let (stop, stopped) = std::sync::mpsc::channel();
        let _worker = std::thread::Builder::new()
            .name("desktop-entries".into())
            .spawn(move || {
                while matches!(
                    stopped.recv_timeout(core::time::Duration::from_secs(30)),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    match sender.try_send(installed_entries()) {
                        Ok(()) | Err(std::sync::mpsc::TrySendError::Full(_)) => {}
                        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break,
                    }
                }
            })?;
        Ok(Self {
            entries,
            updates,
            _stop: stop,
        })
    }

    /// Accepts a completed refresh without waiting for discovery.
    pub fn poll(&mut self) {
        if let Ok(entries) = self.updates.try_recv() {
            self.entries = entries;
        }
    }

    /// Returns the cached desktop entry ids without accessing the filesystem.
    #[must_use]
    pub fn entries(&self) -> &[String] {
        &self.entries
    }
}
