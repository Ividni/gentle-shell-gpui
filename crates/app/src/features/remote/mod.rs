//! Remote access: this machine as a host other machines reach. On or off,
//! where it listens and the address others dial live in Configuration →
//! Remote access and in the app's `settings.json` (`remoteHost`, modeled by
//! `gentle_core::remote_host`). While it is on the app listens with
//! `pi_rpc::remote::Host`, whose identity and paired devices live in
//! `<app data dir>/remote`. The title bar shows a Host chip while it listens.
//!
//! Connections that authenticate are served by the session relay
//! (`relay.rs`) until they close: a paired device lists the agent tabs,
//! follows one and drives it. Switching the host off, or moving it to
//! another address or port, detaches the devices and closes their
//! connections with the listener.
//!
//! The other way round, this computer reaches machines it paired with
//! (`machines.rs`): each is added from its pairing link, saved next to this
//! computer's identity and kept connected while the app is open. Their
//! sessions open as conversation-only tabs ([`OpenSession`]), which are
//! never saved nor listed to this machine's own devices.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use gentle_core::remote_host::RemoteHost;
use gpui_kit::*;
use pi_rpc::remote::{Device, Host, Listener};

use crate::shared::{data_dir, qr::Qr, themes};

mod machines;
mod relay;
#[cfg(test)]
mod tests;

pub use gentle_core::remote_machines::Machine as SavedMachine;
pub use machines::{
    AddVia, Machine, State as MachineState, add as add_machine, add_server, browse,
    close as close_session, follow, open_session, opening as opening_session,
    remove as remove_machine, rename as rename_machine, start_here, this_machine,
};

/// One of a machine's sessions, as a tab follows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRef {
    /// The machine's key fingerprint.
    pub machine: String,
    pub machine_name: String,
    /// The host's id of the session.
    pub session: String,
    pub title: String,
}

/// Open `SessionRef` as a tab of the shown workspace.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = remote, no_json)]
pub struct OpenSession(pub SessionRef);

/// Browse the folders of the machine whose key it is, to start a session in
/// one (the folder explorer, on that machine).
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = remote, no_json)]
pub struct BrowseMachine(pub String);

/// A paired device asked this window for an agent tab in this folder: the
/// workspace rooted there shows (created when missing) with a new agent tab.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = remote, no_json)]
pub struct StartAgent(pub std::path::PathBuf);

/// A paired device asked this window to close the agent tab whose session
/// is this id (its view's entity id): its pane closes as its close button
/// would, asking here first while its agent works.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = remote, no_json)]
pub struct CloseAgent(pub u64);

/// The color a session status of `tone` is drawn in.
pub fn status_color(tone: gentle_core::remote_machines::Tone) -> gpui_kit::Hsla {
    use crate::shared::ui;
    use gentle_core::remote_machines::Tone;
    match tone {
        Tone::Working => ui::accent(),
        Tone::Waiting => ui::warning(),
        Tone::Error => ui::danger(),
        Tone::Quiet => ui::faint(),
    }
}

/// Why a remote tab's Files, Git, Terminal and Browser show nothing: they
/// read this computer, and its agent runs on `machine`.
pub fn conversation_only(machine: &str) -> String {
    format!(
        "This tab's agent runs on {machine}. Files, Git, Terminal and Browser show this \
         computer, so they aren't available for it; its conversation is."
    )
}

/// A loopback port for a test host, free when chosen. It comes from
/// 20000-29999, which no system hands out for port 0 (the ephemeral ranges
/// start at 32768 or 49152), so tests that bind port 0 in parallel can't
/// take it between this choice and the host's listen. A port counts as free
/// when nothing answers on it: probing by binding would leave a listening
/// socket that a child another test is forking can hold on to until it
/// execs, and the host's listen would then fail.
#[cfg(test)]
pub(crate) fn test_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let start = (std::process::id() % 10_000) as u16;
    (0..10_000)
        .map(|_| 20_000 + (start + NEXT.fetch_add(1, Ordering::SeqCst)) % 10_000)
        .find(|port| {
            let address = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, *port));
            std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(200))
                .is_err()
        })
        .expect("a free port in 20000-29999")
}

/// Key of the app's `settings.json`.
const KEY: &str = "remoteHost";

/// A pairing code on screen: the link a device opens, and its QR.
pub struct Pairing {
    pub link: String,
    pub qr: Rc<Qr>,
}

pub struct Remote {
    setting: RemoteHost,
    /// `<app data dir>/remote`; `None` when the system has no data dir.
    dir: Option<PathBuf>,
    /// The app's `settings.json`, where the setting is saved.
    store: Option<PathBuf>,
    /// Opened when the host is first switched on, or at startup when it was
    /// paired before.
    host: Option<Arc<Host>>,
    listener: Option<Listener>,
    /// Why the host is not listening although it is on.
    error: Option<String>,
    /// Why the last change could not be saved: it applies until the app
    /// closes, and the saved value is read at the next start.
    save_error: Option<String>,
    /// The code minted last, or why it could not be.
    pairing: Option<Result<Pairing, String>>,
    devices: Vec<Device>,
    /// Why the device list could not be read or a device revoked.
    devices_error: Option<String>,
    /// The agent tabs and the devices connected.
    relay: relay::Relay,
    /// The machines this computer reaches.
    machines: machines::Machines,
    _sessions: Subscription,
    _accept: Task<()>,
}

impl Global for Remote {}

/// The `gentle-shell-server` this app runs for this machine's agents: the
/// one beside its own program (the installers put it there), else one on
/// the PATH. With it, what its environment needs: an isolated app
/// (`GENTLE_SHELL_GPUI_DATA_DIR`) gets a server of its own, in its folder.
pub(crate) fn this_machine_server() -> anyhow::Result<(PathBuf, Vec<(String, std::ffi::OsString)>)>
{
    let name = if cfg!(windows) {
        "gentle-shell-server.exe"
    } else {
        "gentle-shell-server"
    };
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))
        .filter(|program| program.is_file());
    let program = beside
        .or_else(|| pi_rpc::find_program("gentle-shell-server"))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "gentle-shell-server isn't installed beside this app nor on the PATH, so \
                 local agents run inside the app and stop when it quits"
            )
        })?;
    let mut env = Vec::new();
    if data_dir::overridden()
        && let Some(dir) = data_dir::app()
    {
        env.push((
            "GENTLE_SHELL_SERVER_DIR".to_string(),
            dir.join("server").into_os_string(),
        ));
    }
    Ok((program, env))
}

/// Read the saved setting and listen when it is on.
pub fn init(cx: &mut App) {
    load(
        themes::store_path(),
        data_dir::app().map(|dir| dir.join("remote")),
        true,
        cx,
    );
}

/// [`init`] with the settings file and the host's directory given; this
/// machine's server is reached when `this_machine`.
pub(crate) fn load(store: Option<PathBuf>, dir: Option<PathBuf>, this_machine: bool, cx: &mut App) {
    let host_name = sysinfo::System::host_name().unwrap_or_default();
    let saved = store
        .as_deref()
        .and_then(|path| themes::read_key(path, KEY));
    let setting = RemoteHost::from_json(saved.as_ref(), &host_name);
    // A host paired before shows its devices even while it is off.
    let host_files_exist = dir.as_deref().is_some_and(Path::exists);
    let sessions = relay::observe_sessions(cx);
    let machines = machines::Machines::load(dir.clone(), this_machine, cx);
    cx.set_global(Remote {
        setting,
        dir,
        store,
        host: None,
        listener: None,
        error: None,
        save_error: None,
        pairing: None,
        devices: Vec::new(),
        devices_error: None,
        relay: relay::Relay::default(),
        machines,
        _sessions: sessions,
        _accept: Task::ready(()),
    });
    if host_files_exist {
        let remote = cx.global_mut::<Remote>();
        if let Err(err) = remote.open_host() {
            remote.devices_error = Some(err);
        }
        remote.read_devices();
    }
    restart(cx);
}

pub fn get(cx: &App) -> Option<&Remote> {
    cx.try_global::<Remote>()
}

/// Where this machine listens for other machines; `None` while it doesn't.
pub fn listening(cx: &App) -> Option<SocketAddr> {
    get(cx)?.listening()
}

impl Remote {
    pub fn setting(&self) -> &RemoteHost {
        &self.setting
    }

    pub fn listening(&self) -> Option<SocketAddr> {
        self.listener.as_ref().map(Listener::local_addr)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn save_error(&self) -> Option<&str> {
        self.save_error.as_deref()
    }

    pub fn pairing(&self) -> Option<&Result<Pairing, String>> {
        self.pairing.as_ref()
    }

    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    pub fn devices_error(&self) -> Option<&str> {
        self.devices_error.as_deref()
    }

    /// The machines this computer reaches, in the order they were added.
    pub fn machines(&self) -> &[Machine] {
        &self.machines.list
    }

    /// Why the machine list could not be read or saved.
    pub fn machines_error(&self) -> Option<&str> {
        self.machines.error.as_deref()
    }

    /// A machine is being paired.
    pub fn adding_machine(&self) -> bool {
        self.machines.adding
    }

    /// Why the last machine could not be added.
    pub fn add_machine_error(&self) -> Option<&str> {
        self.machines.add_error.as_deref()
    }

    /// Which form the last add came from.
    pub fn add_via(&self) -> AddVia {
        self.machines.add_via
    }

    /// What the last add that worked did.
    pub fn added_machine(&self) -> Option<&str> {
        self.machines.added.as_deref()
    }

    /// How many adds have worked; it changes with each.
    pub fn adds(&self) -> u64 {
        self.machines.adds
    }

    /// How many admitted connections are open.
    #[cfg(test)]
    pub fn connections(&self) -> usize {
        self.relay.peers()
    }

    fn open_host(&mut self) -> Result<Arc<Host>, String> {
        if let Some(host) = &self.host {
            return Ok(host.clone());
        }
        let dir = self
            .dir
            .as_deref()
            .ok_or("This system has no data folder for the host's files.")?;
        let host = Host::open(dir).map_err(|err| format!("{err:#}"))?;
        self.host = Some(host.clone());
        Ok(host)
    }

    /// Read the device list again; whether it could be read.
    fn read_devices(&mut self) -> bool {
        let Some(host) = &self.host else {
            return false;
        };
        match host.devices() {
            Ok(devices) => {
                self.devices = devices;
                self.devices_error = None;
                true
            }
            Err(err) => {
                self.devices_error = Some(format!("{err:#}"));
                false
            }
        }
    }

    /// Stop listening, detach the devices and close their connections.
    fn stop(&mut self) {
        self._accept = Task::ready(());
        self.listener = None;
        self.relay.stop();
        self.error = None;
        self.retire_code();
    }

    /// Take the code minted last off the screen so it can no longer pair.
    /// It lives in the host until it is used or expires, and the host has no
    /// way to cancel it, so a new code that is never shown replaces it:
    /// 128 random bits nobody holds. The listener and its connections keep
    /// running. When that fails, the screen says so.
    fn retire_code(&mut self) {
        if self.pairing.take().is_none() {
            return;
        }
        let Some(host) = &self.host else {
            return;
        };
        // Any valid address and port: the link is dropped.
        if let Err(err) = host.pairing_link("localhost", 1, SystemTime::now()) {
            self.pairing = Some(Err(format!(
                "The last pairing code could not be retired and works until it \
                 expires: {err:#}"
            )));
        }
    }
}

/// Save a new setting and apply it: switching on listens, switching off
/// stops, and a new address or port listens there instead. The caller has
/// validated it (`gentle_core::remote_host`).
pub fn set(setting: RemoteHost, cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let remote = cx.global_mut::<Remote>();
    // The same value again only matters when it is on and not listening:
    // choosing On after a failed listen tries once more.
    let retry = setting.enabled && remote.listener.is_none();
    if remote.setting == setting && !retry {
        return;
    }
    let relisten = retry
        || remote.setting.enabled != setting.enabled
        || remote.setting.socket_addr() != setting.socket_addr();
    remote.setting = setting.clone();
    // A code on screen carries the old address or port.
    remote.retire_code();
    // Written here, in order: two saves on other threads could land
    // swapped and leave the earlier choice on disk.
    if let Some(path) = &remote.store {
        remote.save_error = themes::write_key(path, KEY, setting.to_json())
            .err()
            .map(|err| err.to_string());
    }
    if relisten {
        restart(cx);
    } else {
        cx.refresh_windows();
    }
}

/// Stop listening, then listen again when the setting is on. A failure is
/// kept for Configuration to show; nothing else is tried.
fn restart(cx: &mut App) {
    let remote = cx.global_mut::<Remote>();
    remote.stop();
    let incoming = if remote.setting.enabled {
        let address = remote.setting.socket_addr();
        match remote
            .open_host()
            .and_then(|host| host.listen(address).map_err(|err| format!("{err:#}")))
        {
            Ok(listener) => {
                let incoming = listener.connections();
                remote.listener = Some(listener);
                remote.read_devices();
                Some(incoming)
            }
            Err(err) => {
                remote.error = Some(err);
                None
            }
        }
    } else {
        None
    };
    if let Some(incoming) = incoming {
        let accept = cx.spawn(async move |cx| {
            while let Ok(connection) = incoming.recv().await {
                cx.update(|cx| relay::admit(connection, cx));
            }
        });
        cx.global_mut::<Remote>()._accept = accept;
    }
    cx.refresh_windows();
}

/// Mint a pairing code for the address others reach this machine by and the
/// port it listens on. Only while listening.
pub fn new_pairing(cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let remote = cx.global_mut::<Remote>();
    let (Some(host), Some(address)) = (remote.host.clone(), remote.listening()) else {
        return;
    };
    let pairing = host
        .pairing_link(&remote.setting.reach, address.port(), SystemTime::now())
        .map_err(|err| format!("{err:#}"))
        .and_then(|link| {
            let link = link.to_string();
            let qr = Qr::new(&link).ok_or("The pairing link is too long for a QR code.")?;
            Ok(Pairing {
                link,
                qr: Rc::new(qr),
            })
        });
    remote.pairing = Some(pairing);
    cx.refresh_windows();
}

/// Remove the device with public key `key`; its live connections close,
/// and nothing it sent that is still waiting is acted on. What it already
/// started (a run, a shell command) keeps going until it ends or the window
/// stops it.
pub fn revoke(key: &str, cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let remote = cx.global_mut::<Remote>();
    let Some(host) = remote.host.clone() else {
        return;
    };
    match host.revoke(key) {
        Ok(_) => {
            remote.relay.revoke(key);
            remote.read_devices();
        }
        Err(err) => remote.devices_error = Some(format!("{err:#}")),
    }
    cx.refresh_windows();
}
