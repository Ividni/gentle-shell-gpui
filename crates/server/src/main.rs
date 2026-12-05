//! `gentle-shell-server`: Gentle Shell's agent sessions on a machine without
//! a desktop, as Rex's server keeps terminals. The server starts each
//! session's `gentle-shell --mode rpc`, keeps it running whether or not a
//! client is connected, and serves the session relay
//! (`pi_rpc::remote::relay`) on a local socket only its owner can open.
//! Other machines reach it over SSH: Gentle Shell Desktop runs
//! `ssh HOST gentle-shell-server stdio`, which joins this socket, starting
//! the server when none runs. With `--tailnet` it also listens on the
//! machine's Tailscale addresses, for its owner (`tailnet.rs`).
//!
//! ```text
//! gentle-shell-server run [OPTIONS]      serve in the foreground (systemd runs this)
//! gentle-shell-server start [OPTIONS]    serve in the background, unless one serves
//! gentle-shell-server stop               stop the server and its sessions
//! gentle-shell-server status             whether one serves, and its sessions
//! gentle-shell-server stdio              bridge stdin and stdout to the server (SSH)
//! gentle-shell-server install [OPTIONS]  start at boot and keep running logged out
//! gentle-shell-server uninstall          undo install
//! gentle-shell-server version
//! ```

mod bridge;
mod host;
mod local;
mod paths;
mod saved;
mod service;
mod tailnet;

use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "\
gentle-shell-server: Gentle Shell's agent sessions on a machine without a desktop

Usage: gentle-shell-server <command> [options]

Commands:
  run        Serve in the foreground (what a service manager runs)
  start      Serve in the background, unless a server already runs
  stop       Stop the server and every session it runs
  status     Say whether a server runs, and list its sessions
  stdio      Bridge stdin and stdout to the server, starting it if needed;
             Gentle Shell Desktop runs this over SSH
  install    Start the server with this machine or session, and now, with
             the options given (systemd, launchd, or the Windows Run key)
  uninstall  Undo install
  version    Print the version

Options (run, start, install):
  --tailnet[=PORT]            Also listen on this machine's Tailscale addresses
                              (port 47471 by default); only the Tailscale user
                              who owns this machine gets in
  --tailnet-allow-identified  Let in anyone Tailscale identifies (needed on a
                              tagged machine); your tailnet's access rules
                              decide who reaches the port

The server listens on its own machine only (a socket in its state folder, or
on Windows a loopback port with a private token). Connect from Gentle Shell
Desktop under Configuration > Remote access > Machines with ssh://user@host,
or tailscale://host with --tailnet.
";

fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_default();
    let result = match command.as_str() {
        "version" | "--version" | "-V" => {
            println!("gentle-shell-server {VERSION}");
            Ok(())
        }
        "" | "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(())
        }
        other => run(other),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gentle-shell-server: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: &str) -> anyhow::Result<()> {
    let paths = paths::Paths::resolve()?;
    match command {
        "run" => host::serve(&paths, &options()?),
        "start" => service::start(&paths, &options()?).map(|started| {
            let endpoint = paths.endpoint.display();
            if started {
                println!("started; endpoint {endpoint}");
            } else {
                println!("already running; endpoint {endpoint}");
            }
        }),
        "stop" => service::stop(&paths),
        "status" => service::status(&paths),
        "stdio" => bridge::stdio(&paths),
        "install" => service::install(&paths, &options()?),
        "uninstall" => service::uninstall(&paths),
        other => anyhow::bail!("unknown command {other:?}; see gentle-shell-server help"),
    }
}

/// The options after the command.
fn options() -> anyhow::Result<host::Options> {
    host::Options::parse(&std::env::args().skip(2).collect::<Vec<_>>())
}
