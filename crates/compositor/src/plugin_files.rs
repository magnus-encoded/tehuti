use crate::contexts::Debounce;
use core::time::Duration;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, Metadata},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Instant,
};
use tehuti_protocol::{Manifest, PluginKind};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    changed: (i64, i64),
}

impl From<Metadata> for Stamp {
    fn from(metadata: Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.len(),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

fn read_manifest(path: &Path) -> io::Result<(Manifest, Stamp)> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("manifest must be a regular file"));
    }
    let mut bytes = Vec::new();
    let _count = file.take(65_537).read_to_end(&mut bytes)?;
    let mut manifest = tehuti_protocol::parse_manifest(&bytes).map_err(io::Error::other)?;
    if let Some(directory) = path.parent() {
        manifest.executable = directory
            .join(&manifest.executable)
            .to_string_lossy()
            .into_owned();
    }
    Ok((manifest, metadata.into()))
}

pub(super) struct Files {
    path: PathBuf,
    executable: PathBuf,
    baseline: Manifest,
    running: Manifest,
    executable_changed: bool,
    kind: PluginKind,
    applications: BTreeSet<String>,
    manifest_stamp: Option<Stamp>,
    executable_stamp: Option<Stamp>,
    debounce: Debounce,
}

impl Files {
    pub(super) fn load(path: &Path) -> io::Result<(Self, Manifest)> {
        let (manifest, stamp) = read_manifest(path)?;
        let files = Self {
            path: path.to_owned(),
            executable: PathBuf::from(&manifest.executable),
            baseline: manifest.clone(),
            running: manifest.clone(),
            executable_changed: false,
            kind: manifest.kind,
            applications: manifest.app_ids.iter().cloned().collect(),
            manifest_stamp: Some(stamp),
            executable_stamp: fs::metadata(&manifest.executable).ok().map(Stamp::from),
            debounce: Debounce::default(),
        };
        Ok((files, manifest))
    }

    fn poll(&mut self, now: Instant) -> Option<io::Result<Manifest>> {
        let manifest = fs::symlink_metadata(&self.path).ok().map(Stamp::from);
        let executable = fs::metadata(&self.executable).ok().map(Stamp::from);
        if self.manifest_stamp != manifest || self.executable_stamp != executable {
            self.executable_changed |= self.executable_stamp != executable;
            self.manifest_stamp = manifest;
            self.executable_stamp = executable;
            self.debounce.changed(now);
        }
        if !self.debounce.due(now) {
            return None;
        }
        let changed = core::mem::take(&mut self.executable_changed);
        Some(match self.reload() {
            Err(error) if changed => {
                let plugin = self
                    .running
                    .plugin_id
                    .as_ref()
                    .unwrap_or(&self.running.executable);
                tracing::warn!(%plugin, %error, "plugin reload skipped");
                Ok(self.running.clone())
            }
            result => result,
        })
    }

    fn reload(&mut self) -> io::Result<Manifest> {
        let (manifest, _) = read_manifest(&self.path)?;
        if self.kind != manifest.kind
            || self.applications != manifest.app_ids.iter().cloned().collect()
            || !manifest
                .permissions
                .iter()
                .all(|permission| self.baseline.permissions.contains(permission))
            || !manifest
                .events
                .iter()
                .all(|event| self.baseline.events.contains(event))
        {
            return Err(io::Error::other("change waits for renewed approval"));
        }
        let executable = Path::new(&manifest.executable);
        executable.clone_into(&mut self.executable);
        let stamp = fs::metadata(executable).map(Stamp::from);
        self.executable_stamp = stamp.as_ref().ok().copied();
        stamp.map(|_| {
            self.running = manifest.clone();
            manifest
        })
    }
}

pub(super) type Changes = BTreeMap<usize, io::Result<Manifest>>;

pub(super) struct Watch {
    changes: mpsc::Receiver<Changes>,
    _stop: mpsc::Sender<()>,
}

impl Watch {
    pub(super) fn start(mut files: Vec<Files>) -> io::Result<Self> {
        let (sender, changes) = mpsc::sync_channel(1);
        let (stop, stopped) = mpsc::channel();
        let _worker = std::thread::Builder::new()
            .name("plugin-files".into())
            .spawn(move || {
                while stopped.recv_timeout(Duration::from_millis(100)) == Err(mpsc::RecvTimeoutError::Timeout)
                {
                    let now = Instant::now();
                    let updates: Changes = files
                        .iter_mut()
                        .enumerate()
                        .filter_map(|(index, entry)| Some((index, entry.poll(now)?)))
                        .collect();
                    if !updates.is_empty() && sender.send(updates).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { changes, _stop: stop })
    }

    pub(super) fn changes(&self) -> Changes {
        self.changes.try_recv().unwrap_or_default()
    }
}
