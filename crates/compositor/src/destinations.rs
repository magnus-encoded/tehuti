//! Desktop shell destinations and their alternative routes.
use serde::{Deserialize, Serialize};
use std::{
    io::{Read as _, Write as _},
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
};
use tehuti_protocol::{Action, Context};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Desktop,
    Project,
    Window,
    Custom,
    Menu,
    Workspace,
    Aspect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Target {
    Desktop(String),
    Url(String),
    Action(Action),
    Window(u64),
    Application(String),
    Menu(String),
    Workspace(u64),
    Aspect(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub icon: String,
    pub target: Target,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub name: String,
    pub extra_names: Vec<String>,
    pub routes: Vec<Route>,
    pub source: Source,
    /// A settings page (Categories has Settings): ranks below applications on ties.
    pub settings: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub identity: u64,
    pub app_id: String,
    pub title: String,
    pub chip: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DesktopName {
    app_id: String,
    name: Option<String>,
    startup_wm_class: Option<String>,
}

#[derive(Debug, Default)]
pub struct Table {
    entries: Vec<Destination>,
    desktop_names: Vec<DesktopName>,
}

impl Table {
    /// Builds a table from local discovery and custom configuration.
    ///
    /// # Errors
    /// Custom configuration cannot be read or parsed.
    pub fn read(
        config: &Path,
        projects: &Path,
        data: &[PathBuf],
        contexts: &[Context],
        windows: &[Window],
    ) -> Result<Self, String> {
        let mut table = Self::default();
        let mut seen = std::collections::HashSet::new();
        for directory in data {
            desktop_entries(&directory.join("applications"), "", 0, &mut seen, &mut table);
        }
        for name in crate::speech_vocabulary::directory_names(projects) {
            let routes: Vec<_> = contexts
                .iter()
                .filter_map(|context| {
                    context
                        .mapped_speech_action(&format!("Work on {name}"))
                        .map(|action| {
                            let mut route = route("folder", Target::Action(action));
                            route.context = Some(context.app_id().into());
                            route
                        })
                })
                .collect();
            if !routes.is_empty() {
                table.insert(Destination {
                    name,
                    extra_names: Vec::new(),
                    routes,
                    source: Source::Project,
                    settings: false,
                });
            }
        }
        table.update_windows(windows);
        for custom in read_custom(config)?.destinations {
            custom.validate()?;
            table
                .entries
                .retain(|entry| !entry.name.eq_ignore_ascii_case(&custom.name));
            table.entries.push(Destination {
                name: custom.name,
                extra_names: custom.extra_names,
                routes: custom.routes,
                source: Source::Custom,
                settings: false,
            });
        }
        Ok(table)
    }

    #[must_use]
    pub fn entries(&self) -> &[Destination] {
        &self.entries
    }

    #[must_use]
    pub fn app_names(&self) -> Vec<(String, String)> {
        enum StartupClass<'entry> {
            Unique(&'entry str),
            Ambiguous,
        }

        let mut by_file_name = std::collections::BTreeMap::new();
        let mut by_wm_class = std::collections::BTreeMap::new();
        for entry in &self.desktop_names {
            let _previous = by_file_name.insert(entry.app_id.as_str(), entry.name.as_deref());
            if let (Some(name), Some(wm_class)) = (entry.name.as_deref(), entry.startup_wm_class.as_deref()) {
                match by_wm_class.entry(wm_class) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        let _inserted = slot.insert(StartupClass::Unique(name));
                    }
                    std::collections::btree_map::Entry::Occupied(mut slot) => {
                        if let StartupClass::Unique(existing) = slot.get()
                            && *existing != name
                        {
                            *slot.get_mut() = StartupClass::Ambiguous;
                        }
                    }
                }
            }
        }
        let mut names: Vec<(String, String)> = by_file_name
            .iter()
            .filter_map(|(app_id, name)| Some(((*app_id).to_owned(), (*name)?.to_owned())))
            .collect();
        for (wm_class, claim) in by_wm_class {
            if let StartupClass::Unique(name) = claim
                && !by_file_name.contains_key(wm_class)
            {
                names.push((wm_class.to_owned(), name.to_owned()));
            }
        }
        names
    }

    pub(crate) fn update_workspaces(&mut self, snapshot: &tehuti_core::layout::Snapshot) {
        self.entries.retain(|entry| entry.source != Source::Workspace);
        for (index, workspace) in snapshot
            .outputs
            .iter()
            .flat_map(|output| &output.workspaces)
            .enumerate()
        {
            let number = index.saturating_add(1).to_string();
            let (name, extra_names) = workspace.name.clone().map_or_else(
                || (format!("Workspace {number}"), vec![number.clone()]),
                |name| (name, Vec::new()),
            );
            self.insert(Destination {
                name,
                extra_names,
                routes: vec![route("desktop", Target::Workspace(workspace.workspace.0))],
                source: Source::Workspace,
                settings: false,
            });
        }
    }

    #[must_use]
    pub fn name_for(&self, target: &Target) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| {
                entry
                    .routes
                    .iter()
                    .any(|route| route.steps.iter().any(|step| &step.target == target))
            })
            .map(|entry| entry.name.as_str())
    }

    pub(crate) fn add_menu(&mut self, hidden: &[tehuti_core::menu::Command]) {
        for command in tehuti_core::menu::ITEMS
            .into_iter()
            .filter(|command| !hidden.contains(command))
        {
            self.insert(Destination {
                name: command.label().into(),
                extra_names: Vec::new(),
                routes: vec![route("system", Target::Menu(command.key().into()))],
                source: Source::Menu,
                settings: false,
            });
        }
    }

    pub(crate) fn add_aspects(&mut self) {
        for &(phrase, label) in tehuti_core::adjuster::BUILT_IN_ASPECTS {
            self.insert(Destination {
                name: label.into(),
                extra_names: Vec::new(),
                routes: vec![route("adjuster", Target::Aspect(phrase.into()))],
                source: Source::Aspect,
                settings: false,
            });
        }
    }

    fn insert(&mut self, destination: Destination) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| {
            entry.source == destination.source && entry.name.eq_ignore_ascii_case(&destination.name)
        }) {
            entry.routes.extend(destination.routes);
            entry.extra_names.extend(destination.extra_names);
        } else {
            self.entries.push(destination);
        }
    }

    /// Replaces live window routes while preserving custom overrides.
    pub fn update_windows(&mut self, windows: &[Window]) {
        self.entries.retain(|entry| entry.source != Source::Window);
        for window in windows {
            let base = if window.chip.is_empty() {
                &window.title
            } else {
                &window.chip
            };
            let duplicate = windows.iter().filter(|other| other.chip == window.chip).count() > 1;
            let name = if duplicate {
                if window.title.is_empty()
                    || windows
                        .iter()
                        .filter(|other| other.chip == window.chip && other.title == window.title)
                        .count()
                        > 1
                {
                    format!("{base}: {}", window.identity)
                } else {
                    format!("{base}: {}", window.title)
                }
            } else {
                base.clone()
            };
            if self
                .entries
                .iter()
                .any(|entry| entry.source == Source::Custom && entry.name.eq_ignore_ascii_case(&name))
            {
                continue;
            }
            self.insert(Destination {
                name,
                extra_names: [&window.title, &window.chip, &window.app_id]
                    .into_iter()
                    .filter(|alias| !alias.is_empty())
                    .cloned()
                    .collect(),
                routes: vec![route("application-x-executable", Target::Window(window.identity))],
                source: Source::Window,
                settings: false,
            });
        }
    }
}

fn route(icon: &str, target: Target) -> Route {
    Route {
        context: None,
        steps: vec![Step {
            icon: icon.into(),
            target,
        }],
    }
}

fn desktop_entries(
    directory: &Path,
    prefix: &str,
    depth: usize,
    seen: &mut std::collections::HashSet<String>,
    table: &mut Table,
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
                table,
            );
        } else if filename.ends_with(".desktop")
            && seen.insert(entry_id.clone())
            && let Some((destination, desktop_name)) = desktop_destination(&child.path(), entry_id)
        {
            if let Some(destination) = destination {
                table.insert(destination);
            }
            table.desktop_names.push(desktop_name);
        }
    }
}

fn desktop_destination(path: &Path, entry_id: String) -> Option<(Option<Destination>, DesktopName)> {
    let text = crate::speech_vocabulary::read_text(path);
    let mut fields = std::collections::HashMap::new();
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry && let Some((key, value)) = line.split_once('=') {
            let _previous = fields.insert(key.trim_end(), value.trim_start());
        }
    }
    if fields.get("Type") != Some(&"Application") || fields.get("Hidden") == Some(&"true") {
        return None;
    }
    let app_id = entry_id.strip_suffix(".desktop")?.to_owned();
    if fields.get("NoDisplay") == Some(&"true") {
        return Some((
            None,
            DesktopName {
                app_id,
                name: None,
                startup_wm_class: None,
            },
        ));
    }
    let name = fields.get("Name").filter(|name| !name.is_empty())?;
    let startup_wm_class = fields
        .get("StartupWMClass")
        .filter(|class| !class.is_empty())
        .map(|class| (*class).to_owned());
    let desktop_name = DesktopName {
        app_id,
        name: Some((*name).into()),
        startup_wm_class,
    };
    let destination = Destination {
        name: (*name).into(),
        extra_names: desktop_extra_names(
            fields.get("GenericName").copied(),
            fields.get("Keywords").copied(),
        ),
        routes: vec![route(
            fields
                .get("Icon")
                .copied()
                .filter(|icon| !icon.trim().is_empty())
                .unwrap_or("application-x-executable"),
            Target::Desktop(entry_id),
        )],
        source: Source::Desktop,
        settings: fields
            .get("Categories")
            .is_some_and(|list| list.split(';').any(|category| category.trim() == "Settings")),
    };
    Some((Some(destination), desktop_name))
}

/// The generic name, each of its words, and each keyword, so one spoken word finds the app.
fn desktop_extra_names(generic_name: Option<&str>, keywords: Option<&str>) -> Vec<String> {
    let generic_name = generic_name.map(str::trim).filter(|name| !name.is_empty());
    let generic_words = generic_name.into_iter().flat_map(str::split_whitespace);
    let keywords = keywords
        .into_iter()
        .flat_map(|list| list.split(';'))
        .map(str::trim);
    let mut names: Vec<String> = Vec::new();
    for name in generic_name.into_iter().chain(generic_words).chain(keywords) {
        if !name.is_empty() && !names.iter().any(|known| known.eq_ignore_ascii_case(name)) {
            names.push(name.into());
        }
    }
    names
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomFile {
    #[serde(default)]
    destinations: Vec<Custom>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Custom {
    name: String,
    #[serde(default)]
    extra_names: Vec<String>,
    routes: Vec<Route>,
}

impl Custom {
    fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty()
            || self.name.contains('\0')
            || self.name.len() > 256
            || self
                .extra_names
                .iter()
                .any(|name| name.trim().is_empty() || name.contains('\0') || name.len() > 256)
            || self.routes.is_empty()
            || self.routes.iter().any(|route| route.steps.is_empty())
        {
            return Err("destination requires a name and nonempty routes".into());
        }
        for step in self.routes.iter().flat_map(|route| &route.steps) {
            let valid = match &step.target {
                Target::Desktop(entry) => {
                    !entry.trim().is_empty() && !entry.starts_with('-') && !entry.contains(['/', '\0'])
                }
                Target::Url(url) => {
                    (url.starts_with("https://") || url.starts_with("http://"))
                        && !url.contains(['\0', '\n', '\r', ' '])
                        && url.split_once("://").is_some_and(|(_, host)| !host.is_empty())
                }
                Target::Application(app_id) => !app_id.trim().is_empty() && !app_id.contains('\0'),
                Target::Action(_) => true,
                Target::Window(_) | Target::Menu(_) | Target::Workspace(_) | Target::Aspect(_) => false,
            };
            if !valid || step.icon.trim().is_empty() || step.icon.contains('\0') {
                return Err("invalid destination route step".into());
            }
        }
        Ok(())
    }
}

fn read_custom(config: &Path) -> Result<CustomFile, String> {
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(config.join("destinations.toml"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(CustomFile::default()),
        Err(error) => return Err(error.to_string()),
    };
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > 65536 {
        return Err("destination configuration must be a regular file within 65536 bytes".into());
    }
    let mut text = String::new();
    let _bytes = file
        .take(65537)
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    if text.len() > 65536 {
        return Err("destination configuration exceeds 65536 bytes".into());
    }
    let parsed: CustomFile = toml::from_str(&text).map_err(|error| error.to_string())?;
    for custom in &parsed.destinations {
        custom.validate()?;
    }
    Ok(parsed)
}

/// Saves an application route from a focused window, replacing the same custom name.
///
/// # Errors
/// The window has no application id or configuration cannot be read or written.
pub fn save(config: &Path, name: &str, window: &Window) -> Result<(), String> {
    if window.app_id.trim().is_empty() {
        return Err("focused window has no application id".into());
    }
    let custom = Custom {
        name: name.trim().into(),
        extra_names: Vec::new(),
        routes: vec![route(
            "application-x-executable",
            Target::Application(window.app_id.clone()),
        )],
    };
    custom.validate()?;
    let mut file = read_custom(config)?;
    file.destinations
        .retain(|entry| !entry.name.eq_ignore_ascii_case(&custom.name));
    file.destinations.push(custom);
    let text = toml::to_string(&file).map_err(|error| error.to_string())?;
    if text.len() > 65536 {
        return Err("destination configuration exceeds 65536 bytes".into());
    }
    std::fs::create_dir_all(config).map_err(|error| error.to_string())?;
    let temporary = config.join("destinations.toml.tmp");
    let mut output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| error.to_string())?;
    if let Err(error) = output.write_all(text.as_bytes()) {
        let _cleanup = std::fs::remove_file(&temporary);
        return Err(error.to_string());
    }
    std::fs::rename(temporary, config.join("destinations.toml")).map_err(|error| error.to_string())
}

impl Table {
    /// Names and extra names offered to the speech engine.
    #[must_use]
    pub fn vocabulary(&self) -> Vec<String> {
        Self::names(self.entries.iter())
    }

    /// Names whose routes are available in the active or global context.
    #[must_use]
    pub fn vocabulary_for(&self, context: Option<&str>) -> Vec<String> {
        Self::names(self.entries.iter().filter(|entry| {
            entry.routes.iter().any(|route| {
                route
                    .context
                    .as_deref()
                    .is_none_or(|scope| scope == "*" || Some(scope) == context)
            })
        }))
    }

    fn names<'table>(entries: impl Iterator<Item = &'table Destination>) -> Vec<String> {
        let mut entries: Vec<_> = entries.collect();
        entries.sort_by_key(|entry| match entry.source {
            Source::Custom => 0,
            Source::Project => 1,
            Source::Window => 2,
            Source::Desktop => 3,
            Source::Menu => 4,
            Source::Workspace => 5,
            Source::Aspect => 6,
        });
        crate::speech_vocabulary::bounded(
            entries
                .into_iter()
                .flat_map(|entry| core::iter::once(entry.name.clone()).chain(entry.extra_names.clone()))
                .collect(),
        )
    }
}

/// Filesystem inputs for destination discovery.
#[derive(Debug)]
pub struct Paths {
    pub config: PathBuf,
    pub projects: PathBuf,
    pub data: Vec<PathBuf>,
}

impl Default for Paths {
    fn default() -> Self {
        let home = std::env::var_os("HOME").map_or_default(PathBuf::from);
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map_or_else(|| home.join(".config"), PathBuf::from)
            .join("tehuti");
        let mut data =
            vec![std::env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from)];
        data.extend(std::env::split_paths(
            &std::env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()),
        ));
        Self {
            config,
            projects: home.join("Projects"),
            data,
        }
    }
}
