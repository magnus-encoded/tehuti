//! Surface membership, layout identity and placement decisions.
use tehuti_core::layout::{
    Command, Layout, LayoutConfig, LayoutError, OutputGeometry, OutputId, Rect, Slot, Snapshot, TileView,
    WindowId, WindowRules, WorkspaceId,
};

#[derive(Debug)]
struct Entry<Key, Window> {
    key: Key,
    window: Window,
    identity: WindowId,
}

#[derive(Debug)]
#[expect(
    clippy::redundant_pub_crate,
    reason = "conflicts with the workspace unreachable_pub lint"
)]
pub(crate) struct Placement<Key, Window> {
    layout: Layout,
    entries: Vec<Entry<Key, Window>>,
    early_fullscreen: Vec<Key>,
    trace: tehuti_core::layout_trace::LayoutTrace,
    next_window: u64,
    windows: tehuti_core::windows::Windows<Key>,
}

#[derive(Debug)]
#[expect(
    clippy::redundant_pub_crate,
    reason = "conflicts with the workspace unreachable_pub lint"
)]
pub(crate) struct Placed<'a, Key, Window> {
    pub key: &'a Key,
    pub window: &'a Window,
    pub identity: u64,
    pub focused: bool,
    pub helper: bool,
    pub helper_position: Option<(f64, f64)>,
    pub tile: Option<(TileView, f64)>,
}

impl<Key: Clone + Eq, Window> Placement<Key, Window> {
    pub(crate) fn new() -> Self {
        Self {
            layout: Layout::new(LayoutConfig::default()),
            entries: Vec::new(),
            early_fullscreen: Vec::new(),
            trace: tehuti_core::layout_trace::LayoutTrace::default(),
            next_window: 0,
            windows: tehuti_core::windows::Windows::new(),
        }
    }

    pub(crate) fn focused_destination(&self) -> Option<u64> {
        self.layout.snapshot().focused_window.map(|identity| identity.0)
    }

    pub(crate) fn active_tiles(&self) -> Vec<(&Window, bool)> {
        let snapshot = self.layout.snapshot();
        snapshot
            .outputs
            .iter()
            .filter_map(|output| output.workspaces.get(output.active_workspace))
            .flat_map(|workspace| &workspace.columns)
            .flat_map(|column| &column.tiles)
            .filter_map(|tile| {
                self.entries
                    .iter()
                    .find(|entry| entry.identity == tile.window)
                    .map(|entry| (&entry.window, snapshot.focused_window == Some(tile.window)))
            })
            .collect()
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        self.layout.snapshot()
    }

    pub(crate) fn resize(&mut self, geometry: OutputGeometry) -> Result<(), LayoutError> {
        if self.layout.snapshot().outputs.is_empty() {
            self.layout.add_output(OutputId(0), geometry, None)
        } else {
            self.layout.update_output(OutputId(0), geometry)
        }
    }

    /// The layout place of a restore claim: under its anchor window when that is still
    /// mapped, otherwise the saved column.
    pub(crate) fn open_at(&self, claim: crate::session_restore::Claim<Key>) -> tehuti_core::layout::OpenAt {
        use crate::session_restore::Claim;
        use tehuti_core::layout::OpenAt;
        match claim {
            Claim::Column { workspace, column } => OpenAt::Column { workspace, column },
            Claim::Under {
                anchor,
                workspace,
                column,
            } => self
                .entries
                .iter()
                .find(|entry| entry.key == anchor)
                .map_or(OpenAt::Column { workspace, column }, |entry| {
                    OpenAt::StackedUnder(entry.identity)
                }),
        }
    }

    pub(crate) fn map(&mut self, key: Key, window: Window, rules: WindowRules) -> Result<(), LayoutError> {
        self.windows.step(tehuti_core::windows::Input::Map(key.clone()));
        let identity = WindowId(self.next_window);
        self.next_window = self.next_window.saturating_add(1);
        let fullscreen = self.early_fullscreen.contains(&key);
        self.early_fullscreen.retain(|candidate| candidate != &key);
        self.layout.add_window(identity, rules)?;
        if fullscreen && let Err(error) = self.layout.set_fullscreen(identity, true) {
            tracing::warn!(%error, "initial fullscreen request failed");
        }
        self.entries.push(Entry {
            key,
            window,
            identity,
        });
        Ok(())
    }

    pub(crate) fn report_client_width(&mut self, key: &Key, width: f64) -> Result<(), LayoutError> {
        if let Some(entry) = self.entries.iter().find(|entry| &entry.key == key) {
            self.layout.report_client_width(entry.identity, width)?;
        }
        Ok(())
    }

    pub(crate) fn unmap(&mut self, key: &Key) -> Option<Window> {
        self.early_fullscreen.retain(|candidate| candidate != key);
        let index = self.entries.iter().position(|entry| &entry.key == key)?;
        let entry = self.entries.remove(index);
        self.windows.step(tehuti_core::windows::Input::Unmap(entry.key));
        if let Err(error) = self.layout.remove_window(entry.identity) {
            tracing::warn!(%error, "window removal failed");
        }
        Some(entry.window)
    }

    pub(crate) fn fullscreen(&mut self, key: &Key, fullscreen: bool) -> Result<(), LayoutError> {
        if let Some(entry) = self.entries.iter().find(|entry| &entry.key == key) {
            self.layout.set_fullscreen(entry.identity, fullscreen)
        } else {
            self.early_fullscreen.retain(|candidate| candidate != key);
            if fullscreen {
                self.early_fullscreen.push(key.clone());
            }
            Ok(())
        }
    }

    /// Ends the pending focus restore when the user has moved focus since the restore last did.
    pub(crate) fn guard_restored_focus(&self, placements: &mut crate::session_restore::Placements<Key>) {
        placements.cancel_focus_if_moved(self.focused());
    }

    /// Returns the prior focus once every restore launch has opened or expired, and the
    /// restore's report once it has settled.
    pub(crate) fn finish_restored_focus(
        &mut self,
        placements: &mut crate::session_restore::Placements<Key>,
        now: std::time::Instant,
    ) -> Option<crate::session_restore::Report> {
        if let Some(target) = placements.settled_focus(now)
            && let Err(error) = self.focus(&target)
        {
            tracing::warn!(%error, "prior focus not restored");
        }
        placements.note_focus(self.focused());
        placements.report(now)
    }

    pub(crate) fn focus(&mut self, key: &Key) -> Result<(), LayoutError> {
        if let Some(entry) = self.entries.iter().find(|entry| &entry.key == key) {
            self.layout.focus_window(entry.identity)?;
        }
        Ok(())
    }

    pub(crate) fn focus_destination(&mut self, identity: u64) -> Result<(), LayoutError> {
        self.layout.focus_window(WindowId(identity))
    }

    pub(crate) fn focus_workspace_id(&mut self, workspace: WorkspaceId) -> Result<(), LayoutError> {
        self.layout.focus_workspace_id(workspace)
    }

    pub(crate) fn is_helper(&self, key: &Key) -> bool {
        self.identity(key)
            .is_some_and(|identity| self.layout.contains_helper(WindowId(identity)))
    }

    pub(crate) fn open_helper(&mut self, key: &Key) -> Result<(), LayoutError> {
        self.entries
            .iter()
            .find(|entry| &entry.key == key)
            .map_or(Ok(()), |entry| self.layout.open_helper(entry.identity))
    }

    pub(crate) fn set_helper(&mut self, key: &Key, helper: bool) -> Result<bool, LayoutError> {
        self.entries
            .iter()
            .find(|entry| &entry.key == key)
            .map_or(Ok(false), |entry| self.layout.set_helper(entry.identity, helper))
    }

    pub(crate) fn apply(&mut self, command: Command) {
        self.layout.apply(command);
    }

    pub(crate) fn follow(&mut self, key: &Key) -> bool {
        let Some(entry) = self.entries.iter().find(|entry| &entry.key == key) else {
            return false;
        };
        let snapshot = self.layout.snapshot();
        let workspace = snapshot
            .outputs
            .iter()
            .flat_map(|output| &output.workspaces)
            .find(|workspace| {
                workspace
                    .columns
                    .iter()
                    .any(|column| column.tiles.iter().any(|tile| tile.window == entry.identity))
            })
            .map(|workspace| workspace.workspace);
        workspace.is_some_and(|workspace| self.layout.focus_workspace_id(workspace).is_ok())
    }

    pub(crate) fn preview(&self) -> Option<Rect> {
        self.layout.preview_window(WindowRules::default())
    }

    pub(crate) fn windows(&self) -> impl Iterator<Item = &Window> {
        self.entries.iter().map(|entry| &entry.window)
    }

    pub(crate) fn focused(&self) -> Option<&Key> {
        let focused = self.layout.snapshot().focused_window?;
        self.entries
            .iter()
            .find(|entry| entry.identity == focused)
            .map(|entry| &entry.key)
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn window(&self, key: &Key) -> Option<&Window> {
        self.entries
            .iter()
            .find(|entry| &entry.key == key)
            .map(|entry| &entry.window)
    }

    pub(crate) fn identity(&self, key: &Key) -> Option<u64> {
        self.entries
            .iter()
            .find(|entry| &entry.key == key)
            .map(|entry| entry.identity.0)
    }

    pub(crate) fn placed(&self, width: impl Fn(&Window) -> f64) -> Vec<Placed<'_, Key, Window>> {
        let placements = self.layout.snapshot().placements();
        self.entries
            .iter()
            .map(|entry| {
                let placement = placements
                    .iter()
                    .find(|placement| placement.window == entry.identity);
                let (tile, helper_position) = match placement.map(|placement| &placement.slot) {
                    Some(Slot::Tile { tile, border }) => (Some((tile.clone(), *border)), None),
                    Some(Slot::Helper { origin, preceding }) => {
                        let offset = preceding
                            .iter()
                            .filter_map(|helper| {
                                self.entries
                                    .iter()
                                    .find(|candidate| candidate.identity == *helper)
                                    .map(|candidate| width(&candidate.window))
                            })
                            .sum::<f64>();
                        (None, Some((core::ops::Add::add(origin.0, offset), origin.1)))
                    }
                    Some(Slot::Hidden) | None => (None, None),
                };
                Placed {
                    key: &entry.key,
                    window: &entry.window,
                    identity: entry.identity.0,
                    focused: placement.is_some_and(|placement| placement.focused),
                    helper: placement.is_some_and(|placement| placement.helper),
                    helper_position,
                    tile,
                }
            })
            .collect()
    }

    pub(crate) fn observe(
        &mut self,
        app_id: impl Fn(&Window) -> Option<String>,
    ) -> Option<tehuti_core::layout_trace::LayoutChange> {
        let entries = &self.entries;
        self.trace.observe(&self.layout.snapshot(), |identity| {
            entries
                .iter()
                .find(|entry| entry.identity == identity)
                .and_then(|entry| app_id(&entry.window))
        })
    }
}

#[cfg(test)]
mod tests;
