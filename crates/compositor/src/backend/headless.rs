use core::{error::Error, time::Duration};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Debug, Clone, Copy)]
pub struct Mode {
    width: u32,
    height: u32,
    refresh: u32,
}

impl Mode {
    /// # Errors
    /// Rejects malformed dimensions and refresh rates outside the supported range.
    pub fn parse(value: Option<&OsStr>) -> Result<Self, &'static str> {
        const ERROR: &str = "TEHUTI_MODE requires WIDTHxHEIGHT@HZ (1 to 8192 pixels per side, 1 to 1000 Hz)";
        let value = value.unwrap_or_else(|| OsStr::new("1920x1080@60"));
        let (size, refresh) = value
            .to_str()
            .and_then(|text| text.split_once('@'))
            .ok_or(ERROR)?;
        let (width, height) = size.split_once('x').ok_or(ERROR)?;
        let number = |text: &str, limit: u32| {
            if !text.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(ERROR);
            }
            text.parse::<u32>()
                .ok()
                .filter(|count| (1..=limit).contains(count))
                .ok_or(ERROR)
        };
        Ok(Self {
            width: number(width, 8192)?,
            height: number(height, 8192)?,
            refresh: number(refresh, 1000)?,
        })
    }

    #[must_use]
    pub const fn size(self) -> (u32, u32) {
        (self.width, self.height)
    }

    #[must_use]
    pub const fn refresh(self) -> u32 {
        self.refresh
    }

    #[must_use]
    pub fn next_deadline(self, epoch: Instant, now: Instant) -> Instant {
        let elapsed = now.saturating_duration_since(epoch);
        let refresh = u64::from(self.refresh);
        let tick = u64::from(elapsed.subsec_nanos()).saturating_mul(refresh) / 1_000_000_000;
        let nanos = tick
            .saturating_add(1)
            .saturating_mul(1_000_000_000)
            .div_ceil(refresh);
        epoch
            .checked_add(Duration::from_secs(elapsed.as_secs()))
            .and_then(|start| start.checked_add(Duration::from_nanos(nanos)))
            .unwrap_or(now)
    }
}

#[derive(Debug)]
pub struct Pace {
    mode: Mode,
    epoch: Instant,
    next: Instant,
}

impl Pace {
    #[must_use]
    pub const fn new(mode: Mode, epoch: Instant) -> Self {
        Self {
            mode,
            epoch,
            next: epoch,
        }
    }

    #[must_use]
    pub fn ready(&self, now: Instant) -> bool {
        now >= self.next
    }

    pub fn drew(&mut self, now: Instant) -> Instant {
        self.next = self.mode.next_deadline(self.epoch, now);
        self.next
    }
}

#[must_use]
pub fn software_renderer(name: &str) -> bool {
    let lowercase = name.to_ascii_lowercase();
    ["llvmpipe", "softpipe", "swrast", "software rasterizer"]
        .iter()
        .any(|software| lowercase.contains(software))
}

/// # Errors
/// Lists the available render nodes when the selection is missing or ambiguous.
pub fn render_node(directory: &Path, requested: Option<&Path>) -> Result<PathBuf, String> {
    let mut nodes = Vec::new();
    match std::fs::read_dir(directory) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|error| format!("{}: {error}", directory.display()))?;
                if entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_prefix("renderD"))
                    .is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
                    })
                {
                    nodes.push(entry.path());
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("{}: {error}", directory.display())),
    }
    nodes.sort();
    match (requested, nodes.as_slice()) {
        (Some(path), _) if nodes.iter().any(|node| node == path) => Ok(path.to_owned()),
        (None, [only]) => Ok(only.clone()),
        _ => {
            let problem = requested.map_or_else(
                || "set TEHUTI_RENDER_NODE".to_owned(),
                |path| format!("TEHUTI_RENDER_NODE={} is absent", path.display()),
            );
            Err(format!(
                "{problem}, found render nodes in {}: {nodes:?}",
                directory.display()
            ))
        }
    }
}

/// # Errors
/// Names the chosen node when opening it fails or EGL reports a software device.
pub fn open_gpu<T>(
    path: &Path,
    open: impl FnOnce(&Path) -> Result<(T, bool), Box<dyn Error>>,
) -> Result<T, String> {
    match open(path) {
        Ok((gpu, false)) => Ok(gpu),
        Ok((_, true)) => Err(format!("{}: EGL reported a software renderer", path.display())),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}
