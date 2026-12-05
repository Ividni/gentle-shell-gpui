//! Matching: the rows and group headers shown for the current query and
//! category, from each source.

use gpui_kit::App;
use gpui_kit::assets::IconName;

use crate::shared::ui;
use gentle_core::fuzzy::{Needle, fuzzy_score, rank_files};

use super::{Branch, Category, Line, PaletteAction, PaletteView, Row, WorkspaceRow};

impl PaletteView {
    /// Re-match the rows against the current query and category.
    pub(super) fn refresh_rows(&mut self, cx: &App) {
        let query = self.query.read(cx).value();
        if query.trim() != self.needle.text {
            self.needle = Needle::new(&query);
        }
        let typed = !self.needle.text.is_empty();
        let all = self.category == Category::All;
        let mut rows = Vec::new();
        if matches!(self.category, Category::All | Category::Workspaces) {
            rows.extend(self.workspace_rows(all, cx));
        }
        if matches!(self.category, Category::All | Category::Commands) {
            rows.extend(self.command_rows(if all { 12 } else { 80 }));
        }
        if self.category == Category::Files || (all && typed) {
            rows.extend(self.file_rows(if all { 8 } else { 60 }));
        }
        if self.category == Category::Branches || (all && typed) {
            rows.extend(self.branch_rows(if all { 5 } else { 60 }));
        }
        if !rows.is_empty() && self.selected >= rows.len() {
            self.selected = rows.len() - 1;
        }
        self.lines = Self::lines(&rows);
        self.rows = rows;
    }

    fn workspace_rows(&self, all: bool, cx: &App) -> Vec<Row> {
        let query = self.needle.text.as_str();
        let mut scored: Vec<(usize, &WorkspaceRow)> = self
            .workspaces
            .iter()
            .filter_map(|w| Some((fuzzy_score(&self.needle.lower, &w.name)?, w)))
            .collect();
        scored.sort_by_key(|(score, w)| (*score, w.index));
        let mut rows: Vec<Row> = scored
            .into_iter()
            .take(if all { 6 } else { usize::MAX })
            .map(|(_, w)| Row {
                icon: if w.current {
                    IconName::Check
                } else {
                    IconName::Layers
                },
                title: w.name.clone(),
                meta: format!(
                    "{} {}{}",
                    w.tabs,
                    if w.tabs == 1 { "tab" } else { "tabs" },
                    if w.current { " · current" } else { "" }
                ),
                detail: String::new(),
                group: "Workspaces",
                action: PaletteAction::SwitchWorkspace(w.index),
                workspace: Some(w.index),
                current: w.current,
            })
            .collect();
        if all {
            if !query.is_empty() {
                rows.extend(self.machine_rows(cx));
            }
            return rows;
        }
        let exists = self
            .workspaces
            .iter()
            .any(|w| w.name.eq_ignore_ascii_case(query));
        if !query.is_empty() && !exists {
            rows.insert(
                0,
                Row {
                    icon: IconName::Plus,
                    title: format!("Create workspace \u{201c}{query}\u{201d}"),
                    meta: String::new(),
                    detail: format!("in {}", ui::split_path(&self.root).1),
                    group: "Workspaces",
                    action: PaletteAction::CreateWorkspace {
                        name: query.to_string(),
                    },
                    workspace: None,
                    current: false,
                },
            );
        }
        // The explorer opens a folder's workspace, creating it when there is
        // none: the one way to make a workspace from another folder.
        rows.push(Row {
            icon: IconName::Folder,
            title: "Browse folders…".into(),
            meta: String::new(),
            detail: ui::with_action_keys(
                "Open or create a workspace in any folder",
                &crate::features::workspace::OpenExplorer,
                None,
                cx,
            )
            .into(),
            group: "Workspaces",
            action: PaletteAction::OpenExplorer,
            workspace: None,
            current: false,
        });
        rows.extend(self.machine_rows(cx));
        // Folders last opened or closed as workspaces, most recent first.
        rows.extend(self.recent.iter().filter_map(|folder| {
            let (parent, name) = ui::split_path(folder);
            fuzzy_score(&self.needle.lower, &name)?;
            Some(Row {
                icon: IconName::FolderClock,
                title: name,
                meta: String::new(),
                detail: parent,
                group: "Recent folders",
                action: PaletteAction::OpenFolder(folder.clone()),
                workspace: None,
                current: false,
            })
        }));
        rows
    }

    /// The machines this computer reaches, each with its sessions and,
    /// when connected, a new one: where the sidebar's Machines goes.
    fn machine_rows(&self, cx: &App) -> Vec<Row> {
        use crate::features::remote::{self, MachineState, SessionRef};
        let Some(state) = remote::get(cx) else {
            return Vec::new();
        };
        let found = |text: &str| fuzzy_score(&self.needle.lower, text).is_some();
        let mut rows = Vec::new();
        for machine in state.machines() {
            let name = &machine.saved.name;
            let named = found(name);
            let sessions: Vec<_> = machine
                .sessions
                .iter()
                .filter(|info| named || found(&info.title))
                .collect();
            if !named && sessions.is_empty() {
                continue;
            }
            let connected = machine.state == MachineState::Connected;
            let count = match machine.sessions.len() {
                1 => "1 session".to_string(),
                n => format!("{n} sessions"),
            };
            rows.push(Row {
                icon: if machine.saved.is_server() {
                    IconName::Server
                } else {
                    IconName::Monitor
                },
                title: name.clone(),
                meta: if connected {
                    count
                } else {
                    "not connected".into()
                },
                detail: String::new(),
                group: "Machines",
                action: PaletteAction::SelectMachine(machine.saved.fingerprint.clone()),
                workspace: None,
                current: false,
            });
            rows.extend(sessions.into_iter().map(|info| {
                Row {
                    icon: IconName::MessageSquare,
                    title: info.title.clone(),
                    // "waiting for you", "working", "last seen 10:42 a.m."…
                    meta: machine
                        .status(info)
                        .map(|status| status.short)
                        .unwrap_or_default(),
                    detail: format!("on {name}"),
                    group: "Machines",
                    action: PaletteAction::OpenRemoteSession(SessionRef {
                        machine: machine.saved.fingerprint.clone(),
                        machine_name: name.clone(),
                        session: info.id.clone(),
                        title: info.title.clone(),
                    }),
                    workspace: None,
                    current: false,
                }
            }));
            if connected && named {
                rows.push(Row {
                    icon: IconName::Plus,
                    title: format!("New session on {name}…"),
                    meta: String::new(),
                    detail: String::new(),
                    group: "Machines",
                    action: PaletteAction::NewRemoteSession(machine.saved.fingerprint.clone()),
                    workspace: None,
                    current: false,
                });
            }
        }
        rows
    }

    fn command_rows(&self, cap: usize) -> Vec<Row> {
        let query = self.needle.command.as_str();
        let mut scored: Vec<(usize, usize, &Row)> = self
            .commands
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let score = fuzzy_score(query, &row.title)
                    .or_else(|| fuzzy_score(query, &row.detail).map(|s| s + 500))?;
                Some((score, i, row))
            })
            .collect();
        // Keep groups together when nothing is typed.
        if !query.is_empty() {
            scored.sort_by_key(|(score, i, _)| (*score, *i));
        }
        scored
            .into_iter()
            .take(cap)
            .map(|(_, _, r)| r.clone())
            .collect()
    }

    fn file_rows(&self, cap: usize) -> Vec<Row> {
        let Some(files) = &self.files else {
            return Vec::new();
        };
        rank_files(files, &self.needle.lower, cap)
            .into_iter()
            .map(|i| {
                let file = &files[i];
                let path = &file.path;
                let (dir, name) = match file.name_at {
                    0 => (String::new(), path.clone()),
                    at => (path[..at - 1].to_string(), path[at..].to_string()),
                };
                Row {
                    icon: IconName::File,
                    title: name,
                    meta: String::new(),
                    detail: dir,
                    group: "Files",
                    action: PaletteAction::OpenFile(self.root.join(path)),
                    workspace: None,
                    current: false,
                }
            })
            .collect()
    }

    /// Local branches, the current one first. One checked out in another
    /// worktree names that folder and opens an agent tab there (a switch
    /// would fail); a folder that is gone says so and opens nothing.
    fn branch_rows(&self, cap: usize) -> Vec<Row> {
        let Some(branches) = &self.branches else {
            return Vec::new();
        };
        let mut scored: Vec<(usize, &Branch)> = branches
            .iter()
            .filter_map(|b| Some((fuzzy_score(&self.needle.lower, &b.name)?, b)))
            .collect();
        scored.sort_by_key(|(score, b)| (!b.current, *score));
        scored
            .into_iter()
            .take(cap)
            .map(|(_, b)| {
                let (icon, meta, detail, action) = match &b.worktree {
                    Some(folder) => {
                        let (prefix, leaf) = ui::split_path(folder);
                        (
                            IconName::FolderGit,
                            if b.missing {
                                "worktree folder missing"
                            } else {
                                "in worktree"
                            },
                            format!("{prefix}{leaf}"),
                            PaletteAction::OpenWorktree(folder.clone()),
                        )
                    }
                    None => (
                        if b.current {
                            IconName::Check
                        } else {
                            IconName::GitBranch
                        },
                        if b.current { "current" } else { "" },
                        String::new(),
                        PaletteAction::SwitchBranch(b.name.clone()),
                    ),
                };
                Row {
                    icon,
                    title: b.name.clone(),
                    meta: meta.into(),
                    detail,
                    group: "Branches",
                    action,
                    workspace: None,
                    current: b.current,
                }
            })
            .collect()
    }

    /// Group headers and rows in display order; the scroll container's children.
    fn lines(rows: &[Row]) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut group = "";
        for (i, row) in rows.iter().enumerate() {
            if row.group != group {
                group = row.group;
                lines.push(Line::Header(group));
            }
            lines.push(Line::Row(i));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    // Not a glob: GPUI exports a `test` attribute that would shadow `#[test]`.
    use gpui_kit::{Entity, KeyBinding, TestAppContext, VisualTestContext};

    use std::path::PathBuf;

    use super::super::{Category, PaletteAction, PaletteInput, PaletteView, WorkspaceRow};
    use crate::features::workspaces::TabLayout;

    fn workspaces(cx: &mut TestAppContext) -> (Entity<PaletteView>, &mut VisualTestContext) {
        open(cx, Category::Workspaces, Vec::new(), Vec::new())
    }

    fn open(
        cx: &mut TestAppContext,
        category: Category,
        workspaces: Vec<WorkspaceRow>,
        recent: Vec<PathBuf>,
    ) -> (Entity<PaletteView>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let input = PaletteInput {
            commands: Vec::new(),
            workspaces,
            recent,
            root: std::env::temp_dir(),
            category,
            tab_layout: TabLayout::Horizontal,
            browser_card: None,
        };
        cx.add_window_view(|window, cx| PaletteView::new(input, window, cx))
    }

    fn search(view: &Entity<PaletteView>, query: &str, cx: &mut VisualTestContext) {
        view.update_in(cx, |this, window, cx| {
            this.query
                .update(cx, |state, cx| state.set_value(query, window, cx));
            this.refresh_rows(cx);
        });
    }

    fn groups(view: &Entity<PaletteView>, cx: &VisualTestContext) -> Vec<&'static str> {
        view.read_with(cx, |this, _| {
            this.rows.iter().map(|row| row.group).collect()
        })
    }

    /// Recent folders follow the workspaces in their own group, most recent
    /// first, and open (or create) the workspace there; a query filters them
    /// by folder name. The open workspaces keep their rows as they were.
    #[gpui::test]
    fn recent_folders_follow_the_workspaces(cx: &mut TestAppContext) {
        let alpha = WorkspaceRow {
            index: 0,
            name: "alpha".into(),
            tabs: 1,
            current: true,
            activity: Default::default(),
        };
        let notes = PathBuf::from("/x/notes-app");
        let beta = PathBuf::from("/y/beta");
        let (view, cx) = open(
            cx,
            Category::Workspaces,
            vec![alpha],
            vec![notes.clone(), beta.clone()],
        );
        assert_eq!(
            titled(&view, cx),
            [
                ("alpha".into(), PaletteAction::SwitchWorkspace(0)),
                ("Browse folders…".into(), PaletteAction::OpenExplorer),
                ("notes-app".into(), PaletteAction::OpenFolder(notes)),
                ("beta".into(), PaletteAction::OpenFolder(beta.clone())),
            ]
        );
        assert_eq!(
            groups(&view, cx),
            [
                "Workspaces",
                "Workspaces",
                "Recent folders",
                "Recent folders"
            ]
        );

        search(&view, "beta", cx);
        let rows = titled(&view, cx);
        let recent: Vec<_> = rows
            .iter()
            .filter(|(_, action)| matches!(action, PaletteAction::OpenFolder(_)))
            .collect();
        assert_eq!(
            recent,
            [&("beta".to_string(), PaletteAction::OpenFolder(beta))]
        );
        assert_eq!(rows.last().map(|(title, _)| title.as_str()), Some("beta"));
    }

    /// All keeps to the open workspaces: recent folders are a Workspaces row.
    #[gpui::test]
    fn recent_folders_stay_out_of_all(cx: &mut TestAppContext) {
        let (view, cx) = open(
            cx,
            Category::All,
            Vec::new(),
            vec![PathBuf::from("/x/notes-app")],
        );
        for query in ["", "notes"] {
            search(&view, query, cx);
            assert!(
                !titled(&view, cx)
                    .iter()
                    .any(|(_, action)| matches!(action, PaletteAction::OpenFolder(_))),
                "query {query:?}"
            );
        }
    }

    fn titled(view: &Entity<PaletteView>, cx: &VisualTestContext) -> Vec<(String, PaletteAction)> {
        view.read_with(cx, |this, _| {
            this.rows
                .iter()
                .map(|row| (row.title.clone(), row.action.clone()))
                .collect()
        })
    }

    /// The details of the rows that run `action`.
    fn details(
        view: &Entity<PaletteView>,
        cx: &VisualTestContext,
        action: &PaletteAction,
    ) -> Vec<String> {
        view.read_with(cx, |this, _| {
            this.rows
                .iter()
                .filter(|row| row.action == *action)
                .map(|row| row.detail.clone())
                .collect()
        })
    }

    /// Making a workspace from a folder is the folder explorer (⌘O), the
    /// same as Browse folders: one row opens it, typed query or not, and
    /// none opens the system's folder dialog. A typed name still offers a
    /// workspace by that name in the current folder.
    #[gpui::test]
    fn a_workspace_from_a_folder_opens_the_explorer(cx: &mut TestAppContext) {
        let (view, cx) = workspaces(cx);
        for query in ["", "notes"] {
            view.update_in(cx, |this, window, cx| {
                this.query
                    .update(cx, |state, cx| state.set_value(query, window, cx));
                this.refresh_rows(cx);
            });
            let rows = titled(&view, cx);
            let explorer: Vec<_> = rows
                .iter()
                .filter(|(_, action)| *action == PaletteAction::OpenExplorer)
                .map(|(title, _)| title.as_str())
                .collect();
            assert_eq!(explorer, ["Browse folders…"], "query {query:?}");
            assert!(
                !rows
                    .iter()
                    .any(|(title, _)| title == "Create workspace from folder…"),
                "query {query:?}: {rows:?}"
            );
            let named = rows
                .iter()
                .any(|(title, _)| title == "Create workspace \u{201c}notes\u{201d}");
            assert_eq!(named, !query.is_empty(), "query {query:?}");
        }
    }

    /// Browse folders names the explorer's keys bound right now, none while
    /// nothing runs it.
    #[gpui::test]
    fn browse_folders_names_the_explorers_live_keys(cx: &mut TestAppContext) {
        let (view, cx) = workspaces(cx);
        let detail = "Open or create a workspace in any folder";
        assert_eq!(details(&view, cx, &PaletteAction::OpenExplorer), [detail]);
        cx.update(|_, cx| {
            cx.bind_keys([KeyBinding::new(
                "ctrl-alt-o",
                crate::features::workspace::OpenExplorer,
                None,
            )])
        });
        view.update(cx, |this, cx| this.refresh_rows(cx));
        let keys = if cfg!(target_os = "macos") {
            "⌃⌥O"
        } else {
            "Ctrl+Alt+O"
        };
        assert_eq!(
            details(&view, cx, &PaletteAction::OpenExplorer),
            [format!("{detail} ({keys})")]
        );
    }
}
