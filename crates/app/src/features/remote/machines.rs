//! The machines this computer reaches. Each one is added from the pairing
//! link its host shows (Configuration → Remote access → Machines): this
//! computer pairs with it under the name the person gives, pins its key and
//! saves it in `<remote>/machines.json` (`gentle_core::remote_machines`),
//! next to `identity.key`, the key this computer is known by as a host and
//! as a device alike. Or it is added by its SSH or tailnet address, when it
//! runs `gentle-shell-server`: this computer's `ssh` reaches it
//! (`pi_rpc::remote::ssh`), or a TCP connection over Tailscale
//! (`pi_rpc::remote::tailnet`), and sessions can be started there too
//! ([`open_session`]). While the app is open each machine is kept
//! connected: a connection that drops, fails or is refused is tried again
//! every [`RETRY`].
//!
//! A connected machine lists its sessions, and a tab follows one through
//! the machine's connection ([`follow`]): what the host sends for a session
//! goes to the tabs following it. When the connection drops they show they
//! are reconnecting, and once it is back they attach again and get a fresh
//! snapshot.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use gentle_core::remote_machines::{self, Machine as Saved, ServerAddress};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use pi_rpc::Incoming;
use pi_rpc::remote::relay::SessionInfo;
use pi_rpc::remote::{Connection, Identity, PairingLink, RemoteSession};
use serde_json::{Value, json};

use super::{Remote, SessionRef};

/// The machine list, in the host's directory.
const FILE: &str = "machines.json";

/// How long a machine waits before it is tried again.
const RETRY: Duration = Duration::from_secs(5);

const BAD_LINK: &str = "That isn't a pairing link. Copy the whole link the other machine \
                        shows, starting with gentle-shell://pair.";
const BAD_CODE: &str = "The pairing code is wrong, expired or already used. Create a new \
                        code on the other machine and paste its link.";
const NO_DIR: &str = "This system has no data folder for the machine list.";
const GONE: &str = "This machine is no longer in the list of machines.";
const OPEN: &str = "This session is already open in a tab.";

/// What a machine's folder holds, from `browse`: its absolute path (`/`
/// between parts) and entries; why not, otherwise.
pub type Browsed = Result<(String, Vec<pi_rpc::remote::relay::FolderEntry>), String>;

/// How a machine's connection stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Connecting,
    Connected,
    /// Why it can't be reached; it is tried again.
    Unreachable(String),
    /// Why it, or this computer, refused the connection; it is tried again.
    Refused(String),
}

/// A machine this computer reaches.
pub struct Machine {
    pub saved: Saved,
    pub state: State,
    /// Its sessions as it last listed them. They stay while it is
    /// unreachable, as last seen then.
    pub sessions: Vec<SessionInfo>,
    /// When its connection was lost (Unix ms), while it is; `None` while
    /// connected, or before it ever was.
    pub last_seen: Option<u64>,
    /// It listed its sessions since it connected: a tab can tell whether
    /// the session it had is still there.
    listed: bool,
    /// The id of the `open` sent and not answered yet.
    opening: Option<String>,
    /// The `browse` requests sent and not answered yet, by id.
    browsing: HashMap<String, async_channel::Sender<Browsed>>,
    /// The `open` requests a local tab sent and not answered yet, by id:
    /// the session started, or why not.
    starting: HashMap<String, async_channel::Sender<Result<String, String>>>,
    /// Why the last session it was asked to start didn't.
    pub open_error: Option<String>,
    connection: Option<Arc<Connection>>,
    /// The tabs following its sessions.
    followers: Vec<Weak<RemoteSession>>,
    /// Connects, reads and reconnects; dropping it closes the connection.
    _follow: Task<()>,
}

/// Where a machine is added from: its pairing link, or its server address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddVia {
    Link,
    Server,
}

pub(super) struct Machines {
    /// `<app data dir>/remote`; `None` when the system has no data dir.
    dir: Option<PathBuf>,
    pub(super) list: Vec<Machine>,
    /// Why the list could not be read or saved.
    pub(super) error: Option<String>,
    pub(super) adding: bool,
    pub(super) add_error: Option<String>,
    /// Which form the last add came from: its outcome shows under it.
    pub(super) add_via: AddVia,
    /// What the last add that worked did, said in words.
    pub(super) added: Option<String>,
    /// Counts adds that worked, so a form can clear its field once.
    pub(super) adds: u64,
    /// This computer's key, read on first use.
    identity: Option<Identity>,
    /// Numbers `open` requests.
    opens: u64,
    _adding: Task<()>,
}

impl Machines {
    /// Read the saved machines and start connecting to each, after this
    /// machine when `this_machine` (its own server; not in tests).
    pub(super) fn load(dir: Option<PathBuf>, this_machine: bool, cx: &mut App) -> Self {
        let mut machines = Self {
            dir,
            list: Vec::new(),
            error: None,
            adding: false,
            add_error: None,
            add_via: AddVia::Link,
            added: None,
            adds: 0,
            identity: None,
            opens: 0,
            _adding: Task::ready(()),
        };
        let saved = match machines.dir.as_deref().map(read) {
            None => Vec::new(),
            Some(Ok(saved)) => saved,
            Some(Err(error)) => {
                machines.error = Some(error);
                Vec::new()
            }
        };
        let identity = if saved.is_empty() {
            None
        } else {
            match machines.identity() {
                Ok(identity) => Some(identity),
                Err(error) => {
                    machines.error = Some(error);
                    None
                }
            }
        };
        // This machine first, always: its server runs the local tabs.
        if this_machine {
            machines
                .list
                .push(Machine::follow(Saved::this_machine(), None, None, cx));
        }
        if let Some(identity) = identity {
            machines.list.extend(
                saved
                    .into_iter()
                    .map(|saved| Machine::follow(saved, Some(identity.clone()), None, cx)),
            );
        }
        machines
    }

    fn identity(&mut self) -> Result<Identity, String> {
        if let Some(identity) = &self.identity {
            return Ok(identity.clone());
        }
        let dir = self.dir.as_deref().ok_or(NO_DIR)?;
        let identity = Identity::load_or_create(dir).map_err(|err| format!("{err:#}"))?;
        self.identity = Some(identity.clone());
        Ok(identity)
    }

    /// Read the saved list, `edit` it and save it; the list saved.
    fn change(&self, edit: impl FnOnce(&mut Vec<Saved>)) -> Result<Vec<Saved>, String> {
        let dir = self.dir.as_deref().ok_or(NO_DIR)?;
        let mut list = read(dir)?;
        edit(&mut list);
        write(dir, &list)?;
        Ok(list)
    }
}

impl Machine {
    /// How its session `info` reads now: what it does, or, while this
    /// machine is unreachable, what it did when last seen.
    pub fn status(&self, info: &SessionInfo) -> Option<remote_machines::SessionStatus> {
        use pi_rpc::remote::relay::Activity as Wire;
        use remote_machines::Activity;
        let activity = info.activity.map(|activity| match activity {
            Wire::Working => Activity::Working,
            Wire::Idle => Activity::Idle,
            Wire::Waiting => Activity::Waiting,
            Wire::Error => Activity::Error,
        });
        remote_machines::session_status(
            activity,
            info.since,
            info.error.as_deref(),
            info.restored,
            self.last_seen,
            crate::features::usage::now_ms().max(0) as u64,
            crate::features::usage::local_offset_secs(),
        )
    }

    /// Keep `saved` connected, starting with `connection` when there is one.
    /// `identity` is this computer's key, for a paired host.
    fn follow(
        saved: Saved,
        identity: Option<Identity>,
        connection: Option<Connection>,
        cx: &mut App,
    ) -> Self {
        let state = if connection.is_some() {
            State::Connected
        } else {
            State::Connecting
        };
        let target = saved.clone();
        let follow = cx.spawn(async move |cx| {
            let mut next = connection;
            loop {
                let connected = match next.take() {
                    Some(connection) => Ok(connection),
                    None => {
                        let (target, identity) = (target.clone(), identity.clone());
                        on_own_thread(move || reach(&target, identity.as_ref())).await
                    }
                };
                let state = match connected {
                    Ok(connection) => {
                        let incoming = connection.incoming();
                        let connection = Arc::new(connection);
                        cx.update(|cx| attached(&target.fingerprint, connection, cx));
                        let mut refused = None;
                        while let Ok(message) = incoming.recv().await {
                            // After `hello`: the host can't serve it now.
                            if message["type"] == "refused" {
                                let reason = message["reason"].as_str().unwrap_or("no reason");
                                refused = Some(refused_by_host(reason));
                            } else {
                                cx.update(|cx| route(&target.fingerprint, &message, cx));
                            }
                        }
                        cx.update(|cx| lost(&target.fingerprint, cx));
                        refused.unwrap_or(State::Connecting)
                    }
                    Err(error) => failure(&error, &target, false),
                };
                cx.update(|cx| set_state(&target.fingerprint, state, cx));
                cx.background_executor().timer(RETRY).await;
            }
        });
        Self {
            saved,
            state,
            sessions: Vec::new(),
            last_seen: None,
            listed: false,
            opening: None,
            browsing: HashMap::new(),
            starting: HashMap::new(),
            open_error: None,
            connection: None,
            followers: Vec::new(),
            _follow: follow,
        }
    }

    /// The tabs following its sessions, while they do.
    fn followers(&mut self) -> Vec<Arc<RemoteSession>> {
        self.followers
            .retain(|follower| follower.upgrade().is_some_and(|f| f.following()));
        self.followers.iter().filter_map(Weak::upgrade).collect()
    }
}

/// The machine whose key is `fingerprint`.
fn machine<'a>(fingerprint: &str, cx: &'a mut App) -> Option<&'a mut Machine> {
    if !cx.has_global::<Remote>() {
        return None;
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines
        .list
        .iter_mut()
        .find(|machine| machine.saved.fingerprint == fingerprint)
}

/// Run `reach` (connecting or pairing) on a thread of its own and wait for
/// it: it blocks, resolving the name without a bound and then for up to the
/// handshake's deadline, and the shared background executor may have only
/// two threads, which a few machines that are down would hold.
async fn on_own_thread(
    reach: impl FnOnce() -> anyhow::Result<Connection> + Send + 'static,
) -> anyhow::Result<Connection> {
    let (done, result) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("remote-reach".into())
        .spawn(move || {
            let _ = done.send_blocking(reach());
        })?;
    result
        .recv()
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the connecting thread stopped")))
}

fn set_state(fingerprint: &str, state: State, cx: &mut App) {
    if let Some(machine) = machine(fingerprint, cx)
        && machine.state != state
    {
        machine.state = state;
        cx.refresh_windows();
    }
}

/// `connection` to the machine is up: it is asked for its sessions, and
/// the tabs following them attach again.
fn attached(fingerprint: &str, connection: Arc<Connection>, cx: &mut App) {
    let Some(machine) = machine(fingerprint, cx) else {
        return;
    };
    let _ = connection.send(&json!({"type": "list"}));
    for follower in machine.followers() {
        follower.attach(connection.clone());
    }
    machine.connection = Some(connection);
    machine.state = State::Connected;
    machine.last_seen = None;
    cx.refresh_windows();
}

/// Give `message` from the machine to whom it is for: its session list to
/// the machine, a session's messages to the tabs following that session.
fn route(fingerprint: &str, message: &Value, cx: &mut App) {
    let Some(machine) = machine(fingerprint, cx) else {
        return;
    };
    // A local tab's session started, or why not.
    if matches!(message["type"].as_str(), Some("opened" | "error"))
        && let Some(id) = message["id"].as_str()
        && let Some(answer) = machine.starting.remove(id)
    {
        let started = match message["type"].as_str() {
            Some("opened") => message["session"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| "the server's answer named no session".to_string()),
            _ => Err(message["message"]
                .as_str()
                .unwrap_or("the server refused")
                .to_string()),
        };
        let _ = answer.try_send(started);
        return;
    }
    // A folder explorer's answer, or why there is none.
    if matches!(message["type"].as_str(), Some("folder" | "error"))
        && let Some(id) = message["id"].as_str()
        && let Some(answer) = machine.browsing.remove(id)
    {
        let browsed = match message["type"].as_str() {
            Some("folder") => pi_rpc::remote::relay::parse_folder(message)
                .ok_or_else(|| "The machine's answer had no folder.".to_string()),
            _ => match message["message"].as_str() {
                // A server from before folders could be browsed.
                Some(why) if why.starts_with("unknown message type") => Err(format!(
                    "{}'s gentle-shell-server can't list folders yet: update it there.",
                    machine.saved.name
                )),
                Some(why) => Err(why.to_string()),
                None => Err("The machine couldn't read that folder.".into()),
            },
        };
        let _ = answer.try_send(browsed);
        return;
    }
    match message["type"].as_str() {
        Some("sessions") => {
            machine.sessions = pi_rpc::remote::relay::parse_sessions(message);
            machine.listed = true;
            cx.refresh_windows();
            return;
        }
        Some("opened") if machine.opening.is_some() && message["id"] == json!(machine.opening) => {
            machine.opening = None;
            let session = message["session"].as_str().unwrap_or_default();
            let title = machine
                .sessions
                .iter()
                .find(|listed| listed.id == session)
                .map_or_else(|| session.to_string(), |listed| listed.title.clone());
            let at = SessionRef {
                machine: machine.saved.fingerprint.clone(),
                machine_name: machine.saved.name.clone(),
                session: session.to_string(),
                title,
            };
            // Where the person asked for it: the window in front.
            if let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied()) {
                let _ = window.update(cx, |_, window, cx| {
                    window.dispatch_action(Box::new(super::OpenSession(at)), cx)
                });
            }
            cx.refresh_windows();
            return;
        }
        Some("error") if machine.opening.is_some() && message["id"] == json!(machine.opening) => {
            machine.opening = None;
            machine.open_error = message["message"].as_str().map(str::to_string);
            // Said where the person asked for it too: it may have been
            // asked from the folder explorer, which is gone by now.
            let said = machine
                .open_error
                .as_ref()
                .map(|why| format!("{} couldn't start a session: {why}", machine.saved.name));
            if let Some(why) = said
                && let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied())
            {
                let _ = window.update(cx, |_, window, cx| {
                    window.push_notification(Notification::warning(why), cx)
                });
            }
            cx.refresh_windows();
            return;
        }
        _ => {}
    }
    if let Some(session) = message["session"].as_str() {
        for follower in machine.followers() {
            if follower.session() == session {
                follower.deliver(message);
            }
        }
    }
}

/// Start a session in `folder` on the machine whose key is `fingerprint`
/// (one running `gentle-shell-server`); it opens as a tab once started.
/// Why not, when it can't be asked.
pub fn open_session(fingerprint: &str, folder: &str, cx: &mut App) -> Result<(), String> {
    let folder = folder.trim();
    if folder.is_empty() {
        return Err("Enter a folder on that machine, like ~/code/app.".into());
    }
    if !cx.has_global::<Remote>() {
        return Ok(());
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines.opens += 1;
    let id = format!("open-{}", machines.opens);
    let machine = machines
        .list
        .iter_mut()
        .find(|machine| machine.saved.fingerprint == fingerprint)
        .ok_or(GONE)?;
    let connection = machine
        .connection
        .as_ref()
        .ok_or("That machine isn't connected right now.")?;
    connection
        .send(&pi_rpc::remote::relay::open(&id, folder))
        .map_err(|err| format!("{err:#}"))?;
    machine.opening = Some(id);
    machine.open_error = None;
    cx.refresh_windows();
    Ok(())
}

/// Stop the session `session` on the machine whose key is `fingerprint`:
/// its agent ends there, and the tabs following it are told. Why not, when
/// it can't be asked.
pub fn close(fingerprint: &str, session: &str, cx: &App) -> Result<(), String> {
    let machine = cx
        .try_global::<Remote>()
        .and_then(|remote| {
            remote
                .machines
                .list
                .iter()
                .find(|machine| machine.saved.fingerprint == fingerprint)
        })
        .ok_or(GONE)?;
    machine
        .connection
        .as_ref()
        .ok_or("That machine isn't connected right now.")?
        .send(&pi_rpc::remote::relay::close(session))
        .map_err(|err| format!("{err:#}"))
}

/// List the folder `path` (empty or `~`: the home) on the machine whose key
/// is `fingerprint`, one running `gentle-shell-server`. The answer comes on
/// the receiver; it closes unanswered when the connection drops. Why not,
/// when it can't be asked.
pub fn browse(
    fingerprint: &str,
    path: &str,
    cx: &mut App,
) -> Result<async_channel::Receiver<Browsed>, String> {
    if !cx.has_global::<Remote>() {
        return Err(GONE.into());
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines.opens += 1;
    let id = format!("browse-{}", machines.opens);
    let machine = machines
        .list
        .iter_mut()
        .find(|machine| machine.saved.fingerprint == fingerprint)
        .ok_or(GONE)?;
    let connection = machine
        .connection
        .as_ref()
        .ok_or("That machine isn't connected right now.")?;
    connection
        .send(&pi_rpc::remote::relay::browse(&id, path))
        .map_err(|err| format!("{err:#}"))?;
    let (answer, answered) = async_channel::bounded(1);
    machine.browsing.insert(id, answer);
    Ok(answered)
}

/// Whether the machine whose key is `fingerprint` is starting a session.
pub fn opening(fingerprint: &str, cx: &App) -> bool {
    cx.try_global::<Remote>().is_some_and(|remote| {
        remote
            .machines
            .list
            .iter()
            .any(|machine| machine.saved.fingerprint == fingerprint && machine.opening.is_some())
    })
}

/// The connection to the machine is gone: its tabs show they reconnect.
fn lost(fingerprint: &str, cx: &mut App) {
    let Some(machine) = machine(fingerprint, cx) else {
        return;
    };
    machine.connection = None;
    machine.listed = false;
    // Its sessions stay, as last seen: from the first loss, not each retry.
    if machine.last_seen.is_none() && !machine.sessions.is_empty() {
        machine.last_seen = Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as u64),
        );
    }
    // Their answers won't come: the explorers waiting on them say so.
    machine.browsing.clear();
    machine.starting.clear();
    for follower in machine.followers() {
        follower.lost();
    }
    cx.refresh_windows();
}

/// How this machine's server stands; `None` when the app doesn't reach it
/// (tests). Connecting until it listed its sessions.
pub fn this_machine(cx: &App) -> Option<State> {
    let machine = cx
        .try_global::<Remote>()?
        .machines
        .list
        .iter()
        .find(|machine| machine.saved.is_this_machine())?;
    Some(match &machine.state {
        State::Connected if !machine.listed => State::Connecting,
        state => state.clone(),
    })
}

/// Run a local tab's agent in this machine's server, started by `launch`
/// in `cwd`, resuming `resume`: the session `served` again when the server
/// still has it (just followed when `attach`, else restarted), else a new
/// one. The receiver gets the session's id, or why not.
pub fn start_here(
    served: Option<&str>,
    attach: bool,
    cwd: &str,
    launch: &pi_rpc::remote::relay::Launch,
    resume: Option<&str>,
    cx: &mut App,
) -> Result<async_channel::Receiver<Result<String, String>>, String> {
    if !cx.has_global::<Remote>() {
        return Err(GONE.into());
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines.opens += 1;
    let id = format!("here-{}", machines.opens);
    let machine = machines
        .list
        .iter_mut()
        .find(|machine| machine.saved.is_this_machine())
        .ok_or(GONE)?;
    let connection = machine
        .connection
        .clone()
        .ok_or("this machine's server isn't connected")?;
    let (answer, answered) = async_channel::bounded(1);
    let listed = served.filter(|served| machine.sessions.iter().any(|s| s.id == *served));
    let sent = match listed {
        Some(session) if attach => {
            let _ = answer.try_send(Ok(session.to_string()));
            Ok(())
        }
        Some(session) => {
            // Its error, if any, reaches the tab following it.
            let _ = answer.try_send(Ok(session.to_string()));
            connection.send(&pi_rpc::remote::relay::restart(
                session,
                cwd,
                Some(launch),
                resume,
            ))
        }
        None => {
            machine.starting.insert(id.clone(), answer);
            connection.send(&pi_rpc::remote::relay::open_with(&id, cwd, launch, resume))
        }
    };
    sent.map_err(|err| format!("{err:#}"))?;
    Ok(answered)
}

/// Follow `at` in a tab: what its host sends for it comes on the receiver.
/// It attaches now when its machine is connected, else once it is.
pub fn follow(
    at: &SessionRef,
    cx: &mut App,
) -> Result<(Arc<RemoteSession>, async_channel::Receiver<Incoming>), String> {
    let machine = machine(&at.machine, cx).ok_or(GONE)?;
    let followers = machine.followers();
    if followers.iter().any(|f| f.session() == at.session) {
        return Err(OPEN.into());
    }
    let (follower, incoming) = RemoteSession::new(&at.session);
    match &machine.connection {
        Some(connection) => follower.attach(connection.clone()),
        None => follower.lost(),
    }
    machine.followers.push(Arc::downgrade(&follower));
    Ok((follower, incoming))
}

/// Connect to `target` the way it was added: over SSH, over the tailnet,
/// as a paired host with its pinned key, or, for this machine, through the
/// server program the app ships with.
fn reach(target: &Saved, identity: Option<&Identity>) -> anyhow::Result<Connection> {
    if target.is_this_machine() {
        let (program, env) = super::this_machine_server()?;
        pi_rpc::remote::local::connect(&program, &env, env!("CARGO_PKG_VERSION"))
    } else if let Some(ssh) = target.ssh() {
        pi_rpc::remote::ssh::connect(&ssh.destination, ssh.port)
    } else if let Some(tailnet) = target.tailnet() {
        pi_rpc::remote::tailnet::connect(&tailnet.host, tailnet.port)
    } else {
        let identity = identity.ok_or_else(|| anyhow::anyhow!(NO_DIR))?;
        pi_rpc::remote::connect(&target.host, target.port, &target.fingerprint, identity)
    }
}

fn refused_by_host(reason: &str) -> State {
    let reason = reason.trim_end_matches('.');
    State::Refused(format!("The other machine refused: {reason}."))
}

/// Why reaching `target` failed, in plain words. `pairing`: it was being
/// added, so nothing was saved.
pub(super) fn failure(error: &anyhow::Error, target: &Saved, pairing: bool) -> State {
    // A server's failures (ssh's, the tailnet's) are already in plain
    // words, and name the address.
    if target.is_server() {
        return if error.is::<pi_rpc::remote::Unreachable>() {
            State::Unreachable(format!("{error:#}."))
        } else {
            State::Refused(format!("{error:#}."))
        };
    }
    if error.is::<pi_rpc::remote::Unreachable>() {
        return State::Unreachable(format!(
            "Couldn't reach {}:{}. Check that the other machine is on, hosting and \
             reachable from this network. ({error:#})",
            target.host, target.port
        ));
    }
    if let Some(reason) = error.to_string().strip_prefix("the host refused: ") {
        return match reason {
            "the pairing code is wrong, expired or already used" => State::Refused(BAD_CODE.into()),
            _ => refused_by_host(reason),
        };
    }
    if error
        .root_cause()
        .to_string()
        .ends_with("the host's key does not match the pinned fingerprint")
    {
        return State::Refused(if pairing {
            "The machine that answered isn't the one that made this link: its key \
             doesn't match. Nothing was saved."
                .into()
        } else {
            "The machine that answered isn't the one paired: its key changed. If it was \
             set up again, remove it and pair again."
                .into()
        });
    }
    State::Refused(format!(
        "Couldn't connect to {}:{}: {error:#}.",
        target.host, target.port
    ))
}

/// Pair with the machine whose pairing link is `link`, this computer named
/// `device` there, and save it. A machine paired again keeps its name.
pub fn add(link: &str, device: &str, cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    if machines.adding {
        return;
    }
    machines.add_via = AddVia::Link;
    machines.added = None;
    let checked = PairingLink::parse(link.trim())
        .map_err(|_| BAD_LINK.to_string())
        .and_then(|link| {
            let device = remote_machines::parse_name(device)
                .map_err(|_| "Enter a name for this computer.".to_string())?;
            Ok((link, device, machines.identity()?))
        });
    let (link, device, identity) = match checked {
        Ok(checked) => checked,
        Err(error) => {
            machines.add_error = Some(error);
            cx.refresh_windows();
            return;
        }
    };
    machines.adding = true;
    machines.add_error = None;
    let pairing = cx.spawn(async move |cx| {
        let paired = {
            let (link, identity) = (link.clone(), identity.clone());
            on_own_thread(move || pi_rpc::remote::pair(&link, &device, &identity)).await
        };
        let new = Saved {
            name: link.host.clone(),
            host: link.host,
            port: link.port,
            fingerprint: link.fingerprint,
        };
        cx.update(|cx| added(new, identity, paired, cx));
    });
    cx.global_mut::<Remote>().machines._adding = pairing;
    cx.refresh_windows();
}

/// Add the machine at `address` (SSH, or `tailscale://`), which runs
/// `gentle-shell-server`, once this computer reaches it.
pub fn add_server(address: &str, cx: &mut App) {
    if !cx.has_global::<Remote>() {
        return;
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    if machines.adding {
        return;
    }
    machines.add_via = AddVia::Server;
    machines.added = None;
    let checked = ServerAddress::parse(address)
        .map_err(|_| {
            "Enter an SSH address like ssh://user@host, or a tailnet one like \
             tailscale://build-box."
                .to_string()
        })
        .and_then(|address| Ok((address.machine(), machines.identity()?)));
    let (new, identity) = match checked {
        Ok(checked) => checked,
        Err(error) => {
            machines.add_error = Some(error);
            cx.refresh_windows();
            return;
        }
    };
    // The same address again would only reconnect it, silently.
    let known = machines
        .list
        .iter()
        .find(|known| known.saved.fingerprint == new.fingerprint)
        .map(|known| known.saved.name.clone());
    if let Some(name) = known {
        machines.add_error = None;
        machines.added = Some(format!("{name} is already in your machines."));
        machines.adds += 1;
        cx.refresh_windows();
        return;
    }
    machines.adding = true;
    machines.add_error = None;
    let reaching = cx.spawn(async move |cx| {
        let reached = {
            let (new, identity) = (new.clone(), identity.clone());
            on_own_thread(move || reach(&new, Some(&identity))).await
        };
        cx.update(|cx| added(new, identity, reached, cx));
    });
    cx.global_mut::<Remote>().machines._adding = reaching;
    cx.refresh_windows();
}

/// Reaching `new` to add it ended: save the machine and keep it connected,
/// or say why not.
fn added(new: Saved, identity: Identity, reached: anyhow::Result<Connection>, cx: &mut App) {
    let machines = &mut cx.global_mut::<Remote>().machines;
    machines.adding = false;
    let connection = match reached {
        Ok(connection) => connection,
        Err(error) => {
            machines.add_error = Some(match failure(&error, &new, true) {
                State::Unreachable(words) | State::Refused(words) => words,
                State::Connecting | State::Connected => format!("{error:#}"),
            });
            cx.refresh_windows();
            return;
        }
    };
    let saved = machines.change(|list| remote_machines::add(list, new.clone()));
    let saved = match saved {
        Ok(list) => list
            .into_iter()
            .find(|saved| saved.fingerprint == new.fingerprint)
            .unwrap_or(new),
        Err(error) => {
            machines.add_error = Some(format!(
                "Added, but the machine list couldn't be saved: {error}"
            ));
            cx.refresh_windows();
            return;
        }
    };
    machines.error = None;
    machines.added = Some(format!("Added {}.", saved.name));
    machines.adds += 1;
    let fingerprint = saved.fingerprint.clone();
    let mut machine = Machine::follow(saved, Some(identity), Some(connection), cx);
    let list = &mut cx.global_mut::<Remote>().machines.list;
    match list
        .iter_mut()
        .find(|known| known.saved.fingerprint == fingerprint)
    {
        Some(known) => {
            machine.followers = std::mem::take(&mut known.followers);
            *known = machine;
        }
        None => list.push(machine),
    }
    cx.refresh_windows();
}

/// Forget the machine whose key is `fingerprint`: its connection closes.
pub fn remove(fingerprint: &str, cx: &mut App) {
    if !cx.has_global::<Remote>() || fingerprint == remote_machines::THIS_MACHINE {
        return;
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    match machines.change(|list| list.retain(|saved| saved.fingerprint != fingerprint)) {
        Ok(_) => {
            machines.error = None;
            machines.added = None;
            for machine in &mut machines.list {
                if machine.saved.fingerprint == fingerprint {
                    for follower in machine.followers() {
                        follower.end(GONE.into());
                    }
                }
            }
            machines
                .list
                .retain(|machine| machine.saved.fingerprint != fingerprint);
        }
        Err(error) => machines.error = Some(error),
    }
    cx.refresh_windows();
}

/// Call the machine whose key is `fingerprint` `name`, or say why `name`
/// can't be one. A save that fails is kept in the list's error.
pub fn rename(fingerprint: &str, name: &str, cx: &mut App) -> Result<(), &'static str> {
    let name = remote_machines::parse_name(name)?;
    if !cx.has_global::<Remote>() || fingerprint == remote_machines::THIS_MACHINE {
        return Ok(());
    }
    let machines = &mut cx.global_mut::<Remote>().machines;
    let saved = machines.change(|list| {
        if let Some(saved) = list.iter_mut().find(|s| s.fingerprint == fingerprint) {
            saved.name = name.clone();
        }
    });
    match saved {
        Ok(_) => {
            machines.error = None;
            if let Some(machine) = machines
                .list
                .iter_mut()
                .find(|machine| machine.saved.fingerprint == fingerprint)
            {
                machine.saved.name = name;
            }
        }
        Err(error) => machines.error = Some(error),
    }
    cx.refresh_windows();
    Ok(())
}

/// The saved machines; none when the file doesn't exist yet.
fn read(dir: &Path) -> Result<Vec<Saved>, String> {
    let path = dir.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => remote_machines::parse(&text).map_err(|e| format!("{} is {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("Couldn't read {}: {e}", path.display())),
    }
}

/// Save `list` atomically: a temp file renamed over the list.
fn write(dir: &Path, list: &[Saved]) -> Result<(), String> {
    let path = dir.join(FILE);
    let temp = dir.join(format!(".{FILE}.{}.tmp", std::process::id()));
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&temp, remote_machines::to_text(list)))
        .and_then(|()| std::fs::rename(&temp, &path));
    written.map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("Couldn't save {}: {e}", path.display())
    })
}
