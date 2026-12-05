//! The session relay's messages: what a paired device and its host say over
//! a [`super::Connection`] after `hello`, in protocol version
//! [`super::PROTOCOL_VERSION`]. A session is one of the host's agent tabs;
//! the relay forwards its own RPC records (Pi's events, UI requests and
//! responses) and translates only ids.
//!
//! A device sends:
//!
//! - `{"type":"list"}`: the host answers `sessions`.
//! - `{"type":"attach","session":"…"}`: the host sends `snapshot`, then an
//!   `event` for each record the session's backend writes, in order.
//! - `{"type":"detach","session":"…"}`: the host answers `detached`.
//! - `{"type":"request","session":"…","id":"…","command":{…}}`: any RPC
//!   command of an attached session; the host answers `response` with the
//!   device's `id`. Answers to questions go in `answer`, Desktop channel
//!   requests in `desktop`, and prompts the window's own channels correlate
//!   (`/gentle:desktop`, `/gentle-ui:event`) are not relayed.
//! - `{"type":"desktop","session":"…","id":"…","payload":"…"}`: one Gentle
//!   Desktop request (the JSON document a `/gentle:desktop` prompt carries)
//!   to an attached session. The host tags its `requestId` per attachment
//!   and sends the prompt, answering `response` with the device's `id`; the
//!   widget record that answers it reaches only this attachment, with its
//!   `requestId` back as sent. Another client's answers never reach it.
//! - `{"type":"answer","session":"…","id":"…","confirmed":true}` (or
//!   `"value":"…"`, or `"cancelled":true`): answers the attached session's
//!   question `id`. The first answer wins, from the window or any device.
//! - `{"type":"open","id":"…","cwd":"…"}`: start a session in the host's
//!   folder `cwd`; the host answers `opened` with the device's `id`. A
//!   headless server (`gentle-shell-server`) starts an agent; the app's
//!   window opens an agent tab there, which it lists like its others.
//! - `{"type":"close","session":"…"}`: stop the session's agent; every
//!   device attached to it gets `detached`. The app's window closes the
//!   session's tab, asking first while its agent works.
//! - `{"type":"browse","id":"…","path":"…"}`: list the host's folder `path`
//!   (`~` or empty is the account's home); the host answers `folder` with
//!   the device's `id`, so a device can pick where to `open`.
//!
//! The host sends:
//!
//! - `{"type":"sessions","sessions":[{"id":"…","title":"…"}]}`: on `list`,
//!   changes. A server's entries also carry `cwd`, `state` ([`Activity`]),
//!   `since` (Unix milliseconds the state began), for `error`, `error`, and
//!   `restored` while a session it brought back after a restart hasn't run.
//! - `{"type":"opened","id":"…","session":"…"}`: the session `open` `id`
//!   started, listed before this.
//! - `{"type":"folder","id":"…","path":"…","entries":[{"name":"…","dir":true,"repo":false}]}`:
//!   what `browse` `id` found: the folder's absolute path (with `/`
//!   between its parts, on any system) and its entries, at most
//!   [`FOLDER_LIMIT`].
//! - `{"type":"snapshot","session":"…","messages":[…],"state":{…},"questions":[…]}`:
//!   the backend's `get_messages` and `get_state` data and the open
//!   questions (`extension_ui_request` records).
//! - `{"type":"event","session":"…","record":{…}}`
//! - `{"type":"response","session":"…","id":"…","record":{…}}`: the
//!   backend's response record, its `id` the device's.
//! - `{"type":"resolved","session":"…","id":"…"}`: a question was answered,
//!   or ended unanswered (its timeout passed, or its run was aborted).
//! - `{"type":"detached","session":"…","reason":"…"}`: on `detach`, when the
//!   session closes or its backend stops, and when the host stops.
//! - `{"type":"error","message":"…"}`, with the `session` and `id` of the
//!   message it refuses when it has them; nothing changed.
//! - `{"type":"refused","reason":"…"}`: the host can't serve this
//!   connection (it could not read its device list to check this device
//!   is still paired); it closes the connection, and nothing the device sent
//!   is handled. Connecting again may succeed.

use crate::UiAnswer;
use crate::desktop_rpc::{MAX_REQUEST_BYTES, PROMPT_COMMAND};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// The longest session or request id a device may send.
const ID_LIMIT: usize = 256;

/// The longest folder a device may ask a session to start in.
const PATH_LIMIT: usize = 4096;

/// The most entries a `folder` lists.
pub const FOLDER_LIMIT: usize = 5_000;

/// Prompts a device may not send, because their answers reach the window by
/// a channel of its own: the Desktop channel's requests, and the generative
/// UI's events, whose outcome the window takes by surface id
/// (`gentle_core::genui::EVENT_COMMAND`, which this crate can't depend on:
/// the app's tests check the two match).
pub const WINDOW_PROMPTS: [&str; 2] = [PROMPT_COMMAND, "/gentle-ui:event"];

/// A message from a device, validated.
#[derive(Debug, Clone)]
pub enum DeviceMessage {
    List,
    Attach {
        session: String,
    },
    Detach {
        session: String,
    },
    /// `command` has a `type` and no `id`.
    Request {
        session: String,
        id: String,
        command: Value,
    },
    Answer {
        session: String,
        id: String,
        answer: UiAnswer,
    },
    /// `payload` is a JSON object with a text `requestId`.
    Desktop {
        session: String,
        id: String,
        payload: String,
    },
    /// `cwd` is not empty; the host checks it is a folder.
    Open {
        id: String,
        cwd: String,
    },
    /// `path` may be empty: the home.
    Browse {
        id: String,
        path: String,
    },
    Close {
        session: String,
    },
}

impl DeviceMessage {
    /// Validate a message from a device: every field it needs, with its
    /// type; why not, otherwise.
    pub fn parse(message: &Value) -> Result<Self, String> {
        let kind = message["type"].as_str().ok_or("a message needs a type")?;
        Ok(match kind {
            "list" => Self::List,
            "attach" => Self::Attach {
                session: id(message, "session")?,
            },
            "detach" => Self::Detach {
                session: id(message, "session")?,
            },
            "request" => Self::Request {
                session: id(message, "session")?,
                id: id(message, "id")?,
                command: command(&message["command"])?,
            },
            "desktop" => Self::Desktop {
                session: id(message, "session")?,
                id: id(message, "id")?,
                payload: desktop_payload(message)?,
            },
            "answer" => Self::Answer {
                session: id(message, "session")?,
                id: id(message, "id")?,
                answer: answer(message)?,
            },
            "open" => Self::Open {
                id: id(message, "id")?,
                cwd: match message["cwd"].as_str() {
                    Some(cwd) if !cwd.trim().is_empty() && cwd.len() <= PATH_LIMIT => {
                        cwd.to_string()
                    }
                    _ => return Err(format!("cwd must be a folder of 1 to {PATH_LIMIT} bytes")),
                },
            },
            "browse" => Self::Browse {
                id: id(message, "id")?,
                path: match message.get("path").filter(|path| !path.is_null()) {
                    None => String::new(),
                    Some(Value::String(path)) if path.len() <= PATH_LIMIT => path.clone(),
                    Some(_) => {
                        return Err(format!("path must be text of up to {PATH_LIMIT} bytes"));
                    }
                },
            },
            "close" => Self::Close {
                session: id(message, "session")?,
            },
            other => return Err(format!("unknown message type {other:?}")),
        })
    }
}

/// `message[field]` as an id: a string of 1 to [`ID_LIMIT`] bytes.
fn id(message: &Value, field: &str) -> Result<String, String> {
    match message[field].as_str() {
        Some(id) if !id.is_empty() && id.len() <= ID_LIMIT => Ok(id.to_string()),
        _ => Err(format!("{field} must be text of 1 to {ID_LIMIT} bytes")),
    }
}

/// A `desktop` message's payload: a JSON object of at most
/// [`MAX_REQUEST_BYTES`] whose `requestId` leaves room for the host's tag.
fn desktop_payload(message: &Value) -> Result<String, String> {
    let payload = message["payload"]
        .as_str()
        .ok_or("a desktop request needs a payload")?;
    if payload.len() > MAX_REQUEST_BYTES {
        return Err(format!(
            "a desktop payload must be at most {MAX_REQUEST_BYTES} bytes"
        ));
    }
    let document: Value = serde_json::from_str(payload)
        .map_err(|_| "a desktop payload must be a JSON object".to_string())?;
    match document["requestId"].as_str() {
        Some(id) if !id.is_empty() && id.len() <= DESKTOP_ID_LIMIT => Ok(payload.to_string()),
        _ => Err(format!(
            "a desktop payload's requestId must be text of 1 to {DESKTOP_ID_LIMIT} bytes"
        )),
    }
}

/// The longest `requestId` a device's Desktop request may carry: the host's
/// tag goes before it, within the server's 128.
const DESKTOP_ID_LIMIT: usize = 64;

/// A mark for one run of a host, to put before its session ids: a device
/// still following a session from before the host restarted never takes a
/// new session that got the same number for it. The clock, in hex.
pub fn run_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{:x}", now.as_nanos() & 0xffff_ffff_ffff)
}

/// What a host puts before the `requestId` of the Desktop requests it
/// relays: its window's own requests never start so, which is how a window
/// sharing the backend tells them apart
/// ([`crate::desktop_rpc::is_relayed_request`]).
pub const RELAYED_REQUEST: &str = crate::desktop_rpc::RELAYED_REQUEST;

/// The prompt that sends attachment `tag`'s Desktop `payload` (checked by
/// [`DeviceMessage::parse`]) to the backend, its `requestId` tagged.
pub fn desktop_command(payload: &str, tag: u64) -> Result<Value, String> {
    let mut document: Map<String, Value> = serde_json::from_str(payload)
        .map_err(|_| "a desktop payload must be a JSON object".to_string())?;
    let request = document
        .get("requestId")
        .and_then(Value::as_str)
        .ok_or("a desktop payload needs a requestId")?;
    let tagged = format!("{RELAYED_REQUEST}{tag}-{request}");
    document.insert("requestId".into(), Value::String(tagged));
    Ok(json!({
        "type": "prompt",
        "message": format!("{PROMPT_COMMAND} {}", Value::Object(document)),
    }))
}

/// What attachment `tag` gets of the backend's `record`: a Desktop widget
/// that answers one of its own requests, with the `requestId` as it sent
/// it; nothing for one answering anyone else's; anything else as it is.
pub fn desktop_record(mut record: Value, tag: u64) -> Option<Value> {
    let widget = record["type"] == "extension_ui_request"
        && record["method"] == "setWidget"
        && record["widgetKey"] == crate::desktop_rpc::WIDGET_KEY;
    let line = match &record["widgetLines"] {
        Value::Array(lines) if widget && lines.len() == 1 => lines[0].as_str(),
        _ => None,
    };
    let Some(line) = line else {
        return Some(record);
    };
    let Ok(Value::Object(mut document)) = serde_json::from_str::<Value>(line) else {
        return Some(record);
    };
    // Events carry no requestId: every client follows them.
    let Some(request) = document.get("requestId") else {
        return Some(record);
    };
    let mine = format!("{RELAYED_REQUEST}{tag}-");
    let restored = request.as_str()?.strip_prefix(&mine)?.to_string();
    document.insert("requestId".into(), Value::String(restored));
    record["widgetLines"] = json!([Value::Object(document).to_string()]);
    Some(record)
}

fn command(command: &Value) -> Result<Value, String> {
    let Some(object) = command.as_object() else {
        return Err("a request needs a command object".into());
    };
    match object.get("type").and_then(Value::as_str) {
        None | Some("") => return Err("a command needs a type".into()),
        Some(kind) if starts_with(kind, "extension_ui_response") => {
            return Err("questions are answered with an answer message".into());
        }
        Some(_) => {}
    }
    match object.get("message") {
        None => {}
        Some(Value::String(text)) => {
            if WINDOW_PROMPTS
                .iter()
                .any(|prefix| starts_with(text, prefix))
            {
                return Err("prompts for the window's own channels are not relayed".into());
            }
        }
        Some(_) => return Err("a command's message must be text".into()),
    }
    let mut object: Map<String, Value> = object.clone();
    // The host numbers it.
    object.remove("id");
    Ok(Value::Object(object))
}

/// Whether `text` starts with `prefix`, in any case and after any leading
/// whitespace or byte order marks.
fn starts_with(text: &str, prefix: &str) -> bool {
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    text.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

fn answer(message: &Value) -> Result<UiAnswer, String> {
    let field = |name| message.get(name).filter(|value| !value.is_null());
    match (field("value"), field("confirmed"), field("cancelled")) {
        (Some(Value::String(value)), None, None) => Ok(UiAnswer::Value(value.clone())),
        (None, Some(Value::Bool(confirmed)), None) => Ok(UiAnswer::Confirmed(*confirmed)),
        (None, None, Some(Value::Bool(true))) => Ok(UiAnswer::Cancelled),
        _ => Err(
            "an answer needs one of value (text), confirmed (true or false) or cancelled (true)"
                .into(),
        ),
    }
}

/// What a session's agent is doing, as a host reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    /// A run is going.
    Working,
    /// Nothing is running and nothing is asked.
    Idle,
    /// A question (confirm, select, input) waits for someone.
    Waiting,
    /// The agent stopped on its own, with a failure.
    Error,
}

impl Activity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Idle => "idle",
            Self::Waiting => "waiting",
            Self::Error => "error",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Working, Self::Idle, Self::Waiting, Self::Error]
            .into_iter()
            .find(|state| state.as_str() == text)
    }
}

/// One entry of `sessions`. A host that doesn't track activity (the app's
/// window) leaves `cwd`, `activity`, `since` and `error` out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub cwd: Option<String>,
    pub activity: Option<Activity>,
    /// Unix milliseconds `activity` began.
    pub since: Option<u64>,
    /// Why the agent stopped, for [`Activity::Error`].
    pub error: Option<String>,
    /// The server brought it back after a restart and it hasn't run since:
    /// its conversation is there, what was running then was interrupted.
    pub restored: bool,
}

impl SessionInfo {
    /// A session known only by its id and title.
    pub fn named(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            cwd: None,
            activity: None,
            since: None,
            error: None,
            restored: false,
        }
    }

    fn to_json(&self) -> Value {
        let mut entry = json!({"id": self.id, "title": self.title});
        if let Some(cwd) = &self.cwd {
            entry["cwd"] = json!(cwd);
        }
        if let Some(activity) = self.activity {
            entry["state"] = json!(activity.as_str());
        }
        if let Some(since) = self.since {
            entry["since"] = json!(since);
        }
        if let Some(error) = &self.error {
            entry["error"] = json!(error);
        }
        if self.restored {
            entry["restored"] = json!(true);
        }
        entry
    }
}

/// `sessions`: each session's id and title, and what a host tracks of it.
pub fn sessions(list: &[SessionInfo]) -> Value {
    let list: Vec<Value> = list.iter().map(SessionInfo::to_json).collect();
    json!({"type": "sessions", "sessions": list})
}

/// A `sessions` message's entries; those without a text id and title are
/// skipped, and an unknown `state` is read as none.
pub fn parse_sessions(message: &Value) -> Vec<SessionInfo> {
    let text = |entry: &Value, field: &str| entry[field].as_str().map(str::to_string);
    message["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(SessionInfo {
                id: text(entry, "id")?,
                title: text(entry, "title")?,
                cwd: text(entry, "cwd"),
                activity: entry["state"].as_str().and_then(Activity::parse),
                since: entry["since"].as_u64(),
                error: text(entry, "error"),
                restored: entry["restored"] == true,
            })
        })
        .collect()
}

/// `opened`: the session a device's `open` (its `id`) started.
pub fn opened(id: &str, session: &str) -> Value {
    json!({"type": "opened", "id": id, "session": session})
}

/// `open`, from a device: a new session in the host's folder `cwd`, which
/// the host answers `opened` under `id`.
pub fn open(id: &str, cwd: &str) -> Value {
    json!({"type": "open", "id": id, "cwd": cwd})
}

/// `close`, from a device: stop the session's agent.
pub fn close(session: &str) -> Value {
    json!({"type": "close", "session": session})
}

/// `browse`, from a device: list the host's folder `path` (empty or `~`:
/// the home), which the host answers `folder` under `id`.
pub fn browse(id: &str, path: &str) -> Value {
    json!({"type": "browse", "id": id, "path": path})
}

/// One entry of a `folder`: its name, whether it is a folder (links
/// followed) and, for a folder, whether it holds a git repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderEntry {
    pub name: String,
    pub dir: bool,
    pub repo: bool,
}

/// `folder`: what `browse` `id` found in `path`.
pub fn folder(id: &str, path: &str, entries: &[FolderEntry]) -> Value {
    let entries: Vec<Value> = entries
        .iter()
        .take(FOLDER_LIMIT)
        .map(|e| json!({"name": e.name, "dir": e.dir, "repo": e.repo}))
        .collect();
    json!({"type": "folder", "id": id, "path": path, "entries": entries})
}

/// `cwd` as typed, with `~` as `home`, when it is a folder: its absolute
/// path (without Windows' `\\?\` prefix, which tools started there may not
/// take); why not, otherwise.
pub fn resolve_folder(cwd: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let cwd = cwd.trim();
    let path = match (cwd.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(cwd),
    };
    if !path.is_absolute() {
        return Err(format!(
            "{cwd} is not an absolute folder (start it with / or ~)"
        ));
    }
    match dunce::canonicalize(&path) {
        Ok(path) if path.is_dir() => Ok(path),
        Ok(_) => Err(format!("{cwd} is not a folder")),
        Err(error) => Err(format!("{cwd}: {error}")),
    }
}

/// What `browse` answers for `path` (empty is `home`): the folder's
/// absolute path with `/` between its parts, and its entries, at most
/// [`FOLDER_LIMIT`], links followed, folders holding a `.git` marked as
/// repositories.
pub fn read_folder(path: &str, home: Option<&Path>) -> Result<(String, Vec<FolderEntry>), String> {
    let path = if path.trim().is_empty() { "~" } else { path };
    let dir = resolve_folder(path, home)?;
    let entries = std::fs::read_dir(&dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?
        .flatten()
        .take(FOLDER_LIMIT)
        .map(|item| {
            let at = item.path();
            let dir = at.is_dir();
            FolderEntry {
                name: item.file_name().to_string_lossy().into_owned(),
                dir,
                repo: dir && at.join(".git").exists(),
            }
        })
        .collect();
    let shown = dir.to_string_lossy();
    let shown = if cfg!(windows) {
        shown.replace('\\', "/")
    } else {
        shown.into_owned()
    };
    Ok((shown, entries))
}

/// A `folder` message's path and entries; entries without a name are
/// skipped. `None` when it has no path.
pub fn parse_folder(message: &Value) -> Option<(String, Vec<FolderEntry>)> {
    let path = message["path"].as_str()?.to_string();
    let entries = message["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .take(FOLDER_LIMIT)
        .filter_map(|e| {
            Some(FolderEntry {
                name: e["name"].as_str().filter(|n| !n.is_empty())?.to_string(),
                dir: e["dir"].as_bool().unwrap_or(false),
                repo: e["repo"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    Some((path, entries))
}

pub fn snapshot(session: &str, messages: Value, state: Value, questions: Vec<Value>) -> Value {
    json!({"type": "snapshot", "session": session, "messages": messages, "state": state,
        "questions": questions})
}

pub fn event(session: &str, record: Value) -> Value {
    json!({"type": "event", "session": session, "record": record})
}

/// `response` for the device's request `id`: the backend's `record`, with
/// that id in place of the host's.
pub fn response(session: &str, id: &str, mut record: Value) -> Value {
    record["id"] = json!(id);
    json!({"type": "response", "session": session, "id": id, "record": record})
}

pub fn resolved(session: &str, id: &str) -> Value {
    json!({"type": "resolved", "session": session, "id": id})
}

pub fn detached(session: &str, reason: &str) -> Value {
    json!({"type": "detached", "session": session, "reason": reason})
}

pub fn refused(reason: &str) -> Value {
    json!({"type": "refused", "reason": reason})
}

/// `attach`, from a device.
pub fn attach(session: &str) -> Value {
    json!({"type": "attach", "session": session})
}

/// `detach`, from a device.
pub fn detach(session: &str) -> Value {
    json!({"type": "detach", "session": session})
}

/// `request`, from a device: `command` under the device's `id`.
pub fn request(session: &str, id: &str, command: Value) -> Value {
    json!({"type": "request", "session": session, "id": id, "command": command})
}

/// `desktop`, from a device: the Desktop request `payload` under the
/// device's `id`.
pub fn desktop(session: &str, id: &str, payload: &str) -> Value {
    json!({"type": "desktop", "session": session, "id": id, "payload": payload})
}

/// `answer`, from a device, to the question `id`.
pub fn answer_to(session: &str, id: &str, answer: &UiAnswer) -> Value {
    let mut message = json!({"type": "answer", "session": session, "id": id});
    match answer {
        UiAnswer::Value(value) => message["value"] = json!(value),
        UiAnswer::Confirmed(confirmed) => message["confirmed"] = json!(confirmed),
        UiAnswer::Cancelled => message["cancelled"] = json!(true),
    }
    message
}

/// `error` for the device's `message`, refused for `reason`; it carries the
/// message's `session` and `id` when they are text.
pub fn error(message: &Value, reason: &str) -> Value {
    let mut error = json!({"type": "error", "message": reason});
    for field in ["session", "id"] {
        if let Some(text) = message.get(field).filter(|value| value.is_string()) {
            error[field] = text.clone();
        }
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_takes_an_optional_path_and_folder_round_trips() {
        let Ok(DeviceMessage::Browse { id, path }) =
            DeviceMessage::parse(&json!({"type": "browse", "id": "b"}))
        else {
            panic!("a browse without a path is the home");
        };
        assert_eq!((id.as_str(), path.as_str()), ("b", ""));
        assert!(DeviceMessage::parse(&json!({"type": "browse", "id": "b", "path": 3})).is_err());
        let entries = [FolderEntry {
            name: "app".into(),
            dir: true,
            repo: true,
        }];
        let sent = folder("b", "/home/me", &entries);
        assert_eq!(
            parse_folder(&sent),
            Some(("/home/me".to_string(), entries.to_vec()))
        );
    }

    #[test]
    fn valid_messages_parse_and_commands_lose_their_id() {
        assert!(matches!(
            DeviceMessage::parse(&json!({"type": "list"})),
            Ok(DeviceMessage::List)
        ));
        let request = json!({"type": "request", "session": "7", "id": "a",
            "command": {"type": "prompt", "message": "hi", "id": "x"}});
        let Ok(DeviceMessage::Request {
            session,
            id,
            command,
        }) = DeviceMessage::parse(&request)
        else {
            panic!("refused");
        };
        assert_eq!((session.as_str(), id.as_str()), ("7", "a"));
        assert_eq!(command, json!({"type": "prompt", "message": "hi"}));
        let answer = json!({"type": "answer", "session": "7", "id": "q", "value": "yes"});
        assert!(matches!(
            DeviceMessage::parse(&answer),
            Ok(DeviceMessage::Answer { answer: UiAnswer::Value(value), .. }) if value == "yes"
        ));
    }

    #[test]
    fn malformed_messages_are_refused_with_a_reason() {
        let long = "x".repeat(ID_LIMIT + 1);
        for message in [
            json!("list"),
            json!({"type": 1}),
            json!({"type": "teleport"}),
            json!({"type": "attach"}),
            json!({"type": "attach", "session": ""}),
            json!({"type": "attach", "session": long}),
            json!({"type": "detach", "session": 7}),
            json!({"type": "request", "session": "7", "id": "1"}),
            json!({"type": "request", "session": "7", "id": "1", "command": {"tag": "x"}}),
            json!({"type": "request", "session": "7", "command": {"type": "abort"}}),
            json!({"type": "request", "session": "7", "id": "1",
                "command": {"type": "extension_ui_response", "id": "q", "cancelled": true}}),
            json!({"type": "request", "session": "7", "id": "1",
                "command": {"type": "prompt", "message": " /gentle:desktop {}"}}),
            json!({"type": "answer", "session": "7", "id": "q"}),
            json!({"type": "answer", "session": "7", "id": "q", "value": 3}),
            json!({"type": "answer", "session": "7", "id": "q", "cancelled": false}),
            json!({"type": "answer", "session": "7", "id": "q", "value": "a", "confirmed": true}),
        ] {
            let refused = DeviceMessage::parse(&message);
            assert!(
                refused.as_ref().is_err_and(|reason| !reason.is_empty()),
                "{message}"
            );
        }
    }

    fn request(command: Value) -> Value {
        json!({"type": "request", "session": "7", "id": "1", "command": command})
    }

    #[test]
    fn commands_that_bypass_the_tab_are_refused_however_they_are_spelled() {
        let mut refused = Vec::new();
        for prefix in ["/gentle:desktop", "/gentle-ui:event"] {
            let spellings = [
                prefix.to_string(),
                prefix.to_uppercase(),
                prefix.replacen("/gentle", "/Gentle", 1),
                format!("{prefix}:2"),
            ];
            for lead in [
                "",
                " ",
                "   ",
                "\t",
                "\n",
                "\u{a0}",
                "\u{feff}",
                " \u{feff}\t",
            ] {
                for spelled in &spellings {
                    for kind in ["prompt", "steer", "follow_up"] {
                        let message = format!("{lead}{spelled} {{}}");
                        refused.push(request(json!({"type": kind, "message": message})));
                    }
                }
            }
        }
        for kind in [
            "extension_ui_response",
            "EXTENSION_UI_RESPONSE",
            "Extension_Ui_Response",
            " extension_ui_response",
            "\textension_ui_response",
            "\u{a0}extension_ui_response",
            "\u{feff}extension_ui_response",
        ] {
            refused.push(request(json!({"type": kind, "id": "q", "cancelled": true})));
        }
        for message in [
            json!(5),
            json!(null),
            json!(true),
            json!(["/gentle:desktop {}"]),
        ] {
            refused.push(request(json!({"type": "prompt", "message": message})));
        }
        let long = "x".repeat(ID_LIMIT + 1);
        let wide = format!("{}é", "x".repeat(ID_LIMIT - 1));
        for id in [long, wide] {
            refused.push(json!({"type": "attach", "session": id}));
            refused.push(json!({"type": "request", "session": "7", "id": id,
                "command": {"type": "abort"}}));
        }
        for message in refused {
            let parsed = DeviceMessage::parse(&message);
            assert!(
                parsed.as_ref().is_err_and(|reason| !reason.is_empty()),
                "{message} was not refused"
            );
        }

        let longest = "x".repeat(ID_LIMIT);
        for message in [
            json!({"type": "attach", "session": longest}),
            json!({"type": "request", "session": longest, "id": longest,
                "command": {"type": "abort"}}),
            request(json!({"type": "prompt", "message": "run /gentle:desktop later"})),
            request(json!({"type": "steer", "message": "/gentle:guide"})),
            request(json!({"type": "abort"})),
        ] {
            assert!(
                DeviceMessage::parse(&message).is_ok(),
                "{message} was refused"
            );
        }
    }

    #[test]
    fn errors_name_what_they_refuse_and_responses_carry_the_device_id() {
        let message = json!({"type": "answer", "session": "7", "id": "q", "value": 1});
        assert_eq!(
            error(&message, "no"),
            json!({"type": "error", "message": "no", "session": "7", "id": "q"})
        );
        assert_eq!(
            error(&json!({"id": 4}), "no"),
            json!({"type": "error", "message": "no"})
        );
        let record = json!({"type": "response", "id": "gs-9", "success": true});
        assert_eq!(
            response("7", "a", record),
            json!({"type": "response", "session": "7", "id": "a",
                "record": {"type": "response", "id": "a", "success": true}})
        );
    }

    #[test]
    fn more_spellings_of_refused_commands_and_non_text_messages_are_refused() {
        let req = |command: Value| json!({"type": "request", "session": "7", "id": "1", "command": command});
        for lead in [
            "\u{2028}",
            "\u{3000}",
            "\u{85}",
            "\u{1680}",
            "\u{202f}",
            "\u{feff}\u{feff} ",
            "\r\n",
        ] {
            for p in ["/gentle:desktop", "/GENTLE-UI:EVENT", "/gEnTlE-Ui:EvEnT"] {
                for kind in ["prompt", "steer", "follow_up", "anything"] {
                    let m = req(json!({"type": kind, "message": format!("{lead}{p}")}));
                    assert!(DeviceMessage::parse(&m).is_err(), "{m} accepted");
                }
            }
        }
        for message in [json!({}), json!([]), json!(1.5), json!(false)] {
            let m = req(json!({"type": "prompt", "message": message}));
            assert_eq!(
                DeviceMessage::parse(&m).unwrap_err(),
                "a command's message must be text"
            );
        }
        let multibyte = req(json!({"type": "prompt", "message": "/gentle:deskto\u{e9}"}));
        assert!(DeviceMessage::parse(&multibyte).is_ok());
        let steer = req(json!({"type": "steer", "message": "/gentle:desktop"}));
        assert!(DeviceMessage::parse(&steer).is_err());
    }

    /// The widget record the backend writes for one Desktop document.
    fn widget(document: Value) -> Value {
        json!({"type": "extension_ui_request", "id": "w", "method": "setWidget",
            "widgetKey": crate::desktop_rpc::WIDGET_KEY,
            "widgetLines": [document.to_string()]})
    }

    fn line(record: &Value) -> Value {
        serde_json::from_str(record["widgetLines"][0].as_str().unwrap()).unwrap()
    }

    #[test]
    fn a_desktop_answer_reaches_only_the_attachment_that_asked_with_its_own_id() {
        let payload = json!({"schema": "s", "requestId": "desktop-3", "method": "get_config",
            "params": {"store": "profiles"}})
        .to_string();
        let message = desktop("7", "d-1", &payload);
        let Ok(DeviceMessage::Desktop { payload, .. }) = DeviceMessage::parse(&message) else {
            panic!("refused");
        };
        let command = desktop_command(&payload, 4).unwrap();
        let sent = command["message"].as_str().unwrap();
        let document: Value =
            serde_json::from_str(sent.strip_prefix("/gentle:desktop ").unwrap()).unwrap();
        assert_eq!(document["requestId"], "relay-4-desktop-3");
        assert_eq!(document["params"]["store"], "profiles");

        let answer = widget(json!({"requestId": "relay-4-desktop-3", "ok": true, "data": {}}));
        let mine = desktop_record(answer.clone(), 4).unwrap();
        assert_eq!(line(&mine)["requestId"], "desktop-3");
        // Attachment 14's tag starts like 4's: still not its answer.
        assert!(desktop_record(answer.clone(), 14).is_none());
        assert!(desktop_record(answer, 40).is_none());
        // The window's own answers and unparseable-request errors are no
        // device's.
        let window = widget(json!({"requestId": "desktop-3", "ok": true}));
        assert!(desktop_record(window, 4).is_none());
        let unparsed = widget(json!({"requestId": null, "ok": false}));
        assert!(desktop_record(unparsed, 4).is_none());
        // Events and other records reach every attachment unchanged.
        let event = widget(json!({"seq": 9, "event": "config_changed"}));
        assert_eq!(desktop_record(event.clone(), 4), Some(event));
        let status = json!({"type": "extension_ui_request", "id": "s", "method": "setStatus"});
        assert_eq!(desktop_record(status.clone(), 4), Some(status));
    }

    #[test]
    fn a_desktop_payload_must_be_an_object_with_a_short_request_id() {
        for payload in [
            json!("not json"),
            json!("[]"),
            json!("{}"),
            json!(r#"{"requestId": 3}"#),
            json!(r#"{"requestId": ""}"#),
            json!(format!(r#"{{"requestId": "{}"}}"#, "x".repeat(65))),
            json!(format!(
                r#"{{"requestId": "a", "pad": "{}"}}"#,
                "x".repeat(MAX_REQUEST_BYTES)
            )),
            json!(3),
        ] {
            let message = json!({"type": "desktop", "session": "7", "id": "1", "payload": payload});
            assert!(DeviceMessage::parse(&message).is_err(), "{payload}");
        }
        let longest = format!(r#"{{"requestId": "{}"}}"#, "x".repeat(64));
        assert!(DeviceMessage::parse(&desktop("7", "1", &longest)).is_ok());
    }

    #[test]
    fn session_entries_round_trip_and_unknown_fields_are_dropped() {
        let list = [
            SessionInfo::named("a", "web"),
            SessionInfo {
                id: "b".into(),
                title: "api".into(),
                cwd: Some("/home/me/api".into()),
                activity: Some(Activity::Error),
                since: Some(1_700_000_000_000),
                error: Some("the agent exited with code 1".into()),
                restored: true,
            },
        ];
        assert_eq!(parse_sessions(&sessions(&list)), list);
        let odd = json!({"type": "sessions", "sessions": [
            {"id": "c", "title": "t", "state": "dreaming", "since": "soon"},
            {"id": 3, "title": "no text id"},
            {"title": "no id"},
        ]});
        assert_eq!(parse_sessions(&odd), [SessionInfo::named("c", "t")]);
    }
}
