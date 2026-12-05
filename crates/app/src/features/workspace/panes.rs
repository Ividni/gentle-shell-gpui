//! Pane creation, preview placement, focus, splits, closing and swapping.

use super::*;

impl Workspace {
    /// Puts a freshly built file, diff or history pane in the current tab: it
    /// replaces the tab's existing pane of the same kind, else splits the
    /// largest pane along its long side, else (no room for two panes) gets
    /// its own tab.
    pub(super) fn place_preview(
        &mut self,
        new: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tab().filter(|t| t.is_built()) else {
            self.push_pane_tab(new, window, cx);
            return;
        };
        let kind = self.panes.get(&new).map(|p| p.item.kind);
        let tree = tab.built_tree().unwrap();
        let preview = tree.leaves().into_iter().find(|id| {
            *id != new
                && self
                    .panes
                    .get(id)
                    .is_some_and(|p| Some(p.item.kind) == kind)
        });
        if let Some(old) = preview
            && let Some(pane) = self.panes.remove(&new)
        {
            self.panes.insert(old, pane);
            self.focus_pane(old, window, cx);
            self.schedule_save(cx);
            return;
        }
        let largest = self
            .pane_sizes(window)
            .into_iter()
            .max_by(|a, b| (a.1 * a.2).total_cmp(&(b.1 * b.2)));
        let Some((target, w, h)) = largest else {
            self.push_pane_tab(new, window, cx);
            return;
        };
        let axis = if w >= h * 1.2 {
            SplitAxis::Horizontal
        } else {
            SplitAxis::Vertical
        };
        if !fits_split(axis, w, h) {
            self.push_pane_tab(new, window, cx);
            return;
        }
        if let Some(tree) = self.tab_mut().and_then(|t| t.built_tree_mut()) {
            tree.split(&target, new, axis);
        }
        self.focus_pane(new, window, cx);
        self.schedule_save(cx);
    }

    /// Opens an already built pane as a new tab.
    pub(super) fn push_pane_tab(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A tab lives in a workspace: with none open yet, the pane's folder
        // becomes the first one, as if chosen in the explorer.
        if self.spaces.is_empty() {
            let folder = self
                .panes
                .get(&pane)
                .map_or_else(|| self.root(), |p| self.pane_cwd(p, cx));
            self.show_folder(folder, window, cx);
        }
        let id = self.alloc_id();
        let Some(space) = self.space_mut() else {
            return;
        };
        space.tabs.push(Tab {
            id,
            pinned: false,
            state: TabState::Built {
                tree: PaneTree::Leaf(pane),
                focused: pane,
            },
        });
        let index = space.tabs.len() - 1;
        self.activate(index, window, cx);
    }

    /// Approximate on-screen size of each pane in the current tab.
    pub(super) fn pane_sizes(&self, window: &Window) -> Vec<(PaneId, f32, f32)> {
        self.tab()
            .and_then(|t| t.built_tree())
            .map(|tree| self.tree_pane_sizes(tree, window))
            .unwrap_or_default()
    }

    /// Approximate on-screen size each pane of `tree` has, or would have if
    /// its tab were the one shown.
    pub(super) fn tree_pane_sizes(
        &self,
        tree: &PaneTree<PaneId>,
        window: &Window,
    ) -> Vec<(PaneId, f32, f32)> {
        let (w, h) = self.pane_area(window);
        let mut out = Vec::new();
        leaf_sizes(tree, w, h, &mut out);
        out
    }

    /// Approximate size of the area the tab's pane tree fills.
    pub(super) fn pane_area(&self, window: &Window) -> (f32, f32) {
        let viewport = window.viewport_size();
        let rem = |n: f32| f32::from(rems(n / 16.).to_pixels(window.rem_size()));
        // Vertical tabs and Files are separate columns. Keep pane hit-testing
        // and split-size calculations aligned with the actual rendered width.
        let window_px =
            f32::from(window.viewport_size().width) / (f32::from(window.rem_size()) / 16.);
        let now = std::time::Instant::now();
        let occupied = |side| {
            let (width, gap) = self.visible_sidebar_geometry(side, window_px, now);
            rem(width + gap)
        };
        let w =
            (f32::from(viewport.width) - rem(12.) - occupied(Side::Tabs) - occupied(Side::Files))
                .max(0.);
        let h = f32::from(viewport.height) - rem(super::render::TITLE_BAR_HEIGHT + 6.);
        (w, h)
    }

    // ── Workspaces ──────────────────────────────────────────────────────────

    pub(super) fn pane_cwd(&self, pane: &Pane, cx: &App) -> PathBuf {
        match &pane.session {
            Some(session) => session.read(cx).cwd().clone(),
            None => pane.cwd.clone(),
        }
    }

    /// An agent pane; its backend starts now with `start_now` (the pane is in
    /// the tab being shown), else the first time its tab is shown.
    pub(super) fn new_agent_pane(
        &mut self,
        cwd: PathBuf,
        prompt: Option<String>,
        resume: Option<PathBuf>,
        start_now: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        let session = cx.new(|cx| SessionView::new(cwd.clone(), prompt, window, cx, start_now));
        if let Some(path) = resume.clone() {
            session.update(cx, |s, cx| s.resume_when_ready(path, cx));
        }
        self.agent_pane(session, cwd, resume, window, cx)
    }

    /// A pane for the agent `session`, in `cwd`.
    pub(super) fn agent_pane(
        &mut self,
        session: Entity<SessionView>,
        cwd: PathBuf,
        resume: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        let id = self.alloc_id();
        let focus = session.read(cx).composer().read(cx).focus_handle(cx);
        let title = {
            let session = session.clone();
            Rc::new(move |cx: &App| SharedString::from(session.read(cx).title()))
        };
        let subscriptions = vec![cx.subscribe_in(
            &session,
            window,
            move |this, session, event: &SessionEvent, window, cx| {
                this.on_session_event(id, session, event, window, cx)
            },
        )];
        let mut pane = Pane {
            item: PaneItem {
                kind: PaneKind::Agent,
                view: session.clone().into(),
                focus,
                title,
                unsaved: None,
            },
            session: Some(session),
            cwd,
            path: None,
            session_file: resume,
            conversation: 0,
            title: SharedString::default(),
            running: false,
            needs_you: false,
            todo: None,
            _subscriptions: subscriptions,
        };
        pane.sync_chrome(cx);
        self.panes.insert(id, pane);
        id
    }

    /// Keep the forked live process in a new tab, restoring the original
    /// saved conversation in the old pane's layout.
    fn finish_fork(
        &mut self,
        id: PaneId,
        session: &Entity<SessionView>,
        original: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .spaces
            .iter()
            .any(|space| space.tabs.iter().any(|tab| tab.state.contains(&id)))
        {
            return;
        }
        self.reveal_pane(id, window, cx);
        let (cwd, backend) = {
            let agent = session.read(cx);
            (agent.cwd().clone(), agent.credential_backend())
        };
        let restored = self.new_agent_pane(cwd, None, Some(original), false, window, cx);
        if let Some(agent) = self
            .panes
            .get(&restored)
            .and_then(|pane| pane.session.clone())
        {
            agent.update(cx, |agent, _| agent.set_fork_backend(backend));
        }
        if let Some(tab) = self.tab_mut() {
            if let Some(tree) = tab.built_tree_mut() {
                tree.swap(&id, &restored);
            }
            if tab.focused() == Some(id) {
                tab.state.set_focused(restored);
            }
        }
        self.push_pane_tab(id, window, cx);
        self.schedule_save(cx);
    }

    /// What an agent asks of the window: pane `id` shows it (its own pane, or
    /// the canvas it floats in).
    pub(super) fn on_session_event(
        &mut self,
        id: PaneId,
        session: &Entity<SessionView>,
        event: &SessionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Another machine's agent: its files, pages and devices are there.
        if session.read(cx).is_remote() {
            match event {
                SessionEvent::OpenFile { .. } | SessionEvent::OpenWeb(_) => {
                    self.refuse_for_remote(Some(session), window, cx);
                    return;
                }
                SessionEvent::AgentWeb(_)
                | SessionEvent::DesignCanvas(_)
                | SessionEvent::Device(_)
                | SessionEvent::DeviceCommand(_) => return,
                _ => {}
            }
        }
        match event {
            // Tab titles, running dots and the saved conversation follow
            // each session; its other changes don't touch the chrome.
            SessionEvent::ChromeChanged => {
                let (file, conversation) = {
                    let session = session.read(cx);
                    (session.session_file(), session.conversation())
                };
                let Some(pane) = self.panes.get_mut(&id) else {
                    return;
                };
                // A new conversation in the pane sets apart the notices of
                // the last one.
                let changed = pane.sync_chrome(cx) || pane.conversation != conversation;
                pane.conversation = conversation;
                if pane.session_file != file {
                    pane.session_file = file;
                    self.schedule_save(cx);
                }
                // An agent that just started may have the docs skill.
                if let Some((Overlay::Docs(view), _)) = &self.overlay {
                    let (view, dir) = (view.clone(), self.docs_skill_dir(cx));
                    view.update(cx, |view, cx| view.set_skill_dir(dir, cx));
                }
                if changed {
                    // An open switcher lists every workspace's activity.
                    if let Some((Overlay::Palette(view), _)) = &self.overlay {
                        let (view, rows) = (view.clone(), self.workspace_rows());
                        view.update(cx, |view, cx| view.set_workspaces(rows, cx));
                    }
                    cx.notify();
                }
            }
            SessionEvent::AgentsPanelChanged => cx.notify(),
            SessionEvent::OpenAgentActivity(helper) => {
                self.open_agent_activity(id, session, helper.clone(), window, cx);
            }
            SessionEvent::OpenProviders => self.open_providers(window, cx),
            // A double Ctrl+C on the idle agent closes its pane as ⌘W does.
            SessionEvent::CloseRequested => self.close_pane(id, window, cx),
            SessionEvent::NewInWorkspace => {
                let root = self
                    .spaces
                    .iter()
                    .find(|space| space.tabs.iter().any(|tab| tab.state.contains(&id)))
                    .map_or_else(|| self.root(), |space| space.root.clone());
                session.update(cx, |session, cx| session.change_cwd(root, window, cx));
                self.schedule_save(cx);
            }
            SessionEvent::OpenScreen(screen) => {
                self.open_screen(*screen, Some(session.clone()), window, cx)
            }
            SessionEvent::BugReport(hint) => {
                self.open_bug_report(hint, window, cx);
            }
            SessionEvent::MusicCommand(args) => self.open_music(args, window, cx),
            SessionEvent::ForkCreated { original } => {
                if matches!(&self.overlay, Some((Overlay::Fork(view), _)) if view.read(cx).is_for(session))
                {
                    self.close_overlay(window, cx);
                }
                self.finish_fork(id, session, original.clone(), window, cx);
            }
            SessionEvent::OpenMemory(target) => {
                self.open_memory(Some(session), target.clone(), window, cx)
            }
            SessionEvent::Effort(level) => {
                if let Some(level) = crate::shared::surge::Level::of(level) {
                    self.play_surge(level, cx)
                }
            }
            SessionEvent::DesignCanvas(canvas) => {
                self.show_design_canvas(canvas.clone(), id, window, cx)
            }
            SessionEvent::Device(intent) => {
                // A device an agent starts itself still shows in the app.
                if crate::features::devices::hub(cx).read(cx).prefs().enabled {
                    let intent = intent.clone();
                    self.devices
                        .update(cx, |panel, cx| panel.follow(intent, cx));
                }
            }
            SessionEvent::DeviceCommand(command) => {
                let command = command.clone();
                self.devices
                    .update(cx, |panel, cx| panel.activity(command, cx));
            }
            SessionEvent::OpenWeb(url) => self.open_web(url.clone(), Some(id), true, window, cx),
            SessionEvent::OpenFile { path, line } => {
                self.open_file_at(path.clone(), *line, window, cx)
            }
            SessionEvent::AgentWeb(url) => {
                self.open_agent_page(url.clone(), Some(id), true, window, cx)
            }
            SessionEvent::Notice { level, message } => {
                let source = self.pane_title(id);
                let origin = notices::Origin {
                    pane: id,
                    conversation: session.read(cx).conversation(),
                };
                let (level, message) = (*level, message.clone());
                self.notices.update(cx, |store, cx| {
                    let now = std::time::Instant::now();
                    store.push(level, message, source, Some(origin), now);
                    cx.notify();
                });
                cx.notify();
            }
        }
    }

    /// A terminal or history (`target` = folder), file (`target` = file) or
    /// canvas (`target` = its file, or a folder for a new one) pane from the
    /// registered factory; a notice when there is none.
    pub(super) fn new_factory_pane(
        &mut self,
        kind: PaneKind,
        target: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        let root = self.root();
        self.new_factory_pane_at(kind, target, &root, window, cx)
    }

    fn new_factory_pane_at(
        &mut self,
        kind: PaneKind,
        target: PathBuf,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        let factories = PaneFactories::get(cx);
        let factory = match kind {
            PaneKind::Terminal => factories.terminal,
            PaneKind::File => factories.file,
            PaneKind::History => factories.history,
            PaneKind::Canvas => factories.canvas,
            PaneKind::Tower => factories.tower,
            PaneKind::Agent => None,
        };
        let Some(factory) = factory else {
            window.push_notification(
                Notification::info(format!(
                    "{} panes are not available in this build.",
                    match kind {
                        PaneKind::File => "File",
                        PaneKind::History => "Git",
                        PaneKind::Canvas => "Canvas",
                        PaneKind::Tower => "Tower",
                        _ => "Terminal",
                    }
                )),
                cx,
            );
            return None;
        };
        // A canvas started from a folder gets a new file; the folder stays
        // its cwd, so splitting from it opens the next one there too.
        let (canvas_cwd, target) = match kind {
            PaneKind::Canvas if target.extension().is_none_or(|e| e != "json") => {
                (Some(target), crate::features::canvas::new_canvas_path())
            }
            _ => (None, target),
        };
        let item = factory(target.clone(), window, cx);
        let id = self.alloc_id();
        let (cwd, path) = match kind {
            PaneKind::File => (
                target
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| root.to_path_buf()),
                Some(target),
            ),
            PaneKind::Canvas => (
                canvas_cwd.unwrap_or_else(|| root.to_path_buf()),
                Some(target),
            ),
            _ => (target, None),
        };
        // A terminal whose shell exits (`exit`, Ctrl-D) closes its pane; a
        // double Ctrl+C at its idle prompt closes it as ⌘W does.
        let subscriptions = item
            .view
            .clone()
            .downcast::<crate::features::terminal::TerminalView>()
            .ok()
            .map(|terminal| {
                cx.subscribe_in(
                    &terminal,
                    window,
                    move |this, _, event: &crate::features::terminal::TerminalEvent, window, cx| {
                        use crate::features::terminal::TerminalEvent;
                        match event {
                            TerminalEvent::Exited => this.close_pane_now(id, window, cx),
                            TerminalEvent::CloseRequested => this.close_pane(id, window, cx),
                            TerminalEvent::TitleChanged => {}
                        }
                    },
                )
            })
            .into_iter()
            .collect();
        let mut pane = Pane {
            item,
            session: None,
            cwd,
            path,
            session_file: None,
            conversation: 0,
            title: SharedString::default(),
            running: false,
            needs_you: false,
            todo: None,
            _subscriptions: subscriptions,
        };
        pane.sync_chrome(cx);
        if kind == PaneKind::Canvas
            && let Ok(canvas) = pane.item.view.clone().downcast::<CanvasView>()
        {
            canvas.update(cx, |canvas, _| canvas.set_cwd(pane.cwd.clone()));
            pane._subscriptions.push(cx.subscribe_in(
                &canvas,
                window,
                move |this, _, event: &CanvasEvent, window, cx| match event {
                    // Its agent's asks go where an agent pane's do, shown
                    // as this canvas pane.
                    CanvasEvent::AgentStarted(session) => {
                        let subscription = cx.subscribe_in(
                            session,
                            window,
                            move |this, session, event: &SessionEvent, window, cx| {
                                this.on_session_event(id, session, event, window, cx)
                            },
                        );
                        if let Some(pane) = this.panes.get_mut(&id) {
                            pane._subscriptions.push(subscription);
                        }
                    }
                },
            ));
        }
        self.panes.insert(id, pane);
        Some(id)
    }

    /// The canvas pane `id` shows, if it is one.
    pub(super) fn canvas_view(&self, id: PaneId) -> Option<Entity<CanvasView>> {
        self.panes.get(&id)?.item.view.clone().downcast().ok()
    }

    /// A pane for an already built file view of `path`.
    pub(super) fn file_pane(&mut self, item: PaneItem, path: PathBuf, cx: &App) -> PaneId {
        let id = self.alloc_id();
        let cwd = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.root());
        let mut pane = Pane {
            item,
            session: None,
            cwd,
            path: Some(path),
            session_file: None,
            conversation: 0,
            title: SharedString::default(),
            running: false,
            needs_you: false,
            todo: None,
            _subscriptions: Vec::new(),
        };
        pane.sync_chrome(cx);
        self.panes.insert(id, pane);
        id
    }

    pub(super) fn new_pane(
        &mut self,
        kind: PaneKind,
        target: PathBuf,
        prompt: Option<String>,
        resume: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        match kind {
            // Register the pane before starting its backend. Activation
            // starts shown agents after the new tab has been inserted.
            PaneKind::Agent => Some(self.new_agent_pane(target, prompt, resume, false, window, cx)),
            PaneKind::Terminal
            | PaneKind::File
            | PaneKind::History
            | PaneKind::Canvas
            | PaneKind::Tower => self.new_factory_pane(kind, target, window, cx),
        }
    }

    /// Pane `saved` of workspace `space`, in the folder it was saved in.
    /// When that folder is gone, an agent keeps it and says so (see
    /// `BackendStatus::FolderMissing`): its conversation never resumes
    /// elsewhere. A terminal, Git or Tower pane, which holds nothing to
    /// lose, opens in the workspace's folder and says so, still saved with
    /// its own.
    pub(super) fn restore_pane_in_space(
        &mut self,
        space: usize,
        saved: &SavedPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        let root = self.spaces[space].root.clone();
        let opened_in = |cx: &mut Context<Self>, window: &mut Window| {
            if saved.cwd.is_dir() {
                return saved.cwd.clone();
            }
            let instead = if root.is_dir() {
                root.clone()
            } else {
                crate::cli::default_cwd()
            };
            window.push_notification(
                Notification::warning(format!(
                    "Folder not found: {}. The {} opened in {} instead.",
                    saved.cwd.display(),
                    match saved.kind {
                        PaneKind::History => "Git pane",
                        PaneKind::Tower => "Tower pane",
                        _ => "terminal",
                    },
                    instead.display()
                )),
                cx,
            );
            instead
        };
        let id = match saved.kind {
            PaneKind::Agent => {
                let resume = saved.session.clone().filter(|p| p.exists());
                // Started once its tab is shown (see `start_shown`).
                let id = self.new_agent_pane(saved.cwd.clone(), None, resume, false, window, cx);
                if let Some(session) = self.panes.get(&id).and_then(|p| p.session.clone()) {
                    let (title, served) = (saved.title.clone(), saved.served.clone());
                    session.update(cx, |s, _| {
                        s.set_restored_title(title);
                        s.follow_served(served);
                    });
                }
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.sync_chrome(cx);
                }
                return Some(id);
            }
            PaneKind::Terminal => {
                PaneFactories::get(cx).terminal.as_ref()?;
                let cwd = opened_in(cx, window);
                self.new_factory_pane_at(PaneKind::Terminal, cwd, &root, window, cx)?
            }
            PaneKind::File => {
                let path = saved.path.clone().filter(|p| p.is_file())?;
                PaneFactories::get(cx).file.as_ref()?;
                return self.new_factory_pane_at(PaneKind::File, path, &root, window, cx);
            }
            PaneKind::Tower => {
                PaneFactories::get(cx).tower.as_ref()?;
                let cwd = opened_in(cx, window);
                self.new_factory_pane_at(PaneKind::Tower, cwd, &root, window, cx)?
            }
            PaneKind::History => {
                PaneFactories::get(cx).history.as_ref()?;
                let cwd = opened_in(cx, window);
                self.new_factory_pane_at(PaneKind::History, cwd, &root, window, cx)?
            }
            PaneKind::Canvas => {
                let path = saved.path.clone()?;
                PaneFactories::get(cx).canvas.as_ref()?;
                let id = self.new_factory_pane_at(PaneKind::Canvas, path, &root, window, cx)?;
                // Its agent works in the folder it had and picks up its
                // conversation the next time it opens (or says its folder
                // is gone, as an agent tab does).
                let resume = saved.session.clone().filter(|p| p.exists());
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.cwd = saved.cwd.clone();
                    pane.session_file = resume.clone();
                }
                if let Some(canvas) = self.canvas_view(id) {
                    canvas.update(cx, |canvas, _| {
                        canvas.set_cwd(saved.cwd.clone());
                        if let Some(resume) = resume {
                            canvas.resume_agent(resume);
                        }
                    });
                }
                return Some(id);
            }
        };
        // Saved with its own folder, wherever it opened.
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.cwd = saved.cwd.clone();
        }
        Some(id)
    }

    pub(super) fn open_tab(
        &mut self,
        kind: PaneKind,
        target: PathBuf,
        prompt: Option<String>,
        resume: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.new_pane(kind, target, prompt, resume, window, cx) else {
            return;
        };
        self.push_pane_tab(pane, window, cx);
    }

    /// Build tab `tab_index` of workspace `space_index` if it is still an
    /// unbuilt placeholder.
    pub(super) fn ensure_tab_built(
        &mut self,
        space_index: usize,
        tab_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = self
            .spaces
            .get(space_index)
            .and_then(|space| space.tabs.get(tab_index))
            .and_then(|tab| tab.state.unbuilt())
            .cloned();
        let Some(saved) = saved else {
            return;
        };
        let leaves = saved.layout.leaves();
        let mut built = Vec::new();
        let tree = saved.layout.filter_map(&mut |pane: &SavedPane| {
            let id = self.restore_pane_in_space(space_index, pane, window, cx);
            built.push(id);
            id
        });
        let Some(tree) = tree else {
            // Nothing could be restored; keep the workspace empty if this
            // was its last tab, rather than silently launching another agent.
            self.spaces[space_index].tabs.remove(tab_index);
            tab_panel::after_removal(&mut self.spaces[space_index], tab_index);
            self.prune_tab_selection(cx);
            return;
        };
        let focused = built
            .get(saved.focused.min(leaves.len().saturating_sub(1)))
            .copied()
            .flatten()
            .or_else(|| tree.leaves().first().copied())
            .unwrap_or_default();
        if let Some(tab) = self.spaces[space_index].tabs.get_mut(tab_index) {
            tab.state.set_built(tree, focused);
        }
    }

    pub(super) fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let space_index = self.current;
        let Some(space) = self.space_mut() else {
            return;
        };
        let index = index.min(space.tabs.len().saturating_sub(1));
        tab_panel::record_previous(space, index);
        space.active = index;
        // A tab that restores nothing (its file is gone) is dropped and the
        // tab shown before it (else the next one) takes its place, so the
        // shown tab is always built.
        loop {
            let active = self.spaces[space_index].active;
            if !self.spaces[space_index]
                .tabs
                .get(active)
                .is_some_and(|t| !t.is_built())
            {
                break;
            }
            self.ensure_tab_built(space_index, active, window, cx);
        }
        self.focus_active(window, cx);
        self.start_shown(window, cx);
        // One selection: the tab shown selects its machine (another
        // machine's session) or its workspace (this computer).
        self.selected_machine = self.spaces[space_index]
            .tabs
            .get(self.spaces[space_index].active)
            .and_then(|tab| self.tab_machine(&tab.state, cx));
        self.schedule_save(cx);
        cx.notify();
    }

    /// Start the backends of the shown tab's agents: restored tabs start the
    /// first time they are shown rather than all at launch.
    pub(super) fn start_shown(&self, window: &mut Window, cx: &mut App) {
        let Some(tab) = self.tab() else { return };
        for id in tab.leaves() {
            if let Some(session) = self.panes.get(&id).and_then(|p| p.session.as_ref()) {
                session.update(cx, |s, cx| s.ensure_started(window, cx));
            }
        }
    }

    /// Focus the active tab's focused pane, or the workspace's own root
    /// handle when there is no pane (an empty workspace): the root handle is
    /// what keeps the window-level shortcuts reachable there. While pane mode
    /// is on the keyboard stays on its handle, so a pane's own keys (Enter,
    /// Tab, Backspace, an IME) can't act; the highlight follows the focused
    /// pane anyway, and every way out of the mode clears it before calling
    /// this.
    pub(super) fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if self.pane_mode {
            self.pane_mode_focus.focus(window, cx);
            return;
        }
        if let Some(pane) = self.focused_pane().and_then(|id| self.panes.get(&id)) {
            pane.item.focus.focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
    }

    /// Pane mode lasts while its handle holds the keyboard. `away` (something
    /// covers the panes, or the window went to the background) ends it and
    /// hands the keyboard back to the active pane; focus leaving the handle
    /// (a click in a pane, Tab) ends it too, and whatever took the focus
    /// keeps it. Called on every render.
    pub(super) fn sync_pane_mode(
        &mut self,
        away: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pane_mode {
            return;
        }
        let parked = self.pane_mode_focus.is_focused(window);
        if away || !parked {
            self.pane_mode = false;
            if parked {
                self.focus_active(window, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn focus_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut()
            && tab.state.contains(&pane)
        {
            tab.state.set_focused(pane);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Whether a notice's pane is still open and still shows the session
    /// that sent it.
    pub(super) fn notice_reach(&self, origin: &notices::Origin) -> notices::Reach {
        origin.reach(self.panes.get(&origin.pane).map(|p| p.conversation))
    }

    /// Show the pane wherever it lives: its workspace, its tab, then focus.
    pub(super) fn reveal_pane(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.spaces.iter().enumerate().find_map(|(s, space)| {
            space
                .tabs
                .iter()
                .position(|tab| tab.state.contains(&pane))
                .map(|t| (s, t))
        });
        let Some((space, tab)) = found else {
            return;
        };
        if space != self.current {
            // Switch directly to the tab holding the pane, not the old selection.
            self.spaces[space].active = tab;
            self.switch_workspace(space, window, cx);
        } else {
            self.activate(tab, window, cx);
        }
        self.focus_pane(pane, window, cx);
    }

    /// Split the focused pane: with `what`, that kind and target; otherwise
    /// the focused pane's kind in its folder (or on its file). `before`
    /// places the new pane before the focused one (left or above).
    pub(super) fn split(
        &mut self,
        axis: SplitAxis,
        what: Option<(PaneKind, PathBuf)>,
        before: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(focused) = self.focused_pane() else {
            if !self.ask_for_workspace(window, cx) {
                let root = self.root();
                self.open_tab(PaneKind::Agent, root, None, None, window, cx);
            }
            return;
        };
        let (kind, target) = match what {
            Some(what) => what,
            None => {
                let pane = &self.panes[&focused];
                let kind = pane.item.kind;
                let target = match (kind, &pane.path) {
                    (PaneKind::File, Some(path)) => path.clone(),
                    _ => self.pane_cwd(pane, cx),
                };
                (kind, target)
            }
        };
        let Some(pane) = self.new_pane(kind, target, None, None, window, cx) else {
            return;
        };
        let room = self
            .pane_sizes(window)
            .into_iter()
            .find(|(id, ..)| *id == focused)
            .is_none_or(|(_, w, h)| fits_split(axis, w, h));
        if !room {
            self.push_pane_tab(pane, window, cx);
            return;
        }
        if let Some(tree) = self.tab_mut().and_then(|t| t.built_tree_mut()) {
            tree.insert(&focused, pane, axis, before);
        }
        self.focus_pane(pane, window, cx);
        self.schedule_save(cx);
    }

    /// Move focus to the spatial neighbour of the focused pane.
    pub(super) fn focus_neighbour(
        &mut self,
        direction: PaneDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(focused) = self.focused_pane() else {
            return;
        };
        let Some(tree) = self.tab().and_then(|t| t.built_tree()) else {
            return;
        };
        // `neighbour` wants the full size the tree fills, not the pane's.
        let (w, h) = self.pane_area(window);
        if let Some(next) = tree.neighbour(&focused, direction, w, h) {
            self.focus_pane(next, window, cx);
        }
    }

    /// Move the focused pane's nearest border in `direction` by one step
    /// (tmux `resize-pane`), keeping both sides of the changed split at
    /// least the pane minimum.
    pub(super) fn resize_pane(
        &mut self,
        direction: PaneDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const STEP: f32 = 0.05;
        let Some(focused) = self.focused_pane() else {
            return;
        };
        let (w, h) = self.pane_area(window);
        let min_px = match direction {
            PaneDirection::Left | PaneDirection::Right => MIN_PANE_WIDTH,
            PaneDirection::Up | PaneDirection::Down => MIN_PANE_HEIGHT,
        };
        let Some(tree) = self.tab_mut().and_then(|t| t.built_tree_mut()) else {
            return;
        };
        if tree.resize_toward(&focused, direction, STEP, min_px, w, h) {
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// A new pane tiled like Hyprland's dwindle: the focused pane splits
    /// along its longer side (the other one if only that fits), so panes
    /// spiral in instead of lining up in one row. No room: a new tab.
    pub(super) fn tile(
        &mut self,
        what: Option<(PaneKind, PathBuf)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = self.focused_pane();
        let axis = self
            .pane_sizes(window)
            .into_iter()
            .find(|(id, ..)| Some(*id) == focused)
            .and_then(|(_, w, h)| tile_axis(w, h))
            // No size yet, or no room either way: `split` opens a tab.
            .unwrap_or(SplitAxis::Horizontal);
        self.split(axis, what, false, window, cx);
    }

    pub(super) fn split_with_kind(
        &mut self,
        kind: PaneKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == PaneKind::Terminal && self.refuse_for_remote(None, window, cx) {
            return;
        }
        let cwd = self.active_cwd(cx);
        self.tile(Some((kind, cwd)), window, cx);
    }

    /// An agent action belongs to its issuer even when another pane now has
    /// focus. Window actions without an issuer belong to the focused pane.
    pub(super) fn refuse_for_remote(
        &self,
        source: Option<&Entity<SessionView>>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let machine = match source {
            Some(session) => session.read(cx).remote_machine().map(str::to_owned),
            None => self.focused_remote(cx),
        };
        let Some(machine) = machine else { return false };
        let reason = crate::features::remote::conversation_only(&machine);
        window.push_notification(Notification::info(reason), cx);
        true
    }

    /// Drop `moving` on `target` at `zone`: beside it on that side, or swap
    /// the two in the middle. A side whose halves wouldn't fit swaps instead.
    pub(super) fn move_pane(
        &mut self,
        moving: PaneId,
        target: PaneId,
        zone: DropZone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placement = zone.placement().filter(|(axis, _)| {
            self.pane_sizes(window)
                .into_iter()
                .find(|(id, ..)| *id == target)
                .is_none_or(|(_, w, h)| fits_split(*axis, w, h))
        });
        let Some((axis, before)) = placement else {
            self.swap_panes(moving, target, cx);
            return;
        };
        if moving == target {
            return;
        }
        if let Some(tab) = self.tab_mut()
            && let Some(tree) = tab.built_tree_mut()
        {
            let new_tree = std::mem::replace(tree, PaneTree::Leaf(moving));
            *tree = new_tree.moved(&moving, &target, axis, before);
            tab.state.set_focused(moving);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// Where tab `tab_id` dropped on pane `target` of the shown tab at `zone`
    /// would land: that edge's side, or for the middle the longer side (as
    /// ⌘D tiles). `None` when it can't: the shown tab itself, a tab of
    /// another workspace, or a target too small to halve that way.
    pub(super) fn tab_drop_zone(
        &self,
        tab_id: usize,
        target: PaneId,
        zone: DropZone,
        window: &Window,
    ) -> Option<DropZone> {
        let tabs = &self.space()?.tabs;
        let shown = self.tab()?;
        if shown.id == tab_id
            || !shown.state.contains(&target)
            || !tabs.iter().any(|t| t.id == tab_id)
        {
            return None;
        }
        let (_, w, h) = self
            .pane_sizes(window)
            .into_iter()
            .find(|(id, ..)| *id == target)?;
        match zone.placement() {
            Some((axis, _)) => fits_split(axis, w, h).then_some(zone),
            None => tile_axis(w, h).map(|axis| match axis {
                SplitAxis::Horizontal => DropZone::Right,
                SplitAxis::Vertical => DropZone::Bottom,
            }),
        }
    }

    /// Tab `tab_id` dropped on pane `target` of the shown tab at `zone` (see
    /// [`Self::tab_drop_zone`]): its panes leave it, keeping their layout,
    /// and split `target` on that side; the emptied tab is gone and its
    /// focused pane takes focus. Panes move as they are: agents keep their
    /// running session.
    pub(super) fn drop_tab_on_pane(
        &mut self,
        tab_id: usize,
        target: PaneId,
        zone: DropZone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((axis, before)) = self
            .tab_drop_zone(tab_id, target, zone, window)
            .and_then(DropZone::placement)
        else {
            return;
        };
        let space = self.current;
        let index_of = |this: &Self| this.spaces[space].tabs.iter().position(|t| t.id == tab_id);
        // A tab not shown yet is built first (it may restore nothing).
        if let Some(index) = index_of(self) {
            self.ensure_tab_built(space, index, window, cx);
        }
        let Some(index) = index_of(self) else { return };
        self.finish_tab_rename(true, window, cx);
        let source = self.spaces[space].tabs.remove(index);
        tab_panel::after_removal(&mut self.spaces[space], index);
        self.prune_tab_selection(cx);
        let TabState::Built { tree, focused } = source.state else {
            return;
        };
        if let Some(shown) = self.tab_mut().and_then(|t| t.built_tree_mut()) {
            graft(shown, &target, tree, axis, before);
        }
        self.start_shown(window, cx);
        self.focus_pane(focused, window, cx);
        self.schedule_save(cx);
    }

    /// Pane `pane` of the shown tab leaves it for a new tab right after it,
    /// which is shown. A tab's only pane stays where it is.
    pub(super) fn move_pane_to_new_tab(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.alloc_id();
        let Some(space) = self.space_mut() else {
            return;
        };
        let index = space.active;
        let Some(tab) = space.tabs.get_mut(index) else {
            return;
        };
        if !tab.state.remove_pane(&pane) {
            return;
        }
        let pinned = tab.pinned;
        space.tabs.insert(
            index + 1,
            Tab {
                id,
                pinned,
                state: TabState::Built {
                    tree: PaneTree::Leaf(pane),
                    focused: pane,
                },
            },
        );
        self.activate(index + 1, window, cx);
    }

    /// Every pane of the shown tab in a tab of its own, in reading order
    /// where the tab was: the tab keeps its first pane, the others follow
    /// it, and the tab of the pane that had focus is shown.
    pub(super) fn unsplit_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab() else { return };
        let (leaves, focused, pinned) = (tab.leaves(), tab.focused(), tab.pinned);
        let Some((&first, rest)) = leaves.split_first().filter(|(_, rest)| !rest.is_empty()) else {
            return;
        };
        let ids: Vec<usize> = rest.iter().map(|_| self.alloc_id()).collect();
        let Some(space) = self.space_mut() else {
            return;
        };
        let index = space.active;
        space.tabs[index]
            .state
            .set_built(PaneTree::Leaf(first), first);
        for (offset, (&pane, id)) in rest.iter().zip(ids).enumerate() {
            space.tabs.insert(
                index + 1 + offset,
                Tab {
                    id,
                    pinned,
                    state: TabState::Built {
                        tree: PaneTree::Leaf(pane),
                        focused: pane,
                    },
                },
            );
        }
        let shown = leaves.iter().position(|p| Some(*p) == focused);
        self.activate(index + shown.unwrap_or(0), window, cx);
    }

    /// Close `pane`, asking first when it holds unsaved edits or its agent
    /// is working or waiting on you.
    pub(super) fn close_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.unsaved_titles([pane], cx);
        let busy = self.busy_titles([pane], cx);
        if unsaved.is_empty() && busy.is_empty() {
            self.close_pane_now(pane, window, cx);
        } else {
            self.confirm_close(unsaved, busy, window, cx, move |this, window, cx| {
                this.close_pane_now(pane, window, cx)
            });
        }
    }

    /// Titles of the file panes among `panes` with edits not yet saved.
    pub(super) fn unsaved_titles(
        &self,
        panes: impl IntoIterator<Item = PaneId>,
        cx: &App,
    ) -> Vec<SharedString> {
        panes
            .into_iter()
            .filter_map(|id| self.panes.get(&id))
            .filter(|p| p.item.unsaved.as_ref().is_some_and(|u| u(cx)))
            .map(|p| (p.item.title)(cx))
            .collect()
    }

    /// Titles of the agents among `panes` in the middle of something:
    /// running a turn or waiting on a dialog. Closing one stops it; one in
    /// this machine's server goes on there, so it isn't asked about.
    pub(super) fn busy_titles(
        &self,
        panes: impl IntoIterator<Item = PaneId>,
        cx: &App,
    ) -> Vec<SharedString> {
        panes
            .into_iter()
            .filter_map(|id| self.panes.get(&id))
            .filter(|p| p.running || p.needs_you)
            .filter(|p| {
                p.session
                    .as_ref()
                    .is_none_or(|session| session.read(cx).served().is_none())
            })
            .map(|p| p.title.clone())
            .collect()
    }

    /// "Close anyway?" for files with unsaved edits and agents at work;
    /// `then` runs only on confirm.
    pub(super) fn confirm_close(
        &mut self,
        unsaved: Vec<SharedString>,
        busy: Vec<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let names = |titles: &[SharedString]| {
            titles
                .iter()
                .map(|t| format!("\u{201c}{}\u{201d}", t.trim_end_matches(" •")))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let title = match (unsaved.len(), busy.len()) {
            (0, 1) => format!("Stop {} and close it?", names(&busy)),
            (0, n) => format!("Stop {n} agents and close them?"),
            (1, 0) => format!("Close {} without saving?", names(&unsaved)),
            (n, 0) => format!("Close {n} files without saving?"),
            _ => "Close unsaved files and working agents?".to_string(),
        };
        let mut lines = Vec::new();
        if !unsaved.is_empty() {
            lines.push(format!(
                "Unsaved edits in {} are lost. {} saves first.",
                names(&unsaved),
                ui::shortcut("S")
            ));
        }
        if !busy.is_empty() {
            lines.push(format!(
                "{} {} working or waiting for your answer; closing stops {}. The \
                 conversation is kept: {} reopens it.",
                names(&busy),
                if busy.len() == 1 { "is" } else { "are" },
                if busy.len() == 1 { "it" } else { "them" },
                closed::reopen_keys(cx),
            ));
        }
        let description = lines.join(" ");
        let ok = if busy.is_empty() {
            "Close without saving"
        } else {
            "Stop and close"
        };
        let this = cx.entity().downgrade();
        let then = Rc::new(then);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, then) = (this.clone(), then.clone());
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(ok)
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let then = then.clone();
                    let _ = this.update(cx, |this, cx| then(this, window, cx));
                    true
                })
        });
    }

    pub(super) fn close_pane_now(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let space = self.current;
        let Some(index) = self
            .space()
            .and_then(|s| s.tabs.iter().position(|t| t.state.contains(&pane)))
        else {
            return;
        };
        if self.spaces[space].tabs[index].state.len() == 1 {
            self.close_tab_now(index, window, cx);
            return;
        }
        self.remember_close(space, index, &[pane], cx);
        let active = index == self.spaces[space].active;
        self.spaces[space].tabs[index].state.remove_pane(&pane);
        // Dropping a session drops its PiProcess, which shuts the backend down.
        self.panes.remove(&pane);
        if active {
            self.focus_active(window, cx);
        }
        self.announce_close(window, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    /// Close tab `index`, asking first when any of its panes holds unsaved
    /// edits or an agent at work.
    pub(super) fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tab_in_space(self.current, index, window, cx);
    }

    /// Close a tab from a sidebar row or menu, resolving its current index
    /// by identity rather than by a possibly stale row position.
    pub(super) fn close_tab_by_id(
        &mut self,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.spaces.iter().enumerate().find_map(|(space, entry)| {
            entry
                .tabs
                .iter()
                .position(|tab| tab.id == id)
                .map(|index| (space, index))
        });
        if let Some((space, index)) = target {
            self.close_tab_in_space(space, index, window, cx);
        }
    }

    /// Close tab `index` of workspace `space`. Unbuilt tabs close without
    /// a confirmation and can be reopened from the closed tab stack.
    pub(super) fn close_tab_in_space(
        &mut self,
        space: usize,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.spaces.get(space).and_then(|s| s.tabs.get(index)) else {
            return;
        };
        if !tab.is_built() {
            self.close_unbuilt_tab(space, index, window, cx);
            return;
        }
        let leaves = tab.leaves();
        let unsaved = self.unsaved_titles(leaves.clone(), cx);
        let busy = self.busy_titles(leaves, cx);
        if unsaved.is_empty() && busy.is_empty() {
            self.close_tab_now_in_space(space, index, window, cx);
        } else {
            let id = tab.id;
            self.confirm_close(unsaved, busy, window, cx, move |this, window, cx| {
                // The tab may have moved while the dialog was open.
                let index = this
                    .spaces
                    .get(space)
                    .and_then(|s| s.tabs.iter().position(|t| t.id == id));
                if let Some(index) = index {
                    this.close_tab_now_in_space(space, index, window, cx);
                }
            });
        }
    }

    fn close_unbuilt_tab(
        &mut self,
        space: usize,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (saved, tab_id, pinned) = {
            let tab = self.spaces.get(space).and_then(|s| s.tabs.get(index));
            let saved = tab.and_then(|t| t.state.unbuilt()).cloned();
            let id = tab.map(|t| t.id).unwrap_or(0);
            let pinned = tab.map(|t| t.pinned).unwrap_or(false);
            (saved, id, pinned)
        };
        let Some(saved) = saved else { return };
        let title = saved
            .layout
            .leaves()
            .get(
                saved
                    .focused
                    .min(saved.layout.leaves().len().saturating_sub(1)),
            )
            .map(super::sidebars::saved_title)
            .unwrap_or_default();
        if let Some(closed) = closed::Closed::unbuilt(space, tab_id, index, pinned, saved, title) {
            if self.closed.len() == closed::KEEP {
                self.closed.remove(0);
            }
            self.closed.push(closed);
        }
        self.spaces[space].tabs.remove(index);
        self.finish_tab_close(space, index, window, cx);
    }

    pub(super) fn close_tab_now(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tab_now_in_space(self.current, index, window, cx);
    }

    fn close_tab_now_in_space(
        &mut self,
        space: usize,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index >= self.spaces[space].tabs.len() {
            return;
        }
        let leaves = self.spaces[space].tabs[index].leaves();
        self.remember_close(space, index, &leaves, cx);
        let tab = self.spaces[space].tabs.remove(index);
        for pane in tab.leaves() {
            self.panes.remove(&pane);
        }
        self.finish_tab_close(space, index, window, cx);
    }

    fn finish_tab_close(
        &mut self,
        space: usize,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tab_panel::after_removal(&mut self.spaces[space], index);
        self.prune_tab_selection(cx);
        self.announce_close(window, cx);
        if space == self.current && !self.spaces[space].tabs.is_empty() {
            self.activate(self.spaces[space].active, window, cx);
        } else {
            // Closing the last tab leaves an empty workspace with no pane to
            // own the keyboard: keep the root handle focused so the
            // window-level shortcuts stay reachable there.
            if space == self.current {
                self.focus_active(window, cx);
            }
            self.schedule_save(cx);
            cx.notify();
            if self.spaces[space].tabs.is_empty() {
                self.after_last_tab(space, window, cx, |_, _, _, _| {});
            }
        }
    }

    pub(super) fn swap_panes(&mut self, a: PaneId, b: PaneId, cx: &mut Context<Self>) {
        if a == b {
            return;
        }
        if let Some(tab) = self.tab_mut()
            && let Some(tree) = tab.built_tree_mut()
            && tree.contains(&a)
            && tree.contains(&b)
        {
            tree.swap(&a, &b);
            self.schedule_save(cx);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{Context, EntityId, TestAppContext, Window};

    use super::super::tab_panel::tests::with_workspace;
    use super::{
        DropZone, PaneId, PaneKind, PaneTree, SavedPane, SavedTab, Space, SplitAxis, Tab, TabState,
        Workspace,
    };
    use crate::features::palette::PaletteAction;

    /// A new terminal tab, shown: its id and its pane.
    fn open_terminal_tab(
        ws: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> (usize, PaneId) {
        let root = ws.space().unwrap().root.clone();
        ws.open_tab(PaneKind::Terminal, root, None, None, window, cx);
        let tab = ws.tab().unwrap();
        (tab.id, tab.focused().unwrap())
    }

    fn views(ws: &Workspace, panes: &[PaneId]) -> Vec<EntityId> {
        panes
            .iter()
            .map(|p| ws.panes[p].item.view.entity_id())
            .collect()
    }

    fn leaf_split(axis: SplitAxis, first: PaneId, second: PaneId) -> PaneTree<PaneId> {
        PaneTree::Split {
            axis,
            ratio: 0.5,
            first: Box::new(PaneTree::Leaf(first)),
            second: Box::new(PaneTree::Leaf(second)),
        }
    }

    /// A tab dropped on a pane of the shown tab joins it on that edge's
    /// side; the middle tiles along the longer side, as ⌘D does. The dragged
    /// tab is gone and its pane, the same view, has focus.
    #[gpui::test]
    fn dropping_a_tab_on_a_pane_splits_it_on_that_side(cx: &mut TestAppContext) {
        let space = Space::new("A".into(), std::env::temp_dir());
        with_workspace(cx, vec![space], 0, |ws, window, cx| {
            let cases = [
                (DropZone::Left, SplitAxis::Horizontal, true),
                (DropZone::Right, SplitAxis::Horizontal, false),
                (DropZone::Top, SplitAxis::Vertical, true),
                (DropZone::Bottom, SplitAxis::Vertical, false),
                // The test window is wider than it is tall.
                (DropZone::Center, SplitAxis::Horizontal, false),
            ];
            for (zone, axis, before) in cases {
                let (shown, target) = open_terminal_tab(ws, window, cx);
                let (dragged, moving) = open_terminal_tab(ws, window, cx);
                let view = views(ws, &[moving]);
                let tabs = ws.space().unwrap().tabs.len();
                ws.activate(tabs - 2, window, cx);
                ws.drop_tab_on_pane(dragged, target, zone, window, cx);
                assert_eq!(ws.space().unwrap().tabs.len(), tabs - 1, "{zone:?}");
                assert!(ws.space().unwrap().tabs.iter().all(|t| t.id != dragged));
                let tab = ws.tab().unwrap();
                assert_eq!(tab.id, shown);
                let tree = if before {
                    leaf_split(axis, moving, target)
                } else {
                    leaf_split(axis, target, moving)
                };
                assert_eq!(tab.built_tree(), Some(&tree), "{zone:?}");
                assert_eq!(ws.focused_pane(), Some(moving));
                assert_eq!(views(ws, &[moving]), view);
            }
        });
    }

    /// Dropping the shown tab on itself, a tab of another workspace, or on a
    /// pane too small to halve that way changes nothing (and no zone shows);
    /// the middle of a narrow, tall pane stacks instead.
    #[gpui::test]
    fn a_tab_dropped_where_it_cannot_split_changes_nothing(cx: &mut TestAppContext) {
        let root = std::env::temp_dir();
        let mut elsewhere = Space::new("B".into(), root.clone());
        elsewhere.tabs.push(Tab {
            id: 7,
            pinned: false,
            state: TabState::Unbuilt(SavedTab {
                layout: PaneTree::Leaf(SavedPane {
                    kind: PaneKind::Terminal,
                    cwd: root.clone(),
                    path: None,
                    session: None,
                    title: None,
                    served: None,
                }),
                pinned: false,
                focused: 0,
            }),
        });
        let space = Space::new("A".into(), root);
        with_workspace(cx, vec![space, elsewhere], 0, |ws, window, cx| {
            let (shown, target) = open_terminal_tab(ws, window, cx);
            ws.split(SplitAxis::Horizontal, None, false, window, cx);
            ws.split(SplitAxis::Horizontal, None, false, window, cx);
            let narrow = ws.focused_pane().unwrap();
            let (other, moving) = open_terminal_tab(ws, window, cx);
            ws.activate(0, window, cx);
            let layout = |ws: &Workspace| {
                let tabs: Vec<usize> = ws.space().unwrap().tabs.iter().map(|t| t.id).collect();
                (
                    tabs,
                    ws.tab().unwrap().built_tree().cloned(),
                    ws.focused_pane(),
                )
            };
            let unchanged = layout(ws);
            for (tab, pane, zone) in [
                (shown, target, DropZone::Left),
                (7, target, DropZone::Left),
                (other, narrow, DropZone::Left),
                (other, narrow, DropZone::Right),
            ] {
                assert_eq!(ws.tab_drop_zone(tab, pane, zone, window), None);
                ws.drop_tab_on_pane(tab, pane, zone, window, cx);
                assert_eq!(layout(ws), unchanged, "tab {tab} on {zone:?}");
            }
            assert_eq!(ws.spaces[1].tabs.len(), 1);
            assert_eq!(
                ws.tab_drop_zone(other, narrow, DropZone::Center, window),
                Some(DropZone::Bottom)
            );
            ws.drop_tab_on_pane(other, narrow, DropZone::Center, window, cx);
            assert_eq!(ws.space().unwrap().tabs.len(), 1);
            let tree = ws.tab().unwrap().built_tree().unwrap();
            assert_eq!(tree.leaves().last(), Some(&moving));
            assert!(tree.contains(&narrow));
        });
    }

    /// Unsplit: every pane of the shown tab in a tab of its own, in reading
    /// order where the tab was; the same views, the focused one still
    /// focused.
    #[gpui::test]
    fn unsplitting_gives_every_pane_its_own_tab(cx: &mut TestAppContext) {
        let space = Space::new("A".into(), std::env::temp_dir());
        with_workspace(cx, vec![space], 0, |ws, window, cx| {
            let (left, _) = open_terminal_tab(ws, window, cx);
            let (split, first) = open_terminal_tab(ws, window, cx);
            ws.split(SplitAxis::Horizontal, None, false, window, cx);
            let second = ws.focused_pane().unwrap();
            ws.split(SplitAxis::Vertical, None, false, window, cx);
            let third = ws.focused_pane().unwrap();
            let (right, _) = open_terminal_tab(ws, window, cx);
            ws.activate(1, window, cx);
            ws.focus_pane(second, window, cx);
            let before = views(ws, &[first, second, third]);
            ws.unsplit_tab(window, cx);
            let tabs = &ws.space().unwrap().tabs;
            assert_eq!(tabs.len(), 5);
            assert_eq!([tabs[0].id, tabs[1].id, tabs[4].id], [left, split, right]);
            let trees: Vec<_> = tabs[1..4].iter().map(|t| t.built_tree().cloned()).collect();
            assert_eq!(
                trees,
                [first, second, third].map(|p| Some(PaneTree::Leaf(p)))
            );
            assert_eq!(ws.space().unwrap().active, 2);
            assert_eq!(ws.focused_pane(), Some(second));
            assert_eq!(views(ws, &[first, second, third]), before);
            // One pane: nothing to unsplit.
            ws.unsplit_tab(window, cx);
            assert_eq!(ws.space().unwrap().tabs.len(), 5);
        });
    }

    /// Move to new tab: the pane leaves its tab for a new one right after
    /// it, shown; a tab's only pane stays.
    #[gpui::test]
    fn moving_a_pane_to_a_new_tab(cx: &mut TestAppContext) {
        let space = Space::new("A".into(), std::env::temp_dir());
        with_workspace(cx, vec![space], 0, |ws, window, cx| {
            let (split, first) = open_terminal_tab(ws, window, cx);
            ws.split(SplitAxis::Horizontal, None, false, window, cx);
            let second = ws.focused_pane().unwrap();
            let (after, _) = open_terminal_tab(ws, window, cx);
            ws.activate(0, window, cx);
            let before = views(ws, &[second]);
            ws.move_pane_to_new_tab(second, window, cx);
            let tabs = &ws.space().unwrap().tabs;
            assert_eq!(tabs.len(), 3);
            assert_eq!([tabs[0].id, tabs[2].id], [split, after]);
            assert_eq!(tabs[0].built_tree(), Some(&PaneTree::Leaf(first)));
            assert_eq!(tabs[0].focused(), Some(first));
            assert_eq!(tabs[1].built_tree(), Some(&PaneTree::Leaf(second)));
            assert_eq!(ws.space().unwrap().active, 1);
            assert_eq!(ws.focused_pane(), Some(second));
            assert_eq!(views(ws, &[second]), before);
            ws.move_pane_to_new_tab(second, window, cx);
            assert_eq!(ws.space().unwrap().tabs.len(), 3);
        });
    }

    /// The palette's "Move pane to new tab" takes the focused pane out and
    /// "Unsplit tab" gives each pane of the shown tab its own.
    #[gpui::test]
    fn the_palette_moves_the_focused_pane_out_and_unsplits(cx: &mut TestAppContext) {
        let space = Space::new("A".into(), std::env::temp_dir());
        with_workspace(cx, vec![space], 0, |ws, window, cx| {
            let (_, first) = open_terminal_tab(ws, window, cx);
            ws.split(SplitAxis::Horizontal, None, false, window, cx);
            let second = ws.focused_pane().unwrap();
            ws.split(SplitAxis::Horizontal, None, false, window, cx);
            let third = ws.focused_pane().unwrap();
            ws.run_palette_action(PaletteAction::MoveToNewTab, window, cx);
            let trees = |ws: &Workspace| -> Vec<_> {
                let tabs = &ws.space().unwrap().tabs;
                tabs.iter().map(|t| t.built_tree().cloned()).collect()
            };
            assert_eq!(
                trees(ws),
                [
                    Some(leaf_split(SplitAxis::Horizontal, first, second)),
                    Some(PaneTree::Leaf(third))
                ]
            );
            assert_eq!(ws.focused_pane(), Some(third));
            ws.activate(0, window, cx);
            ws.run_palette_action(PaletteAction::UnsplitTab, window, cx);
            assert_eq!(
                trees(ws),
                [first, second, third].map(|p| Some(PaneTree::Leaf(p)))
            );
            assert_eq!(ws.focused_pane(), Some(second));
        });
    }

    /// A pane closed in a tab that later joined another one by dragging
    /// reopens alone: the panes that stayed open aren't put in a second tab.
    #[gpui::test]
    fn reopening_after_a_tab_was_dropped_keeps_each_pane_in_one_tab(cx: &mut TestAppContext) {
        let space = Space::new("A".into(), std::env::temp_dir());
        with_workspace(cx, vec![space], 0, |ws, window, cx| {
            let (_, shown) = open_terminal_tab(ws, window, cx);
            let (dragged, kept) = open_terminal_tab(ws, window, cx);
            ws.split(SplitAxis::Horizontal, None, false, window, cx);
            let closing = ws.focused_pane().unwrap();
            ws.close_pane_now(closing, window, cx);
            ws.activate(0, window, cx);
            ws.drop_tab_on_pane(dragged, shown, DropZone::Right, window, cx);
            ws.reopen_closed(window, cx);
            let tabs = &ws.space().unwrap().tabs;
            assert_eq!(tabs.len(), 2);
            for pane in ws.panes.keys() {
                let holders = tabs.iter().filter(|t| t.state.contains(pane)).count();
                assert_eq!(holders, 1, "pane {pane}");
            }
            assert!(tabs[0].state.contains(&kept));
        });
    }

    /// An agent tab restored in a folder that's gone (a removed worktree)
    /// stays there with its conversation, before and after it starts: it is
    /// saved exactly as it was, and says so itself rather than in a notice.
    #[gpui::test]
    fn a_restored_agent_keeps_a_folder_that_is_gone(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!("gs-restore-gone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let conversation = root.join("conversation.jsonl");
        std::fs::write(&conversation, "").unwrap();
        let saved = SavedPane {
            kind: PaneKind::Agent,
            cwd: root.join("shop.worktrees").join("restore-me"),
            path: None,
            session: Some(conversation),
            served: None,
            title: None,
        };
        let space = Space::new("shop".into(), root.clone());
        with_workspace(cx, vec![space], 0, move |workspace, window, cx| {
            let id = workspace
                .restore_pane_in_space(0, &saved, window, cx)
                .unwrap();
            assert_eq!(workspace.saved_pane(id, cx).as_ref(), Some(&saved));
            let session = workspace.panes[&id].session.clone().unwrap();
            session.update(cx, |session, cx| session.ensure_started(window, cx));
            assert_eq!(workspace.saved_pane(id, cx).as_ref(), Some(&saved));
            assert_eq!(window.notifications(cx).len(), 0);
        });
        std::fs::remove_dir_all(&root).unwrap();
    }
}
