//! Destination discovery, launcher views, invitation state and launched children.
use crate::{
    destinations::{Destination, Route},
    launch::{Failure, Launch, Launches},
};
use std::time::Instant;
use tehuti_core::{AppIdentity, unit_verbs::DestinationKind};

#[must_use]
pub fn destinations(
    entries: &[Destination],
    kind: DestinationKind,
    focused: Option<&str>,
) -> (Vec<tehuti_core::launcher::Destination>, Vec<Route>) {
    use crate::destinations::{Source, Target};
    let mut destinations = Vec::new();
    let mut routes = Vec::new();
    for entry in entries {
        if kind == DestinationKind::Creation
            || (kind == DestinationKind::Project && entry.source != Source::Project)
        {
            continue;
        }
        for (index, route) in entry.routes.iter().enumerate() {
            if entry.source == Source::Desktop && index > 0 {
                continue;
            }
            if duplicates_desktop_route(route, entries) {
                continue;
            }
            let open = route
                .steps
                .iter()
                .any(|step| matches!(step.target, Target::Window(_)));
            let description = describe(route, &entry.name);
            let (extra_names, keywords) = if entry.source == Source::Desktop {
                (Vec::new(), entry.extra_names.clone())
            } else {
                (entry.extra_names.clone(), Vec::new())
            };
            destinations.push(tehuti_core::launcher::Destination {
                name: entry.name.clone(),
                extra_names,
                keywords,
                route: description,
                open,
                settings: entry.settings,
                focused: route.context.as_deref().is_some_and(|context| {
                    focused.is_some_and(|name| AppIdentity::new(context).matches(AppIdentity::new(name)))
                }),
                safety: if route.steps.iter().any(|step| {
                    matches!(
                        step.target,
                        Target::Action(_) | Target::Menu(_) | Target::Aspect(_)
                    )
                }) {
                    tehuti_core::launcher::Safety::Changes
                } else if open {
                    tehuti_core::launcher::Safety::Focus
                } else {
                    tehuti_core::launcher::Safety::Launch
                },
            });
            routes.push(route.clone());
        }
    }
    (destinations, routes)
}

fn describe(route: &Route, name: &str) -> String {
    use crate::destinations::Target;
    route
        .steps
        .iter()
        .map(|step| match &step.target {
            Target::Desktop(entry_id) => {
                format!("start {}", entry_id.strip_suffix(".desktop").unwrap_or(entry_id))
            }
            Target::Url(value) | Target::Application(value) | Target::Menu(value) | Target::Aspect(value) => {
                value.clone()
            }
            Target::Workspace(_) => "workspace".into(),
            Target::Window(_) => "open window".into(),
            Target::Action(_) => name.into(),
        })
        .collect::<Vec<_>>()
        .join(" → ")
}

fn duplicates_desktop_route(route: &Route, entries: &[Destination]) -> bool {
    use crate::destinations::{Source, Target};
    let [step] = route.steps.as_slice() else {
        return false;
    };
    let Target::Application(application) = &step.target else {
        return false;
    };
    let app = AppIdentity::new(application);
    entries.iter().any(|entry| {
        entry.source == Source::Desktop
            && entry.routes.iter().any(|desktop_route| {
                desktop_route.steps.iter().any(|desktop_step| {
                    matches!(&desktop_step.target,
                        Target::Desktop(desktop_id)
                            if app.matches(AppIdentity::new(desktop_id)))
                })
            })
    })
}

/// The session-start invitation's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Invitation {
    /// Embedders and tests that never asked for it.
    Off,
    Ready,
    /// A pick from the invitation is starting; its window has a grace period to appear.
    Launching(Instant),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InvitationView {
    Hidden,
    Close,
    Show,
}

#[derive(Debug)]
pub(crate) struct Session {
    children: Launches,
    desktop_entries: crate::desktop::EntryCache,
    paths: crate::destinations::Paths,
    table: crate::destinations::Table,
    routes: Vec<Route>,
    invitation: Invitation,
    windows: Vec<crate::destinations::Window>,
}

impl Session {
    pub(crate) fn new() -> std::io::Result<Self> {
        Ok(Self {
            children: Launches::default(),
            desktop_entries: crate::desktop::EntryCache::new()?,
            paths: crate::destinations::Paths::default(),
            table: crate::destinations::Table::default(),
            routes: Vec::new(),
            invitation: Invitation::Off,
            windows: Vec::new(),
        })
    }

    pub(crate) const fn paths(&self) -> &crate::destinations::Paths {
        &self.paths
    }
    pub(crate) const fn table(&self) -> &crate::destinations::Table {
        &self.table
    }
    pub(crate) fn windows(&self) -> &[crate::destinations::Window] {
        &self.windows
    }
    pub(crate) fn configure(&mut self, paths: crate::destinations::Paths) {
        self.paths = paths;
    }

    pub(crate) fn rebuild(
        &mut self,
        contexts: &[tehuti_protocol::Context],
        hidden: &[tehuti_core::menu::Command],
        snapshot: &tehuti_core::layout::Snapshot,
    ) -> Result<Vec<(String, String)>, String> {
        let mut table = crate::destinations::Table::read(
            &self.paths.config,
            &self.paths.projects,
            &self.paths.data,
            contexts,
            &self.windows,
        )?;
        table.add_menu(hidden);
        table.add_aspects();
        table.update_workspaces(snapshot);
        self.table = table;
        Ok(self.table.app_names())
    }

    pub(crate) fn update_workspaces(&mut self, snapshot: &tehuti_core::layout::Snapshot) {
        self.table.update_workspaces(snapshot);
    }

    pub(crate) fn update_windows(&mut self, windows: Vec<crate::destinations::Window>) -> bool {
        if windows == self.windows {
            return false;
        }
        self.table.update_windows(&windows);
        self.windows = windows;
        true
    }

    /// Builds the launcher view. It rewrites the routes through `rows`, so
    /// indices from an earlier view are stale.
    pub(crate) fn show(
        &mut self,
        request: &tehuti_core::unit_verbs::LauncherRequest,
        typed: bool,
        focused: Option<&str>,
        title: &str,
        contexts: &[tehuti_protocol::Context],
        level: tehuti_core::Level,
    ) -> tehuti_core::launcher::Launcher {
        let destinations = self.rows(request.kind, focused);
        let mut launcher = if typed {
            tehuti_core::launcher::Launcher::typed(&request.query, destinations)
        } else {
            tehuti_core::launcher::Launcher::new(&request.query, destinations, None)
        };
        let active = focused
            .and_then(|app_id| tehuti_core::own_context(contexts, app_id, title))
            .map(tehuti_protocol::Context::launcher);
        let global = contexts
            .iter()
            .find(|context| context.app_id() == "*")
            .map(tehuti_protocol::Context::launcher);
        let enabled = active
            .and_then(|settings| settings.auto_pick)
            .or_else(|| global.and_then(|settings| settings.auto_pick))
            .unwrap_or(true);
        let delay = active
            .and_then(|settings| settings.delay_ms)
            .or_else(|| global.and_then(|settings| settings.delay_ms))
            .map_or(5000, core::num::NonZeroU32::get);
        launcher.configure(enabled, core::time::Duration::from_millis(u64::from(delay)));
        let level = match level {
            tehuti_core::Level::App => "App",
            tehuti_core::Level::Columns => "Columns",
        };
        launcher.set_scope(request.kind, level, focused);
        tracing::info!(query = request.query, rows = ?launcher.list().candidates(), "launcher local ranking");
        let jev = active
            .and_then(|settings| settings.jev)
            .or_else(|| global.and_then(|settings| settings.jev))
            .unwrap_or(false);
        let key_present = std::env::var_os("TYPESAFE_API_KEY").is_some_and(|key| !key.is_empty());
        if let Some(jev_request) = launcher.jev_request(jev, key_present, level, focused) {
            // The network client is not wired yet; the local ranking stands.
            tracing::info!(?jev_request, "launcher Jev request skipped: no client");
        }
        launcher
    }

    /// Rewrites the routes that `choose` and `route` index into; call it
    /// whenever the rows shown change.
    pub(crate) fn rows(
        &mut self,
        kind: DestinationKind,
        focused: Option<&str>,
    ) -> Vec<tehuti_core::launcher::Destination> {
        let (rows, routes) = destinations(self.table.entries(), kind, focused);
        self.routes = routes;
        rows
    }

    pub(crate) fn route(&self, index: usize) -> Option<&Route> {
        self.routes.get(index)
    }

    pub(crate) fn choose(&mut self, index: usize, empty: bool, now: Instant) -> Option<Route> {
        let route = self.routes.get(index)?.clone();
        if self.invitation != Invitation::Off && empty {
            self.invitation = Invitation::Launching(now);
        }
        Some(route)
    }

    pub(crate) const fn enable_invitation(&mut self) {
        self.invitation = Invitation::Ready;
    }

    pub(crate) fn invitation(&mut self, occupied: bool, blocked: bool, now: Instant) -> InvitationView {
        if self.invitation == Invitation::Off {
            return InvitationView::Hidden;
        }
        if occupied {
            self.invitation = Invitation::Ready;
            return InvitationView::Close;
        }
        let waiting = matches!(self.invitation, Invitation::Launching(since) if now.duration_since(since) < core::time::Duration::from_secs(10));
        if waiting || blocked {
            return InvitationView::Hidden;
        }
        self.routes.clear();
        InvitationView::Show
    }

    pub(crate) fn launch_failed(&mut self) {
        if self.invitation != Invitation::Off {
            self.invitation = Invitation::Ready;
        }
    }

    pub(crate) fn control_launch(&mut self, launch: &crate::launch::Launch) -> Result<(), String> {
        self.children.start(launch, Instant::now())
    }

    pub(crate) fn installed(&self) -> Vec<String> {
        self.desktop_entries.entries().to_vec()
    }

    pub(crate) fn launch_application(&mut self, entry: &str, socket: Option<&std::ffi::OsStr>) -> bool {
        self.launch_with_token(entry, socket, None)
    }

    /// Launches an entry; a restore launch carries its token in the environment.
    pub(crate) fn launch_with_token(
        &mut self,
        entry: &str,
        socket: Option<&std::ffi::OsStr>,
        token: Option<usize>,
    ) -> bool {
        let result = socket
            .ok_or_else(|| "no compositor socket".to_owned())
            .and_then(|socket| {
                let mut launch =
                    crate::desktop::launch_for(entry, socket)?.labelled(&self.display_name(entry));
                if let Some(token) = token {
                    launch = launch.with_env(crate::session_restore::TOKEN_VARIABLE, token.to_string());
                }
                self.children.start(&launch, Instant::now())
            });
        match result {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "desktop launch failed");
                false
            }
        }
    }

    pub(crate) fn launch_restored(
        &mut self,
        window: &crate::session_restore::SavedWindow,
        socket: Option<&std::ffi::OsStr>,
        token: usize,
    ) -> bool {
        let result = socket
            .ok_or_else(|| "no compositor socket".to_owned())
            .and_then(|socket| window.launch(socket))
            .and_then(|launch| {
                self.children.start(
                    &launch
                        .labelled(&self.display_name(&window.app_id))
                        .with_env(crate::session_restore::TOKEN_VARIABLE, token.to_string()),
                    Instant::now(),
                )
            });
        if let Err(error) = result {
            tracing::warn!(%error, "restore launch failed");
            return false;
        }
        true
    }

    /// The name the launcher shows for a desktop entry id, else the id without its suffix.
    fn display_name(&self, entry: &str) -> String {
        use crate::destinations::Target;
        let app = AppIdentity::new(entry);
        self.table
            .entries()
            .iter()
            .find(|candidate| {
                candidate.routes.iter().any(|route| {
                    route
                        .steps
                        .iter()
                        .any(|step| matches!(&step.target, Target::Desktop(value) if app.matches(AppIdentity::new(value))))
                })
            })
            .map_or_else(
                || entry.strip_suffix(".desktop").unwrap_or(entry).to_owned(),
                |candidate| candidate.name.clone(),
            )
    }

    pub(crate) fn launch_url(&mut self, url: &str, socket: Option<&std::ffi::OsStr>) -> bool {
        let Some(socket) = socket else {
            return false;
        };
        let launch = Launch::new("xdg-open", "Link").arg(url).on_socket(socket);
        match self.children.start(&launch, Instant::now()) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "launcher URL failed");
                false
            }
        }
    }

    pub(crate) fn shutdown(&mut self) {
        self.children = Launches::default();
    }

    pub(crate) fn poll(&mut self, now: Instant) -> Vec<Failure> {
        let failed = self.children.poll(now);
        self.desktop_entries.poll();
        failed
    }
}

#[cfg(test)]
mod tests;
