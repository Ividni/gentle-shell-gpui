//! Machines, under the workspaces: each machine this computer reaches, how
//! its connection stands, and its sessions on an indent guide. A session
//! opens as a tab of the shown workspace, or shows the tab already
//! following it; a server's `+` asks for a folder to start one in.

use super::parts::{INDENT, ROW};
use super::*;
use crate::features::remote::{self, MachineState, SavedMachine, SessionRef};
use gentle_core::remote_machines::{SessionStatus, Tone};

/// A machine as the sidebar lists it: saved, its connection, how many
/// sessions it has, and the ones a search leaves with their status.
type Listed = (
    SavedMachine,
    MachineState,
    usize,
    Vec<(String, String, Option<SessionStatus>)>,
);

impl Workspace {
    /// The Machines section, while any machine is saved; while searching,
    /// only the machines and sessions that match.
    pub(super) fn machines_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let state = remote::get(cx)?;
        let query = self.tab_search.read(cx).value().trim().to_lowercase();
        let found = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
        let machines: Vec<Listed> = state
            .machines()
            .iter()
            .filter_map(|machine| {
                let named = found(&machine.saved.name);
                let sessions: Vec<_> = machine
                    .sessions
                    .iter()
                    .filter(|info| named || found(&info.title))
                    .map(|info| (info.id.clone(), info.title.clone(), machine.status(info)))
                    .collect();
                (named || !sessions.is_empty()).then(|| {
                    let total = machine.sessions.len();
                    (
                        machine.saved.clone(),
                        machine.state.clone(),
                        total,
                        sessions,
                    )
                })
            })
            .collect();
        if machines.is_empty() {
            return None;
        }
        let mut section = v_flex().gap_px().child(
            h_flex()
                .px_2()
                .pt_3()
                .pb_1()
                .justify_between()
                .child(ui::section_label("Machines"))
                .child(self.machine_action("sidebar-add-machine", "Add a machine", None, cx)),
        );
        for (ix, (saved, connection, total, sessions)) in machines.into_iter().enumerate() {
            section = section.child(self.machine_sidebar_row(ix, &saved, &connection, total, cx));
            let mut guide = v_flex()
                .flex_none()
                .ml(rems(10. / 16.))
                .pl(rems(4. / 16.))
                .border_l_1()
                .border_color(ui::border().opacity(0.6))
                .gap_px();
            if sessions.is_empty() && connection == MachineState::Connected {
                guide = guide.child(Self::quiet_row("No sessions yet", INDENT - 14.));
            }
            for (n, (id, title, status)) in sessions.into_iter().enumerate() {
                let at = SessionRef {
                    machine: saved.fingerprint.clone(),
                    machine_name: saved.name.clone(),
                    session: id,
                    title,
                };
                guide = guide.child(self.remote_session_row((ix, n), at, status, cx));
            }
            section = section.child(guide);
        }
        Some(section)
    }

    /// The pane of the tab following `machine`'s session `session`, if one
    /// does: for this machine, the local tab whose agent runs in it.
    pub(in super::super) fn remote_session_pane(
        &self,
        machine: &str,
        session: &str,
        cx: &App,
    ) -> Option<PaneId> {
        let here = machine == gentle_core::remote_machines::THIS_MACHINE;
        self.panes.iter().find_map(|(id, pane)| {
            let view = pane.session.as_ref()?.read(cx);
            let found = if here {
                view.served() == Some(session)
            } else {
                view.remote_session()
                    .is_some_and(|at| at.machine == machine && at.session == session)
            };
            found.then_some(*id)
        })
    }

    /// A machine as a 26 px row: its icon, name, connection dot and session
    /// count. A click selects it (⌘O then browses its folders) or, selected,
    /// unselects it; a right click opens it in Remote access. A connected
    /// server gets a `+` that starts a session there.
    fn machine_sidebar_row(
        &self,
        ix: usize,
        saved: &SavedMachine,
        connection: &MachineState,
        sessions: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let address = saved.address();
        let (status, why) = match connection {
            MachineState::Connecting => ("Connecting", None),
            MachineState::Connected => ("Connected", None),
            MachineState::Unreachable(why) => ("Unreachable", Some(why.as_str())),
            MachineState::Refused(why) => ("Refused", Some(why.as_str())),
        };
        // One highlight: the machine's row, unless the tab shown is one of
        // its sessions, whose row has it then.
        let selected = self.selected_machine.as_deref() == Some(saved.fingerprint.as_str())
            && self
                .shown_remote(cx)
                .is_none_or(|at| at.machine != saved.fingerprint);
        let tip: SharedString = match why {
            Some(why) => format!("{} · {status} · {address}\n{why}", saved.name),
            None => format!("{} · {status} · {address}", saved.name),
        }
        .into();
        let dot = match connection {
            MachineState::Connecting => {
                ui::spinner(gpui_kit::component::Size::XSmall, ui::muted()).into_any_element()
            }
            state => div()
                .size(rems(6. / 16.))
                .rounded_full()
                .bg(match state {
                    MachineState::Connected => ui::success(),
                    MachineState::Unreachable(_) => ui::warning(),
                    _ => ui::danger(),
                })
                .into_any_element(),
        };
        let can_start = *connection == MachineState::Connected;
        let fingerprint = saved.fingerprint.clone();
        h_flex()
            .id(("sidebar-machine", ix))
            .flex_none()
            .w_full()
            .h(rems(ROW / 16.))
            .pl(rems(8. / 16.))
            .pr_2()
            .gap_1p5()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |d| d.bg(ui::raised()))
            .when(!selected, |d| d.hover(|d| d.bg(ui::surface_hover())))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected_machine = match this.selected_machine.take() {
                    Some(was) if was == fingerprint => None,
                    _ => Some(fingerprint.clone()),
                };
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| this.open_remote_access(window, cx)),
            )
            .child(
                Icon::new(if saved.is_server() {
                    IconName::Server
                } else {
                    IconName::Monitor
                })
                .xsmall()
                .text_color(ui::muted()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ui::muted())
                    .child(saved.name.clone()),
            )
            .child(
                h_flex()
                    .flex_none()
                    .size(rems(12. / 16.))
                    .items_center()
                    .justify_center()
                    .child(dot),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(ui::SIDEBAR_METADATA_SIZE))
                    .text_color(ui::faint())
                    .child(sessions.to_string()),
            )
            .when(can_start, |d| {
                d.child(self.machine_action(
                    ("sidebar-machine-new-session", ix),
                    "New session on this machine",
                    Some(saved.fingerprint.clone()),
                    cx,
                ))
            })
    }

    /// A `+`: with `new_session_on`, the folder explorer on that machine, to
    /// start a session in one of its folders; without, Remote access to add
    /// a machine.
    fn machine_action(
        &self,
        id: impl Into<ElementId>,
        tip: &'static str,
        new_session_on: Option<String>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        h_flex()
            .id(id)
            .flex_none()
            .size(rems(22. / 16.))
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|d| d.bg(ui::surface_hover()))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                match new_session_on.clone() {
                    Some(fingerprint) => this.open_remote_explorer(fingerprint, window, cx),
                    None => this.open_remote_access(window, cx),
                }
            }))
            .child(Icon::new(IconName::Plus).xsmall().text_color(ui::muted()))
    }

    /// The remote session the tab shown follows, if it does.
    fn shown_remote(&self, cx: &App) -> Option<SessionRef> {
        let pane = self.panes.get(&self.focused_pane()?)?;
        pane.session.as_ref()?.read(cx).remote_session().cloned()
    }

    /// One of a machine's sessions as a 26 px row: bright while a tab
    /// follows it, with what its agent does (working, waiting for you,
    /// stopped). A click shows that tab, or opens one; its × ends the
    /// session on that machine.
    fn remote_session_row(
        &self,
        ix: (usize, usize),
        at: SessionRef,
        status: Option<SessionStatus>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pane = self.remote_session_pane(&at.machine, &at.session, cx);
        let open = pane.is_some();
        let shown = pane.is_some()
            && pane == self.focused_pane()
            && self.selected_machine.as_deref() == Some(at.machine.as_str());
        let what = status
            .as_ref()
            .map(|status| format!(" · {}", status.detail))
            .unwrap_or_default();
        let tip: SharedString = if open {
            format!("{}{what} · shown in a tab", at.title).into()
        } else {
            format!(
                "{}{what}\nOpen it as a tab; its agent keeps running there",
                at.title
            )
            .into()
        };
        // The same slot as a tab's: a spinner while it works, an amber dot
        // while it waits for you, a red one once it stopped failing.
        let indicator = match status.as_ref().map(|status| status.tone) {
            Some(Tone::Working) => super::expanded_agent_status(true, false, cx.reduce_motion()),
            Some(Tone::Waiting) => super::expanded_agent_status(false, true, cx.reduce_motion()),
            Some(Tone::Error) => Some(
                h_flex()
                    .flex_none()
                    .size(rems(12. / 16.))
                    .items_center()
                    .justify_center()
                    .child(div().size(rems(6. / 16.)).rounded_full().bg(ui::danger())),
            ),
            Some(Tone::Quiet) | None => None,
        };
        let title = at.title.clone();
        let close_tip: SharedString = format!(
            "End \"{}\" on {}: its agent stops",
            at.title, at.machine_name
        )
        .into();
        let (machine, session) = (at.machine.clone(), at.session.clone());
        h_flex()
            .id(SharedString::from(format!(
                "sidebar-remote-session-{}-{}",
                ix.0, ix.1
            )))
            .flex_none()
            .w_full()
            .h(rems(ROW / 16.))
            .pl(rems((6. + INDENT - 14.) / 16.))
            .pr_2()
            .gap_1p5()
            .rounded_md()
            .group("sidebar-remote-session")
            .cursor_pointer()
            .when(shown, |d| d.bg(ui::raised()))
            .when(!shown, |d| d.hover(|d| d.bg(ui::surface_hover())))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.on_open_remote_session(&remote::OpenSession(at.clone()), window, cx)
            }))
            .child(
                Icon::new(IconName::MessageSquare)
                    .xsmall()
                    .text_color(if open { ui::fg() } else { ui::muted() }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                    .text_color(if open { ui::fg() } else { ui::muted() })
                    .child(title),
            )
            .children(indicator)
            .child(
                div()
                    .id(SharedString::from(format!(
                        "sidebar-close-remote-session-{}-{}",
                        ix.0, ix.1
                    )))
                    .flex_none()
                    .size(rems(18. / 16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .text_color(ui::faint())
                    // The same space in every row, shown on hover.
                    .when(!shown, |d| {
                        d.invisible()
                            .group_hover("sidebar-remote-session", |s| s.visible())
                    })
                    .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                    .tooltip(move |window, cx| Tooltip::new(close_tip.clone()).build(window, cx))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |_, _, window, cx| {
                        cx.stop_propagation();
                        if let Err(why) = remote::close_session(&machine, &session, cx) {
                            window.push_notification(Notification::error(why), cx);
                        }
                    }))
                    .child(Icon::new(IconName::X).xsmall()),
            )
    }
}
