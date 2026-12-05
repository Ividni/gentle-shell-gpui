//! Remote access: this machine as a host (on or off, where it listens and
//! the address other machines reach it by), its pairing code and its paired
//! devices; and the other machines this computer reaches. Listening,
//! pairing, revoking and keeping machines connected are
//! `features::remote`'s.

use gentle_core::remote_host::{RemoteHost, parse_listen, parse_port, parse_reach};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsView;
use super::layout::{control, section};
use crate::features::remote;
use crate::shared::{qr, ui};

/// The fields a person types into, in the order shown.
#[derive(Clone, Copy)]
enum Field {
    Address,
    Port,
    Reach,
}

impl Field {
    const ALL: [Field; 3] = [Field::Address, Field::Port, Field::Reach];

    /// Its place in [`Self::ALL`], and in [`RemoteUi`]'s arrays.
    fn index(self) -> usize {
        match self {
            Field::Address => 0,
            Field::Port => 1,
            Field::Reach => 2,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Field::Address => "Listen on",
            Field::Port => "Port",
            Field::Reach => "Reached at",
        }
    }

    fn text(self, setting: &RemoteHost) -> String {
        match self {
            Field::Address => setting.listen.to_string(),
            Field::Port => setting.port.to_string(),
            Field::Reach => setting.reach.clone(),
        }
    }

    /// `setting` with this field set to `text`, or why `text` is refused.
    fn apply(self, setting: RemoteHost, text: &str) -> Result<RemoteHost, &'static str> {
        Ok(match self {
            Field::Address => RemoteHost {
                listen: parse_listen(text)?,
                ..setting
            },
            Field::Port => RemoteHost {
                port: parse_port(text)?,
                ..setting
            },
            Field::Reach => RemoteHost {
                reach: parse_reach(text)?,
                ..setting
            },
        })
    }
}

pub(super) struct RemoteUi {
    /// One input per [`Field`], in its order.
    inputs: [Entity<InputState>; Field::ALL.len()],
    /// Why the text in each field was refused; the setting kept its value.
    refused: [Option<&'static str>; Field::ALL.len()],
    /// A machine's pairing link, pasted.
    machine_link: Entity<InputState>,
    /// The name this computer goes by on the machines it pairs with.
    machine_device: Entity<InputState>,
    /// The new name of the machine being renamed, whose key is `renaming`.
    machine_name: Entity<InputState>,
    renaming: Option<String>,
    /// Why the name typed was refused.
    name_refused: Option<&'static str>,
    /// An SSH or tailnet address of a machine running `gentle-shell-server`.
    machine_server: Entity<InputState>,
    /// The add count last seen: a newer one clears the field it came from.
    seen_adds: u64,
    _inputs: Vec<Subscription>,
}

impl RemoteUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let setting = remote::get(cx).map(|remote| remote.setting().clone());
        let inputs = Field::ALL.map(|field| {
            let text = setting.as_ref().map(|s| field.text(s)).unwrap_or_default();
            cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(text, window, cx);
                state
            })
        });
        let mut subscriptions: Vec<Subscription> = Field::ALL
            .iter()
            .zip(&inputs)
            .map(|(field, input)| {
                let field = *field;
                cx.subscribe(input, move |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        this.apply_remote_field(field, cx);
                    }
                })
            })
            .collect();
        let machine_link =
            cx.new(|cx| InputState::new(window, cx).placeholder("gentle-shell://pair?v=1&host=…"));
        let host_name = sysinfo::System::host_name().unwrap_or_default();
        let machine_device = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(host_name, window, cx);
            state
        });
        let machine_name = cx.new(|cx| InputState::new(window, cx));
        let machine_server = cx.new(|cx| {
            InputState::new(window, cx).placeholder("ssh://user@build-box or tailscale://build-box")
        });
        subscriptions.push(
            cx.subscribe(&machine_server, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_server_machine(cx);
                }
            }),
        );
        subscriptions.push(
            cx.subscribe(&machine_link, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_machine(cx);
                }
            }),
        );
        subscriptions.push(
            cx.subscribe(&machine_name, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.apply_machine_name(cx);
                }
            }),
        );
        subscriptions.push(
            cx.observe_global_in::<remote::Remote>(window, |this, window, cx| {
                this.clear_added_field(window, cx)
            }),
        );
        Self {
            inputs,
            refused: [None; Field::ALL.len()],
            machine_link,
            machine_device,
            machine_name,
            renaming: None,
            name_refused: None,
            machine_server,
            seen_adds: remote::get(cx).map_or(0, |state| state.adds()),
            _inputs: subscriptions,
        }
    }
}

impl SettingsView {
    /// Open on Remote access (the title bar's Host chip, the sidebar).
    pub(crate) fn show_remote_access(&mut self, cx: &mut Context<Self>) {
        self.navigate_to(super::navigation::SettingsPage::RemoteAccess, cx);
    }

    /// A machine added: empty the field it was added from.
    fn clear_added_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = remote::get(cx) else {
            return;
        };
        let (adds, via) = (state.adds(), state.add_via());
        if adds == self.remote.seen_adds {
            return;
        }
        self.remote.seen_adds = adds;
        let field = match via {
            remote::AddVia::Link => &self.remote.machine_link,
            remote::AddVia::Server => &self.remote.machine_server,
        };
        field.update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    /// Take what was typed in `field`: a valid value is saved and applied,
    /// an invalid one is refused with the reason and changes nothing.
    fn apply_remote_field(&mut self, field: Field, cx: &mut Context<Self>) {
        let Some(setting) = remote::get(cx).map(|remote| remote.setting().clone()) else {
            return;
        };
        let text = self.remote.inputs[field.index()]
            .read(cx)
            .value()
            .to_string();
        let applied = field.apply(setting, &text);
        self.remote.refused[field.index()] = applied.as_ref().err().copied();
        if let Ok(setting) = applied {
            remote::set(setting, cx);
        }
        cx.notify();
    }

    pub(super) fn remote_host_section(&self, cx: &mut Context<Self>) -> Div {
        let Some(state) = remote::get(cx) else {
            return section(IconName::Server, "This machine").child(
                div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child("Remote access isn't available in this window."),
            );
        };
        let setting = state.setting().clone();
        let listening = state.listening();
        let error = state.error().map(str::to_string);
        let unsaved = state.save_error().map(|error| {
            status_line(
                IconName::CircleAlert,
                ui::danger(),
                format!("Applies until the app closes, but couldn't be saved: {error}"),
            )
        });
        // Switching on with no address to be reached at is refused under
        // that field, as a typed value is.
        let switch = cx.listener(|this, index: &usize, _, cx| {
            if let Some(setting) = remote::get(cx).map(|remote| remote.setting().clone()) {
                match setting.switched(*index == 1) {
                    Ok(setting) => remote::set(setting, cx),
                    Err(reason) => this.remote.refused[Field::Reach.index()] = Some(reason),
                }
            }
            cx.notify();
        });
        let status = match (listening, error) {
            (Some(address), _) => Some(status_line(
                IconName::CircleCheck,
                ui::success(),
                format!("Listening on {address}. Paired devices can connect."),
            )),
            (None, Some(error)) => Some(status_line(
                IconName::CircleAlert,
                ui::danger(),
                format!("Not listening: {error}"),
            )),
            (None, None) => None,
        };
        section(IconName::Server, "This machine")
            .child(control(
                "Host",
                false,
                ui::segmented(
                    "remote-host",
                    &["Off", "On"],
                    Some(usize::from(setting.enabled)),
                    switch,
                ),
            ))
            .children(unsaved)
            .children(status)
            .children(Field::ALL.map(|field| self.remote_field(field)))
            .child(div().pt_2().text_xs().text_color(ui::faint()).child(
                "Press Enter to apply a change. Other machines dial the Reached at \
                 address, which goes into the pairing link: a listen address such as \
                 0.0.0.0 isn't one they can reach. Any address that reaches this machine \
                 works: on your local network, over a VPN, or a host name.",
            ))
    }

    fn remote_field(&self, field: Field) -> Div {
        let refused = self.remote.refused[field.index()];
        control(
            field.label(),
            false,
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    ui::field().w_full().h(rems(30. / 16.)).child(
                        Input::new(&self.remote.inputs[field.index()])
                            .appearance(false)
                            .small(),
                    ),
                )
                .children(
                    refused.map(|reason| div().text_xs().text_color(ui::danger()).child(reason)),
                ),
        )
    }

    pub(super) fn remote_pairing_section(&self, cx: &mut Context<Self>) -> Div {
        let section = section(IconName::Link, "Pair a device");
        let Some(state) = remote::get(cx).filter(|remote| remote.listening().is_some()) else {
            return section.child(
                div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child("Switch this machine on as a host to pair a device."),
            );
        };
        let shown = state.pairing();
        let code: AnyElement = match shown {
            None => div().into_any_element(),
            Some(Err(error)) => {
                status_line(IconName::CircleAlert, ui::danger(), error.clone()).into_any_element()
            }
            Some(Ok(pairing)) => {
                let link = pairing.link.clone();
                h_flex()
                    .pt_3()
                    .gap_4()
                    .flex_wrap()
                    .items_start()
                    .child(qr::view(pairing.qr.clone(), rems(184. / 16.)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(rems(200. / 16.))
                            .gap_2()
                            .child(div().text_xs().text_color(ui::muted()).child(
                                "Scan the code on the other device, or open the link there.",
                            ))
                            .child(
                                div()
                                    .id("remote-pairing-link")
                                    .p_2()
                                    .rounded_md()
                                    .bg(ui::well())
                                    .text_size(ui::code_rems(12.))
                                    .font_family(ui::mono())
                                    .text_color(ui::fg())
                                    .child(link.clone()),
                            )
                            .child(
                                h_flex().child(
                                    Button::new("remote-copy-link")
                                        .ghost()
                                        .small()
                                        .icon(Icon::new(IconName::Copy))
                                        .label("Copy link")
                                        .on_click(move |_, window, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                link.clone(),
                                            ));
                                            window.push_notification(
                                                Notification::success("Copied to the clipboard."),
                                                cx,
                                            );
                                        }),
                                ),
                            )
                            .child(div().text_xs().text_color(ui::faint()).child(format!(
                                "Valid for {} minutes and works once. A new code replaces \
                                 this one.",
                                pi_rpc::remote::CODE_LIFETIME.as_secs() / 60
                            ))),
                    )
                    .into_any_element()
            }
        };
        section
            .child(
                h_flex().child(
                    Button::new("remote-new-code")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::Link))
                        .label(if matches!(shown, Some(Ok(_))) {
                            "New code"
                        } else {
                            "Create a pairing code"
                        })
                        .on_click(|_, _, cx| remote::new_pairing(cx)),
                ),
            )
            .child(code)
    }

    pub(super) fn remote_devices_section(&self, cx: &mut Context<Self>) -> Div {
        let section = section(IconName::Smartphone, "Paired devices");
        let Some(state) = remote::get(cx) else {
            return section;
        };
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        let rows = state.devices().iter().enumerate().map(|(ix, device)| {
            let key = device.key.clone();
            let short: String = device.key.chars().take(12).collect();
            let added = gentle_core::sessions::relative_time(now_ms, device.added as i64 * 1000);
            h_flex()
                .py_1()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .text_color(ui::fg())
                                .child(device.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(ui::faint())
                                .child(format!("Added {added} · key {short}…")),
                        ),
                )
                .child(
                    Button::new(("remote-revoke", ix))
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Unlink))
                        .label("Revoke")
                        .tooltip("Remove this device; it can't connect until it pairs again")
                        .on_click(move |_, _, cx| remote::revoke(&key, cx)),
                )
        });
        section
            .children(
                state
                    .devices_error()
                    .map(|error| status_line(IconName::CircleAlert, ui::danger(), error.into())),
            )
            .when(state.devices().is_empty(), |section| {
                section.child(
                    div()
                        .text_xs()
                        .text_color(ui::muted())
                        .child("No devices yet. A device that pairs shows here."),
                )
            })
            .children(rows)
    }
}

impl SettingsView {
    /// Pair with the machine whose link was pasted.
    fn add_machine(&mut self, cx: &mut Context<Self>) {
        let link = self.remote.machine_link.read(cx).value().to_string();
        let device = self.remote.machine_device.read(cx).value().to_string();
        remote::add_machine(&link, &device, cx);
        cx.notify();
    }

    /// Add the server whose SSH or tailnet address was typed.
    fn add_server_machine(&mut self, cx: &mut Context<Self>) {
        let address = self.remote.machine_server.read(cx).value().to_string();
        remote::add_server(&address, cx);
        cx.notify();
    }

    /// Rename the machine being renamed to what was typed; an empty name is
    /// refused and the field stays.
    fn apply_machine_name(&mut self, cx: &mut Context<Self>) {
        let Some(fingerprint) = self.remote.renaming.clone() else {
            return;
        };
        let name = self.remote.machine_name.read(cx).value().to_string();
        self.remote.name_refused = remote::rename_machine(&fingerprint, &name, cx).err();
        if self.remote.name_refused.is_none() {
            self.remote.renaming = None;
        }
        cx.notify();
    }

    pub(super) fn remote_machines_section(&self, cx: &mut Context<Self>) -> Div {
        let section = section(IconName::Monitor, "Machines");
        let Some(state) = remote::get(cx) else {
            return section;
        };
        let machines: Vec<Listed> = state
            .machines()
            .iter()
            .map(|machine| {
                let sessions = machine
                    .sessions
                    .iter()
                    .map(|info| (info.id.clone(), info.title.clone(), machine.status(info)))
                    .collect();
                let open_error = machine.open_error.clone();
                (
                    machine.saved.clone(),
                    machine.state.clone(),
                    sessions,
                    open_error,
                )
            })
            .collect();
        let adding = state.adding_machine();
        let via = state.add_via();
        // The last add's outcome, under the form it came from.
        let outcome = state
            .add_machine_error()
            .map(|error| status_line(IconName::CircleAlert, ui::danger(), error.to_string()))
            .or_else(|| {
                state.added_machine().map(|added| {
                    status_line(IconName::CircleCheck, ui::success(), added.to_string())
                })
            });
        let (link_outcome, server_outcome) = match via {
            remote::AddVia::Link => (outcome, None),
            remote::AddVia::Server => (None, outcome),
        };
        let list_error = state.machines_error().map(str::to_string);
        let rows: Vec<Div> = machines
            .iter()
            .enumerate()
            .map(|(ix, (saved, connection, sessions, open_error))| {
                v_flex()
                    .child(self.machine_row(ix, saved, connection, cx))
                    .children(self.new_session_row(ix, saved, open_error.as_deref(), cx))
                    .children(sessions.iter().enumerate().map(|(n, (id, title, status))| {
                        session_row((ix, n), saved, id, title, status.as_ref())
                    }))
            })
            .collect();
        section
            .child(div().text_xs().text_color(ui::muted()).child(
                "Other machines this computer reaches. Create a pairing code on the \
                 other machine and paste its link here, or add a machine running \
                 gentle-shell-server by its SSH address (this computer's ssh logs in with \
                 your keys) or its tailnet address (tailscale://, when it runs with \
                 --tailnet). Sessions you start there keep running when you disconnect.",
            ))
            .children(
                list_error.map(|error| status_line(IconName::CircleAlert, ui::danger(), error)),
            )
            .children(rows)
            .child(self.machine_input("Pairing link", &self.remote.machine_link))
            .child(self.machine_input("This computer", &self.remote.machine_device))
            .child(
                h_flex().pt_2().child(
                    Button::new("remote-add-machine")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::Plus))
                        .label("Add machine")
                        .loading(adding && via == remote::AddVia::Link)
                        .disabled(adding)
                        .on_click(cx.listener(|this, _, _, cx| this.add_machine(cx))),
                ),
            )
            .children(link_outcome)
            .child(self.machine_input("Server address", &self.remote.machine_server))
            .child(
                h_flex().pt_2().child(
                    Button::new("remote-add-server")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::Plus))
                        .label("Add server")
                        .loading(adding && via == remote::AddVia::Server)
                        .disabled(adding)
                        .on_click(cx.listener(|this, _, _, cx| this.add_server_machine(cx))),
                ),
            )
            .children(server_outcome)
    }

    /// Under a machine: New session, which opens the folder explorer on that
    /// machine, and why the last one didn't start.
    fn new_session_row(
        &self,
        ix: usize,
        saved: &remote::SavedMachine,
        open_error: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let fingerprint = saved.fingerprint.clone();
        let opening = remote::opening_session(&fingerprint, cx);
        let row = h_flex().pl_4().child(
            Button::new(("remote-new-session", ix))
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::Plus))
                .label("New session")
                .loading(opening)
                .disabled(opening)
                .tooltip(
                    "Pick a folder of that machine to start an agent in; it keeps running there",
                )
                .on_click(cx.listener(move |_, _, window, cx| {
                    window.dispatch_action(Box::new(remote::BrowseMachine(fingerprint.clone())), cx)
                })),
        );
        Some(v_flex().py_0p5().child(row).children(open_error.map(|why| {
            div()
                .pl_4()
                .text_xs()
                .text_color(ui::danger())
                .child(why.to_string())
        })))
    }

    fn machine_input(&self, label: &'static str, input: &Entity<InputState>) -> Div {
        control(
            label,
            false,
            ui::field()
                .flex_1()
                .min_w_0()
                .h(rems(30. / 16.))
                .child(Input::new(input).appearance(false).small()),
        )
    }

    /// One machine: its name (or the field renaming it), where it is and how
    /// its connection stands, then Rename and Remove, which never yield.
    fn machine_row(
        &self,
        ix: usize,
        saved: &remote::SavedMachine,
        connection: &remote::MachineState,
        cx: &mut Context<Self>,
    ) -> Div {
        let fingerprint = saved.fingerprint.clone();
        let renaming = self.remote.renaming.as_deref() == Some(fingerprint.as_str());
        let (label, color, reason) = match connection {
            remote::MachineState::Connecting => ("Connecting", ui::muted(), None),
            remote::MachineState::Connected => ("Connected", ui::success(), None),
            remote::MachineState::Unreachable(why) => ("Unreachable", ui::warning(), Some(why)),
            remote::MachineState::Refused(why) => ("Refused", ui::danger(), Some(why)),
        };
        let name: AnyElement = if renaming {
            v_flex()
                .gap_1()
                .child(
                    ui::field().w_full().h(rems(30. / 16.)).child(
                        Input::new(&self.remote.machine_name)
                            .appearance(false)
                            .small(),
                    ),
                )
                .children(
                    self.remote
                        .name_refused
                        .map(|reason| div().text_xs().text_color(ui::danger()).child(reason)),
                )
                .into_any_element()
        } else {
            div()
                .truncate()
                .text_sm()
                .text_color(ui::fg())
                .child(saved.name.clone())
                .into_any_element()
        };
        let rename = {
            let (fingerprint, current) = (fingerprint.clone(), saved.name.clone());
            cx.listener(move |this, _, window, cx| {
                this.remote.renaming = Some(fingerprint.clone());
                this.remote.name_refused = None;
                this.remote.machine_name.update(cx, |state, cx| {
                    state.set_value(current.clone(), window, cx);
                    state.focus(window, cx);
                });
                cx.notify();
            })
        };
        h_flex()
            .py_1()
            .gap_2()
            .items_start()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(name)
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(ui::faint())
                            .child(saved.address()),
                    )
                    .children(
                        reason
                            .map(|why| div().text_xs().text_color(ui::muted()).child(why.clone())),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .child(ui::chip(label, color))
                    // This machine is always there, under its own name.
                    .when(!saved.is_this_machine(), |row| {
                        row.child(
                            Button::new(("remote-rename-machine", ix))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Pencil))
                                .tooltip("Rename")
                                .on_click(rename),
                        )
                        .child(
                            Button::new(("remote-remove-machine", ix))
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Trash))
                                .tooltip(if saved.is_server() {
                                    "Remove: forget this machine here; its server keeps running"
                                } else {
                                    "Remove: forget this machine here; pair again to add it back"
                                })
                                .on_click(move |_, _, cx| remote::remove_machine(&fingerprint, cx)),
                        )
                    }),
            )
    }
}

/// A saved machine, how its connection stands, its sessions and why the
/// last one it was asked to start didn't.
type Listed = (
    remote::SavedMachine,
    remote::MachineState,
    Vec<(
        String,
        String,
        Option<gentle_core::remote_machines::SessionStatus>,
    )>,
    Option<String>,
);

/// One of a machine's sessions: its title, what it does, and Open, which
/// never yields; it opens as a tab of the shown workspace.
fn session_row(
    ix: (usize, usize),
    machine: &remote::SavedMachine,
    id: &str,
    title: &str,
    status: Option<&gentle_core::remote_machines::SessionStatus>,
) -> Div {
    let at = remote::SessionRef {
        machine: machine.fingerprint.clone(),
        machine_name: machine.name.clone(),
        session: id.to_string(),
        title: title.to_string(),
    };
    h_flex()
        .pl_4()
        .py_0p5()
        .gap_2()
        .child(
            Icon::new(IconName::MessageSquare)
                .xsmall()
                .text_color(ui::muted()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(ui::fg())
                .child(title.to_string()),
        )
        .children(status.map(|status| {
            let detail: SharedString = status.detail.clone().into();
            div()
                .id(SharedString::from(format!(
                    "remote-session-status-{}-{}",
                    ix.0, ix.1
                )))
                .flex_none()
                .text_xs()
                .text_color(remote::status_color(status.tone))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
                })
                .child(status.short.clone())
        }))
        .child(
            Button::new(SharedString::from(format!(
                "remote-open-session-{}-{}",
                ix.0, ix.1
            )))
            .ghost()
            .xsmall()
            .flex_none()
            .icon(Icon::new(IconName::ExternalLink))
            .label("Open")
            .tooltip("Open as a tab of this workspace; its agent keeps running there")
            .on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(remote::OpenSession(at.clone())), cx)
            }),
        )
}

/// A status line under a control: an icon and wrapping text in `color`.
fn status_line(icon: IconName, color: Hsla, text: String) -> Div {
    h_flex()
        .pt_2()
        .gap_2()
        .items_start()
        .text_xs()
        .text_color(color)
        .child(Icon::new(icon).xsmall().flex_none())
        .child(div().flex_1().min_w_0().child(text))
}
