//! Title bar chrome, tabs, pane tree and pane rendering.

use super::badge::{Mark, workspace_avatar};
use super::menu::WorkspaceMenuSource;
use super::tab_panel::TabMenu;
use super::*;
use gpui_kit::component::Selectable as _;

impl Workspace {
    // ── Rendering ───────────────────────────────────────────────────────────

    // The chrome reads each pane's `title`/`running` snapshot, never the
    // views themselves: see `Pane::title`.
    /// The task list a tab's ring shows: its first agent's that has one.
    pub(super) fn tab_todo(&self, tab: &Tab) -> Option<crate::features::session::TodoBrief> {
        tab.leaves()
            .iter()
            .find_map(|id| self.panes.get(id).and_then(|p| p.todo.clone()))
    }

    pub(super) fn tab_running(&self, tab: &Tab) -> bool {
        tab.leaves()
            .iter()
            .any(|id| self.panes.get(id).is_some_and(|p| p.running))
    }

    /// What the agents of `space` do. A tab not built yet has no
    /// panes, so it counts as idle.
    pub(super) fn space_activity(&self, space: &Space) -> Activity {
        let mut activity = Activity::default();
        for id in space.tabs.iter().flat_map(|tab| tab.leaves()) {
            match self.panes.get(&id) {
                Some(pane) if pane.needs_you => activity.needs_you += 1,
                Some(pane) if pane.running => activity.working += 1,
                _ => {}
            }
        }
        activity
    }

    /// What the agents of the other workspaces do, for the workspace chip.
    fn elsewhere_activity(&self) -> Activity {
        let mut total = Activity::default();
        for (index, space) in self.spaces.iter().enumerate() {
            if index != self.current {
                let activity = self.space_activity(space);
                total.working += activity.working;
                total.needs_you += activity.needs_you;
            }
        }
        total
    }

    pub(super) fn pane_title(&self, id: PaneId) -> SharedString {
        self.panes
            .get(&id)
            .map(|p| p.title.clone())
            .unwrap_or_default()
    }

    /// The shown workspace's chip; none while no workspace is open.
    pub(super) fn render_workspace_chip(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let space = self.space()?;
        let name = space.name.clone();
        // Agents in the other workspaces: a dot here, details in the switcher.
        let elsewhere = self.elsewhere_activity();
        let (tip, dot) = if elsewhere.needs_you > 0 {
            (
                "Switch workspace · an agent in another one needs you",
                Some(ui::warning()),
            )
        } else if elsewhere.working > 0 {
            (
                "Switch workspace · agents are working in another one",
                Some(ui::accent()),
            )
        } else {
            ("Switch workspace", None)
        };
        let tip = ui::with_action_keys(tip, &OpenWorkspaces, None, cx);
        Some(
            h_flex()
                .id("workspace-chip")
                .h(rems(TITLE_ITEM / 16.))
                .pl(rems(5. / 16.))
                .pr(rems(6. / 16.))
                .gap(rems(7. / 16.))
                .flex_none()
                // Same shape and hover as a tab, with a lighter backing than the
                // active tab's: it labels the workspace (as in Tern) without
                // competing with it, and stays readable over a see-through
                // window or a busy backdrop.
                .rounded(rems(8. / 16.))
                .border_1()
                .border_color(ui::border().opacity(0.6))
                .bg(ui::popover_bg().opacity(0.55))
                .text_size(rems(12.5 / 16.))
                .cursor_pointer()
                .hover(|s| s.bg(ui::popover_bg().opacity(0.8)))
                .when(!self.popups_open(), |chip| {
                    chip.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })
                // Keep clicks on the chip from turning into window drags: `occlude`
                // hides the title bar's drag area from Windows' hit test, and
                // stopping the mouse-down keeps TitleBar from starting a move.
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    this.open_workspace_selector(event.position(), window, cx)
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_workspace_menu(
                            this.current,
                            WorkspaceMenuSource::Chip,
                            event.position,
                            window,
                            cx,
                        );
                    }),
                )
                .child(workspace_avatar(&Mark::of(space)))
                .map(|chip| {
                    if self.renaming_workspace(self.current, WorkspaceMenuSource::Chip) {
                        chip.child(
                            div()
                                .w(rems(160. / 16.))
                                .child(self.workspace_rename_input(cx)),
                        )
                    } else {
                        chip.child(
                            div()
                                .max_w(rems(160. / 16.))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(ui::fg())
                                .child(name),
                        )
                    }
                })
                .when_some(dot, |d, color| {
                    d.child(
                        div()
                            .size(rems(6. / 16.))
                            .flex_none()
                            .rounded_full()
                            .bg(color),
                    )
                })
                .child(
                    Icon::new(IconName::ChevronDown)
                        .xsmall()
                        .text_color(ui::faint()),
                ),
        )
    }

    pub(super) fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (tabs, shown) = self
            .space()
            .map_or((&[][..], 0), |space| (&space.tabs[..], space.active));
        let weak = cx.entity().downgrade();
        h_flex()
            .id("horizontal-tab-strip")
            .gap(px(2.))
            .min_w_0()
            .children(tabs.iter().enumerate().map(|(i, tab)| {
                let active = i == shown;
                let running = self.tab_running(tab);
                let needs_you = tab
                    .leaves()
                    .iter()
                    .any(|id| self.panes.get(id).is_some_and(|pane| pane.needs_you));
                let focused = tab.focused();
                let saved = tab.state.saved_focused();
                let kind = match (&focused, &saved) {
                    (Some(id), _) => self.panes.get(id).map(|p| p.item.kind),
                    (None, Some(saved)) => Some(saved.kind),
                    _ => None,
                }
                .unwrap_or(PaneKind::Agent);
                let count = tab.state.len();
                let title = match (&focused, &saved) {
                    (Some(id), _) => self.pane_title(*id),
                    (None, Some(saved)) => sidebars::saved_title(saved),
                    _ => SharedString::default(),
                };
                let icon_color = if active { ui::petal() } else { ui::faint() };
                let is_tab_selected = self.is_tab_selected(self.current, tab.id);
                let drag = TabDrag {
                    tab: tab.id,
                    title: title.clone(),
                };
                let tab_menu = TabMenu {
                    space: self.current,
                    id: tab.id,
                    can_rename: kind == PaneKind::Agent && tab.is_built(),
                    pinned: tab.pinned,
                    can_up: false,
                    can_down: false,
                    compact: true,
                };
                let item = h_flex()
                    .min_w_0()
                    .overflow_hidden()
                    .id(("tab", tab.id))
                    .group("tab")
                    .h(rems(TITLE_ITEM / 16.))
                    .pl(rems(10. / 16.))
                    .pr(rems(4. / 16.))
                    .gap(rems(7. / 16.))
                    .rounded(rems(8. / 16.))
                    .text_size(rems(12.5 / 16.))
                    .cursor_pointer()
                    .relative()
                    // The fill marks the active tab, like Tern; the petal icon
                    // carries the accent. The fill is the opaque popover layer
                    // with a hairline, so it reads over a see-through window
                    // and a busy backdrop alike; every tab keeps the border's
                    // width so none shifts when another is picked. A selected
                    // tab, the active one included, is ringed in petal.
                    .border_1()
                    .when(active, |this| {
                        this.bg(ui::popover_bg().opacity(0.92))
                            .border_color(ui::border())
                            .shadow_sm()
                            .text_color(ui::fg())
                    })
                    .when(!active && is_tab_selected, |this| {
                        this.bg(ui::raised()).text_color(ui::fg())
                    })
                    .when(!active && !is_tab_selected, |this| {
                        this.border_color(gpui_kit::transparent_black())
                            .text_color(ui::muted())
                            .hover(|s| s.bg(ui::surface_hover().opacity(0.6)).text_color(ui::fg()))
                    })
                    .when(is_tab_selected, |this| {
                        this.border_color(ui::petal().opacity(0.45))
                    })
                    // Keep clicks on tabs from turning into window drags (see the
                    // workspace chip).
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_tab_menu(tab_menu, event.position, window, cx);
                        }),
                    )
                    // A double-click on an agent tab renames its session.
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.on_tab_click(i, event, None, window, cx);
                    }))
                    // Drag a tab onto another to put it there.
                    .on_drag(drag, |drag, _, _, cx| {
                        cx.new(|_| DragChip(drag.title.clone()))
                    })
                    .drag_over::<TabDrag>(|style, _, _, _| style.bg(ui::petal().opacity(0.18)))
                    .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| {
                        this.move_tab(drag.tab, i, cx)
                    }))
                    .child(
                        div()
                            .size(rems(14. / 16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if running {
                                ui::pulse(
                                    div().size(rems(7. / 16.)).rounded_full().bg(ui::accent()),
                                )
                                .into_any_element()
                            } else if kind == PaneKind::Agent {
                                div()
                                    .text_size(rems(13. / 16.))
                                    .line_height(relative(1.))
                                    .text_color(icon_color)
                                    .child("❀")
                                    .into_any_element()
                            } else {
                                Icon::new(kind.icon())
                                    .small()
                                    .text_color(icon_color)
                                    .into_any_element()
                            }),
                    )
                    .child(
                        match self.renaming.as_ref().filter(|r| Some(r.pane) == focused) {
                            Some(rename) => div()
                                .w(rems(160. / 16.))
                                .h(rems(20. / 16.))
                                .px_1()
                                .flex()
                                .items_center()
                                .rounded(rems(5. / 16.))
                                .bg(ui::well())
                                // Clicks in the field edit it rather than the tab.
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_action(cx.listener(Self::cancel_tab_rename))
                                .child(Input::new(&rename.input).appearance(false).xsmall())
                                .into_any_element(),
                            None => {
                                let title = title.clone();
                                div()
                                    .id(("tab-title", tab.id))
                                    .min_w_0()
                                    .max_w(rems(180. / 16.))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                                    .when(!self.popups_open(), |d| {
                                        let title = title.clone();
                                        d.tooltip(move |window, cx| {
                                            Tooltip::new(title.clone()).build(window, cx)
                                        })
                                    })
                                    .child(title)
                                    .into_any_element()
                            }
                        },
                    )
                    .when_some(
                        crate::features::session::todo_style::tab_progress(cx)
                            .then(|| self.tab_todo(tab))
                            .flatten(),
                        |d, brief| d.child(tab_todo_ring(("tab-todo", tab.id), &brief, 14.)),
                    )
                    .when(count > 1, |d| {
                        d.child(
                            div()
                                .h(rems(1.))
                                .min_w(rems(1.))
                                .px(rems(4. / 16.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(rems(5. / 16.))
                                .bg(ui::surface_hover().opacity(0.7))
                                .text_size(rems(10. / 16.))
                                .line_height(relative(1.))
                                .text_color(ui::muted())
                                .child(count.to_string()),
                        )
                    })
                    .child(
                        div()
                            .id(("close-tab", tab.id))
                            .size(rems(18. / 16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(rems(5. / 16.))
                            .text_color(ui::faint())
                            .invisible()
                            .group_hover("tab", |s| s.visible())
                            .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(i, window, cx);
                            }))
                            .child(Icon::new(IconName::X).xsmall()),
                    )
                    .when(running && !needs_you, |d| {
                        d.child(ui::tab_work_orbit(rems(8. / 16.), cx.reduce_motion()))
                    });
                // Tabs shrink (titles end in …) so the title bar's buttons
                // keep their place in a narrow window.
                ui::appear(("tab-in", tab.id), div().flex().min_w_0().child(item))
            }))
            .child(
                div()
                    .flex_none()
                    .ml(px(2.))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(
                        title_button("new-tab", IconName::Plus)
                            .tooltip(ui::with_action_keys("New tab", &NewTab, None, cx))
                            .dropdown_menu(move |menu, window, cx| {
                                new_tab_menu(menu, weak.clone(), window, cx)
                            })
                            .on_open_change(|open, window, cx| {
                                crate::features::browser::popover_open("new-tab", *open, window, cx)
                            }),
                    ),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_empty_area_menu(event.position, window, cx);
                }),
            )
    }

    /// Pane `id`'s drop zone under a drag (`None`: the pointer left it or
    /// nothing lands there). Only this pane's own hint is its to clear.
    fn set_drop_hint(&mut self, id: PaneId, zone: Option<DropZone>, cx: &mut Context<Self>) {
        match zone.map(|zone| (id, zone)) {
            Some(hint) if self.drop_hint != Some(hint) => {
                self.drop_hint = Some(hint);
                cx.notify();
            }
            None if self.drop_hint.is_some_and(|(pane, _)| pane == id) => {
                self.drop_hint = None;
                cx.notify();
            }
            _ => {}
        }
    }

    /// One title-bar button for the focused pane's layout: tile, split,
    /// unsplit and close, each named with its shortcut (the menu takes arrow
    /// keys too).
    pub(super) fn render_layout_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let split = self.tab().is_some_and(|tab| tab.state.len() > 1);
        let target = self
            .focused_pane()
            .map(|id| self.pane_title(id))
            .unwrap_or_default()
            .trim_end_matches(" •")
            .to_string();
        div()
            .debug_selector(|| "title-layout-trigger".into())
            // Clicks here are not title-bar drags.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                title_button("title-layout", IconName::LayoutDashboard)
                    .tooltip("Panes: tile, split, unsplit or close the focused one")
                    .dropdown_menu(move |menu, window, cx| {
                        type Act = fn(&mut Workspace, &mut Window, &mut Context<Workspace>);
                        let entry = |icon: IconName,
                                     label: &'static str,
                                     detail: &'static str,
                                     keys: Option<SharedString>,
                                     act: Act| {
                            let weak = weak.clone();
                            PopupMenuItem::element(move |_, _| {
                                menu_row(icon, label, detail, keys.clone())
                            })
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |this, cx| act(this, window, cx));
                            })
                        };
                        let close = {
                            let weak = weak.clone();
                            let target = target.clone();
                            let keys = ui::action_keys(&ClosePane, None, cx);
                            PopupMenuItem::element(move |_, _| {
                                h_flex()
                                    .debug_selector(|| "layout-close".into())
                                    .gap_2p5()
                                    .py_0p5()
                                    .w_full()
                                    .child(Icon::new(IconName::X).small().text_color(ui::danger()))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .child(format!("Close \u{201c}{target}\u{201d}")),
                                    )
                                    .when_some(keys.clone(), |d, keys| d.child(ui::kbd(keys)))
                            })
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.on_close_pane(&ClosePane, window, cx)
                                });
                            })
                        };
                        let menu = menu
                            .min_w(rems(280. / 16.).to_pixels(window.rem_size()))
                            .item(entry(
                                IconName::LayoutDashboard,
                                "New pane, tiled",
                                "Same kind, beside the focused one",
                                ui::action_keys(&TilePane, None, cx),
                                |this, window, cx| this.on_tile_pane(&TilePane, window, cx),
                            ))
                            .item(entry(
                                IconName::Columns2,
                                "Split right",
                                "Same kind, to the right",
                                ui::action_keys(&SplitRight, None, cx),
                                |this, window, cx| {
                                    this.split(SplitAxis::Horizontal, None, false, window, cx)
                                },
                            ))
                            .item(entry(
                                IconName::Rows2,
                                "Split down",
                                "Same kind, below",
                                ui::action_keys(&SplitDown, None, cx),
                                |this, window, cx| this.on_split_down(&SplitDown, window, cx),
                            ))
                            .item(entry(
                                IconName::Bot,
                                "Split with agent",
                                "New agent pane",
                                None,
                                |this, window, cx| {
                                    this.on_new_agent_pane(&NewAgentPane, window, cx)
                                },
                            ))
                            .item(entry(
                                IconName::SquareTerminal,
                                "Split with terminal",
                                "New terminal pane",
                                None,
                                |this, window, cx| {
                                    this.on_new_terminal_pane(&NewTerminalPane, window, cx)
                                },
                            ));
                        // Back out of a split: only a tab with several panes has one.
                        let menu = if split {
                            menu.separator()
                                .item(entry(
                                    IconName::ExternalLink,
                                    "Move to new tab",
                                    "The focused pane, in a tab of its own",
                                    None,
                                    |this, window, cx| {
                                        if let Some(pane) = this.focused_pane() {
                                            this.move_pane_to_new_tab(pane, window, cx)
                                        }
                                    },
                                ))
                                .item(entry(
                                    IconName::Ungroup,
                                    "Unsplit tab",
                                    "Every pane in a tab of its own",
                                    None,
                                    |this, window, cx| this.unsplit_tab(window, cx),
                                ))
                        } else {
                            menu
                        };
                        menu.separator().item(close)
                    })
                    .on_open_change(|open, window, cx| {
                        crate::features::browser::popover_open("title-layout", *open, window, cx)
                    }),
            )
    }

    pub(super) fn render_screens_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let open_screen = matches!(
            self.overlay,
            Some((
                Overlay::Settings(_)
                    | Overlay::Profiles(_)
                    | Overlay::Memory(_)
                    | Overlay::Sessions(_)
                    | Overlay::Providers(_),
                _
            ))
        );
        div()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                title_button("title-screens", IconName::Settings)
                    .selected(open_screen)
                    .tooltip(ui::with_action_keys(
                        "Configuration, profiles, memory, sessions, providers",
                        &OpenSettings,
                        None,
                        cx,
                    ))
                    .dropdown_menu(move |menu, window, cx| {
                        type Open = fn(&mut Workspace, &mut Window, &mut Context<Workspace>);
                        let entry = |icon: IconName,
                                     label: &'static str,
                                     detail: &'static str,
                                     keys: Option<SharedString>,
                                     open: Open| {
                            let weak = weak.clone();
                            PopupMenuItem::element(move |_, _| {
                                menu_row(icon, label, detail, keys.clone())
                            })
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |this, cx| open(this, window, cx));
                            })
                        };
                        menu.min_w(rems(280. / 16.).to_pixels(window.rem_size()))
                            .item(entry(
                                IconName::Settings,
                                "Configuration",
                                "Theme, models, integrations, updates",
                                ui::action_keys(&OpenSettings, None, cx),
                                |this, window, cx| this.open_settings(window, cx),
                            ))
                            .item(entry(
                                IconName::Route,
                                "Profiles",
                                "Model and effort per agent",
                                None,
                                |this, window, cx| this.open_profiles(window, cx),
                            ))
                            .item(entry(
                                IconName::Brain,
                                "Memory",
                                "Engram observations",
                                None,
                                |this, window, cx| {
                                    this.open_memory(None, Default::default(), window, cx)
                                },
                            ))
                            .item(entry(
                                IconName::RotateCcwClock,
                                "Sessions",
                                "Resume a past session",
                                ui::action_keys(&OpenSessions, None, cx),
                                |this, window, cx| this.open_sessions(window, cx),
                            ))
                            .item(entry(
                                IconName::KeyRound,
                                "Providers",
                                "Sign-in and API keys",
                                ui::action_keys(&OpenProviders, None, cx),
                                |this, window, cx| this.open_providers(window, cx),
                            ))
                    })
                    .on_open_change(|open, window, cx| {
                        crate::features::browser::popover_open("title-screens", *open, window, cx)
                    }),
            )
    }

    pub(super) fn render_tree(
        &self,
        tab: &Tab,
        node: &PaneTree<PaneId>,
        path: &mut Vec<bool>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            PaneTree::Leaf(id) => self.render_pane(tab, *id, window, cx),
            PaneTree::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let axis = *axis;
                let horizontal = axis == SplitAxis::Horizontal;
                path.push(false);
                let first = self.render_tree(tab, first, path, window, cx);
                path.pop();
                path.push(true);
                let second = self.render_tree(tab, second, path, window, cx);
                path.pop();
                let key = path
                    .iter()
                    .map(|b| if *b { '1' } else { '0' })
                    .collect::<String>();
                let drag = DividerDrag {
                    tab: tab.id,
                    path: path.clone(),
                };
                let (tab_id, here) = (tab.id, path.clone());
                let cell = |child: AnyElement, share: f32| {
                    div()
                        .flex()
                        // Zero basis, grow by share: the space left after the
                        // divider splits exactly at the ratio.
                        .flex_basis(px(0.))
                        .flex_grow(share)
                        .flex_shrink(1.)
                        .min_w_0()
                        .min_h_0()
                        .when(horizontal, |d| d.h_full())
                        .when(!horizontal, |d| d.w_full())
                        .child(child)
                };
                div()
                    .flex()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .when(horizontal, |d| d.flex_row())
                    .when(!horizontal, |d| d.flex_col())
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<DividerDrag>, _, cx| {
                            let drag = event.drag(cx);
                            if drag.tab != tab_id || drag.path != here {
                                return;
                            }
                            let bounds = event.bounds;
                            let position = event.event.position;
                            let share = if horizontal {
                                (position.x - bounds.left()) / bounds.size.width
                            } else {
                                (position.y - bounds.top()) / bounds.size.height
                            };
                            // Keep both sides at least the minimum pane size
                            // (when the split has room for that at all).
                            let (total, min) = if horizontal {
                                (f32::from(bounds.size.width), MIN_PANE_WIDTH)
                            } else {
                                (f32::from(bounds.size.height), MIN_PANE_HEIGHT)
                            };
                            let bound = min / total.max(1.);
                            let share = if bound < 0.5 {
                                share.clamp(bound, 1. - bound)
                            } else {
                                share
                            };
                            let path = here.clone();
                            if let Some(tab) = this.tab_mut()
                                && tab.id == tab_id
                                && tab
                                    .built_tree_mut()
                                    .is_some_and(|tree| tree.set_ratio(&path, share))
                            {
                                this.schedule_save(cx);
                                cx.notify();
                            }
                        },
                    ))
                    .child(cell(first, *ratio))
                    .child(
                        div()
                            .id(SharedString::from(format!("divider-{}-{key}", tab.id)))
                            .group("divider")
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(horizontal, |d| {
                                d.w(px(DIVIDER)).h_full().cursor_col_resize()
                            })
                            .when(!horizontal, |d| {
                                d.h(px(DIVIDER)).w_full().cursor_row_resize()
                            })
                            .on_drag(drag, |_, _, _, cx| cx.new(|_| Invisible))
                            .child(crate::shared::floating::divider_handle(
                                "divider", horizontal,
                            )),
                    )
                    .child(cell(second, 1.0 - *ratio))
                    .into_any_element()
            }
        }
    }

    pub(super) fn render_pane(
        &self,
        tab: &Tab,
        id: PaneId,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(pane) = self.panes.get(&id) else {
            return div().into_any_element();
        };
        let tiled = tab.state.len() > 1;
        let focused = tiled && tab.focused() == Some(id);
        let title = pane.title.clone();
        let body = div()
            .id(("pane", id))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .rounded_xl()
            .bg(ui::panel())
            // The edge Panel borders chose (neutral by default, clear when
            // Off); a split's focused pane shows the petal instead. The width
            // stays so focus and setting changes don't shift content.
            .border_1()
            .border_color(if focused {
                ui::petal().opacity(0.45)
            } else {
                crate::shared::panel_borders::edge(cx)
            })
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                if let Some(tab) = this.tab_mut()
                    && tab.focused() != Some(id)
                    && tab.state.contains(&id)
                {
                    tab.state.set_focused(id);
                    cx.notify();
                }
            }))
            // Dragging a pane over this one: track which zone the pointer is
            // in (only while it's over this pane, and never over itself).
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<PaneDrag>, _, cx| {
                    let bounds = event.bounds;
                    let position = event.event.position;
                    let zone =
                        (bounds.contains(&position) && event.drag(cx).pane != id).then(|| {
                            let x = (position.x - bounds.left()) / bounds.size.width;
                            let y = (position.y - bounds.top()) / bounds.size.height;
                            DropZone::at(x, y)
                        });
                    this.set_drop_hint(id, zone, cx);
                }),
            )
            .on_drop(cx.listener(move |this, drag: &PaneDrag, window, cx| {
                let zone = this
                    .drop_hint
                    .take()
                    .filter(|(pane, _)| *pane == id)
                    .map_or(DropZone::Center, |(_, zone)| zone);
                this.move_pane(drag.pane, id, zone, window, cx);
            }))
            // Dragging a tab of this workspace (sidebar or tab bar) over this
            // pane: the side it would split, when there is room for it.
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<TabDrag>, window, cx| {
                    let bounds = event.bounds;
                    let position = event.event.position;
                    let zone = bounds
                        .contains(&position)
                        .then(|| {
                            let x = (position.x - bounds.left()) / bounds.size.width;
                            let y = (position.y - bounds.top()) / bounds.size.height;
                            this.tab_drop_zone(event.drag(cx).tab, id, DropZone::at(x, y), window)
                        })
                        .flatten();
                    this.set_drop_hint(id, zone, cx);
                }),
            )
            .on_drop(cx.listener(move |this, drag: &TabDrag, window, cx| {
                if let Some((_, zone)) = this.drop_hint.take().filter(|(pane, _)| *pane == id) {
                    this.drop_tab_on_pane(drag.tab, id, zone, window, cx);
                }
            }))
            // The pink border alone marks focus: a straight accent line on top
            // can't follow the rounded corners now that panes have no header.
            // Cached: a notify elsewhere (another pane, the chrome) reuses this
            // pane's last frame instead of rebuilding it.
            .child(
                div().flex_1().min_h_0().child(
                    pane.item
                        .view
                        .clone()
                        .cached(StyleRefinement::default().size_full()),
                ),
            )
            // An agent's live indicators, over it: their frames redraw the
            // layer and this window, while the agent's view stays cached.
            .children(
                pane.session
                    .as_ref()
                    .map(|session| session.read(cx).live_layer()),
            )
            .children(
                self.drop_hint
                    .filter(|(pane, _)| *pane == id && cx.has_active_drag())
                    .map(|(_, zone)| drop_overlay(zone)),
            );
        // The grip: a pill straddling the pane's top edge (outside the
        // clipped body); drag it onto another pane's edge to move the pane
        // there, or onto its middle to swap the two.
        let grip = h_flex()
            .absolute()
            // Inside the ~4 px gap under the title bar, not over the tabs.
            .top(rems(-4. / 16.))
            .left_0()
            .right_0()
            .justify_center()
            .child(
                div()
                    .id(("pane-grip", id))
                    .w(rems(34. / 16.))
                    .h(rems(14. / 16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(ui::surface())
                    .border_1()
                    .border_color(if focused {
                        ui::petal().opacity(0.45)
                    } else {
                        ui::border()
                    })
                    .text_color(ui::faint())
                    .cursor_grab()
                    .invisible()
                    .when(focused, |d| d.visible())
                    .group_hover(SharedString::from(format!("pane-wrap-{id}")), |s| {
                        s.visible()
                    })
                    .hover(|s| s.text_color(ui::fg()).border_color(ui::border_strong()))
                    .on_drag(
                        PaneDrag {
                            pane: id,
                            title: title.clone(),
                        },
                        |drag, _, _, cx| cx.new(|_| DragChip(drag.title.clone())),
                    )
                    .child(Icon::new(IconName::GripHorizontal).xsmall()),
            );
        ui::appear(
            ("pane-in", id),
            div()
                .group(SharedString::from(format!("pane-wrap-{id}")))
                .relative()
                .flex()
                .size_full()
                .child(body)
                .when(tiled, |d| d.child(grip)),
        )
        .into_any_element()
    }

    pub(super) fn render_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        match self.tab() {
            Some(tab) => match tab.built_tree() {
                Some(tree) => {
                    let mut path = Vec::new();
                    self.render_tree(tab, tree, &mut path, window, cx)
                }
                // `activate` builds the shown tab before it is drawn.
                None => div().into_any_element(),
            },
            // No workspace yet: the explorer chooses the first one.
            None if self.spaces.is_empty() => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .text_sm()
                .text_color(ui::muted())
                .child("No workspace open")
                .child(
                    Button::new("empty-open-folder")
                        .primary()
                        .small()
                        .icon(Icon::new(IconName::FolderOpen))
                        .label("Open folder")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.on_open_explorer(&OpenExplorer, window, cx)
                        })),
                )
                .into_any_element(),
            None => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .text_sm()
                .text_color(ui::muted())
                .child("No agents in this workspace yet")
                .child(
                    Button::new("empty-new-tab")
                        .primary()
                        .small()
                        .icon(Icon::new(IconName::Plus))
                        .label("Open agent")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.on_new_tab(&NewTab, window, cx)),
                        ),
                )
                .into_any_element(),
        }
    }
}

/// Height of the title bar's pills, tabs and buttons.
pub(super) const TITLE_ITEM: f32 = 28.;

/// A quiet square icon button for the title bar.
pub(super) fn title_button(id: &'static str, icon: IconName) -> Button {
    Button::new(id).ghost().xsmall().icon(Icon::new(icon))
}

/// The new-tab menu (Agent, Terminal, Canvas, Tower), shared by the title
/// bar's + and the vertical navigator's.
pub(super) fn new_tab_menu(
    menu: PopupMenu,
    weak: WeakEntity<Workspace>,
    window: &Window,
    cx: &App,
) -> PopupMenu {
    let item =
        |icon: IconName, label: &'static str, detail: &'static str, keys: Option<SharedString>| {
            PopupMenuItem::element(move |_, _| menu_row(icon, label, detail, keys.clone()))
        };
    let (agent, terminal, canvas, tower) = (weak.clone(), weak.clone(), weak.clone(), weak);
    menu.min_w(rems(260. / 16.).to_pixels(window.rem_size()))
        .item(
            item(
                IconName::Bot,
                "Agent tab",
                "Gentle Shell in this folder",
                ui::action_keys(&NewTab, None, cx),
            )
            .on_click(move |_, window, cx| {
                let _ = agent.update(cx, |this, cx| this.on_new_tab(&NewTab, window, cx));
            }),
        )
        .item(
            item(
                IconName::SquareTerminal,
                "Terminal tab",
                "A shell in this folder",
                ui::action_keys(&NewTerminalTab, None, cx),
            )
            .on_click(move |_, window, cx| {
                let _ = terminal.update(cx, |this, cx| {
                    this.on_new_terminal_tab(&NewTerminalTab, window, cx)
                });
            }),
        )
        .item(
            item(
                IconName::PenTool,
                "Canvas tab",
                "A whiteboard: ink, shapes, notes",
                ui::action_keys(&NewCanvasTab, None, cx),
            )
            .on_click(move |_, window, cx| {
                let _ = canvas.update(cx, |this, cx| {
                    this.on_new_canvas_tab(&NewCanvasTab, window, cx)
                });
            }),
        )
        .item(
            item(
                IconName::Building2,
                "Tower tab",
                "Gentle Tower: every session as a floor",
                None,
            )
            .on_click(move |_, window, cx| {
                let _ = tower.update(cx, |this, cx| this.open_tower(window, cx));
            }),
        )
}

/// A two-line menu entry: icon, label, muted description, the keys bound to
/// it (none when `keys` is `None`; see `ui::action_keys`).
pub(super) fn menu_row(
    icon: IconName,
    label: &'static str,
    detail: &'static str,
    keys: Option<SharedString>,
) -> impl IntoElement {
    h_flex()
        .debug_selector(move || label.into())
        .gap_2p5()
        .py_0p5()
        .w_full()
        .child(
            div()
                .size(rems(26. / 16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .border_1()
                .border_color(ui::border_strong())
                .bg(ui::well())
                .text_color(ui::petal())
                .child(Icon::new(icon).small()),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().text_color(ui::fg()).child(label))
                .child(div().text_xs().text_color(ui::muted()).child(detail)),
        )
        .when_some(keys, |d, keys| d.child(ui::kbd(keys)))
}

/// Where a dragged pane would land on the pane under the pointer: that half
/// for an edge, the whole pane (a swap) in the middle.
fn drop_overlay(zone: DropZone) -> impl IntoElement {
    let area = div()
        .absolute()
        .m(px(6.))
        .rounded_xl()
        .bg(ui::petal().opacity(0.12))
        .border_2()
        .border_color(ui::petal().opacity(0.6));
    let area = match zone {
        DropZone::Left => area.left_0().top_0().bottom_0().w(relative(0.5)),
        DropZone::Right => area.right_0().top_0().bottom_0().w(relative(0.5)),
        DropZone::Top => area.top_0().left_0().right_0().h(relative(0.5)),
        DropZone::Bottom => area.bottom_0().left_0().right_0().h(relative(0.5)),
        DropZone::Center => area.inset_0(),
    };
    ui::popover_in(("pane-drop", zone as usize), area)
}

/// The ring an agent tab carries with Progress on tab on; its tooltip lists
/// the tasks.
pub(super) fn tab_todo_ring(
    id: impl Into<ElementId>,
    brief: &crate::features::session::TodoBrief,
    size: f32,
) -> Stateful<Div> {
    let lines = brief.lines.clone();
    div()
        .id(id)
        .flex_none()
        .size(rems(size / 16.))
        .child(crate::features::session::tab_ring(brief, rems(size / 16.)))
        .tooltip(move |window, cx| Tooltip::new(lines.clone()).build(window, cx))
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::HashMap;
    use std::rc::Rc;

    use gpui_kit::component::input::InputState;
    use gpui_kit::{AppContext as _, Focusable as _, TestAppContext, WindowOptions};

    use super::super::{
        DevicePanel, Invisible, Music, Notices, Pane, PaneFactories, PaneItem, PaneKind, PaneTree,
        Space, Tab, TabLayout, TabState, Workspace,
    };

    fn workspace_window(
        cx: &mut TestAppContext,
    ) -> (gpui_kit::Entity<Workspace>, gpui_kit::VisualTestContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            // Register every global the workspace render reads, with the
            // inert defaults a test window can't obtain from the real startup.
            crate::shared::themes::init(cx);
            crate::shared::backdrop::init(cx);
            crate::features::browser::init(cx);
            crate::features::app_update::init(cx);
            crate::features::hydration::init(cx);
            cx.set_global(PaneFactories::default());
        });
        let (window_handle, workspace) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Workspace {
                        spaces: vec![
                            Space::new("A".into(), std::env::temp_dir()),
                            Space::new("B".into(), std::env::temp_dir()),
                        ],
                        current: 0,
                        panes: HashMap::new(),
                        next_id: 0,
                        overlay: None,
                        web_shown: Default::default(),
                        sidebar: None,
                        sidebar_cwd: None,
                        sidebar_memory_active: false,
                        sidebar_memory: None,
                        sidebar_agents_active: false,
                        sidebar_agents: None,
                        sidebar_history_active: false,
                        sidebar_history: None,
                        layout_profiles: {
                            let mut profiles =
                                crate::features::workspaces::LayoutProfiles::default();
                            profiles.current_mut().sidebar_visible = false;
                            profiles
                        },
                        sidebar_visible: false,
                        tab_layout: TabLayout::Horizontal,
                        tabs_sidebar_motion: Default::default(),
                        files_sidebar_motion: Default::default(),
                        sidebar_compact: false,
                        tabs_sidebar_hidden: false,
                        tabs_sidebar_width: gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH,
                        files_sidebar_width: gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH,
                        badge_picker: None,
                        open_menu: None,
                        workspace_rename: None,
                        tab_selection: None,
                        tab_search: cx.new(|cx| InputState::new(window, cx)),
                        save_task: Some(gpui_kit::Task::ready(())),
                        _title_poll: gpui_kit::Task::ready(()),
                        _lifecycle: Vec::new(),
                        shell_check: Default::default(),
                        notices: cx.new(|_| Notices::default()),
                        renaming: None,
                        surge: None,
                        surge_runs: 0,
                        _surge_end: None,
                        stages: Vec::new(),
                        next_stage: 1,
                        opened_outside: Default::default(),
                        canvas_outside: Default::default(),
                        browser_dock_drag: None,
                        browser_dock_room: Default::default(),
                        resume_welcome: None,
                        drop_hint: None,
                        pane_mode: false,
                        pane_mode_focus: cx.focus_handle(),
                        leader: None,
                        selected_machine: None,
                        closed: Vec::new(),
                        recent_folders: Vec::new(),
                        music: cx.new(|cx| Music::new(window, cx)),
                        devices: cx.new(DevicePanel::new),
                        focus: cx.focus_handle(),
                        right_sidebar_focus: cx.focus_handle(),
                    })
                })
            })
            .unwrap();
        (
            workspace,
            gpui_kit::VisualTestContext::from_window(window_handle, cx),
        )
    }

    /// The workspace's own root focus handle keeps the window-level
    /// shortcuts (⌘T / ⌘⇧T / ⌘O) reachable when there is no pane to own the
    /// keyboard. Before the fix, an empty workspace renders only a button and
    /// a message, nothing registers a focusable element, and the window has
    /// no focused element, so the dispatch path starts at the actionless
    /// root and none of those bindings reaches the workspace's listeners.
    #[gpui::test]
    fn empty_workspace_shortcuts_reach_the_root_focus_handle(cx: &mut TestAppContext) {
        let (workspace, mut cx) = workspace_window(cx);
        cx.run_until_parked();
        // Draw the empty workspace A so the rendered dispatch tree is current.
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        // Nothing has focused the root handle before the switch.
        let focus = workspace.read_with(&cx, |workspace, _| workspace.focus.clone());
        cx.update(|window, _| assert!(!focus.is_focused(window)));

        // Switch to the empty workspace B through the real entry path: no
        // manual `focus_active` call, exactly what the app does.
        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.switch_workspace(1, window, cx)
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        // The switch focused the root handle, so each of the three reported
        // shortcuts resolves to the workspace's action listeners.
        cx.update(|window, cx| {
            let focus = workspace.read(cx).focus.clone();
            assert!(focus.is_focused(window));
            assert!(window.is_action_available_in(&super::super::NewTab, &focus));
            assert!(window.is_action_available_in(&super::super::NewTerminalTab, &focus));
            assert!(window.is_action_available_in(&super::super::OpenExplorer, &focus));
        });

        // Make a tab available and open the actual title-bar dropdown.
        cx.update(|_, cx| {
            workspace.update(cx, |workspace, cx| {
                use super::super::{Tab, TabState};
                use crate::features::workspaces::{SavedPane, SavedTab};
                use crate::shared::pane::{PaneKind, PaneTree};
                workspace.spaces[1].tabs.push(Tab {
                    id: 1,
                    pinned: false,
                    state: TabState::Unbuilt(SavedTab {
                        layout: PaneTree::Leaf(SavedPane {
                            kind: PaneKind::Terminal,
                            cwd: std::env::temp_dir(),
                            path: None,
                            session: None,
                            title: None,
                            served: None,
                        }),
                        pinned: false,
                        focused: 0,
                    }),
                });
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let at = cx
            .debug_bounds("title-layout-trigger")
            .expect("layout button")
            .center();
        cx.simulate_click(at, gpui_kit::Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        for label in [
            "New pane, tiled",
            "Split right",
            "Split down",
            "layout-close",
        ] {
            assert!(
                cx.debug_bounds(label).is_some(),
                "missing menu entry: {label}"
            );
        }
        let missing: Vec<_> = ["Split with agent", "Split with terminal"]
            .into_iter()
            .filter(|label| cx.debug_bounds(label).is_none())
            .collect();
        assert!(missing.is_empty(), "missing menu entries: {missing:?}");
    }

    // Each interaction runs in its own process: SessionView reads its homes and
    // starts a launcher, neither of which may point at the user's installation.
    pub(crate) fn isolated(name: &str) -> bool {
        const MARKER: &str = "GPUI_LAYOUT_MENU_TEST_CHILD";
        if std::env::var(MARKER).ok().as_deref() == Some(name) {
            return false;
        }
        let leaf = name.rsplit("::").next().unwrap();
        let root = std::env::temp_dir().join(format!("gpui-menu-{}-{leaf}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let launcher = root.join(if cfg!(windows) {
            "launcher.cmd"
        } else {
            "launcher"
        });
        std::fs::write(
            &launcher,
            if cfg!(windows) {
                "@exit /b 0\r\n"
            } else {
                "#!/bin/sh\nexit 0\n"
            },
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.arg(name).arg("--exact").arg("--nocapture");
        for key in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "GENTLE_SHELL_GPUI_DATA_DIR",
            "GENTLE_SHELL_HOME",
            "PI_CODING_AGENT_DIR",
            "GENTLE_PI_CONFIG_HOME",
            "GENTLE_SHELL_USER_PI_HOME",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
        ] {
            command.env(key, root.join(key));
        }
        command
            .env("GENTLE_SHELL_CONFIG", root.join("config.json"))
            .env("GENTLE_SHELL_BIN", &launcher)
            .env("SHELL", &launcher)
            .env("PATH", &root)
            .env("TEMP", &root)
            .env("TMP", &root)
            .env("TMPDIR", &root)
            .env("GENTLE_SHELL_ARGS", "")
            .env(MARKER, name)
            .current_dir(&root);
        let status = command.status().expect("run isolated menu test");
        assert!(status.success(), "isolated menu test failed: {status}");
        true
    }

    fn activate_split(
        cx: &mut TestAppContext,
        label: &'static str,
        expected: super::super::PaneKind,
    ) {
        use std::rc::Rc;

        use super::super::{Invisible, PaneItem, PaneKind};
        let starts = Rc::new(std::cell::Cell::new(0));
        let (workspace, mut cx) = workspace_window(cx);
        cx.update(|window, cx| {
            if expected == PaneKind::Agent {
                cx.set_global(crate::features::session::InertTestBackend(starts.clone()));
            }
            crate::features::files::init(cx);
            cx.set_global(PaneFactories {
                terminal: Some(Rc::new(|_, _, cx| PaneItem {
                    kind: PaneKind::Terminal,
                    view: cx.new(|_| Invisible).into(),
                    focus: cx.focus_handle(),
                    title: Rc::new(|_| "Terminal".into()),
                    unsaved: None,
                })),
                ..Default::default()
            });
            workspace.update(cx, |ws, cx| {
                let pane = ws
                    .new_factory_pane(PaneKind::Terminal, std::env::temp_dir(), window, cx)
                    .unwrap();
                ws.push_pane_tab(pane, window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let original = workspace.read_with(&cx, |ws, _| ws.focused_pane().unwrap());
        let at = cx
            .debug_bounds("title-layout-trigger")
            .expect("layout button")
            .center();
        cx.simulate_click(at, gpui_kit::Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let at = cx.debug_bounds(label).expect("split menu entry").center();
        cx.simulate_click(at, gpui_kit::Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        workspace.read_with(&cx, |ws, _| {
            let leaves = ws.tab().unwrap().leaves();
            assert_eq!(leaves.len(), 2);
            assert!(leaves.contains(&original), "original pane preserved");
            assert_eq!(ws.panes[&original].item.kind, PaneKind::Terminal);
            let added = *leaves.iter().find(|id| **id != original).unwrap();
            assert_eq!(ws.panes[&added].item.kind, expected);
            if expected == PaneKind::Agent {
                assert!(ws.panes[&added].session.is_some(), "real session view");
            }
        });
        assert_eq!(starts.get(), usize::from(expected == PaneKind::Agent));
    }

    #[gpui::test]
    fn layout_menu_split_with_agent_activates(cx: &mut TestAppContext) {
        if isolated("features::workspace::view::tests::layout_menu_split_with_agent_activates") {
            return;
        }
        activate_split(cx, "Split with agent", super::super::PaneKind::Agent);
    }

    #[gpui::test]
    fn layout_menu_split_with_terminal_activates(cx: &mut TestAppContext) {
        if isolated("features::workspace::view::tests::layout_menu_split_with_terminal_activates") {
            return;
        }
        activate_split(cx, "Split with terminal", super::super::PaneKind::Terminal);
    }

    /// Hiding the Files sidebar must hand the keyboard back to the active
    /// pane when the sidebar (its tree or its docked Git panel) had focus.
    /// Before the fix, focus stayed on a focus handle that was no longer
    /// rendered, the dispatch path left the workspace, and every shortcut died.
    #[gpui::test]
    fn hiding_the_files_sidebar_returns_focus_to_the_active_pane(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            crate::shared::themes::init(cx);
            crate::shared::backdrop::init(cx);
            crate::features::browser::init(cx);
            crate::features::app_update::init(cx);
            crate::features::hydration::init(cx);
            crate::features::files::init(cx);
            cx.set_global(PaneFactories::default());
        });
        let root = std::env::temp_dir().join(format!("gs-sidebar-focus-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());

        let (window_handle, workspace) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    let tree = cx.new(|cx| {
                        crate::features::files::FileTreeView::new(root.clone(), window, cx)
                    });
                    cx.new(|cx| {
                        let mut ws = Workspace {
                            spaces: vec![Space::new("A".into(), root.clone())],
                            current: 0,
                            panes: HashMap::new(),
                            next_id: 1,
                            overlay: None,
                            web_shown: Default::default(),
                            sidebar: Some(tree),
                            sidebar_cwd: None,
                            sidebar_memory_active: false,
                            sidebar_memory: None,
                            sidebar_agents_active: false,
                            sidebar_agents: None,
                            sidebar_history_active: false,
                            sidebar_history: None,
                            sidebar_visible: true,
                            layout_profiles: crate::features::workspaces::LayoutProfiles::default(),
                            tab_layout: TabLayout::Horizontal,
                            tabs_sidebar_motion: Default::default(),
                            files_sidebar_motion: Default::default(),
                            tabs_sidebar_width: gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH,
                            files_sidebar_width: gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH,
                            sidebar_compact: false,
                            tabs_sidebar_hidden: false,
                            badge_picker: None,
                            open_menu: None,
                            workspace_rename: None,
                            tab_selection: None,
                            tab_search: cx.new(|cx| InputState::new(window, cx)),
                            save_task: Some(gpui_kit::Task::ready(())),
                            _title_poll: gpui_kit::Task::ready(()),
                            _lifecycle: Vec::new(),
                            notices: cx.new(|_| Notices::default()),
                            renaming: None,
                            surge: None,
                            surge_runs: 0,
                            _surge_end: None,
                            stages: Vec::new(),
                            next_stage: 1,
                            opened_outside: Default::default(),
                            canvas_outside: Default::default(),
                            browser_dock_drag: None,
                            browser_dock_room: Default::default(),
                            resume_welcome: None,
                            drop_hint: None,
                            closed: Vec::new(),
                            music: cx.new(|cx| Music::new(window, cx)),
                            devices: cx.new(DevicePanel::new),
                            focus: cx.focus_handle(),
                            right_sidebar_focus: cx.focus_handle(),
                            shell_check: Default::default(),
                            pane_mode: false,
                            pane_mode_focus: cx.focus_handle(),
                            leader: None,
                            selected_machine: None,
                            recent_folders: Vec::new(),
                        };
                        ws.panes.insert(
                            1,
                            Pane {
                                item: PaneItem {
                                    kind: PaneKind::Terminal,
                                    view: cx.new(|_| Invisible).into(),
                                    focus: cx.focus_handle(),
                                    title: Rc::new(|_| "Terminal".into()),
                                    unsaved: None,
                                },
                                session: None,
                                cwd: root.clone(),
                                path: None,
                                session_file: None,
                                conversation: 0,
                                title: "Terminal".into(),
                                running: false,
                                needs_you: false,
                                todo: None,
                                _subscriptions: Vec::new(),
                            },
                        );
                        ws.spaces[0].tabs.push(Tab {
                            id: 1,
                            pinned: false,
                            state: TabState::Built {
                                tree: PaneTree::Leaf(1),
                                focused: 1,
                            },
                        });
                        ws
                    })
                })
            })
            .unwrap();
        let mut cx = gpui_kit::VisualTestContext::from_window(window_handle, cx);
        cx.run_until_parked();

        // Focus the Files tree, then draw so the dispatch tree is current.
        cx.update(|window, cx| {
            let tree = workspace.read(cx).sidebar.clone().unwrap();
            let tree_focus = tree.read(cx).focus_handle(cx);
            tree_focus.focus(window, cx);
            let _ = window.draw(cx);
            assert!(tree_focus.is_focused(window));
        });

        // ⌘B hides the sidebar while its tree owns the keyboard.
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.toggle_sidebar(window, cx));
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        // Focus is back on the active pane, not the now-hidden tree.
        cx.update(|window, cx| {
            let pane_focus = workspace.read(cx).panes[&1].item.focus.clone();
            assert!(!workspace.read(cx).sidebar_visible);
            assert!(pane_focus.is_focused(window));
        });
    }

    /// A workspace showing a tab that follows another machine's session
    /// (its machine isn't known here, so it never connects), with a
    /// terminal factory that would open one.
    fn with_remote_tab(
        cx: &mut TestAppContext,
    ) -> (gpui_kit::Entity<Workspace>, gpui_kit::VisualTestContext) {
        let (workspace, mut cx) = workspace_window(cx);
        cx.update(|window, cx| {
            crate::features::files::init(cx);
            cx.set_global(PaneFactories {
                terminal: Some(Rc::new(|_, _, cx| PaneItem {
                    kind: PaneKind::Terminal,
                    view: cx.new(|_| Invisible).into(),
                    focus: cx.focus_handle(),
                    title: Rc::new(|_| "Terminal".into()),
                    unsaved: None,
                })),
                ..Default::default()
            });
            let at = crate::features::remote::SessionRef {
                machine: "SHA256:unknown".into(),
                machine_name: "studio".into(),
                session: "7".into(),
                title: "agent".into(),
            };
            workspace.update(cx, |ws, cx| {
                ws.on_open_remote_session(&crate::features::remote::OpenSession(at), window, cx)
            });
        });
        cx.run_until_parked();
        (workspace, cx)
    }

    #[gpui::test]
    fn a_remote_tab_is_shown_but_never_saved(cx: &mut TestAppContext) {
        let (workspace, cx) = with_remote_tab(cx);
        workspace.read_with(&cx, |ws, cx| {
            assert_eq!(ws.spaces[0].tabs.len(), 1);
            let pane = &ws.panes[&ws.focused_pane().unwrap()];
            assert_eq!(pane.title.as_ref(), "agent · studio");
            assert!(ws.snapshot(cx).workspaces[0].tabs.is_empty());
        });
    }

    #[gpui::test]
    fn conversation_only_refuses_local_screens(cx: &mut TestAppContext) {
        use super::super::PaletteAction;
        use gentle_core::commands::Screen;
        use gpui_kit::component::WindowExt as _;

        let (workspace, mut cx) = with_remote_tab(cx);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let pane = ws.focused_pane();
                // A missing Tower factory would also produce a notification. Install an
                // inert one so reaching it would open a pane, never a service.
                let mut factories = PaneFactories::get(cx);
                factories.tower = factories.terminal.clone();
                cx.set_global(factories);
                for action in [
                    PaletteAction::Screen(Screen::Changes),
                    PaletteAction::Screen(Screen::Tower),
                    PaletteAction::Screen(Screen::Resume),
                    PaletteAction::Sessions,
                    PaletteAction::Memory,
                ] {
                    let before = window.notifications(cx).len();
                    ws.run_palette_action(action, window, cx);
                    assert!(ws.overlay.is_none());
                    assert_eq!(ws.focused_pane(), pane);
                    assert_eq!(window.notifications(cx).len(), before + 1);
                }
                // A window command in a terminal uses its cwd, not the fallback agent.
                let cwd = ws.root().join("terminal-folder");
                ws.open_tab(PaneKind::Terminal, cwd.clone(), None, None, window, cx);
                let count = ws.panes.len();
                ws.run_palette_action(PaletteAction::Screen(Screen::Tower), window, cx);
                assert_eq!(ws.panes.len(), count + 1);
                assert_eq!(ws.panes[&ws.focused_pane().unwrap()].cwd, cwd);
            });
        });
    }

    #[gpui::test]
    fn conversation_only_refuses_events_from_the_issuing_tab(cx: &mut TestAppContext) {
        use crate::features::session::SessionEvent;
        use gentle_core::commands::Screen;
        use gpui_kit::component::WindowExt as _;

        let (workspace, mut cx) = with_remote_tab(cx);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                let issuer = ws.focused_pane().unwrap();
                let remote = ws.active_session().unwrap();
                ws.open_tab(PaneKind::Terminal, ws.root(), None, None, window, cx);
                let focused = ws.focused_pane();
                assert_ne!(focused, Some(issuer));
                let count = ws.panes.len();
                for event in [
                    SessionEvent::OpenFile {
                        path: ws.root().join("fixture.rs"),
                        line: None,
                    },
                    SessionEvent::OpenWeb("https://example.invalid".into()),
                    SessionEvent::OpenMemory(Default::default()),
                    SessionEvent::OpenScreen(Screen::Changes),
                    SessionEvent::OpenScreen(Screen::Tower),
                    SessionEvent::OpenScreen(Screen::Resume),
                ] {
                    let before = window.notifications(cx).len();
                    ws.on_session_event(issuer, &remote, &event, window, cx);
                    assert_eq!(window.notifications(cx).len(), before + 1);
                    assert!(ws.overlay.is_none());
                    assert_eq!(ws.panes.len(), count);
                    assert_eq!(ws.focused_pane(), focused);
                }
            });
        });
    }

    #[gpui::test]
    fn conversation_only_tower_uses_the_issuing_machine(cx: &mut TestAppContext) {
        use crate::features::session::{InertTestBackend, SessionEvent};
        use gentle_core::commands::Screen;

        if isolated(
            "features::workspace::view::tests::conversation_only_tower_uses_the_issuing_machine",
        ) {
            return;
        }
        let (workspace, mut cx) = with_remote_tab(cx);
        cx.update(|window, cx| {
            cx.set_global(InertTestBackend(Default::default()));
            let mut factories = PaneFactories::get(cx);
            factories.tower = Some(Rc::new(|_, _, cx| PaneItem {
                kind: PaneKind::Tower,
                view: cx.new(|_| Invisible).into(),
                focus: cx.focus_handle(),
                title: Rc::new(|_| "Tower".into()),
                unsaved: None,
            }));
            cx.set_global(factories);
            workspace.update(cx, |ws, cx| {
                let remote = ws.focused_pane().unwrap();
                let cwd = ws
                    .root()
                    .join(format!("local-tower-{}", std::process::id()));
                std::fs::create_dir(&cwd).unwrap();
                ws.open_tab(PaneKind::Agent, cwd.clone(), None, None, window, cx);
                let issuer = ws.focused_pane().unwrap();
                let local = ws.active_session().unwrap();
                ws.reveal_pane(remote, window, cx);
                ws.on_session_event(
                    issuer,
                    &local,
                    &SessionEvent::OpenScreen(Screen::Tower),
                    window,
                    cx,
                );
                let pane = &ws.panes[&ws.focused_pane().unwrap()];
                assert_eq!(pane.item.kind, PaneKind::Tower);
                assert_eq!(pane.cwd, cwd);
                std::fs::remove_dir(cwd).unwrap();
            });
        });
    }

    #[gpui::test]
    fn files_git_terminal_and_browser_say_why_a_remote_tab_has_none(cx: &mut TestAppContext) {
        use gpui_kit::component::WindowExt as _;

        let (workspace, mut cx) = with_remote_tab(cx);
        let session = workspace.read_with(&cx, |ws, _| ws.active_session().unwrap());
        cx.update(|window, cx| {
            let tree = cx.new(|cx| {
                crate::features::files::FileTreeView::new(std::env::temp_dir(), window, cx)
            });
            workspace.update(cx, |ws, cx| {
                ws.sidebar = Some(tree.clone());
                ws.sync_sidebar_cwd(cx);
            });
            let reason = tree.read(cx).unavailable().map(str::to_string);
            assert!(
                reason.is_some_and(|r| r.contains("studio")),
                "Files and Git"
            );
        });
        // Each says why instead of opening: a terminal, a page, a file.
        let shown = |cx: &mut gpui_kit::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.notifications(cx).len())
        };
        let panes = workspace.read_with(&cx, |ws, _| ws.panes.len());
        let before = shown(&mut cx);
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.on_new_terminal_tab(&super::super::NewTerminalTab, window, cx)
            })
        });
        assert_eq!(shown(&mut cx), before + 1, "Terminal");
        cx.update(|_, cx| {
            session.update(cx, |_, cx| {
                cx.emit(crate::features::session::SessionEvent::OpenWeb(
                    "http://localhost:3000".into(),
                ))
            })
        });
        assert_eq!(shown(&mut cx), before + 2, "Browser");
        cx.update(|_, cx| {
            session.update(cx, |_, cx| {
                cx.emit(crate::features::session::SessionEvent::OpenFile {
                    path: "/srv/app/main.rs".into(),
                    line: None,
                })
            })
        });
        assert_eq!(shown(&mut cx), before + 3, "a file of the conversation");
        workspace.read_with(&cx, |ws, _| {
            assert_eq!(ws.panes.len(), panes, "nothing opened");
            assert!(ws.stages.is_empty(), "no browser card");
        });
    }
}
