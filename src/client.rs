//! One program's session (§6, §8, §9).

use crate::{
    element::{ActionName, Selection},
    tree::{Compiled, Error, Ids, MAX_TEXT, Tree, clean},
    tty::{self, Tty},
    wire::{self, Answer, Capabilities, Event, Scanner},
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    fmt,
    io::Write as _,
    mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

/// How many times the terminal can lose its place among incremental updates
/// before the rest of the session is full ones (§8.4).
const RESYNCS_BEFORE_FULL: usize = 3;
/// How long to wait for the terminal to answer the fence sent when a session
/// ends (§6.6).
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
/// How long [`Client::probe`] waits for a terminal that answers nothing.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// Called when the program has something to do.
type Waker = Arc<dyn Fn() + Send + Sync>;

/// Something a screen reader or an agent asked the program to do.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Action {
    /// The key of the element to act on.
    pub key: String,
    /// What to do to it. Only what the element listed arrives here.
    pub kind: ActionKind,
}

impl Action {
    /// An action, for a program's own tests.
    pub fn new(key: impl Into<String>, kind: ActionKind) -> Self {
        Self {
            key: key.into(),
            kind,
        }
    }
}

/// What to do to an element, with what it takes to do it. An element lists the
/// [`ActionName`] of each one it accepts.
#[derive(Clone, Debug, PartialEq)]
#[allow(missing_docs)]
#[non_exhaustive]
pub enum ActionKind {
    Click,
    Focus,
    Expand,
    Collapse,
    Increment,
    Decrement,
    ScrollIntoView,
    ScrollUp,
    ScrollDown,
    ShowContextMenu,
    Dismiss,
    /// Replace the element's text, for [`ActionName::SetValue`]. The new text has
    /// no control characters, except for line breaks and tabs if the element is
    /// multiline.
    SetValue(String),
    /// Replace the element's number, for [`ActionName::SetValue`].
    SetNumber(f64),
    /// Move the caret or selection.
    SetSelection(Selection),
    /// Do one of the element's [`custom_actions`], by its id.
    ///
    /// [`custom_actions`]: crate::Element::custom_actions
    Custom(u16),
}

impl ActionKind {
    /// The name an element lists it by. `None` for custom actions, which are
    /// listed by id (§9.2).
    pub(crate) fn name(&self) -> Option<ActionName> {
        Some(match self {
            Self::Click => ActionName::Click,
            Self::Focus => ActionName::Focus,
            Self::Expand => ActionName::Expand,
            Self::Collapse => ActionName::Collapse,
            Self::Increment => ActionName::Increment,
            Self::Decrement => ActionName::Decrement,
            Self::ScrollIntoView => ActionName::ScrollIntoView,
            Self::ScrollUp => ActionName::ScrollUp,
            Self::ScrollDown => ActionName::ScrollDown,
            Self::ShowContextMenu => ActionName::ShowContextMenu,
            Self::Dismiss => ActionName::Dismiss,
            Self::SetValue(_) | Self::SetNumber(_) => ActionName::SetValue,
            Self::SetSelection(_) => ActionName::SetSelection,
            Self::Custom(_) => return None,
        })
    }
}

/// How soon an announcement is spoken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    /// Once the screen reader has finished speaking.
    #[default]
    Polite,
    /// At once.
    Assertive,
}

/// A program's side of a session. The session ends when this is dropped, which
/// waits for the terminal like [`Client::suspend`].
pub struct Client {
    /// The session.
    state: Mutex<State>,
}

/// What the terminal has said about the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Support {
    /// It has yet to answer.
    Asked,
    /// It supports it.
    Yes,
    /// It doesn't, or there's no terminal.
    No,
}

/// The session.
#[allow(clippy::struct_excessive_bools)]
struct State {
    /// The program's display name.
    name: String,
    /// The terminal, if there is one.
    tty: Option<Tty>,
    support: Support,
    /// Whether the program passes its input to [`Client::feed`]. If not, the
    /// terminal can't be heard asking for trees or sending actions (§6.3a).
    hears: bool,
    /// Finds the terminal's messages in the input.
    scanner: Scanner,
    /// Whether the session has started.
    enabled: bool,
    /// Whether the program has handed the terminal to another (§6.4).
    suspended: bool,
    /// Whether the terminal has asked for trees.
    demanded: bool,
    /// What the terminal can take.
    limits: Capabilities,
    /// Node ids.
    ids: Ids,
    /// The tree the terminal has, or `None` if it needs a full one.
    sent: Option<Compiled>,
    /// Whether the terminal may have a tree, even if it needs a full one.
    shown: bool,
    /// The last update's sequence number.
    seq: u64,
    /// The last message's group (§3.3).
    group: u32,
    /// Whether there have been incremental updates since the last full one.
    incremental: bool,
    /// How many times the terminal has lost its place.
    resyncs: usize,
    /// Actions the program hasn't taken yet.
    actions: VecDeque<Action>,
    waker: Option<Waker>,
}

impl Client {
    /// Asks the terminal whether it supports the protocol, without waiting for
    /// the answer. That comes in through [`Client::feed`], and starts the
    /// session. Call this once the terminal is in raw mode, or else the answer
    /// shows up on the screen.
    ///
    /// The terminal is told that the program takes text actions, which arrive as
    /// OSC sequences (§9.3), so the program's input parser has to pass those to
    /// [`Client::feed`] and not read them as typing.
    ///
    /// Without a terminal, and always on systems other than Unix and Windows, the
    /// client does nothing.
    #[must_use]
    pub fn start(name: &str) -> Self {
        Self::asking(name, tty::open().ok())
    }

    fn asking(name: &str, tty: Option<Tty>) -> Self {
        let mut state = State::new(name, tty, Support::Asked);
        state.hears = true;
        // Without a fence after it (§6.1), because crossterm keeps the answers to
        // those to itself, and could take this one for the answer to its own. So
        // a terminal that ignores the query never says no.
        state.write(wire::QUERY);
        Self::from(state)
    }

    /// Like [`Client::start`], for a program that can't pass its input to
    /// [`Client::feed`]. Such a program sends whole trees, whether or not
    /// anything reads them, and is offered no actions (§6.3a).
    ///
    /// This waits for the terminal's answer, so call it before anything else
    /// reads the terminal's input. Whatever else was read is returned too. It
    /// was typed before the program started, so it belongs to the program.
    ///
    /// It also starts the session, to read the key that the terminal wants with
    /// every message. A session belongs to the screen it starts on (§6.5), so
    /// switch to the alternate screen first, if the program draws on it.
    ///
    /// The terminal can still send messages of its own later, so the program's
    /// framework has to ignore escape sequences that it doesn't know. crossterm
    /// 0.29 doesn't: it swallows key presses after one. Programs on it need the
    /// [patched version](https://github.com/osc508/crossterm/tree/osc508), which
    /// passes the messages on, and [`Client::start`].
    #[must_use]
    pub fn probe(name: &str) -> (Self, Vec<u8>) {
        let mut state = State::new(name, tty::open().ok(), Support::Asked);
        let answer = state.ask(&[wire::QUERY, wire::FENCE].concat(), PROBE_TIMEOUT);
        let mut answer = answer.unwrap_or_default();
        state.support = if answer.supported {
            Support::Yes
        } else {
            Support::No
        };
        answer.rest.extend(state.begin());
        (Self::from(state), answer.rest)
    }

    fn from(state: State) -> Self {
        Self {
            state: Mutex::new(state),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets a callback for when the program has something to do: the terminal
    /// wants a tree, so draw a frame and publish it, or an action has arrived.
    /// It runs on the thread that calls [`Client::feed`]. A program that does
    /// both after everything it reads doesn't need one.
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.state().waker = Some(Arc::new(wake));
    }

    /// Takes the program's input, which can be split anywhere, and looks for
    /// the terminal's messages in it. Returns whether the input was nothing but
    /// whole messages of the protocol's, so that a program that passes one
    /// sequence at a time can drop those. Others are safe to skip.
    #[allow(clippy::must_use_candidate)] // a program may pass on everything
    pub fn feed(&self, input: &[u8]) -> bool {
        let mut state = self.state();
        let (sequences, own) = state.scanner.scan(input);
        let mut woken = false;
        for event in sequences
            .iter()
            .filter_map(|sequence| wire::parse(sequence))
        {
            woken |= state.event(event);
        }
        let waker = state.waker.clone().filter(|_| woken);
        drop(state);
        if let Some(wake) = waker {
            wake();
        }
        own
    }

    /// Whether the terminal supports the protocol, or `None` if it hasn't
    /// answered yet. Some terminals that don't support it never answer.
    #[must_use]
    pub fn supported(&self) -> Option<bool> {
        match self.state().support {
            Support::Asked => None,
            support => Some(support == Support::Yes),
        }
    }

    /// Whether anything is reading trees. It's cheap, so check it before
    /// building one.
    #[must_use]
    pub fn wanted(&self) -> bool {
        self.state().wanted()
    }

    /// Sends what has changed since the last tree. It does nothing if nothing
    /// has, or if no one wants trees.
    ///
    /// # Errors
    ///
    /// When the tree breaks one of the protocol's limits, or the terminal can't
    /// be written to. The terminal still has the last tree that could be sent.
    pub fn publish(&self, tree: &Tree) -> Result<(), Error> {
        self.state().publish(tree)
    }

    /// Says that there's no tree right now, such as on a screen the program
    /// can't describe yet (§4). Consumers go back to the terminal's text, and the
    /// session goes on, so publish a tree again when there is one. It does
    /// nothing if the terminal has no tree, or if no one wants trees.
    ///
    /// # Errors
    ///
    /// If the terminal can't be written to.
    pub fn clear(&self) -> Result<(), Error> {
        self.state().clear()
    }

    /// Asks for something to be said that isn't on screen as an element, such
    /// as "Copied to clipboard" (§4). Where it is on screen, use a
    /// [`Status`](crate::Role::Status) element. It does nothing if no one wants
    /// trees.
    ///
    /// # Errors
    ///
    /// If the terminal can't be written to.
    pub fn announce(&self, text: &str, priority: Priority) -> Result<(), Error> {
        let mut state = self.state();
        if !state.wanted() {
            return Ok(());
        }
        let text = clean(text, MAX_TEXT, false);
        let payload = serde_json::json!({ "text": text, "priority": priority });
        if !state.send("t=announce", &payload.to_string()) {
            return Err(Error::Write);
        }
        Ok(())
    }

    /// Takes the actions that have arrived.
    #[must_use]
    pub fn drain_actions(&self) -> Vec<Action> {
        self.state().actions.drain(..).collect()
    }

    /// Ends the session before the program hands the terminal to another, such
    /// as an editor, or stops itself (§6.4). Call it while nothing else reads
    /// the terminal: it reads and drops the terminal's last messages for the
    /// session, for up to a second (§6.6).
    pub fn suspend(&self) {
        let mut state = self.state();
        if !mem::replace(&mut state.suspended, true) {
            state.end();
        }
    }

    /// Starts a session again after [`Client::suspend`]. After [`Client::probe`],
    /// call it before anything else reads the terminal, because it waits for the
    /// terminal's answer, for up to a second.
    pub fn resume(&self) {
        let mut state = self.state();
        if mem::take(&mut state.suspended) {
            state.begin(); // drops what was typed meanwhile, as `suspend` does
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.suspend();
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state();
        formatter
            .debug_struct("Client")
            .field("support", &state.support)
            .field("wanted", &state.wanted())
            .finish_non_exhaustive()
    }
}

impl State {
    fn new(name: &str, tty: Option<Tty>, support: Support) -> Self {
        Self {
            name: name.into(),
            support: if tty.is_some() { support } else { Support::No },
            tty,
            hears: false,
            scanner: Scanner::default(),
            enabled: false,
            suspended: false,
            demanded: false,
            limits: Capabilities::MINIMUM,
            ids: Ids::default(),
            sent: None,
            shown: false,
            seq: 0,
            group: 0,
            incremental: false,
            resyncs: 0,
            actions: VecDeque::new(),
            waker: None,
        }
    }

    /// Handles one of the terminal's messages, and returns whether the program
    /// has something to do about it.
    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::Supported(supported) if self.support == Support::Asked => {
                self.support = if supported { Support::Yes } else { Support::No };
                self.begin();
            }
            _ if !self.enabled => {}
            Event::Supported(_) => {}
            Event::Capabilities(limits) => self.limits = limits,
            Event::Demand(resync) => {
                // Only a terminal that turned an incremental update down counts
                // against them, not a consumer attaching (§8.4).
                if mem::take(&mut self.incremental) && resync {
                    self.resyncs += 1;
                }
                self.demanded = true;
                self.sent = None;
                return true;
            }
            Event::Idle => {
                self.demanded = false;
                self.sent = None;
            }
            Event::Action { node, mut action } => {
                let sent = self.sent.as_ref();
                if let Some(key) = sent.and_then(|sent| sent.accepts(node, &action.kind)) {
                    key.clone_into(&mut action.key);
                    if let (Some(sent), ActionKind::SetValue(value)) = (sent, &mut action.kind) {
                        *value = sent.typed(node, value);
                    }
                    self.actions.push_back(action);
                    return true;
                }
            }
        }
        false
    }

    fn wanted(&self) -> bool {
        if self.hears {
            self.demanded
        } else {
            self.support == Support::Yes && !self.suspended
        }
    }

    /// Starts the session, if the terminal supports it. A program that can't
    /// hear the terminal later has to read the session key right away (§6.3a).
    /// Whatever else was read is returned.
    fn begin(&mut self) -> Vec<u8> {
        if self.support != Support::Yes || self.suspended {
            return Vec::new();
        }
        self.enabled = true;
        if self.hears {
            self.write(&[wire::ENABLE, wire::ACTIONS].concat());
            return Vec::new();
        }
        let answer = self.ask(&[wire::ENABLE, wire::FENCE].concat(), PROBE_TIMEOUT);
        if answer.is_none() {
            self.write(wire::ENABLE); // not a tty, so there's nothing to read
        }
        let answer = answer.unwrap_or_default();
        self.limits = answer.limits.unwrap_or(Capabilities::MINIMUM);
        answer.rest
    }

    fn publish(&mut self, tree: &Tree) -> Result<(), Error> {
        if !self.wanted() {
            return Ok(());
        }
        // Actions can only be delivered to a program that hears the terminal.
        let next = Compiled::new(tree, &mut self.ids, self.limits.nodes, self.hears)?;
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
            Some((json, false)) if self.hears && self.resyncs < RESYNCS_BEFORE_FULL => {
                (json, false)
            }
            _ => (next.full(&self.name, seq), true),
        };
        if json.len() > self.limits.message {
            return Err(Error::TooLarge);
        }
        if !self.send(if full { "t=update:f=1" } else { "t=update" }, &json) {
            return Err(Error::Write);
        }
        self.seq = seq;
        self.sent = Some(next);
        self.shown = true;
        self.incremental = !full;
        Ok(())
    }

    fn clear(&mut self) -> Result<(), Error> {
        if !self.wanted() || !self.shown {
            return Ok(());
        }
        if !self.write(wire::clear(self.limits.key).as_bytes()) {
            return Err(Error::Write);
        }
        self.sent = None;
        self.shown = false;
        self.incremental = false;
        Ok(())
    }

    /// Sends a message. Returns whether the terminal could be written to.
    fn send(&mut self, parameters: &str, payload: &str) -> bool {
        self.group = (self.group + 1) & 0x7fff_ffff;
        let message = wire::sequences(parameters, payload, self.group, &self.limits);
        self.write(message.as_bytes())
    }

    fn write(&mut self, output: &[u8]) -> bool {
        self.tty
            .as_mut()
            .is_some_and(|tty| tty.write_all(output).and_then(|()| tty.flush()).is_ok())
    }

    /// Writes `questions`, the last of them a fence, and reads the answers.
    /// `None` if there's no terminal to answer them.
    fn ask(&mut self, questions: &[u8], timeout: Duration) -> Option<Answer> {
        let mut tty = self.tty.as_ref()?.try_clone().ok()?;
        let raw = tty.try_clone().ok()?;
        tty::raw(&raw, || {
            if self.write(questions) {
                wire::read_answers(&mut tty, timeout)
            } else {
                Answer::default()
            }
        })
        .ok()
    }

    /// Ends the session and forgets it, because the terminal does too. Then
    /// reads what the terminal sent until it answers a fence, so that nothing it
    /// sent for the session reaches whatever reads the terminal next (§6.6). An
    /// answer to the query that hasn't come yet mustn't reach it either.
    fn end(&mut self) {
        if mem::take(&mut self.enabled) || self.support == Support::Asked {
            let answer = self.ask(&[wire::DISABLE, wire::FENCE].concat(), DRAIN_TIMEOUT);
            if answer.is_none() {
                self.write(wire::DISABLE); // not a tty, so there's nothing to read
            }
            if self.support == Support::Asked {
                let supported = answer.is_some_and(|answer| answer.supported);
                self.support = if supported { Support::Yes } else { Support::No };
            }
        }
        self.scanner = Scanner::default();
        self.demanded = false;
        self.limits = Capabilities::MINIMUM;
        self.sent = None;
        self.shown = false;
        self.incremental = false;
        self.resyncs = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::tests::list;
    use std::{
        fs::File,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    const DEMAND: &[u8] = b"\x1b[?508;2y";
    const ENABLED: &str = "\x1b[?2508h\x1b[?2509h\x1b[?2510h";

    /// A file standing in for the tty.
    struct Tty(PathBuf);

    impl Tty {
        fn new(name: &str) -> (Self, File) {
            let path =
                std::env::temp_dir().join(format!("osc508-{name}-{}.tty", std::process::id()));
            let file = File::create(&path).unwrap();
            (Self(path), file)
        }

        /// With a client that hears the terminal, which wants trees.
        fn demanding(name: &str) -> (Self, Client) {
            let (tty, file) = Self::new(name);
            let client = Client::asking("test", Some(tty::fake(file)));
            client.feed(b"\x1b[?2508;2$y");
            client.feed(DEMAND);
            (tty, client)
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
    fn starts_once_the_terminal_says_that_it_supports_the_protocol() {
        for (answer, supported) in [
            ("\x1b[?2508;2$y", true),
            ("\x1b[?2508;0$y", false),
            ("\x1b[?2508;4$y", false),
        ] {
            let (tty, file) = Tty::new("asking");
            let client = Client::asking("test", Some(tty::fake(file)));
            assert_eq!(client.supported(), None);
            client.feed(DEMAND); // too soon to be for this session
            client.publish(&list(&["a"])).unwrap();
            assert_eq!(tty.read(), "\x1b[?2508$p");
            assert!(client.feed(answer.as_bytes()));
            assert_eq!(client.supported(), Some(supported));
            // Only the first answer counts: nothing else was asked.
            client.feed(b"\x1b[?2508;2$y");
            assert_eq!(tty.read().ends_with(ENABLED), supported, "{answer}");
            client.feed(DEMAND);
            assert_eq!(client.wanted(), supported);
        }
    }

    #[test]
    fn does_nothing_without_a_terminal() {
        let client = Client::asking("test", None);
        client.feed(b"\x1b[?2508;2$y");
        client.feed(DEMAND);
        assert_eq!(client.supported(), Some(false));
        assert!(!client.wanted());
        client.publish(&list(&["a"])).unwrap();
    }

    #[test]
    fn sends_a_full_tree_on_demand_and_then_only_changes() {
        let (tty, client) = Tty::demanding("demand");
        client.publish(&list(&["a"])).unwrap();
        client.publish(&list(&["a"])).unwrap(); // nothing to send
        client.publish(&list(&["b", "c", "d"])).unwrap();
        client.publish(&list(&["b", "c", "x"])).unwrap();
        let written = tty.read();
        assert_eq!(written.matches("t=update:f=1;").count(), 2);
        assert_eq!(written.matches("t=update;").count(), 1);
        assert!(decoded(&written)[0].contains(r#""actions":["click"]"#));

        // idle stops the trees until the next demand.
        assert!(client.feed(b"\x1b[?508;3y"));
        assert!(!client.wanted());
        client.publish(&list(&["d"])).unwrap();
        assert_eq!(tty.read(), written);
        client.feed(DEMAND);
        client.publish(&list(&["d"])).unwrap();
        assert_eq!(tty.read().matches("t=update:f=1;").count(), 3);
    }

    #[test]
    fn sends_whole_trees_to_a_terminal_it_cant_hear() {
        let (tty, file) = Tty::new("deaf");
        let client = Client::from(State::new("test", Some(tty::fake(file)), Support::Yes));
        client.state().begin();
        assert!(client.wanted());
        assert_eq!(tty.read(), "\x1b[?2508h");
        client.publish(&list(&["a", "x"])).unwrap();
        client.publish(&list(&["a", "x"])).unwrap(); // nothing to send
        client.publish(&list(&["b", "x"])).unwrap();
        let written = tty.read();
        assert!(written.starts_with("\x1b[?2508h\x1b]508;t=update:f=1;"));
        assert_eq!(written.matches(":f=1;").count(), 2);
        // Nothing could deliver actions, so none are offered.
        let trees = decoded(&written);
        assert!(!trees.iter().any(|tree| tree.contains("actions")));
        client.suspend();
        assert!(!client.wanted());
        client.resume();
        client.publish(&list(&["b", "x"])).unwrap();
        assert_eq!(tty.read().matches("\x1b[?2508h").count(), 2);
    }

    #[test]
    fn repeats_the_session_key() {
        let (tty, client) = Tty::demanding("key");
        client.feed(b"\x1b[?508;1;1;4;1024;10000;7;12345;54321;33333y");
        client.publish(&list(&["a", "x"])).unwrap();
        client.publish(&list(&["b", "x"])).unwrap();
        client.announce("hi", Priority::Polite).unwrap();
        client.clear().unwrap();
        // The terminal starts a session over if the mode is set again.
        client.feed(b"\x1b[?508;1;1;4;1024;10000;7;1;2;3y");
        client.feed(DEMAND);
        client
            .publish(&list(&["\u{1F600}".repeat(200).as_str(); 20]))
            .unwrap();
        let written = tty.read();
        for start in [
            "t=update:f=1:k=12345.54321.33333;",
            "t=update:k=12345.54321.33333;",
            "t=announce:k=12345.54321.33333;",
            "t=clear:k=12345.54321.33333\x1b\\",
            "t=update:f=1:k=1.2.3:i=",
        ] {
            assert!(written.contains(start), "{start}");
        }
        let sequences: Vec<_> = written.split_inclusive("\x1b\\").collect();
        assert!(
            sequences
                .iter()
                .all(|s| s.contains(":k=") && s.len() <= 4096 + 32)
        );
        // The next session has its own.
        client.suspend();
        client.resume();
        client.feed(DEMAND);
        client.publish(&list(&["a", "x"])).unwrap();
        assert!(tty.read().contains("t=update:f=1;"));
    }

    #[test]
    fn stops_sending_changes_to_a_terminal_that_keeps_losing_its_place() {
        let (tty, client) = Tty::demanding("resyncs");
        for label in ["1", "2", "3"] {
            client.publish(&list(&["a", label])).unwrap();
            // A consumer attaching doesn't count.
            client.feed(DEMAND);
            client.publish(&list(&["a", label, "x"])).unwrap();
            client.publish(&list(&["a", label, "y"])).unwrap();
            client.feed(b"\x1b[?508;2;1y");
        }
        let before = tty.read().matches(":f=1;").count();
        client.publish(&list(&["a", "4"])).unwrap();
        client.publish(&list(&["a", "5"])).unwrap();
        assert_eq!(tty.read().matches(":f=1;").count(), before + 2);
    }

    #[test]
    fn counts_a_repeated_demand_for_one_update_once() {
        let (tty, client) = Tty::demanding("repeated");
        client.publish(&list(&["a", "x"])).unwrap();
        client.publish(&list(&["b", "x"])).unwrap();
        for _ in 0..4 {
            client.feed(b"\x1b[?508;2;1y");
        }
        client.publish(&list(&["c", "x"])).unwrap();
        client.publish(&list(&["d", "x"])).unwrap();
        assert_eq!(tty.read().matches("t=update;").count(), 2);
    }

    #[test]
    fn clears_the_tree_until_the_next_one() {
        let cleared = "\x1b]508;t=clear\x1b\\";
        let (tty, client) = Tty::demanding("clear");
        client.clear().unwrap(); // there's no tree yet
        assert!(!tty.read().contains(cleared));
        client.publish(&list(&["a", "x"])).unwrap();
        client.publish(&list(&["b", "x"])).unwrap();
        client.feed(DEMAND); // the terminal still has the old one
        client.clear().unwrap();
        client.clear().unwrap();
        assert!(client.wanted());
        assert!(tty.read().ends_with(cleared));
        assert_eq!(tty.read().matches(cleared).count(), 1);
        client.publish(&list(&["b", "x"])).unwrap();
        assert_eq!(tty.read().matches("t=update:f=1;").count(), 2);
        // No one wants trees, and then the session is over.
        client.feed(b"\x1b[?508;3y");
        client.clear().unwrap();
        client.suspend();
        client.resume();
        client.feed(DEMAND);
        client.clear().unwrap();
        assert_eq!(tty.read().matches(cleared).count(), 1);
    }

    #[test]
    fn says_when_the_terminal_cant_be_written_to() {
        let (tty, _) = Tty::new("read-only");
        let file = File::open(&tty.0).unwrap();
        let client = Client::asking("test", Some(tty::fake(file)));
        client.feed(b"\x1b[?2508;2$y");
        client.feed(DEMAND);
        assert_eq!(client.publish(&list(&["a"])), Err(Error::Write));
        assert_eq!(client.announce("a", Priority::Polite), Err(Error::Write));
    }

    #[test]
    fn announces_and_suspends() {
        let (tty, client) = Tty::demanding("suspend");
        client.publish(&list(&["a"])).unwrap();
        client.announce("Copied", Priority::Polite).unwrap();
        assert!(tty.read().contains("\x1b]508;t=announce;"));
        client.suspend(); // not a tty, so it can only disable
        assert!(tty.read().ends_with("\x1b[?2508l"));
        let before = tty.read().len();
        client.feed(DEMAND);
        client.publish(&list(&["b"])).unwrap();
        client.announce("Copied", Priority::Assertive).unwrap();
        assert_eq!(tty.read().len(), before);
        client.resume();
        assert_eq!(&tty.read()[before..], ENABLED);
        assert!(!client.wanted());
    }

    #[test]
    fn passes_on_only_the_actions_that_were_offered() {
        let (_tty, client) = Tty::demanding("actions");
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = wakes.clone();
        client.set_waker(move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        client.feed(DEMAND);
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        client.publish(&list(&["a", "b"])).unwrap();
        assert!(client.feed(b"\x1b[?508;4;0;3;3y")); // expand, not offered
        assert!(client.feed(b"\x1b[?508;4;0;99;1y")); // no such node
        assert!(client.feed(b"\x1b[?508;9y")); // from a later revision
        assert!(!client.feed(b"\x1b[?2026;2$y")); // not the protocol's
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert!(client.feed(b"\x1b[?508;4;0;3;1y"));
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
        let expected = Action::new("option 1", ActionKind::Click);
        assert_eq!(client.drain_actions(), [expected]);

        let mut tree = list(&["a"]);
        tree.root.actions = vec![ActionName::SetValue];
        client.publish(&tree).unwrap();
        // {"value":"a\\nb"}
        client.feed(b"\x1b]508;t=action:node=1:do=set_value;eyJ2YWx1ZSI6ImFcbmIifQ\x1b\\");
        assert_eq!(
            client.drain_actions()[0].kind,
            ActionKind::SetValue("ab".into())
        );
    }

    /// The full trees in what was written.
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
