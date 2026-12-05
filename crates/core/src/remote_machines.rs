//! The machines this computer reaches (Configuration → Remote access →
//! Machines): `machines.json`, next to this computer's identity key, a JSON
//! array of [`Machine`]. Each one was added from a host's pairing link and
//! keeps the host key's fingerprint it was paired with, or from an SSH
//! address of a machine running `gentle-shell-server` ([`SshAddress`]).

use serde::{Deserialize, Serialize};

/// A machine this computer paired with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    /// What the person calls it: the link's host until renamed.
    pub name: String,
    /// The address or host name it is dialed at.
    pub host: String,
    pub port: u16,
    /// The fingerprint of the host key pinned when pairing. For a machine
    /// reached over SSH, its address (`ssh://…`, [`SshAddress::to_url`]):
    /// SSH pins the host key itself, in `known_hosts`. Either way, what
    /// tells machines apart.
    pub fingerprint: String,
}

impl Machine {
    /// A machine reached over SSH at `address`, named after its host.
    pub fn over_ssh(address: &SshAddress) -> Self {
        Self {
            name: address.host().to_string(),
            host: address.destination.clone(),
            port: address.port.unwrap_or(22),
            fingerprint: address.to_url(),
        }
    }

    /// A machine reached over the tailnet at `address`, named after its
    /// host: a MagicDNS name's first label, an address whole.
    pub fn over_tailnet(address: &TailnetAddress) -> Self {
        let host = &address.host;
        let name = match host.parse::<std::net::IpAddr>() {
            Ok(_) => host.as_str(),
            Err(_) => host.split('.').next().unwrap_or(host),
        };
        Self {
            name: name.to_string(),
            host: host.clone(),
            port: address.port,
            fingerprint: address.to_url(),
        }
    }

    /// This machine, reached through its own server: never saved, always
    /// first in the list.
    pub fn this_machine() -> Self {
        Self {
            name: "This machine".into(),
            host: String::new(),
            port: 0,
            fingerprint: THIS_MACHINE.into(),
        }
    }

    /// Whether it is this machine.
    pub fn is_this_machine(&self) -> bool {
        self.fingerprint == THIS_MACHINE
    }

    /// Its SSH address, when it is reached over SSH.
    pub fn ssh(&self) -> Option<SshAddress> {
        self.fingerprint
            .starts_with(SSH_SCHEME)
            .then(|| SshAddress::parse(&self.fingerprint).ok())
            .flatten()
    }

    /// Its tailnet address, when it is reached over Tailscale.
    pub fn tailnet(&self) -> Option<TailnetAddress> {
        self.fingerprint
            .starts_with(TAILNET_SCHEME)
            .then(|| TailnetAddress::parse(&self.fingerprint).ok())
            .flatten()
    }

    /// Whether it is a headless server (`gentle-shell-server`), reached
    /// over SSH or the tailnet, or this machine's own, where sessions can be
    /// started from here.
    pub fn is_server(&self) -> bool {
        self.is_this_machine() || self.ssh().is_some() || self.tailnet().is_some()
    }

    /// Where it is reached, as shown under its name.
    pub fn address(&self) -> String {
        if self.is_this_machine() {
            return "its own gentle-shell-server".into();
        }
        match (self.ssh(), self.tailnet()) {
            (Some(ssh), _) => ssh.to_url(),
            (_, Some(tailnet)) => tailnet.to_url(),
            _ => format!("{}:{}", self.host, self.port),
        }
    }
}

/// This machine's key in the machine list ([`Machine::this_machine`]).
pub const THIS_MACHINE: &str = "local://this-machine";

/// What the person types to add a server: an SSH or a tailnet address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerAddress {
    Ssh(SshAddress),
    Tailnet(TailnetAddress),
}

impl ServerAddress {
    /// `tailscale://…` (or `ts://…`) is a tailnet address; anything else is
    /// read as an SSH one.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let text = text.trim();
        if TAILNET_SCHEMES
            .iter()
            .any(|scheme| text.starts_with(scheme))
        {
            TailnetAddress::parse(text).map(Self::Tailnet)
        } else {
            SshAddress::parse(text).map(Self::Ssh)
        }
    }

    /// The machine it adds.
    pub fn machine(&self) -> Machine {
        match self {
            Self::Ssh(address) => Machine::over_ssh(address),
            Self::Tailnet(address) => Machine::over_tailnet(address),
        }
    }
}

const TAILNET_SCHEME: &str = "tailscale://";
const TAILNET_SCHEMES: [&str; 2] = [TAILNET_SCHEME, "ts://"];

/// The port `gentle-shell-server --tailnet` listens on by default
/// (`pi_rpc::remote::tailnet::DEFAULT_PORT`, which this crate can't see).
pub const TAILNET_PORT: u16 = 47471;

/// Where to reach a `gentle-shell-server` on the tailnet: a MagicDNS name
/// or a tailnet address, and the port of its `--tailnet` listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailnetAddress {
    pub host: String,
    pub port: u16,
}

impl TailnetAddress {
    /// `tailscale://host[:port]` or `ts://host[:port]`; an IPv6 host goes in
    /// brackets. Why not otherwise.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const BAD: &str = "Enter a tailnet address like tailscale://build-box or \
                           tailscale://build-box.tail1234.ts.net:47471.";
        let text = text.trim();
        let rest = TAILNET_SCHEMES
            .iter()
            .find_map(|scheme| text.strip_prefix(scheme))
            .ok_or(BAD)?;
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let (host, port) = match rest.strip_prefix('[') {
            Some(bracketed) => {
                let (host, after) = bracketed.split_once(']').ok_or(BAD)?;
                match after {
                    "" => (host, None),
                    _ => (host, Some(after.strip_prefix(':').ok_or(BAD)?)),
                }
            }
            None => match rest.rsplit_once(':') {
                Some((host, port)) if !host.contains(':') => (host, Some(port)),
                _ => (rest, None),
            },
        };
        let port = match port {
            None => TAILNET_PORT,
            Some(port) => port.parse::<u16>().ok().filter(|p| *p > 0).ok_or(BAD)?,
        };
        let plain = !host.is_empty()
            && !host.starts_with(['-', '.'])
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-.:".contains(c));
        if !plain {
            return Err(BAD);
        }
        Ok(Self {
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    /// `tailscale://host:port`.
    pub fn to_url(&self) -> String {
        if self.host.contains(':') {
            format!("{TAILNET_SCHEME}[{}]:{}", self.host, self.port)
        } else {
            format!("{TAILNET_SCHEME}{}:{}", self.host, self.port)
        }
    }
}

const SSH_SCHEME: &str = "ssh://";

/// Where to reach a `gentle-shell-server` over SSH: what `ssh` is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshAddress {
    /// `[user@]host`, or a `Host` of the person's ssh config.
    pub destination: String,
    /// `None`: ssh's own choice (its config, else 22).
    pub port: Option<u16>,
}

impl SshAddress {
    /// `ssh://[user@]host[:port]` or `[user@]host[:port]`, as typed; an
    /// IPv6 host goes in brackets when a port follows. Why not otherwise.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const BAD: &str = "Enter an SSH address like ssh://user@host or user@host:2222.";
        let text = text.trim();
        let rest = text.strip_prefix(SSH_SCHEME).unwrap_or(text);
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let (user, host_port) = match rest.rsplit_once('@') {
            Some((user, host_port)) => (Some(user), host_port),
            None => (None, rest),
        };
        let (host, port) = if let Some(bracketed) = host_port.strip_prefix('[') {
            let (host, after) = bracketed.split_once(']').ok_or(BAD)?;
            let port = match after {
                "" => None,
                _ => Some(after.strip_prefix(':').ok_or(BAD)?),
            };
            (host, port)
        } else {
            match host_port.rsplit_once(':') {
                // A bare IPv6 address has several colons and no port.
                Some((host, port)) if !host.contains(':') => (host, Some(port)),
                _ => (host_port, None),
            }
        };
        let port = match port {
            None => None,
            Some(port) => Some(port.parse::<u16>().ok().filter(|p| *p > 0).ok_or(BAD)?),
        };
        let plain = |part: &str| {
            !part.is_empty()
                && !part.starts_with('-')
                && !part
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || "/@[]'\"\\`$;&|<>".contains(c))
        };
        if !plain(host) || user.is_some_and(|user| !plain(user)) {
            return Err(BAD);
        }
        let destination = match user {
            Some(user) => format!("{user}@{host}"),
            None => host.to_string(),
        };
        Ok(Self { destination, port })
    }

    /// The host, without the user.
    pub fn host(&self) -> &str {
        self.destination
            .rsplit_once('@')
            .map_or(self.destination.as_str(), |(_, host)| host)
    }

    /// `ssh://[user@]host[:port]`.
    pub fn to_url(&self) -> String {
        let host = self.host();
        let user = &self.destination[..self.destination.len() - host.len()];
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        match self.port {
            Some(port) => format!("{SSH_SCHEME}{user}{host}:{port}"),
            None => format!("{SSH_SCHEME}{user}{host}"),
        }
    }
}

/// The machines in `machines.json`'s text, or why it isn't a machine list.
pub fn parse(text: &str) -> Result<Vec<Machine>, String> {
    serde_json::from_str(text).map_err(|error| format!("not a machine list: {error}"))
}

/// `machines.json`'s text for `list`.
pub fn to_text(list: &[Machine]) -> String {
    let mut text = serde_json::to_string_pretty(list).unwrap_or_else(|_| "[]".into());
    text.push('\n');
    text
}

/// Add `machine` to `list`. A machine paired again (the same host key)
/// takes the new address and port and keeps the name it had.
pub fn add(list: &mut Vec<Machine>, machine: Machine) {
    match list
        .iter_mut()
        .find(|known| known.fingerprint == machine.fingerprint)
    {
        Some(known) => {
            known.host = machine.host;
            known.port = machine.port;
        }
        None => list.push(machine),
    }
}

/// A name as typed, trimmed; why not when it is empty.
pub fn parse_name(text: &str) -> Result<String, &'static str> {
    let name = text.trim();
    if name.is_empty() {
        return Err("Enter a name.");
    }
    Ok(name.to_string())
}

/// What a machine's session is doing, as its server lists it
/// (`pi_rpc::remote::relay::Activity`, which this crate can't see).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Working,
    Idle,
    Waiting,
    Error,
}

/// How a session's status reads: `tone` picks its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// A run is going.
    Working,
    /// Someone must answer.
    Waiting,
    /// The agent stopped, failing.
    Error,
    /// Idle, or only known from before the machine became unreachable.
    Quiet,
}

/// A session's status: `short` beside its name, `detail` in its tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStatus {
    pub short: String,
    pub detail: String,
    pub tone: Tone,
}

/// The status of a session its server last listed as `activity` since
/// `since` (Unix ms), with `error` for a failure, and `restored` when the
/// server brought it back after a restart and it hasn't run since.
/// `last_seen` (Unix ms) is when the machine became unreachable, if it is:
/// what it was doing is then only the last known, never shown as going on.
/// `now` and the local `offset_secs` from UTC place the times. `None` for a
/// host that doesn't say (an app's window).
pub fn session_status(
    activity: Option<Activity>,
    since: Option<u64>,
    error: Option<&str>,
    restored: bool,
    last_seen: Option<u64>,
    now: u64,
    offset_secs: i64,
) -> Option<SessionStatus> {
    let activity = activity?;
    let at = |ms: u64| {
        let (ms, now) = (ms as i64, now as i64);
        let clock = crate::usage::time::clock(ms, offset_secs);
        let day = crate::usage::time::local_day(ms, offset_secs);
        if day == crate::usage::time::local_day(now, offset_secs) {
            clock
        } else {
            format!("{} {clock}", crate::usage::time::day_label(day))
        }
    };
    let failure = || format!("stopped: {}", error.unwrap_or("the agent ended"));
    if let Some(seen) = last_seen {
        let was = match activity {
            Activity::Working => "was working".to_string(),
            Activity::Waiting => "was waiting for you".to_string(),
            Activity::Idle => "idle".to_string(),
            Activity::Error => failure(),
        };
        let seen = format!("last seen {}", at(seen));
        return Some(SessionStatus {
            short: seen.clone(),
            detail: format!("{was} · {seen}; the machine is unreachable"),
            tone: Tone::Quiet,
        });
    }
    let since = since
        .map(|ms| format!(" since {}", at(ms)))
        .unwrap_or_default();
    Some(match activity {
        Activity::Working => SessionStatus {
            short: "working".into(),
            detail: format!("working{since}"),
            tone: Tone::Working,
        },
        Activity::Waiting => SessionStatus {
            short: "waiting for you".into(),
            detail: format!("waiting for you{since}"),
            tone: Tone::Waiting,
        },
        Activity::Idle if restored => SessionStatus {
            short: "restored".into(),
            detail: format!(
                "restored after a restart{since}: the conversation is back; what was running then was interrupted"
            ),
            tone: Tone::Quiet,
        },
        Activity::Idle => SessionStatus {
            short: "idle".into(),
            detail: format!("idle{since}"),
            tone: Tone::Quiet,
        },
        Activity::Error => SessionStatus {
            short: "stopped".into(),
            detail: format!("{}{since}", failure()),
            tone: Tone::Error,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(name: &str, host: &str, fingerprint: &str) -> Machine {
        Machine {
            name: name.into(),
            host: host.into(),
            port: 47470,
            fingerprint: fingerprint.into(),
        }
    }

    #[test]
    fn a_list_round_trips_through_its_file_text() {
        let list = vec![
            machine("studio", "studio.local", "SHA256:a"),
            machine("100.64.0.2", "100.64.0.2", "SHA256:b"),
        ];
        assert_eq!(parse(&to_text(&list)), Ok(list));
        assert_eq!(parse("[]"), Ok(Vec::new()));
    }

    #[test]
    fn a_damaged_file_is_refused_with_a_reason() {
        for text in ["", "{}", "[{\"name\":\"x\"}]", "[1]", "nope"] {
            assert!(
                parse(text).is_err_and(|reason| reason.starts_with("not a machine list")),
                "{text:?}"
            );
        }
    }

    #[test]
    fn pairing_the_same_host_again_moves_it_and_keeps_its_name() {
        let mut list = vec![machine("studio", "studio.local", "SHA256:a")];
        add(&mut list, machine("10.0.0.9", "10.0.0.9", "SHA256:a"));
        assert_eq!(list, [machine("studio", "10.0.0.9", "SHA256:a")]);
        add(&mut list, machine("laptop", "laptop", "SHA256:b"));
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].name, "laptop");
    }

    #[test]
    fn a_name_is_trimmed_and_never_empty() {
        assert_eq!(parse_name("  studio "), Ok("studio".into()));
        assert_eq!(parse_name(" \t"), Err("Enter a name."));
    }

    #[test]
    fn ssh_addresses_parse_with_or_without_scheme_user_and_port() {
        let address = |destination: &str, port| SshAddress {
            destination: destination.into(),
            port,
        };
        for (text, expected) in [
            (
                "ssh://me@build.example.com",
                address("me@build.example.com", None),
            ),
            (" me@build:2222 ", address("me@build", Some(2222))),
            ("ssh://devbox/", address("devbox", None)),
            ("[fd00::2]:22", address("fd00::2", Some(22))),
            ("me@fd00::2", address("me@fd00::2", None)),
        ] {
            assert_eq!(SshAddress::parse(text), Ok(expected), "{text}");
        }
        for text in [
            "",
            "ssh://",
            "-oProxyCommand=x",
            "me@-host",
            "me@host:0",
            "me@host:99999",
            "me@host:22x",
            "me @host",
            "host;rm",
            "a@b@c",
            "[fd00::2",
        ] {
            assert!(SshAddress::parse(text).is_err(), "{text:?} was accepted");
        }
    }

    #[test]
    fn an_ssh_machine_is_told_apart_by_its_address_and_round_trips() {
        let address = SshAddress::parse("me@[fd00::2]:2200").unwrap();
        assert_eq!(address.to_url(), "ssh://me@[fd00::2]:2200");
        let over_ssh = Machine::over_ssh(&address);
        assert_eq!((over_ssh.name.as_str(), over_ssh.port), ("fd00::2", 2200));
        assert_eq!(over_ssh.ssh(), Some(address));
        let list = vec![over_ssh];
        assert_eq!(parse(&to_text(&list)), Ok(list));
        assert_eq!(machine("studio", "studio.local", "SHA256:a").ssh(), None);
    }

    #[test]
    fn tailnet_addresses_parse_with_the_default_port_and_round_trip() {
        let address = |host: &str, port| TailnetAddress {
            host: host.into(),
            port,
        };
        for (text, expected) in [
            ("tailscale://build-box", address("build-box", TAILNET_PORT)),
            (
                " ts://Build.tail1234.ts.net:7297/ ",
                address("build.tail1234.ts.net", 7297),
            ),
            (
                "tailscale://100.64.0.7",
                address("100.64.0.7", TAILNET_PORT),
            ),
            (
                "tailscale://[fd7a:115c:a1e0::7]:9",
                address("fd7a:115c:a1e0::7", 9),
            ),
        ] {
            let parsed = TailnetAddress::parse(text).unwrap();
            assert_eq!(parsed, expected, "{text}");
            assert_eq!(TailnetAddress::parse(&parsed.to_url()), Ok(parsed));
        }
        for text in [
            "build-box",
            "tailscale://",
            "tailscale://-x",
            "tailscale://me@box",
            "tailscale://box:0",
            "tailscale://box;ls",
        ] {
            assert!(
                TailnetAddress::parse(text).is_err(),
                "{text:?} was accepted"
            );
        }
    }

    #[test]
    fn a_server_address_is_tailnet_by_its_scheme_and_ssh_otherwise() {
        let tailnet = ServerAddress::parse("tailscale://build.tail1234.ts.net").unwrap();
        let named = tailnet.machine();
        assert_eq!(named.name, "build");
        assert!(named.tailnet().is_some() && named.ssh().is_none() && named.is_server());
        let ssh = ServerAddress::parse("me@build").unwrap().machine();
        assert!(ssh.ssh().is_some() && ssh.tailnet().is_none() && ssh.is_server());
        let ip = ServerAddress::parse("ts://100.64.0.7").unwrap().machine();
        assert_eq!(ip.name, "100.64.0.7");
        assert!(!machine("studio", "studio.local", "SHA256:a").is_server());
    }

    #[test]
    fn a_session_status_says_what_it_does_and_never_working_when_unreachable() {
        // 2023-11-14 22:13:20 UTC; the reader is at UTC-6.
        let now = 1_700_000_000_000;
        let offset = -6 * 3600;
        let ten_min_ago = now - 600_000;
        let status = |activity, last_seen| {
            session_status(
                Some(activity),
                Some(ten_min_ago),
                None,
                false,
                last_seen,
                now,
                offset,
            )
            .unwrap()
        };
        let working = status(Activity::Working, None);
        assert_eq!(
            (working.short.as_str(), working.tone),
            ("working", Tone::Working)
        );
        assert_eq!(working.detail, "working since 4:03 p.m.");
        let waiting = status(Activity::Waiting, None);
        assert_eq!(
            (waiting.short.as_str(), waiting.tone),
            ("waiting for you", Tone::Waiting)
        );

        let error = session_status(
            Some(Activity::Error),
            Some(ten_min_ago),
            Some("the agent exited with code 1"),
            false,
            None,
            now,
            offset,
        )
        .unwrap();
        assert_eq!(error.tone, Tone::Error);
        assert_eq!(
            error.detail,
            "stopped: the agent exited with code 1 since 4:03 p.m."
        );

        // Unreachable: the last known state, quiet, with when it was seen.
        let gone = status(Activity::Working, Some(now - 60_000));
        assert_eq!(gone.tone, Tone::Quiet);
        assert_eq!(gone.short, "last seen 4:12 p.m.");
        assert!(gone.detail.starts_with("was working · last seen 4:12 p.m."));
        // Seen on another day: the day too.
        let yesterday = status(Activity::Idle, Some(now - 86_400_000));
        assert_eq!(yesterday.short, "last seen Nov 13 4:13 p.m.");

        // Brought back after a restart: said so until it runs.
        let restored = session_status(
            Some(Activity::Idle),
            Some(ten_min_ago),
            None,
            true,
            None,
            now,
            offset,
        )
        .unwrap();
        assert_eq!(
            (restored.short.as_str(), restored.tone),
            ("restored", Tone::Quiet)
        );
        assert_eq!(
            restored.detail,
            "restored after a restart since 4:03 p.m.: the conversation is back; what was running then was interrupted"
        );

        // A host that doesn't say: nothing.
        assert_eq!(
            session_status(None, None, None, false, None, now, offset),
            None
        );
    }
}
