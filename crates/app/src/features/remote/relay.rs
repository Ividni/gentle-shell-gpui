//! The session relay: what a paired device does with this machine's agent
//! tabs over its connection (the messages are `pi_rpc::remote::relay`'s).
//!
//! Every agent tab (`SessionView`) is a session from the moment it is built
//! until it is released, under its entity id. A device attached to a session
//! gets the records of the tab's backend through a tap (`PiProcess::tap`),
//! which never waits: a forwarder per attachment, on the background
//! executor, builds the snapshot and then sends each record. Requests go to
//! the backend with ids it numbers itself (`PiProcess::relay`), so they
//! never meet the window's or another device's; the forwarder gives each
//! response back its device's id. Answers to questions go through the tab,
//! like the window's, so whichever comes first wins.
//!
//! A device that does not keep up waits in its backlog, never the tab or
//! another device; one that falls [`DEVICE_BACKLOG`] records behind is
//! dropped. Messages are taken from a connection as they arrive and handled
//! at once on the UI thread, while the device is still connected: once it
//! is revoked or the host stops, what it sent and is still waiting is
//! dropped unread. A connection is served only if, when the app takes it,
//! a fresh read of the device list has its device and it is still open, so
//! one revoked before then is never served; when that read fails, the
//! device is told it is refused and why. Revoking sends nothing to a
//! backend on the device's behalf: work it already started there (a run, a
//! shell command) keeps going until it ends or the window stops it.
//!
//! A forwarder runs on another thread and doesn't stop at once when its
//! attachment goes, so it sends only through its attachment's [`Gate`],
//! closed when the attachment goes: nothing it sends follows the
//! `detached` the device gets then.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use gpui_kit::*;
use pi_rpc::PiProcess;
use pi_rpc::remote::Connection;
use pi_rpc::remote::relay::{self as wire, DeviceMessage};
use serde_json::{Value, json};

use super::Remote;
use crate::features::session::{SessionEvent, SessionView};

/// How many of a session's records may wait for one device. One that falls
/// this far behind is dropped: its connection closes.
const DEVICE_BACKLOG: usize = 256;

/// Bytes a device may have unread before its forwarder waits for it to
/// catch up, the records waiting in its backlog meanwhile.
const DEVICE_WINDOW: usize = 1024 * 1024;

/// How often a forwarder waiting for its device looks whether the backlog
/// overflowed meanwhile.
const BACKLOG_CHECK: Duration = Duration::from_millis(100);

const NOT_ATTACHED: &str = "this device is not attached to that session";
const NO_SESSION: &str = "there is no such session";
const UNREAD_DEVICES: &str =
    "the host could not read its device list to check this device; try again";

/// The sessions and the devices connected.
#[derive(Default)]
pub(super) struct Relay {
    sessions: Vec<Session>,
    peers: Vec<Peer>,
    /// Numbers peers and attachments.
    counter: u64,
    /// Agent tabs devices asked to open, until the tab is built: the peer,
    /// the device's id and the folder.
    opening: Vec<(u64, String, PathBuf)>,
}

struct Session {
    id: String,
    view: WeakEntity<SessionView>,
    window: AnyWindowHandle,
    title: String,
}

/// A connected device.
struct Peer {
    number: u64,
    connection: Arc<Connection>,
    attached: Vec<Attachment>,
}

struct Attachment {
    session: String,
    number: u64,
    /// The device's id of each request in flight, by the backend's.
    pending: Pending,
    gate: Gate,
    process: Weak<PiProcess>,
    _forward: Task<()>,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.gate.close();
    }
}

type Pending = Arc<Mutex<HashMap<String, String>>>;

/// Whether an attachment's forwarder may still send. A send holds it, and
/// it is closed before the device is told it was detached, so nothing the
/// forwarder sends follows that message.
#[derive(Clone, Default)]
struct Gate(Arc<Mutex<bool>>);

impl Gate {
    fn close(&self) {
        *self.0.lock().unwrap() = true;
    }

    /// Send `message` unless the gate is closed.
    fn send(&self, connection: &Connection, message: &Value) -> Result<(), End> {
        let closed = self.0.lock().unwrap();
        if *closed {
            return Err(End::Detached);
        }
        connection.send(message).map_err(|_| End::Behind)
    }
}

impl Relay {
    /// How many devices are connected.
    #[cfg(test)]
    pub(super) fn peers(&self) -> usize {
        self.peers.len()
    }

    /// How many sessions devices are attached to, in all.
    #[cfg(all(test, unix))]
    pub(super) fn attachments(&self) -> usize {
        self.peers.iter().map(|peer| peer.attached.len()).sum()
    }

    /// Messages received from devices and not handled yet.
    #[cfg(all(test, unix))]
    pub(super) fn waiting(&self) -> usize {
        self.peers
            .iter()
            .map(|peer| peer.connection.incoming().len())
            .sum()
    }

    /// Tell each device what it was attached to, then close each connection
    /// in order, so those messages reach a device that is reading.
    pub(super) fn stop(&mut self) {
        for peer in self.peers.drain(..) {
            for attachment in &peer.attached {
                attachment.gate.close();
                let detached = wire::detached(&attachment.session, "the host stopped");
                let _ = peer.connection.send(&detached);
            }
            peer.connection.finish();
        }
    }

    /// The device with public key `key` was revoked: its connections are
    /// no longer served, so nothing it sent and is still waiting is acted
    /// on, and its attachments stop. Nothing is sent for it: what it already
    /// started keeps going until it ends or the window stops it.
    pub(super) fn revoke(&mut self, key: &str) {
        self.peers.retain(|peer| peer.connection.peer_key() != key);
    }

    fn peer(&mut self, number: u64) -> Option<&mut Peer> {
        self.peers.iter_mut().find(|peer| peer.number == number)
    }

    fn sessions(&self) -> Value {
        let list: Vec<wire::SessionInfo> = self
            .sessions
            .iter()
            .map(|session| wire::SessionInfo::named(&session.id, &session.title))
            .collect();
        wire::sessions(&list)
    }

    /// Send every device the session list, after it changed.
    fn announce(&self) {
        let sessions = self.sessions();
        for peer in &self.peers {
            let _ = peer.connection.send(&sessions);
        }
    }
}

/// The relay, while the app has remote access.
fn relay_mut(cx: &mut App) -> Option<&mut Relay> {
    if cx.has_global::<Remote>() {
        Some(&mut cx.global_mut::<Remote>().relay)
    } else {
        None
    }
}

/// The id devices know the tab `view` by: this run's mark, then the view's
/// entity id, so a device still following a tab from before the app
/// restarted never takes a new tab that reuses the number.
pub(crate) fn session_id(view: EntityId) -> String {
    static RUN: std::sync::LazyLock<String> = std::sync::LazyLock::new(wire::run_id);
    format!("{}-{}", *RUN, view.as_u64())
}

/// Follow every agent tab built from now on as a session.
pub(super) fn observe_sessions(cx: &mut App) -> Subscription {
    cx.observe_new(|view: &mut SessionView, window, cx| {
        // Another machine's session: listing it would loop back to it.
        let (Some(window), false) = (window, view.is_remote()) else {
            return;
        };
        let entity = cx.entity();
        let id = session_id(entity.entity_id());
        let session = Session {
            id: id.clone(),
            view: entity.downgrade(),
            window: window.window_handle(),
            title: view.title(),
        };
        cx.subscribe_self(|view, event, cx| {
            if matches!(event, SessionEvent::ChromeChanged) {
                retitle(&session_id(cx.entity().entity_id()), view.title(), cx);
            }
        })
        .detach();
        cx.on_release(move |_, cx| release(&id, cx)).detach();
        // A tab a device asked for: tell it which session it is.
        let cwd = dunce::canonicalize(view.cwd()).unwrap_or_else(|_| view.cwd().clone());
        if let Some(relay) = relay_mut(cx) {
            relay.sessions.push(session);
            relay.announce();
            if let Some(at) = relay
                .opening
                .iter()
                .position(|(_, _, folder)| *folder == cwd)
            {
                let (peer, asked, _) = relay.opening.remove(at);
                if let Some(peer) = relay.peer(peer) {
                    let id = session_id(entity.entity_id());
                    let _ = peer.connection.send(&wire::opened(&asked, &id));
                }
            }
        }
    })
}

fn retitle(id: &str, title: String, cx: &mut App) {
    let Some(relay) = relay_mut(cx) else {
        return;
    };
    if let Some(session) = relay.sessions.iter_mut().find(|session| session.id == id)
        && session.title != title
    {
        session.title = title;
        relay.announce();
    }
}

/// The tab `id` is gone: its devices are detached and told.
fn release(id: &str, cx: &mut App) {
    let Some(relay) = relay_mut(cx) else {
        return;
    };
    relay.sessions.retain(|session| session.id != id);
    for peer in &mut relay.peers {
        let before = peer.attached.len();
        peer.attached.retain(|attachment| attachment.session != id);
        if peer.attached.len() < before {
            let _ = peer
                .connection
                .send(&wire::detached(id, "the session closed"));
        }
    }
    relay.announce();
    cx.refresh_windows();
}

/// Serve `connection` until it closes. The device list is read again: a
/// new device may have paired, and admission goes by this read alone. One
/// whose device is no longer paired, or that already closed (revoked
/// between the host authenticating it and now), is dropped unserved:
/// nothing it sent is handled. When the list can't be read, the device is
/// told it is refused and why, and its connection closes.
pub(super) fn admit(connection: Connection, cx: &mut App) {
    let messages = connection.incoming();
    let remote = cx.global_mut::<Remote>();
    if !remote.read_devices() {
        let _ = connection.send(&wire::refused(UNREAD_DEVICES));
        connection.finish();
        cx.refresh_windows();
        return;
    }
    let paired = remote
        .devices
        .iter()
        .any(|device| device.key == connection.peer_key());
    if !paired || messages.is_closed() {
        cx.refresh_windows();
        return;
    }
    remote.relay.counter += 1;
    let number = remote.relay.counter;
    remote.relay.peers.push(Peer {
        number,
        connection: Arc::new(connection),
        attached: Vec::new(),
    });
    cx.spawn(async move |cx| {
        while let Ok(message) = messages.recv().await {
            if !cx.update(|cx| handle(number, &message, cx)) {
                break;
            }
        }
        cx.update(|cx| {
            if let Some(relay) = relay_mut(cx) {
                relay.peers.retain(|peer| peer.number != number);
            }
            cx.refresh_windows();
        });
    })
    .detach();
    cx.refresh_windows();
}

/// Act on one message from device `number` and answer it: an error, and
/// nothing changed, when it is malformed or can't be done. `false`, and
/// nothing done, once the device is no longer connected (revoked, or the
/// host stopped).
fn handle(number: u64, message: &Value, cx: &mut App) -> bool {
    if relay_mut(cx).and_then(|relay| relay.peer(number)).is_none() {
        return false;
    }
    let reply = match DeviceMessage::parse(message, wire::Host::Window) {
        Ok(parsed) => act(number, parsed, cx),
        Err(reason) => Err(reason),
    };
    let reply = match reply {
        Ok(None) => return true,
        Ok(Some(reply)) => reply,
        Err(reason) => wire::error(message, &reason),
    };
    if let Some(peer) = cx.global_mut::<Remote>().relay.peer(number) {
        let _ = peer.connection.send(&reply);
    }
    true
}

fn act(number: u64, message: DeviceMessage, cx: &mut App) -> Result<Option<Value>, String> {
    let relay = &mut cx.global_mut::<Remote>().relay;
    match message {
        DeviceMessage::List => Ok(Some(relay.sessions())),
        DeviceMessage::Attach { session } => attach(number, session, cx).map(|()| None),
        DeviceMessage::Detach { session } => {
            let peer = relay.peer(number).ok_or(NOT_ATTACHED)?;
            let at = peer
                .attached
                .iter()
                .position(|attachment| attachment.session == session)
                .ok_or(NOT_ATTACHED)?;
            peer.attached.remove(at);
            Ok(Some(wire::detached(&session, "the device detached")))
        }
        DeviceMessage::Request {
            session,
            id,
            command,
        } => request(relay, number, &session, id, |_| Ok(command)),
        // Tagged with the attachment, so its answer reaches only it, and
        // this window's tab leaves it alone.
        DeviceMessage::Desktop {
            session,
            id,
            payload,
        } => request(relay, number, &session, id, |tag| {
            wire::desktop_command(&payload, tag)
        }),
        DeviceMessage::Answer {
            session,
            id,
            answer,
        } => {
            let attached = relay
                .peer(number)
                .is_some_and(|peer| peer.attached.iter().any(|a| a.session == session));
            if !attached {
                return Err(NOT_ATTACHED.into());
            }
            let found = relay.sessions.iter().find(|s| s.id == session);
            let (view, window) = found
                .and_then(|s| Some((s.view.upgrade()?, s.window)))
                .ok_or(NO_SESSION)?;
            window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| view.answer_remote(&id, answer, window, cx))
                })
                .map_err(|_| NO_SESSION.to_string())?
                .map(|()| None)
                .map_err(str::to_string)
        }
        // A device opens an agent tab in this window, in a folder it may
        // pick by browsing, or closes one: it can already drive any tab
        // here, so this gives it nothing more.
        DeviceMessage::Open {
            id,
            cwd,
            launch: None,
            resume: None,
        } => {
            let folder = wire::resolve_folder(&cwd, dirs::home_dir().as_deref())?;
            let window = cx
                .active_window()
                .or_else(|| cx.windows().first().copied())
                .ok_or("this machine has no window open")?;
            cx.global_mut::<Remote>()
                .relay
                .opening
                .push((number, id, folder.clone()));
            window
                .update(cx, |_, window, cx| {
                    window.dispatch_action(Box::new(super::StartAgent(folder)), cx)
                })
                .map_err(|_| "this machine has no window open".to_string())?;
            Ok(None)
        }
        DeviceMessage::Open { .. } => Err("this window starts its agents as it chooses".into()),
        DeviceMessage::Restart { .. } => Err("this window restarts its own agents".into()),
        DeviceMessage::Browse { id, path } => {
            let connection = relay
                .peer(number)
                .map(|peer| peer.connection.clone())
                .ok_or(NOT_ATTACHED)?;
            // Off the UI thread: a large or slow folder doesn't stall it.
            cx.background_executor()
                .spawn(async move {
                    let reply = match wire::read_folder(&path, dirs::home_dir().as_deref()) {
                        Ok((path, entries)) => wire::folder(&id, &path, &entries),
                        Err(why) => wire::error(&json!({ "id": id }), &why),
                    };
                    let _ = connection.send(&reply);
                })
                .detach();
            Ok(None)
        }
        DeviceMessage::Close { session } => {
            let (window, view) = relay
                .sessions
                .iter()
                .find(|s| s.id == session)
                .map(|s| (s.window, s.view.entity_id()))
                .ok_or(NO_SESSION)?;
            let id = view.as_u64();
            window
                .update(cx, |_, window, cx| {
                    window.dispatch_action(Box::new(super::CloseAgent(id)), cx)
                })
                .map_err(|_| NO_SESSION.to_string())?;
            Ok(None)
        }
    }
}

/// Write device `number`'s command to attached `session`'s backend, its
/// response to come back under the device's `id`; `command` is given the
/// attachment's number.
fn request(
    relay: &mut Relay,
    number: u64,
    session: &str,
    id: String,
    command: impl FnOnce(u64) -> Result<Value, String>,
) -> Result<Option<Value>, String> {
    let attachment = relay
        .peer(number)
        .and_then(|peer| peer.attached.iter().find(|a| a.session == session))
        .ok_or(NOT_ATTACHED)?;
    let command = command(attachment.number)?;
    let process = attachment
        .process
        .upgrade()
        .ok_or("that session's agent stopped")?;
    // Held while the command is written, so its response can't reach the
    // forwarder before its id is known.
    let mut pending = attachment.pending.lock().unwrap();
    let ours = process.relay(command).map_err(|err| format!("{err:#}"))?;
    pending.insert(ours, id);
    Ok(None)
}

/// Attach device `number` to `session`: a tap on its backend, and the
/// requests whose answers make the snapshot, all before any record is
/// forwarded.
fn attach(number: u64, session: String, cx: &mut App) -> Result<(), String> {
    let relay = &mut cx.global_mut::<Remote>().relay;
    let peer = relay.peer(number).ok_or(NOT_ATTACHED)?;
    if peer.attached.iter().any(|a| a.session == session) {
        return Err("this device is already attached to that session".into());
    }
    let connection = peer.connection.clone();
    let view = relay
        .sessions
        .iter()
        .find(|s| s.id == session)
        .and_then(|s| s.view.upgrade())
        .ok_or(NO_SESSION)?;
    let view = view.read(cx);
    let process = view.process().ok_or(if view.served().is_some() {
        "that session's agent runs in this machine's gentle-shell-server: add the machine \
         by its SSH or tailnet address to reach it"
    } else {
        "that session's agent is not running"
    })?;
    let (sink, records) = async_channel::bounded(DEVICE_BACKLOG);
    process.tap(sink);
    let asked = (|| {
        let messages = process.relay(json!({"type": "get_messages"}))?;
        anyhow::Ok((messages, process.relay(json!({"type": "get_state"}))?))
    })();
    let (messages, state) = asked.map_err(|err| format!("{err:#}"))?;
    let relay = &mut cx.global_mut::<Remote>().relay;
    relay.counter += 1;
    let serial = relay.counter;
    let pending = Pending::default();
    let gate = Gate::default();
    let forwarder = Forwarder {
        session: session.clone(),
        tag: serial,
        connection,
        records,
        pending: pending.clone(),
        gate: gate.clone(),
        process: Arc::downgrade(&process),
        executor: cx.background_executor().clone(),
    };
    let forward = cx.spawn(async move |cx| {
        let end = cx.background_spawn(forwarder.run(messages, state)).await;
        cx.update(|cx| ended(number, serial, end, cx));
    });
    if let Some(peer) = cx.global_mut::<Remote>().relay.peer(number) {
        peer.attached.push(Attachment {
            session,
            number: serial,
            pending,
            gate,
            process: Arc::downgrade(&process),
            _forward: forward,
        });
    }
    Ok(())
}

/// Why a forwarder stopped.
enum End {
    /// The device fell [`DEVICE_BACKLOG`] records behind, or its
    /// connection closed.
    Behind,
    /// The session's backend stopped.
    Stopped,
    /// The attachment is gone: its gate closed.
    Detached,
}

/// Attachment `serial` of device `number` stopped forwarding: a device that
/// fell behind is dropped, and one whose session's backend stopped is told.
fn ended(number: u64, serial: u64, end: End, cx: &mut App) {
    let Some(relay) = relay_mut(cx) else {
        return;
    };
    let Some(peer) = relay.peer(number) else {
        return;
    };
    let Some(at) = peer.attached.iter().position(|a| a.number == serial) else {
        return;
    };
    let attachment = peer.attached.remove(at);
    match end {
        End::Stopped => {
            let detached = wire::detached(&attachment.session, "the session's agent stopped");
            let _ = peer.connection.send(&detached);
        }
        End::Behind => relay.peers.retain(|peer| peer.number != number),
        End::Detached => {}
    }
    cx.refresh_windows();
}

/// Moves one session's records to one device.
struct Forwarder {
    session: String,
    /// The attachment's number: its Desktop requests' tag.
    tag: u64,
    connection: Arc<Connection>,
    records: async_channel::Receiver<Value>,
    pending: Pending,
    gate: Gate,
    process: Weak<PiProcess>,
    executor: BackgroundExecutor,
}

impl Forwarder {
    /// Send the snapshot, then every record, until the device falls behind
    /// or the backend stops. `messages` and `state` are the ids of the
    /// `get_messages` and `get_state` requests sent after the tap began.
    async fn run(self, messages: String, state: String) -> End {
        match self.join(&messages, &state).await {
            Ok(()) => loop {
                let sent = match self.next().await {
                    Ok(record) => self.forward(record).await,
                    Err(end) => Err(end),
                };
                if let Err(end) = sent {
                    return end;
                }
            },
            Err(end) => end,
        }
    }

    /// Records before the `get_messages` answer are in it, except the
    /// questions, which go in the snapshot; those after it wait until the
    /// `get_state` answer completes the snapshot, then follow it.
    async fn join(&self, messages: &str, state: &str) -> Result<(), End> {
        let mut questions: Vec<Value> = Vec::new();
        let mut conversation = None;
        let mut held = Vec::new();
        loop {
            let record = self.next().await?;
            let answers = |id: &str| record["type"] == "response" && record["id"] == id;
            match &conversation {
                None if answers(messages) => {
                    conversation = Some(record["data"]["messages"].clone());
                }
                None if is_question(&record) => questions.push(record),
                None if record["type"] == "extension_ui_response" => {
                    questions.retain(|question| question["id"] != record["id"]);
                }
                None if record["type"] != "response" => {}
                Some(conversation) if answers(state) => {
                    let snapshot = wire::snapshot(
                        &self.session,
                        conversation.clone(),
                        record["data"].clone(),
                        questions,
                    );
                    self.send(&snapshot).await?;
                    for record in held {
                        self.forward(record).await?;
                    }
                    return Ok(());
                }
                _ if held.len() == DEVICE_BACKLOG => return Err(End::Behind),
                _ => held.push(record),
            }
        }
    }

    /// The next record, or why there is none: a tap closed while its
    /// backend runs was full.
    async fn next(&self) -> Result<Value, End> {
        if self.records.is_closed() && !self.stopped() {
            return Err(End::Behind);
        }
        self.records.recv().await.map_err(|_| {
            if self.stopped() {
                End::Stopped
            } else {
                End::Behind
            }
        })
    }

    fn stopped(&self) -> bool {
        self.process.upgrade().is_none_or(|process| process.ended())
    }

    /// Send `record` as the relay message it makes: a response to one of
    /// this device's requests with its id back, an answer written as
    /// `resolved`, anything else as an event. Other responses are not this
    /// device's.
    async fn forward(&self, record: Value) -> Result<(), End> {
        let message = match record["type"].as_str() {
            Some("response") => {
                let ours = record["id"].as_str().unwrap_or_default();
                let Some(id) = self.pending.lock().unwrap().remove(ours) else {
                    return Ok(());
                };
                wire::response(&self.session, &id, record)
            }
            Some("extension_ui_response") => {
                wire::resolved(&self.session, record["id"].as_str().unwrap_or_default())
            }
            // A Desktop answer reaches only the attachment that asked.
            Some("extension_ui_request") => match wire::desktop_record(record, self.tag) {
                Some(record) => wire::event(&self.session, record),
                None => return Ok(()),
            },
            _ => wire::event(&self.session, record),
        };
        self.send(&message).await
    }

    /// Send `message` once the device has caught up to [`DEVICE_WINDOW`],
    /// unless its backlog overflows first.
    async fn send(&self, message: &Value) -> Result<(), End> {
        if self.connection.unsent() > DEVICE_WINDOW {
            let caught_up = async {
                self.connection.catch_up(DEVICE_WINDOW).await;
                Ok(())
            };
            let overflowed = async {
                loop {
                    self.executor.timer(BACKLOG_CHECK).await;
                    if self.records.is_closed() && !self.stopped() {
                        return Err(End::Behind);
                    }
                }
            };
            smol::future::or(caught_up, overflowed).await?;
        }
        self.gate.send(&self.connection, message)
    }
}

/// Whether `record` is a question the agent waits on: a dialog request.
fn is_question(record: &Value) -> bool {
    record["type"] == "extension_ui_request"
        && serde_json::from_value::<pi_rpc::UiRequest>(record.clone())
            .is_ok_and(|request| request.method.is_dialog())
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::SystemTime;

    use gpui_kit::{Task, TestAppContext};
    use pi_rpc::remote::{Host, Identity};

    // Not a glob: GPUI exports a `test` attribute that would shadow `#[test]`.
    use super::{
        Arc, Attachment, DEVICE_BACKLOG, Duration, Forwarder, Gate, Pending, Weak, json, wire,
    };

    /// On real threads, as in the app: an attachment goes and its device is
    /// told `detached` while its forwarder, on another thread, is still fed
    /// records; nothing from that forwarder reaches the device after it.
    #[gpui_kit::test]
    fn nothing_a_running_forwarder_sends_follows_detached(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!(
            "gentle-remote-gate-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let host = Host::open(&dir.join("host")).unwrap();
        let port = crate::features::remote::test_port();
        let listener = host.listen((Ipv4Addr::LOCALHOST, port).into()).unwrap();
        let link = host
            .pairing_link("127.0.0.1", port, SystemTime::now())
            .unwrap();
        let phone = Identity::load_or_create(&dir.join("phone")).unwrap();
        let device = pi_rpc::remote::pair(&link, "phone", &phone).unwrap();
        let connection = Arc::new(listener.connections().recv_blocking().unwrap());

        let (sink, records) = async_channel::bounded(DEVICE_BACKLOG);
        let attachment = Attachment {
            session: "s".into(),
            number: 1,
            pending: Pending::default(),
            gate: Gate::default(),
            process: Weak::new(),
            _forward: Task::ready(()),
        };
        let forwarder = Forwarder {
            session: "s".into(),
            tag: 1,
            connection: connection.clone(),
            records,
            pending: attachment.pending.clone(),
            gate: attachment.gate.clone(),
            process: Weak::new(),
            executor: cx.executor(),
        };
        let forwarding =
            std::thread::spawn(move || smol::block_on(forwarder.run("m".into(), "s".into())));
        sink.send_blocking(json!({"type": "response", "id": "m", "data": {"messages": []}}))
            .unwrap();
        sink.send_blocking(json!({"type": "response", "id": "s", "data": {}}))
            .unwrap();
        let feeding = Arc::new(AtomicBool::new(true));
        let feeder = {
            let feeding = feeding.clone();
            std::thread::spawn(move || {
                let mut n = 0;
                while feeding.load(Ordering::SeqCst)
                    && sink.send_blocking(json!({"type": "tick", "n": n})).is_ok()
                {
                    n += 1;
                    std::thread::sleep(Duration::from_micros(200));
                }
            })
        };
        let incoming = device.incoming();
        assert_eq!(incoming.recv_blocking().unwrap()["type"], "snapshot");
        for _ in 0..10 {
            assert_eq!(incoming.recv_blocking().unwrap()["type"], "event");
        }

        // As `act` detaches: the attachment goes, then the device is told.
        drop(attachment);
        connection
            .send(&wire::detached("s", "the device detached"))
            .unwrap();
        // Records keep coming meanwhile.
        std::thread::sleep(Duration::from_millis(200));
        feeding.store(false, Ordering::SeqCst);
        feeder.join().unwrap();
        forwarding.join().unwrap();
        connection.send(&json!({"type": "end"})).unwrap();

        let mut after = Vec::new();
        let mut told = false;
        loop {
            let message = incoming.recv_blocking().unwrap();
            if message["type"] == "end" {
                break;
            } else if told {
                after.push(message);
            } else {
                told = message["type"] == "detached";
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(told, "the device was never told it was detached");
        assert!(
            after.is_empty(),
            "{} messages followed detached",
            after.len()
        );
    }
}
