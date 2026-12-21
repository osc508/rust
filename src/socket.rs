//! The socket transport (§10): messages as JSON lines.

use crate::{ActionData, ActionName, Capabilities, Event, VERSION, client::Shared};
use serde::Deserialize;
use serde_json::json;
use std::{
    env,
    io::{BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, SyncSender},
    },
    thread,
    time::Duration,
};

/// Names the terminal's socket.
const SOCKET_ENV: &str = "OSC508_SOCKET";
/// How long to leave between attempts to connect, at first and at most. A
/// terminal may be started, or restarted, long after the program in a
/// multiplexer.
const RETRY: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(30)];
/// Messages waiting for a terminal that isn't reading. Past this the connection
/// is dropped, and the next one starts from a full tree.
const QUEUE_LENGTH: usize = 64;

/// Where the terminal's socket may be, best first. A long-lived multiplexer can
/// pass on a variable from a terminal that has since gone, so the well-known
/// path is there even when the variable is set.
pub(crate) fn paths() -> Vec<PathBuf> {
    let var = |name| env::var_os(name).filter(|value| !value.is_empty());
    let well_known = if cfg!(target_os = "macos") {
        var("HOME").map(|home| PathBuf::from(home).join("Library/Application Support/osc508"))
    } else {
        var("XDG_RUNTIME_DIR")
            .map(|dir| PathBuf::from(dir).join("osc508"))
            .or_else(|| {
                let uid = rustix::process::getuid().as_raw();
                Some(PathBuf::from(format!("/tmp/osc508-{uid}")))
            })
    };
    var(SOCKET_ENV)
        .map(PathBuf::from)
        .into_iter()
        .chain(well_known.map(|dir| dir.join("socket")))
        .collect()
}

/// Every multiplexer the environment mentions. Which of them is innermost, and
/// whether any is left over from elsewhere, is for the terminal to work out.
fn multiplexers(var: impl Fn(&str) -> Option<String>) -> Vec<serde_json::Value> {
    let var = |name| var(name).filter(|value| !value.is_empty());
    let mut found = Vec::new();
    if let Some(pane) = var("ZELLIJ_PANE_ID") {
        let session = var("ZELLIJ_SESSION_NAME").unwrap_or_default();
        found.push(json!({"kind": "zellij", "server": session, "pane": pane}));
    }
    if let Some(tmux) = var("TMUX") {
        let server = tmux.split(',').next().unwrap_or_default();
        let pane = var("TMUX_PANE").unwrap_or_default();
        found.push(json!({"kind": "tmux", "server": server, "pane": pane}));
    }
    found
}

/// Keeps a connection to the first of `paths` that has a terminal listening,
/// for as long as the client is there.
pub(crate) fn start(name: &str, paths: Vec<PathBuf>, client: Arc<Shared>) {
    let mut hello = json!({"t": "hello", "v": VERSION, "name": name, "pid": std::process::id()});
    let mux = multiplexers(|name| env::var(name).ok());
    if !mux.is_empty() {
        hello["mux"] = mux.into();
    }
    // Without the thread there's no socket, as if no terminal had one.
    let _ = thread::Builder::new().name("osc508".into()).spawn(move || {
        let mut retry = RETRY[0];
        loop {
            // The later paths are for when nothing is listening, not for
            // when a terminal turns the program away.
            if let Some(stream) = paths.iter().find_map(|path| UnixStream::connect(path).ok())
                && session(stream, &hello.to_string(), &client)
            {
                // A terminal that answered is worth coming straight back to.
                retry = RETRY[0];
            }
            if !client.wait(retry) {
                break;
            }
            retry = RETRY[1].min(retry * 2);
        }
    });
}

/// One connection, from start to finish. Returns whether the terminal accepted
/// the program: one that doesn't show its pane can hang up.
fn session(stream: UnixStream, hello: &str, client: &Shared) -> bool {
    let Some(outbox) = stream.try_clone().ok().and_then(Outbox::new) else {
        return false;
    };
    outbox.send(hello.to_owned());
    if !client.event(Event::Connected(outbox)) {
        return false;
    }
    let mut accepted = false;
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        if let Some(event) = parse(&line) {
            accepted |= matches!(event, Event::Capabilities(_));
            if !client.event(event) {
                break;
            }
        }
    }
    client.event(Event::Disconnected);
    accepted
}

/// The sending end of a connection, which never waits for the terminal.
#[derive(Debug)]
pub(crate) struct Outbox {
    /// Lines for the thread that writes them.
    lines: SyncSender<String>,
    /// The connection, for hanging up.
    stream: UnixStream,
}

impl Outbox {
    fn new(stream: UnixStream) -> Option<Self> {
        let (lines, queue) = mpsc::sync_channel::<String>(QUEUE_LENGTH);
        let mut writer = stream.try_clone().ok()?;
        thread::Builder::new()
            .name("osc508-write".into())
            .spawn(move || {
                for mut line in queue {
                    line.push('\n');
                    if writer.write_all(line.as_bytes()).is_err() {
                        let _ = writer.shutdown(Shutdown::Both); // ends the reading too
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { lines, stream })
    }

    fn send(&self, line: String) -> bool {
        let sent = self.lines.try_send(line).is_ok();
        if !sent {
            self.hang_up();
        }
        sent
    }

    /// Starts the session. Without `trees` it's only for actions.
    pub(crate) fn enable(&self, trees: bool) {
        let enable = json!({"t": "enable", "trees": trees, "actions": true, "text_actions": true});
        self.send(enable.to_string());
    }

    /// Ends the session, keeping the connection (§10).
    pub(crate) fn disable(&self) {
        self.send(r#"{"t":"disable"}"#.to_owned());
    }

    /// Sends an update's payload, which is a JSON object. Returns whether the
    /// connection is still there.
    pub(crate) fn update(&self, payload: &str) -> bool {
        self.send(payload.replacen('{', r#"{"t":"update","#, 1))
    }

    /// Sends an announcement's payload, which is a JSON object.
    pub(crate) fn announce(&self, payload: &str) {
        self.send(payload.replacen('{', r#"{"t":"announce","#, 1));
    }

    /// Ends the connection, and the session with it.
    pub(crate) fn hang_up(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// A line from the terminal. `None` for one from a later revision.
fn parse(line: &str) -> Option<Event> {
    #[derive(Deserialize)]
    #[serde(tag = "t", rename_all = "lowercase")]
    enum Line {
        Caps {
            #[serde(default)]
            msg: usize,
            #[serde(default)]
            nodes: usize,
        },
        Demand {
            #[serde(default)]
            reason: u32,
        },
        Idle,
        Action {
            node: u32,
            #[serde(rename = "do")]
            name: ActionName,
            #[serde(default)]
            data: ActionData,
        },
    }
    Some(match serde_json::from_str(line).ok()? {
        // Never less than every terminal has to take.
        Line::Caps { msg, nodes } => Event::Capabilities(Capabilities {
            message: Capabilities::MINIMUM.message.max(msg.saturating_mul(1024)),
            nodes: Capabilities::MINIMUM.nodes.max(nodes),
        }),
        Line::Demand { reason } => Event::Demand(reason == 1),
        Line::Idle => Event::Idle,
        Line::Action { node, name, data } => Event::Action { node, name, data },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_multiplexer() {
        let environment = |name: &str| {
            let value = match name {
                "ZELLIJ_PANE_ID" => "12",
                "ZELLIJ_SESSION_NAME" => "box",
                "TMUX" => "/tmp/tmux-501/default,4321,0",
                "TMUX_PANE" => "%3",
                _ => return None,
            };
            Some(value.to_owned())
        };
        assert_eq!(
            multiplexers(environment),
            [
                json!({"kind": "zellij", "server": "box", "pane": "12"}),
                json!({"kind": "tmux", "server": "/tmp/tmux-501/default", "pane": "%3"}),
            ]
        );
        assert_eq!(multiplexers(|_| None).len(), 0);
        assert_eq!(multiplexers(|_| Some(String::new())).len(), 0);
    }

    #[test]
    fn reads_the_terminals_lines() {
        let Some(Event::Capabilities(limits)) = parse(r#"{"t":"caps","v":1,"msg":1024,"nodes":5}"#)
        else {
            panic!("these are capabilities");
        };
        assert_eq!(limits.message, 1024 * 1024);
        assert_eq!(limits.nodes, 2000);
        assert!(matches!(
            parse(r#"{"t":"action","node":6,"do":"set_value","data":{"value":"cargo t"}}"#),
            Some(Event::Action { node: 6, name, data })
                if name == ActionName::SetValue && data.value.as_deref() == Some("cargo t")
        ));
        assert!(parse(r#"{"t":"later"}"#).is_none());
        assert!(parse("nonsense").is_none());
    }
}
