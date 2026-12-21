//! One program's session (§6, §8, §9), whichever way its messages travel.

use crate::{
    Action, Capabilities, Event,
    inband::Terminal,
    socket::{self, Outbox},
    tree::{Compiled, Error, Ids, Tree},
};
use std::{
    collections::VecDeque,
    fmt, mem,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

/// How many times the terminal can lose its place among incremental updates
/// before the rest of the session is full ones (§8.4).
const RESYNCS_BEFORE_FULL: usize = 3;

/// Called when an action arrives.
type Waker = Arc<dyn Fn() + Send + Sync>;

/// A program's side of a session. Publishing never waits for a terminal on the
/// socket, and the session ends when this is dropped.
pub struct Client {
    /// Shared with the thread that reads the socket.
    shared: Arc<Shared>,
}

/// What the program's thread and the socket's share.
pub(crate) struct Shared {
    /// The session.
    state: Mutex<State>,
    /// Told when the client is dropped.
    closed: Condvar,
}

/// The session.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools)]
struct State {
    /// The program's display name.
    name: String,
    /// Whether the client has been dropped.
    closed: bool,
    /// Whether the program has handed the terminal to another (§6.4).
    suspended: bool,
    /// The terminal itself, if it takes trees in-band. If it does, the socket
    /// is only for actions.
    terminal: Option<Terminal>,
    /// The socket, while there's a connection.
    socket: Option<Outbox>,
    /// What the terminal on the socket can take.
    limits: Option<Capabilities>,
    /// Whether the terminal on the socket wants trees.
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
    /// Starts a session with `terminal` if it takes trees in-band, and looks
    /// for a terminal on the socket.
    #[must_use]
    pub fn start(name: &str, terminal: Option<Terminal>) -> Self {
        let client = Self::new(name, terminal);
        socket::start(name, socket::paths(), Arc::clone(&client.shared));
        client
    }

    fn new(name: &str, terminal: Option<Terminal>) -> Self {
        let state = State {
            name: name.into(),
            terminal,
            ..State::default()
        };
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
                closed: Condvar::new(),
            }),
        }
    }

    /// Sets a callback for when an action arrives, run on another thread.
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.shared.state().waker = Some(Arc::new(wake));
    }

    /// Sends what has changed since the last tree, now if the terminal wants
    /// trees, or else once it does. An error means that the tree can't be sent,
    /// and the terminal still has the last one that could.
    ///
    /// # Errors
    ///
    /// When the tree breaks one of the protocol's limits.
    pub fn publish(&self, tree: Tree) -> Result<(), Error> {
        let mut state = self.shared.state();
        state.latest = Some(tree);
        state.send()
    }

    /// Asks consumers to present something that isn't on screen as an
    /// element, such as "Copied to clipboard" (§4). Where it is on screen, use
    /// an element with `live` instead. `assertive` interrupts.
    pub fn announce(&self, text: &str, assertive: bool) {
        let mut state = self.shared.state();
        if state.suspended {
            return;
        }
        let payload = serde_json::json!({
            "text": crate::tree::clean(text, 1024, false),
            "priority": if assertive { "assertive" } else { "polite" },
        })
        .to_string();
        let wanted = state.wanted;
        if let Some(terminal) = &mut state.terminal {
            terminal.announce(&payload);
        } else if let Some(socket) = state.socket.as_ref().filter(|_| wanted) {
            socket.announce(&payload);
        }
    }

    /// Ends the session before the program stops itself or hands the terminal
    /// to another, such as an editor (§6.4). Call it while nothing else reads
    /// the terminal: it reads and drops what the terminal sent for the
    /// session, for up to a second (§6.6).
    pub fn suspend(&self) {
        let mut state = self.shared.state();
        if mem::replace(&mut state.suspended, true) {
            return;
        }
        if let Some(terminal) = &mut state.terminal {
            terminal.drain();
        } else if let Some(socket) = &state.socket {
            socket.disable();
        }
        state.forget_session();
    }

    /// Starts the session again after [`Client::suspend`], with the latest
    /// tree published.
    pub fn resume(&self) {
        let mut state = self.shared.state();
        if !mem::take(&mut state.suspended) {
            return;
        }
        if let Some(socket) = &state.socket {
            socket.enable(state.terminal.is_none());
        }
        // An error has already been reported to the program.
        let _ = state.send();
    }

    /// Handles one of the terminal's messages, if `sequence` is one: a whole
    /// `CSI ? 508 ; … y` or OSC 508 sequence that the program's framework read
    /// from the terminal, such as crossterm's `Event::Sequence`. Returns
    /// whether it was. Only programs whose terminal was given
    /// [`Terminal::listen`] receive these.
    ///
    /// [`Terminal::listen`]: crate::Terminal::listen
    #[allow(clippy::must_use_candidate)] // a program may pass on everything
    pub fn hear(&self, sequence: &[u8]) -> bool {
        let Some(event) = crate::inband::parse(sequence) else {
            return false;
        };
        self.shared.event(event);
        true
    }

    /// Takes the actions that have arrived.
    #[must_use]
    pub fn drain_actions(&self) -> Vec<Action> {
        self.shared.state().actions.drain(..).collect()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        state.closed = true;
        if let Some(terminal) = &mut state.terminal {
            terminal.drain();
        }
        if let Some(socket) = state.socket.take() {
            socket.hang_up(); // which ends the session (§10)
        }
        self.shared.closed.notify_all();
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.shared.state();
        formatter
            .debug_struct("Client")
            .field("terminal", &state.terminal.is_some())
            .field("socket", &state.socket.is_some())
            .field("wanted", &state.wanted)
            .finish_non_exhaustive()
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits before connecting again. Returns whether to go on.
    pub(crate) fn wait(&self, delay: Duration) -> bool {
        let state = self
            .closed
            .wait_timeout_while(self.state(), delay, |state| !state.closed)
            .unwrap_or_else(PoisonError::into_inner);
        !state.0.closed
    }

    /// Handles something from the socket. Returns whether to go on.
    pub(crate) fn event(&self, event: Event) -> bool {
        let mut state = self.state();
        if state.closed {
            if let Event::Connected(socket) = event {
                socket.hang_up();
            }
            return false;
        }
        if let Some(wake) = state.event(event) {
            drop(state);
            wake();
        }
        true
    }
}

impl State {
    /// Handles something from the socket, and returns the waker if the program
    /// has something to do.
    fn event(&mut self, event: Event) -> Option<Waker> {
        match event {
            Event::Connected(socket) => {
                if !self.suspended {
                    socket.enable(self.terminal.is_none());
                }
                self.socket = Some(socket);
                self.forget();
                self.offer_actions();
            }
            Event::Disconnected => {
                self.socket = None;
                self.forget();
                self.offer_actions();
            }
            Event::Capabilities(limits) => self.limits = Some(limits),
            Event::Demand(resync) if self.answers_demand() && !self.suspended => {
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
            Event::Idle if self.answers_demand() => {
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

    /// Whether the terminal that has the trees can be heard asking for them.
    fn answers_demand(&self) -> bool {
        self.terminal.as_ref().is_none_or(Terminal::listening)
    }

    /// Tells an in-band terminal which actions can now be delivered, now that
    /// the socket has come or gone.
    fn offer_actions(&mut self) {
        if self.terminal.is_some() {
            // An error has already been reported to the program.
            let _ = self.send();
        }
    }

    /// Forgets the session in-band and on the socket, because the program has
    /// ended it. The next tree is a full one.
    fn forget_session(&mut self) {
        self.wanted = false;
        self.sent = None;
        self.incremental = false;
        self.resyncs = 0;
    }

    /// Forgets a session on the socket, because the terminal has too.
    fn forget(&mut self) {
        if self.terminal.is_none() {
            self.wanted = false;
            self.sent = None;
            self.incremental = false;
            self.resyncs = 0;
            self.limits = None;
        }
    }

    /// Sends the latest tree, or what changed in it.
    fn send(&mut self) -> Result<(), Error> {
        let Some(tree) = &self.latest else {
            return Ok(());
        };
        if self.suspended {
            return Ok(());
        }
        // One that can't be heard gets every tree. One that can gets the first,
        // which starts the session, and then waits to be asked.
        let waits = match &self.terminal {
            None => true,
            Some(terminal) => terminal.listening() && terminal.enabled(),
        };
        if !self.wanted && waits {
            return Ok(());
        }
        let limits = self.limits.unwrap_or(Capabilities::MINIMUM);
        // In-band, actions arrive over the socket, or from the program.
        let actions = self.answers_demand() || self.socket.is_some();
        let next = Compiled::new(tree, &mut self.ids, limits.nodes, actions)?;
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
            Some((json, false)) if self.answers_demand() && self.resyncs < RESYNCS_BEFORE_FULL => {
                (json, false)
            }
            _ => (next.full(&self.name, seq)?, true),
        };
        if json.len() > limits.message {
            return Err(Error::TooLarge);
        }
        let sent = match (&mut self.terminal, &self.socket) {
            (Some(terminal), _) => terminal.update(&json, full),
            (None, Some(socket)) => socket.update(&json),
            (None, None) => false,
        };
        // If not, it's hanging up.
        if sent {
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
    use crate::{ActionData, ActionName, tree::tests::list};
    use serde_json::{Value, json};
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::net::{UnixListener, UnixStream},
        path::PathBuf,
        sync::mpsc,
    };

    /// A terminal listening on a socket of its own.
    struct Listener {
        path: PathBuf,
        listener: UnixListener,
    }

    impl Listener {
        fn new(name: &str) -> Self {
            // Short, because socket paths can't be long.
            let path = PathBuf::from(format!("/tmp/osc508-rust-{}-{name}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path).unwrap();
            Self { path, listener }
        }

        fn accept(&self) -> Peer {
            let (stream, _) = self.listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            Peer(BufReader::new(stream))
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    /// The terminal's end of a connection.
    struct Peer(BufReader<UnixStream>);

    impl Peer {
        fn read(&mut self) -> Value {
            let mut line = String::new();
            self.0.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap_or(Value::Null)
        }

        fn write(&mut self, message: &Value) {
            writeln!(self.0.get_mut(), "{message}").unwrap();
        }
    }

    fn connect(listener: &Listener) -> (Client, Peer) {
        let client = Client::new("test", None);
        let missing = PathBuf::from("/nonexistent/osc508");
        socket::start(
            "test",
            vec![missing, listener.path.clone()],
            Arc::clone(&client.shared),
        );
        let mut peer = listener.accept();
        let hello = peer.read();
        assert_eq!(hello["t"], "hello");
        assert_eq!(hello["v"], 1);
        assert_eq!(hello["name"], "test");
        assert_eq!(hello["pid"], std::process::id());
        assert_eq!(
            peer.read(),
            json!({"t": "enable", "trees": true, "actions": true, "text_actions": true})
        );
        (client, peer)
    }

    #[test]
    fn answers_demand_then_sends_changes() {
        let listener = Listener::new("changes");
        let (client, mut peer) = connect(&listener);
        client.publish(list(&["a", "b"])).unwrap();
        peer.write(&json!({"t": "caps", "v": 1, "chunk": 4, "msg": 1024, "nodes": 10000}));
        peer.write(&json!({"t": "demand"}));
        let update = peer.read();
        assert_eq!(update["t"], "update");
        assert_eq!(update["full"], true);
        assert_eq!(update["nodes"].as_array().map(Vec::len), Some(3));

        client.publish(list(&["a", "b"])).unwrap(); // nothing to send
        client.publish(list(&["a", "c"])).unwrap();
        let update = peer.read();
        assert_eq!(update["full"], Value::Null);
        assert_eq!(update["seq"], 2);
        assert_eq!(update["nodes"].as_array().map(Vec::len), Some(1));

        peer.write(&json!({"t": "demand"}));
        assert_eq!(peer.read()["full"], true);
    }

    #[test]
    fn stops_sending_changes_to_a_terminal_that_keeps_losing_its_place() {
        let listener = Listener::new("resyncs");
        let (client, mut peer) = connect(&listener);
        client.publish(list(&["a", "0"])).unwrap();
        peer.write(&json!({"t": "demand"}));
        assert_eq!(peer.read()["full"], true);
        for label in ["1", "2", "3"] {
            client.publish(list(&["a", label])).unwrap();
            assert_eq!(peer.read()["full"], Value::Null);
            // A consumer attaching doesn't count.
            peer.write(&json!({"t": "demand"}));
            assert_eq!(peer.read()["full"], true);
            client.publish(list(&["a", label, "x"])).unwrap();
            assert_eq!(peer.read()["full"], Value::Null);
            peer.write(&json!({"t": "demand", "reason": 1}));
            assert_eq!(peer.read()["full"], true);
        }
        client.publish(list(&["a", "4"])).unwrap();
        assert_eq!(peer.read()["full"], true);
    }

    #[test]
    fn announces_and_suspends() {
        let listener = Listener::new("suspend");
        let (client, mut peer) = connect(&listener);
        client.publish(list(&["a"])).unwrap();
        peer.write(&json!({"t": "demand"}));
        assert_eq!(peer.read()["full"], true);
        client.announce("Copied", false);
        assert_eq!(
            peer.read(),
            json!({"t": "announce", "text": "Copied", "priority": "polite"})
        );
        client.suspend();
        assert_eq!(peer.read(), json!({"t": "disable"}));
        client.publish(list(&["b"])).unwrap(); // not sent
        client.resume();
        assert_eq!(peer.read()["t"], "enable");
        peer.write(&json!({"t": "demand"}));
        let update = peer.read();
        assert_eq!(update["full"], true);
        assert_eq!(update["nodes"][1]["label"], "b");
    }

    #[test]
    fn passes_on_only_the_actions_that_were_offered() {
        let listener = Listener::new("actions");
        let (client, mut peer) = connect(&listener);
        let (woken, wakes) = mpsc::channel();
        client.set_waker(move || woken.send(()).unwrap());
        client.publish(list(&["a", "b"])).unwrap();
        peer.write(&json!({"t": "demand"}));
        let update = peer.read();
        let node = update["nodes"][2]["id"].clone();
        peer.write(&json!({"t": "action", "node": node, "do": "expand"}));
        peer.write(&json!({"t": "action", "node": 99, "do": "click"}));
        peer.write(&json!({"t": "something later"}));
        peer.write(&json!({"t": "action", "node": node, "do": "click"}));
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        let click = Action {
            key: "option 1".into(),
            name: ActionName::Click,
            data: ActionData::default(),
        };
        assert_eq!(client.drain_actions(), [click]);
        assert_eq!(client.drain_actions(), []);
    }

    #[test]
    fn takes_actions_over_the_socket_for_trees_sent_in_band() {
        let listener = Listener::new("inband");
        let path = listener.path.with_extension("tty");
        let terminal = Terminal::new(std::fs::File::create(&path).unwrap());
        let client = Client::new("test", Some(terminal));
        client.publish(list(&["a"])).unwrap();
        client.publish(list(&["b"])).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.starts_with("\x1b[?2508h\x1b]508;t=update:f=1;"));
        assert_eq!(written.matches(":f=1;").count(), 2);
        assert!(
            !decoded(&written)
                .iter()
                .any(|tree| tree.contains("actions"))
        );

        let shared = Arc::clone(&client.shared);
        socket::start("test", vec![listener.path.clone()], shared);
        let mut peer = listener.accept();
        assert_eq!(peer.read()["t"], "hello");
        assert_eq!(peer.read()["trees"], false);
        let (woken, wakes) = mpsc::channel();
        client.set_waker(move || woken.send(()).unwrap());
        peer.write(&json!({"t": "demand"})); // not for this connection
        peer.write(&json!({"t": "action", "node": 2, "do": "click"}));
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(client.drain_actions()[0].key, "option 0");
        let written = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let trees = decoded(&written);
        assert_eq!(trees.len(), 3);
        assert!(trees[2].contains(r#""actions":["click"]"#));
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

    #[test]
    fn connects_again_and_hangs_up_when_dropped() {
        let listener = Listener::new("again");
        let (client, mut peer) = connect(&listener);
        client.publish(list(&["a"])).unwrap();
        // Answering means it's worth coming straight back to.
        peer.write(&json!({"t": "caps", "v": 1, "chunk": 4, "msg": 1024, "nodes": 10000}));
        peer.write(&json!({"t": "demand"}));
        peer.read();
        drop(peer);

        let mut peer = listener.accept();
        assert_eq!(peer.read()["t"], "hello");
        assert_eq!(peer.read()["t"], "enable");
        peer.write(&json!({"t": "demand"}));
        assert_eq!(peer.read()["full"], true);
        drop(client);
        assert_eq!(peer.read(), Value::Null);
    }
}
