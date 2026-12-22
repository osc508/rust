//! One program's session (§6, §8, §9).

use crate::{
    Action, Capabilities, Event,
    inband::Terminal,
    tree::{Compiled, Error, Ids, Tree},
};
#[cfg(test)]
use std::time::Duration;
use std::{
    collections::VecDeque,
    fmt, mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

/// How many times the terminal can lose its place among incremental updates
/// before the rest of the session is full ones (§8.4).
const RESYNCS_BEFORE_FULL: usize = 3;

/// Called when an action arrives.
type Waker = Arc<dyn Fn() + Send + Sync>;

/// A program's side of a session. The session ends when this is dropped.
pub struct Client {
    /// The session.
    state: Mutex<State>,
}

/// The session.
#[derive(Default)]
struct State {
    /// The program's display name.
    name: String,
    /// Whether the program has handed the terminal to another (§6.4).
    suspended: bool,
    /// The terminal, if it supports the protocol.
    terminal: Option<Terminal>,
    /// What the terminal can take, once it has said.
    limits: Option<Capabilities>,
    /// Whether a consumer wants trees.
    wanted: bool,
    /// The last tree published, to answer a later `demand` with.
    latest: Option<Tree>,
    /// Node ids.
    ids: Ids,
    /// The tree the terminal has, or `None` if it needs a full one.
    sent: Option<Compiled>,
    /// The last update's sequence number.
    seq: u64,
    /// Whether there have been incremental updates since the last full one.
    incremental: bool,
    /// How many times the terminal has lost its place.
    resyncs: usize,
    /// Actions the program hasn't taken yet.
    actions: VecDeque<Action>,
    /// Called when an action arrives.
    waker: Option<Waker>,
}

impl Client {
    /// Starts a session with `terminal`, the one [`Terminal::ask`] asked or
    /// [`probe`] found. Without one, or until it says that it supports the
    /// protocol, the client sends nothing, so a program can publish trees
    /// either way.
    ///
    /// [`probe`]: crate::probe
    #[must_use]
    pub fn start(name: &str, terminal: Option<Terminal>) -> Self {
        Self::new(name, terminal)
    }

    fn new(name: &str, terminal: Option<Terminal>) -> Self {
        let state = State {
            name: name.into(),
            terminal,
            ..State::default()
        };
        Self {
            state: Mutex::new(state),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets a callback for when an action arrives. It runs on the thread that
    /// calls [`Client::hear`].
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.state().waker = Some(Arc::new(wake));
    }

    /// Sends what has changed since the last tree, now if the terminal wants
    /// trees, or else once it does. An error means that the tree can't be sent,
    /// and the terminal still has the last one that could.
    ///
    /// # Errors
    ///
    /// When the tree breaks one of the protocol's limits.
    pub fn publish(&self, tree: Tree) -> Result<(), Error> {
        let mut state = self.state();
        state.latest = Some(tree);
        state.send()
    }

    /// Asks consumers to present something that isn't on screen as an
    /// element, such as "Copied to clipboard" (§4). Where it is on screen, use
    /// an element with `live` instead. `assertive` interrupts.
    pub fn announce(&self, text: &str, assertive: bool) {
        let mut state = self.state();
        if state.suspended {
            return;
        }
        let payload = serde_json::json!({
            "text": crate::tree::clean(text, 1024, false),
            "priority": if assertive { "assertive" } else { "polite" },
        })
        .to_string();
        if let Some(terminal) = &mut state.terminal {
            terminal.announce(&payload);
        }
    }

    /// Ends the session before the program stops itself or hands the terminal
    /// to another, such as an editor (§6.4). Call it while nothing else reads
    /// the terminal: it reads and drops what the terminal sent for the
    /// session, for up to a second (§6.6).
    pub fn suspend(&self) {
        let mut state = self.state();
        if mem::replace(&mut state.suspended, true) {
            return;
        }
        if let Some(terminal) = &mut state.terminal {
            terminal.drain();
        }
        state.forget_session();
    }

    /// Starts the session again after [`Client::suspend`], with the latest
    /// tree published.
    pub fn resume(&self) {
        let mut state = self.state();
        if !mem::take(&mut state.suspended) {
            return;
        }
        // An error has already been reported to the program.
        let _ = state.send();
    }

    /// Handles one of the terminal's messages, if `sequence` is one: a whole
    /// `CSI ? 508 ; … y`, `CSI ? 2508 ; … $ y` or OSC 508 sequence that the program's framework read
    /// from the terminal, such as crossterm's `Event::Sequence`. Returns
    /// whether it was. Only programs whose terminal came from
    /// [`Terminal::ask`] or was given [`Terminal::listen`] receive these.
    ///
    /// [`Terminal::ask`]: crate::Terminal::ask
    /// [`Terminal::listen`]: crate::Terminal::listen
    #[allow(clippy::must_use_candidate)] // a program may pass on everything
    pub fn hear(&self, sequence: &[u8]) -> bool {
        let Some(event) = crate::inband::parse(sequence) else {
            // Kinds from later revisions are the protocol's too, and ignored.
            return (sequence.starts_with(b"\x1b[?508;") && sequence.ends_with(b"y"))
                || sequence.starts_with(b"\x1b]508;");
        };
        let mut state = self.state();
        if let Some(wake) = state.event(event) {
            drop(state);
            wake();
        }
        true
    }

    /// Takes the actions that have arrived.
    #[must_use]
    pub fn drain_actions(&self) -> Vec<Action> {
        self.state().actions.drain(..).collect()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(terminal) = &mut self.state().terminal {
            terminal.drain();
        }
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state();
        formatter
            .debug_struct("Client")
            .field("terminal", &state.terminal.is_some())
            .field("wanted", &state.wanted)
            .finish_non_exhaustive()
    }
}

impl State {
    /// Handles one of the terminal's messages, and returns the waker if the
    /// program has something to do.
    fn event(&mut self, event: Event) -> Option<Waker> {
        match event {
            Event::Supported(supported) => {
                if let Some(terminal) = &mut self.terminal {
                    terminal.answered(supported);
                }
                // An error has already been reported to the program.
                let _ = self.send();
            }
            Event::Capabilities(limits) => self.limits = Some(limits),
            Event::Demand(resync) if self.listening() && !self.suspended => {
                // Only a terminal that turned an incremental update down counts
                // against them, not a consumer attaching (§8.4).
                if mem::take(&mut self.incremental) && resync {
                    self.resyncs += 1;
                }
                self.wanted = true;
                self.sent = None;
                // An error has already been reported to the program, which
                // published the tree.
                let _ = self.send();
            }
            Event::Idle if self.listening() => {
                self.wanted = false;
                self.sent = None;
            }
            Event::Demand(_) | Event::Idle => {}
            Event::Action { node, name, data } => {
                let key = self.sent.as_ref()?.accepts(node, name, data.id)?.to_owned();
                self.actions.push_back(Action { key, name, data });
                return self.waker.clone();
            }
        }
        None
    }

    /// Whether the program passes on what the terminal sends, so that the
    /// terminal can be heard asking for trees and sending actions.
    fn listening(&self) -> bool {
        self.terminal.as_ref().is_some_and(Terminal::listening)
    }

    /// Forgets the session, because the program has ended it. The next tree
    /// is a full one.
    fn forget_session(&mut self) {
        self.wanted = false;
        self.sent = None;
        self.incremental = false;
        self.resyncs = 0;
    }

    /// Sends the latest tree, or what changed in it.
    fn send(&mut self) -> Result<(), Error> {
        let Some(tree) = &self.latest else {
            return Ok(());
        };
        let Some(terminal) = &self.terminal else {
            return Ok(());
        };
        if self.suspended || !terminal.supported() {
            return Ok(());
        }
        // One that can't be heard gets every tree. One that can gets the first,
        // which starts the session, and then waits to be asked.
        let listening = terminal.listening();
        if !self.wanted && listening && terminal.enabled() {
            return Ok(());
        }
        let limits = self.limits.unwrap_or(Capabilities::MINIMUM);
        // Actions can only be delivered to a program that hears the terminal.
        let next = Compiled::new(tree, &mut self.ids, limits.nodes, listening)?;
        let seq = self.seq + 1;
        let changes = match &self.sent {
            Some(sent) => match next.since(sent, seq) {
                Some(changes) => Some(changes),
                None => return Ok(()),
            },
            None => None,
        };
        let (json, full) = match changes {
            // A terminal that can't be heard may have asked for a full one.
            Some((json, false)) if listening && self.resyncs < RESYNCS_BEFORE_FULL => (json, false),
            _ => (next.full(&self.name, seq)?, true),
        };
        if json.len() > limits.message {
            return Err(Error::TooLarge);
        }
        let Some(terminal) = &mut self.terminal else {
            return Ok(());
        };
        if terminal.update(&json, full) {
            self.seq = seq;
            self.sent = Some(next);
            self.incremental = !full;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ActionName, tree::tests::list};
    use std::{path::PathBuf, sync::mpsc};

    /// A file standing in for the tty, and a client writing trees to it.
    struct Tty(PathBuf);

    impl Tty {
        fn new(name: &str, listening: bool) -> (Self, Client) {
            let path =
                std::env::temp_dir().join(format!("osc508-{name}-{}.tty", std::process::id()));
            let terminal = Terminal::new(std::fs::File::create(&path).unwrap());
            let terminal = if listening {
                terminal.listen()
            } else {
                terminal
            };
            (Self(path), Client::new("test", Some(terminal)))
        }

        fn read(&self) -> String {
            std::fs::read_to_string(&self.0).unwrap()
        }
    }

    impl Drop for Tty {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn sends_whole_trees_to_a_terminal_it_cant_hear() {
        let (tty, client) = Tty::new("deaf", false);
        client.publish(list(&["a"])).unwrap();
        client.publish(list(&["a"])).unwrap(); // nothing to send
        client.publish(list(&["b"])).unwrap();
        let written = tty.read();
        assert!(written.starts_with("\x1b[?2508h\x1b]508;t=update:f=1;"));
        assert_eq!(written.matches(":f=1;").count(), 2);
        // Nothing could deliver actions, so none are offered.
        assert!(
            !decoded(&written)
                .iter()
                .any(|tree| tree.contains("actions"))
        );
    }

    #[test]
    fn stops_sending_changes_to_a_terminal_that_keeps_losing_its_place() {
        let (tty, client) = Tty::new("resyncs", true);
        client.publish(list(&["a", "0"])).unwrap();
        client.hear(b"\x1b[?508;2y");
        for label in ["1", "2", "3"] {
            client.publish(list(&["a", label])).unwrap();
            // A consumer attaching doesn't count.
            client.hear(b"\x1b[?508;2y");
            client.publish(list(&["a", label, "x"])).unwrap();
            client.publish(list(&["a", label, "y"])).unwrap();
            client.hear(b"\x1b[?508;2;1y");
        }
        let before = tty.read().matches(":f=1;").count();
        client.publish(list(&["a", "4"])).unwrap();
        client.publish(list(&["a", "5"])).unwrap();
        assert_eq!(tty.read().matches(":f=1;").count(), before + 2);
    }

    #[test]
    fn announces_and_suspends() {
        let (tty, client) = Tty::new("suspend", true);
        client.publish(list(&["a"])).unwrap();
        client.announce("Copied", false);
        assert!(tty.read().contains("\x1b]508;t=announce;"));
        client.suspend(); // not a tty, so it can only disable
        assert!(tty.read().ends_with("\x1b[?2508l"));
        client.publish(list(&["b"])).unwrap(); // not sent
        let before = tty.read().len();
        client.resume();
        assert!(tty.read()[before..].starts_with("\x1b[?2508h\x1b[?2509h\x1b[?2510h"));
    }

    #[test]
    fn passes_on_only_the_actions_that_were_offered() {
        let (_tty, client) = Tty::new("actions", true);
        let (woken, wakes) = mpsc::channel();
        client.set_waker(move || woken.send(()).unwrap());
        client.publish(list(&["a", "b"])).unwrap();
        assert!(client.hear(b"\x1b[?508;4;0;3;3y")); // expand, not offered
        assert!(client.hear(b"\x1b[?508;4;0;99;1y")); // no such node
        assert!(client.hear(b"\x1b[?508;9y")); // from a later revision
        assert!(client.hear(b"\x1b[?508;4;0;3;1y"));
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        let actions = client.drain_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].key, "option 1");
        assert_eq!(actions[0].name, ActionName::Click);
    }

    #[test]
    fn starts_once_the_terminal_says_that_it_supports_the_protocol() {
        for (answer, supported) in [
            ("\x1b[?2508;2$y", true),
            ("\x1b[?2508;0$y", false),
            ("\x1b[?2508;4$y", false),
        ] {
            let (tty, _) = Tty::new("asking", true);
            let terminal = Terminal::asking(std::fs::File::create(&tty.0).unwrap());
            let client = Client::new("test", Some(terminal));
            client.publish(list(&["a"])).unwrap();
            assert_eq!(tty.read(), "\x1b[?2508$p");
            assert!(client.hear(answer.as_bytes()));
            assert_eq!(tty.read().contains("t=update:f=1"), supported, "{answer}");
            // Only the first answer counts: nothing else was asked.
            client.hear(b"\x1b[?2508;2$y");
            assert_eq!(tty.read().contains("t=update:f=1"), supported, "{answer}");
        }
    }

    #[test]
    fn hears_demand_and_actions_in_band_when_listening() {
        let path = std::env::temp_dir().join(format!("osc508-listen-{}.tty", std::process::id()));
        let terminal = Terminal::new(std::fs::File::create(&path).unwrap()).listen();
        let client = Client::new("test", Some(terminal));
        let read = || std::fs::read_to_string(&path).unwrap();

        // The first tree starts the session and asks for actions. Until a
        // consumer wants trees, no more are sent.
        client.publish(list(&["a"])).unwrap();
        client.publish(list(&["b"])).unwrap();
        let written = read();
        assert!(written.starts_with("\x1b[?2508h\x1b[?2509h\x1b[?2510h\x1b]508;t=update:f=1;"));
        assert_eq!(written.matches("t=update").count(), 1);
        assert!(decoded(&written)[0].contains(r#""actions":["click"]"#));

        // Other sequences aren't the protocol's.
        assert!(!client.hear(b"\x1b[?2026;2$y"));
        // demand gets a full tree, and then only changes.
        assert!(client.hear(b"\x1b[?508;2y"));
        client.publish(list(&["c"])).unwrap();
        let written = read();
        assert_eq!(written.matches(":f=1;").count(), 2);
        assert_eq!(written.matches("t=update;").count(), 1);

        // A click on the option in the tree the terminal has.
        let (woken, wakes) = mpsc::channel();
        client.set_waker(move || woken.send(()).unwrap());
        assert!(client.hear(b"\x1b[?508;4;0;2;1y"));
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        let actions = client.drain_actions();
        assert_eq!(actions[0].key, "option 0");
        assert_eq!(actions[0].name, ActionName::Click);

        // idle stops the trees until the next demand.
        assert!(client.hear(b"\x1b[?508;3y"));
        client.publish(list(&["d"])).unwrap();
        assert_eq!(read().matches("t=update").count(), 3);
        std::fs::remove_file(&path).unwrap();
    }

    /// The trees in what was written to an in-band terminal.
    fn decoded(written: &str) -> Vec<String> {
        use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
        written
            .split("\x1b]508;t=update:f=1;")
            .skip(1)
            .map(|update| {
                let payload = update.split("\x1b\\").next().unwrap();
                String::from_utf8(STANDARD_NO_PAD.decode(payload).unwrap()).unwrap()
            })
            .collect()
    }
}
