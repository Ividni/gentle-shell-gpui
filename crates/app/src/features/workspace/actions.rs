//! Keybinding action handlers.

use super::*;

impl Workspace {
    /// A file pane's preview followed a link to another Markdown file: show
    /// it in that pane, or beside it while the pane has unsaved edits.
    pub(super) fn on_show_in_pane(
        &mut self,
        action: &ShowInPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self
            .panes
            .iter()
            .find(|(_, pane)| pane.item.view.entity_id() == action.pane)
            .map(|(id, _)| *id)
        else {
            return;
        };
        let unsaved = self.panes[&id]
            .item
            .unsaved
            .as_ref()
            .is_some_and(|probe| probe(cx));
        let Some(factory) = PaneFactories::get(cx).file.filter(|_| !unsaved) else {
            self.open_file_beside(action.path.clone(), window, cx);
            return;
        };
        let item = factory(action.path.clone(), window, cx);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.item = item;
            pane.cwd = action
                .path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            pane.path = Some(action.path.clone());
            pane.sync_chrome(cx);
        }
        self.focus_pane(id, window, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn on_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.ask_for_workspace(window, cx) {
            return;
        }
        let cwd = self.active_cwd(cx);
        self.open_tab(PaneKind::Agent, cwd, None, None, window, cx);
    }

    pub(super) fn on_new_terminal_tab(
        &mut self,
        _: &NewTerminalTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ask_for_workspace(window, cx) || self.refuse_for_remote(None, window, cx) {
            return;
        }
        let cwd = self.active_cwd(cx);
        self.open_tab(PaneKind::Terminal, cwd, None, None, window, cx);
    }

    /// Remote access opened one of another machine's sessions: a tab of the
    /// shown workspace follows it, until it is closed. It is never saved.
    /// One of this machine's opens as a local tab on its agent.
    pub(super) fn on_open_remote_session(
        &mut self,
        action: &crate::features::remote::OpenSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A session already followed by a tab shows that tab: a second one
        // would be refused by its machine.
        if let Some(pane) = self.remote_session_pane(&action.0.machine, &action.0.session, cx) {
            self.close_overlay(window, cx);
            self.reveal_pane(pane, window, cx);
            return;
        }
        if self.ask_for_workspace(window, cx) {
            return;
        }
        let root = self.root();
        let at = action.0.clone();
        let (session, cwd) = if at.machine == gentle_core::remote_machines::THIS_MACHINE {
            let cwd = crate::features::remote::get(cx)
                .and_then(|remote| {
                    let machine = remote
                        .machines()
                        .iter()
                        .find(|m| m.saved.is_this_machine())?;
                    let listed = machine.sessions.iter().find(|s| s.id == at.session)?;
                    listed.cwd.as_deref().map(PathBuf::from)
                })
                .unwrap_or(root);
            let session = cx.new(|cx| SessionView::new_served(cwd.clone(), at.session, window, cx));
            (session, cwd)
        } else {
            let session = cx.new(|cx| SessionView::new_remote(root.clone(), at, window, cx));
            (session, root)
        };
        let pane = self.agent_pane(session, cwd, None, window, cx);
        self.close_overlay(window, cx);
        self.push_pane_tab(pane, window, cx);
    }

    pub(super) fn on_new_canvas_tab(
        &mut self,
        _: &NewCanvasTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ask_for_workspace(window, cx) {
            return;
        }
        let cwd = self.active_cwd(cx);
        self.open_tab(PaneKind::Canvas, cwd, None, None, window, cx);
    }

    pub(super) fn on_close_tab(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.space().map(|space| space.active) else {
            return;
        };
        self.close_tab(active, window, cx);
    }

    pub(super) fn on_activate_tab1(
        &mut self,
        _: &ActivateTab1,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(0, window, cx);
    }

    pub(super) fn on_activate_tab2(
        &mut self,
        _: &ActivateTab2,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(1, window, cx);
    }

    pub(super) fn on_activate_tab3(
        &mut self,
        _: &ActivateTab3,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(2, window, cx);
    }

    pub(super) fn on_activate_tab4(
        &mut self,
        _: &ActivateTab4,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(3, window, cx);
    }

    pub(super) fn on_activate_tab5(
        &mut self,
        _: &ActivateTab5,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(4, window, cx);
    }

    pub(super) fn on_activate_tab6(
        &mut self,
        _: &ActivateTab6,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(5, window, cx);
    }

    pub(super) fn on_activate_tab7(
        &mut self,
        _: &ActivateTab7,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(6, window, cx);
    }

    pub(super) fn on_activate_tab8(
        &mut self,
        _: &ActivateTab8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(7, window, cx);
    }

    /// Go to tab 9: the last tab (9 only when there are nine or more).
    pub(super) fn on_activate_tab9(
        &mut self,
        _: &ActivateTab9,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last = self.space().map_or(0, |s| s.tabs.len()).saturating_sub(1);
        self.activate(last.min(8), window, cx);
    }

    pub(super) fn on_focus_composer(
        &mut self,
        _: &FocusComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The agent pane's focus handle is its composer; for other pane kinds
        // this still focuses the active pane.
        self.focus_active(window, cx);
    }

    pub(super) fn on_focus_files(
        &mut self,
        _: &FocusFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_right_tool(LayoutTool::Files, window, cx);
        cx.emit(WorkspaceEvent::FocusSidebar(SidebarFocus::Files));
    }

    pub(super) fn on_focus_changes(
        &mut self,
        _: &FocusChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_right_tool(LayoutTool::Git, window, cx);
        cx.emit(WorkspaceEvent::FocusSidebar(SidebarFocus::Changes));
    }

    pub(super) fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let next = (space.active + 1) % space.tabs.len().max(1);
        self.activate(next, window, cx);
    }

    pub(super) fn on_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let len = space.tabs.len().max(1);
        let prev = (space.active + len - 1) % len;
        self.activate(prev, window, cx);
    }

    pub(super) fn on_next_workspace(
        &mut self,
        _: &NextWorkspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_workspace(true, window, cx);
    }

    pub(super) fn on_prev_workspace(
        &mut self,
        _: &PrevWorkspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_workspace(false, window, cx);
    }

    pub(super) fn on_next_agent(
        &mut self,
        _: &NextAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_agent(true, window, cx);
    }

    pub(super) fn on_prev_agent(
        &mut self,
        _: &PrevAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_agent(false, window, cx);
    }

    pub(super) fn on_split_right(
        &mut self,
        _: &SplitRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(SplitAxis::Horizontal, None, false, window, cx);
    }

    /// ⌘D: a new pane tiled Hyprland-style (dwindle), splitting the focused
    /// pane along its longer side.
    pub(super) fn on_tile_pane(
        &mut self,
        _: &TilePane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tile(None, window, cx);
    }

    pub(super) fn on_split_down(
        &mut self,
        _: &SplitDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(SplitAxis::Vertical, None, false, window, cx);
    }

    pub(super) fn on_new_agent_pane(
        &mut self,
        _: &NewAgentPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_with_kind(PaneKind::Agent, window, cx);
    }

    pub(super) fn on_new_terminal_pane(
        &mut self,
        _: &NewTerminalPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_with_kind(PaneKind::Terminal, window, cx);
    }

    pub(super) fn on_close_pane(
        &mut self,
        _: &ClosePane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = self.focused_pane() {
            self.close_pane(pane, window, cx);
        }
    }

    pub(super) fn on_reopen_closed(
        &mut self,
        _: &ReopenClosed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reopen_closed(window, cx);
    }

    pub(super) fn on_focus_next_pane(
        &mut self,
        _: &FocusNextPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(next) = self
            .tab()
            .and_then(|t| t.built_tree()?.cycle(&t.focused()?, true))
        {
            self.focus_pane(next, window, cx);
        }
    }

    pub(super) fn on_focus_prev_pane(
        &mut self,
        _: &FocusPrevPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self
            .tab()
            .and_then(|t| t.built_tree()?.cycle(&t.focused()?, false))
        {
            self.focus_pane(prev, window, cx);
        }
    }

    pub(super) fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_sidebar(window, cx);
    }

    /// Compact the vertical tab sidebar to its icon rail, or expand it.
    pub(super) fn on_toggle_compact_sidebar(
        &mut self,
        _: &ToggleCompactSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_sidebar_compact(cx);
    }

    pub(super) fn request_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_visible && self.files_sidebar_motion.suspended {
            self.files_sidebar_motion.requested_at = Some(std::time::Instant::now());
            cx.notify();
        } else {
            self.toggle_sidebar(window, cx);
        }
    }

    pub(super) fn on_focus_pane_left(
        &mut self,
        _: &FocusPaneLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Left, window, cx);
    }

    pub(super) fn on_focus_pane_right(
        &mut self,
        _: &FocusPaneRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Right, window, cx);
    }

    pub(super) fn on_focus_pane_up(
        &mut self,
        _: &FocusPaneUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Up, window, cx);
    }

    pub(super) fn on_focus_pane_down(
        &mut self,
        _: &FocusPaneDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_neighbour(PaneDirection::Down, window, cx);
    }

    pub(super) fn on_resize_pane_left(
        &mut self,
        _: &ResizePaneLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Left, window, cx);
    }

    pub(super) fn on_resize_pane_right(
        &mut self,
        _: &ResizePaneRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Right, window, cx);
    }

    pub(super) fn on_resize_pane_up(
        &mut self,
        _: &ResizePaneUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Up, window, cx);
    }

    pub(super) fn on_resize_pane_down(
        &mut self,
        _: &ResizePaneDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_pane(PaneDirection::Down, window, cx);
    }

    pub(super) fn on_split_left(
        &mut self,
        _: &SplitLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(SplitAxis::Horizontal, None, true, window, cx);
    }

    pub(super) fn on_split_up(&mut self, _: &SplitUp, window: &mut Window, cx: &mut Context<Self>) {
        self.split(SplitAxis::Vertical, None, true, window, cx);
    }

    pub(super) fn on_toggle_pane_mode(
        &mut self,
        _: &TogglePaneMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane_mode = !self.pane_mode;
        if self.pane_mode {
            self.pane_mode_focus.focus(window, cx);
        } else {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    pub(super) fn on_exit_pane_mode(
        &mut self,
        _: &ExitPaneMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane_mode {
            self.pane_mode = false;
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    pub fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hiding = self.sidebar_visible;
        self.files_sidebar_motion
            .retarget(self.sidebar_visible, cx.reduce_motion());
        self.sidebar_visible = !self.sidebar_visible;
        if self.sidebar_visible {
            self.files_sidebar_motion.requested_at = Some(std::time::Instant::now());
        }
        self.files_sidebar_motion.suspended = false;
        if hiding {
            // Hiding the panel must not leave focus on an element that is no
            // longer rendered: with it gone, the dispatch path never reaches
            // the workspace and every shortcut dies. Hand focus back to the
            // active pane while the old focus is still on the dispatch tree.
            self.refocus_after_sidebar_hide(window, cx);
        }
        cx.emit(WorkspaceEvent::FilesVisibilityChanged(
            self.files_sidebar_visible(),
        ));
        self.schedule_save(cx);
        cx.notify();
    }

    /// When the right sidebar closes, move focus out of it (if it was inside
    /// any view the sidebar shows) to the active pane. The container's own
    /// focus handle covers every focusable child, present and future.
    fn refocus_after_sidebar_hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.right_sidebar_focus.contains_focused(window, cx) {
            self.focus_active(window, cx);
        }
    }

    /// Files and Git only poll while their shared view is visible.
    pub fn files_sidebar_visible(&self) -> bool {
        self.sidebar_visible
            && !self.sidebar_memory_active
            && !self.sidebar_history_active
            && !self.sidebar_agents_active
    }

    pub(super) fn on_open_providers(
        &mut self,
        _: &OpenProviders,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_providers(window, cx);
    }

    /// The file view's header ✕ asks to close the pane showing it.
    pub(super) fn on_close_viewer(
        &mut self,
        action: &CloseViewer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self
            .panes
            .iter()
            .find(|(_, pane)| pane.item.view.entity_id() == action.pane)
            .map(|(id, _)| *id)
        else {
            return;
        };
        self.close_pane(id, window, cx);
    }

    /// The Git pane's file row: what a commit changed in that file, placed
    /// like a preview.
    pub(super) fn on_open_commit_diff(
        &mut self,
        action: &OpenCommitDiff,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(factory) = PaneFactories::get(cx).commit_diff else {
            return;
        };
        let item = factory(action, window, cx);
        let id = self.file_pane(item, action.root.join(&action.path), cx);
        self.place_preview(id, window, cx);
    }

    /// A new agent tab in `cwd` that starts with `prompt` (Explain with the
    /// agent, in the Git pane).
    pub(super) fn on_ask_agent(
        &mut self,
        action: &AskAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_tab(
            PaneKind::Agent,
            action.cwd.clone(),
            Some(action.prompt.clone()),
            None,
            window,
            cx,
        );
    }

    /// A terminal beside the focused pane, in `cwd`.
    pub(super) fn on_open_terminal_at(
        &mut self,
        action: &OpenTerminalAt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tile(Some((PaneKind::Terminal, action.cwd.clone())), window, cx);
    }

    pub(super) fn on_close_overlay(
        &mut self,
        _: &CloseOverlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &self.overlay {
            // An install is running: the screen stays until it ends.
            Some((Overlay::Onboarding(view), _)) if view.read(cx).busy() => {}
            Some((Overlay::Welcome(view), _)) if view.read(cx).busy(cx) => {}
            Some(_) => self.close_overlay(window, cx),
            None => {
                if let Some(session) = self.agents_overlay_session(cx) {
                    session.update(cx, |session, cx| session.close_agents_panel(cx));
                    self.focus_active(window, cx);
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }
        }
    }

    pub(super) fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let retry = match &self.overlay {
            Some((Overlay::Onboarding(view), _)) => view.read(cx).usable(),
            Some((Overlay::Welcome(view), _)) => view.read(cx).usable(cx),
            _ => false,
        };
        self.overlay = None;
        if retry {
            self.retry_failed_sessions(window, cx);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn on_open_sessions(
        &mut self,
        _: &OpenSessions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_sessions(window, cx);
    }

    pub(super) fn on_open_palette(
        &mut self,
        _: &OpenPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(Category::All, window, cx);
    }

    /// ⌘, (Ctrl+, elsewhere): Configuration, or closes it when it's open.
    pub(super) fn on_open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.overlay, Some((Overlay::Settings(_), _))) {
            self.close_overlay(window, cx);
        } else {
            self.open_settings(window, cx);
        }
    }

    pub(super) fn on_open_explorer(
        &mut self,
        _: &OpenExplorer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_explorer(window, cx);
    }

    pub(super) fn on_open_workspaces(
        &mut self,
        _: &OpenWorkspaces,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(Category::Workspaces, window, cx);
    }
}
