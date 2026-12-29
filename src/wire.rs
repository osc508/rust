//! The protocol on the wire (§3): escape sequences on the terminal itself.

use crate::{
    client::{Action, ActionKind},
    element::Selection,
};
use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use serde::Deserialize;
use std::{
    fmt,
    io::{self, Read},
    time::{Duration, Instant},
};

/// Asks whether the terminal supports the protocol (§6.1).
pub(crate) const QUERY: &[u8] = b"\x1b[?2508$p";
/// Something every terminal answers, so that no answer to the question before
/// it means no (§6.1), and its answer to this one comes last (§6.6).
pub(crate) const FENCE: &[u8] = b"\x1b[c";
/// Starts a session.
pub(crate) const ENABLE: &[u8] = b"\x1b[?2508h";
/// Asks for numeric and text actions, after [`ENABLE`] (§6.2).
pub(crate) const ACTIONS: &[u8] = b"\x1b[?2509h\x1b[?2510h";
/// Ends a session.
pub(crate) const DISABLE: &[u8] = b"\x1b[?2508l";
/// The longest sequence worth keeping: a `set_value` with the longest value
/// there can be, in base64 and with every byte escaped.
const MAX_INBOUND: usize = 6 * 16 * 1024 * 4 / 3 + 256;

/// What the terminal can take (§5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Capabilities {
    /// The largest single escape sequence, in bytes.
    pub(crate) chunk: usize,
    /// The largest message, in bytes of JSON.
    pub(crate) message: usize,
    /// The most nodes in a tree.
    pub(crate) nodes: usize,
    /// What it wants back in every sequence, to tell the program from text that
    /// is only printed (§6.2). Terminals from before draft 0.3.25 have none.
    pub(crate) key: Option<Key>,
}

/// The session key. Its `Debug` hides it, so that it can't end up in a log.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Key([u16; 3]);

impl Key {
    /// The key at the start of `numbers`, if all of it is there and in range.
    fn new(numbers: &[u32]) -> Option<Self> {
        let part = |index: usize| {
            let number = u16::try_from(*numbers.get(index)?).ok()?;
            (number != 0).then_some(number)
        };
        Some(Self([part(0)?, part(1)?, part(2)?]))
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(hidden)")
    }
}

impl Capabilities {
    /// What every terminal has to accept (§13).
    pub(crate) const MINIMUM: Self = Self {
        chunk: 4 * 1024,
        message: 256 * 1024,
        nodes: 2000,
        key: None,
    };
}

/// Something from the terminal (§5).
#[derive(Debug)]
pub(crate) enum Event {
    /// Whether it supports the protocol (§6.1).
    Supported(bool),
    /// What it can take.
    Capabilities(Capabilities),
    /// It wants a full tree, and then updates. `true` if it's because it
    /// turned an update down, not because a consumer started wanting trees.
    Demand(bool),
    /// It wants no trees for now.
    Idle,
    /// A consumer wants something done to a node.
    Action {
        /// The node's id on the wire.
        node: u32,
        /// What to do to it. Only the client knows its key.
        action: Action,
    },
}

/// Finds CSI and OSC sequences in input that arrives in pieces.
#[derive(Debug, Default)]
pub(crate) struct Scanner {
    /// Where in a sequence the input has got to.
    state: ScanState,
    /// The sequence so far.
    sequence: Vec<u8>,
    /// Drops the sequence being read.
    too_long: bool,
}

#[derive(Clone, Copy, Debug, Default)]
enum ScanState {
    #[default]
    Text,
    Escape,
    Csi,
    Osc,
    OscEscape,
}

impl Scanner {
    /// The sequences that end in `input`, and whether `input` was nothing but
    /// whole ones of the protocol's.
    pub(crate) fn scan(&mut self, input: &[u8]) -> (Vec<Vec<u8>>, bool) {
        const ESC: u8 = 0x1b;
        let mut found = Vec::new();
        // Where the sequence and the last ESC began, if it was in this input,
        // and how far the input is the protocol's.
        let (mut start, mut escape, mut covered) = (None, None, 0);
        for (index, &byte) in input.iter().enumerate() {
            if byte == ESC {
                escape = Some(index);
            }
            let finished = match (self.state, byte) {
                (ScanState::OscEscape, b'\\') => {
                    self.add(ESC);
                    self.add(byte);
                    true
                }
                (ScanState::Escape | ScanState::OscEscape, _) => {
                    self.state = match byte {
                        b'[' => ScanState::Csi,
                        b']' => ScanState::Osc,
                        ESC => ScanState::Escape,
                        _ => ScanState::Text,
                    };
                    self.sequence = vec![ESC, byte];
                    self.too_long = false;
                    start = if byte == ESC { None } else { escape };
                    false
                }
                (ScanState::Text | ScanState::Csi, ESC) => {
                    self.state = ScanState::Escape;
                    false
                }
                (ScanState::Osc, ESC) => {
                    self.state = ScanState::OscEscape;
                    false
                }
                (ScanState::Text, _) => false,
                (ScanState::Csi, 0x20..=0x7e) => {
                    self.add(byte);
                    byte >= 0x40
                }
                (ScanState::Csi, _) => {
                    self.state = ScanState::Text;
                    false
                }
                (ScanState::Osc, _) => {
                    self.add(byte);
                    byte == 0x07
                }
            };
            if finished {
                self.state = ScanState::Text;
                let sequence = std::mem::take(&mut self.sequence);
                if !self.too_long {
                    if start == Some(covered) && is_own(&sequence) {
                        covered = index + 1;
                    }
                    found.push(sequence);
                }
            }
        }
        (found, !input.is_empty() && covered == input.len())
    }

    fn add(&mut self, byte: u8) {
        if self.sequence.len() < MAX_INBOUND {
            self.sequence.push(byte);
        } else {
            self.too_long = true;
        }
    }
}

/// Whether a sequence is the protocol's, whatever revision it's from.
fn is_own(sequence: &[u8]) -> bool {
    (sequence.starts_with(b"\x1b[?508;") && sequence.ends_with(b"y"))
        || (sequence.starts_with(b"\x1b[?2508;") && sequence.ends_with(b"$y"))
        || sequence.starts_with(b"\x1b]508;")
}

/// Reads until the terminal has answered the fence, or until `timeout`.
pub(crate) fn read_answers(tty: &mut impl Read, timeout: Duration) -> Answer {
    let deadline = Instant::now() + timeout;
    let mut input = Vec::new();
    let mut buffer = [0; 1024];
    while !Answer::find(&input).finished && Instant::now() < deadline {
        match tty.read(&mut buffer) {
            Ok(length) => input.extend_from_slice(&buffer[..length]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // What has been read still counts.
            Err(_) => break,
        }
    }
    Answer::find(&input)
}

/// The terminal's answers, among what was read from it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Answer {
    /// Whether the terminal said that it supports the protocol.
    pub(crate) supported: bool,
    /// What the terminal can take, if it said so.
    pub(crate) limits: Option<Capabilities>,
    /// Whether the second question has been answered.
    pub(crate) finished: bool,
    /// Everything that isn't from the terminal.
    pub(crate) rest: Vec<u8>,
}

impl Answer {
    pub(crate) fn find(mut input: &[u8]) -> Self {
        let mut answer = Self::default();
        while let Some(&first) = input.first() {
            // No key sends CSI ?, so it's from the terminal.
            let sequence = input.strip_prefix(b"\x1b[?").and_then(|body| {
                let length = body.iter().position(|b| (0x40..=0x7e).contains(b))?;
                Some((&body[..length], body[length], &body[length + 1..]))
            });
            if let Some((parameters, last, after)) = sequence {
                match last {
                    b'y' if !answer.finished => {
                        answer.supported |= matches!(parameters, b"2508;1$" | b"2508;2$");
                        let length = b"\x1b[?".len() + parameters.len() + 1;
                        if let Some(Event::Capabilities(limits)) = parse(&input[..length]) {
                            answer.limits = Some(limits);
                        }
                    }
                    b'c' => answer.finished = true,
                    _ => {}
                }
                input = after;
            } else {
                answer.rest.push(first);
                input = &input[1..];
            }
        }
        answer
    }
}

/// One of the terminal's messages (§5, §9.3): `CSI ? 508 ; … y`, or an OSC 508
/// text action. `None` for anything else, including kinds from later revisions.
/// A text action has to come in one piece, as every known terminal sends it.
pub(crate) fn parse(sequence: &[u8]) -> Option<Event> {
    if let Some(status) = sequence
        .strip_prefix(b"\x1b[?2508;")
        .and_then(|body| body.strip_suffix(b"$y"))
    {
        return Some(Event::Supported(matches!(status, b"1" | b"2")));
    }
    if let Some(body) = sequence
        .strip_prefix(b"\x1b[?508;")
        .and_then(|body| body.strip_suffix(b"y"))
    {
        let numbers: Vec<u32> = std::str::from_utf8(body)
            .ok()?
            .split(';')
            .map(|number| {
                if number.is_empty() {
                    Some(0)
                } else {
                    number.parse().ok()
                }
            })
            .collect::<Option<_>>()?;
        return match numbers.as_slice() {
            // Never less than every terminal has to take.
            [1, _version, chunk, message, nodes, _flags, rest @ ..] => {
                Some(Event::Capabilities(Capabilities {
                    chunk: Capabilities::MINIMUM
                        .chunk
                        .max((*chunk as usize).saturating_mul(1024)),
                    message: Capabilities::MINIMUM
                        .message
                        .max((*message as usize).saturating_mul(1024)),
                    nodes: Capabilities::MINIMUM.nodes.max(*nodes as usize),
                    key: Key::new(rest),
                }))
            }
            [2] => Some(Event::Demand(false)),
            [2, reason, ..] => Some(Event::Demand(*reason == 1)),
            [3, ..] => Some(Event::Idle),
            [4, high, low, code, rest @ ..] => {
                let action = Action::new("", numeric_action(*code, rest)?);
                let (high, low) = (u16::try_from(*high).ok()?, u16::try_from(*low).ok()?);
                let node = u32::from(high) << 16 | u32::from(low);
                (node != 0).then_some(Event::Action { node, action })
            }
            _ => None,
        };
    }
    // ESC ] 508 ; t=action:node=2:do=set_value ; payload ST
    let body = sequence.strip_prefix(b"\x1b]508;")?;
    let body = body
        .strip_suffix(b"\x1b\\")
        .or_else(|| body.strip_suffix(b"\x07"))?;
    let body = std::str::from_utf8(body).ok()?;
    let (parameters, payload) = body.split_once(';')?;
    let (mut kind, mut node, mut name) = (None, None, None);
    // Whether this is the first chunk and the last, and so all of them (§3.3).
    let (mut first, mut last) = (true, true);
    for parameter in parameters.split(':') {
        // One without a value is skipped, like one with an unknown key.
        match parameter.split_once('=').unwrap_or_default() {
            ("t", value) => kind = Some(value),
            ("node", value) => node = value.parse().ok().filter(|id| *id != 0),
            ("do", value) => name = Some(value),
            ("n", index) => first = index == "0",
            ("m", more) => last = more != "1",
            _ => {}
        }
    }
    if kind != Some("action") || !first || !last {
        return None;
    }
    let payload = STANDARD_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let data: ActionData = serde_json::from_slice(&payload).ok()?;
    let kind = match name? {
        "set_value" => match data.value {
            Some(value) => ActionKind::SetValue(value),
            None => ActionKind::SetNumber(data.num?),
        },
        "set_selection" => ActionKind::SetSelection(Selection {
            anchor: offset(data.anchor?)?,
            focus: offset(data.focus?)?,
        }),
        _ => return None,
    };
    Some(Event::Action {
        node: node?,
        action: Action::new("", kind),
    })
}

/// What goes with an action that isn't just a name.
#[derive(Default, Deserialize)]
#[serde(default)]
struct ActionData {
    value: Option<String>,
    num: Option<f64>,
    anchor: Option<f64>,
    focus: Option<f64>,
}

/// A whole number from 0, however it's written: 2.0 is one, and 1.5 isn't (§8.6).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked
fn offset(number: f64) -> Option<usize> {
    let whole = number.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&number);
    whole.then_some(number as usize)
}

/// The action a numeric code stands for, with the parameters after it (§9.1).
fn numeric_action(code: u32, rest: &[u32]) -> Option<ActionKind> {
    Some(match code {
        1 => ActionKind::Click,
        2 => ActionKind::Focus,
        3 => ActionKind::Expand,
        4 => ActionKind::Collapse,
        5 => ActionKind::Increment,
        6 => ActionKind::Decrement,
        7 => ActionKind::ScrollIntoView,
        8 => ActionKind::ScrollUp,
        9 => ActionKind::ScrollDown,
        10 => ActionKind::ShowContextMenu,
        11 => ActionKind::Dismiss,
        12 => ActionKind::Custom(u16::try_from(*rest.first()?).ok().filter(|id| *id != 0)?),
        _ => return None,
    })
}

/// The start of a sequence, with the session key if there is one (§6.2).
fn start(parameters: &str, key: Option<Key>) -> String {
    match key {
        Some(key) => format!("\x1b]508;{parameters}:k={key}"),
        None => format!("\x1b]508;{parameters}"),
    }
}

/// Says that there's no tree right now (§4).
pub(crate) fn clear(key: Option<Key>) -> String {
    start("t=clear", key) + "\x1b\\"
}

/// A message as escape sequences no longer than the terminal takes (§3.3).
pub(crate) fn sequences(
    parameters: &str,
    payload: &str,
    group: u32,
    limits: &Capabilities,
) -> String {
    const END: &str = "\x1b\\";
    let chunk = limits.chunk;
    let start = start(parameters, limits.key);
    let payload = STANDARD_NO_PAD.encode(payload);
    if start.len() + 1 + payload.len() + END.len() <= chunk {
        return format!("{start};{payload}{END}");
    }
    // The longest parameters there can be leave this much room.
    let room = chunk - start.len() - END.len() - ":i=2147483647:n=4294967295:m=1;".len();
    let mut output = String::new();
    let mut rest = payload.as_str();
    let mut index = 0;
    while !rest.is_empty() {
        // Base64 is ASCII, so it can be cut anywhere.
        let (piece, after) = rest.split_at(room.min(rest.len()));
        let more = if after.is_empty() { "" } else { ":m=1" };
        let indexed = format!(":i={group}:n={index}{more};");
        output.extend([&start, &indexed, piece, END]);
        rest = after;
        index += 1;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_answers_from_typing() {
        let find = |input: &[u8]| {
            let answer = Answer::find(input);
            (answer.supported, answer.finished, answer.rest)
        };
        assert_eq!(
            find(b"ca\x1b[?2508;2$yrg\x1b[?62;22co"),
            (true, true, b"cargo".to_vec())
        );
        assert_eq!(find(b"\x1b[?2508;0$y\x1b[?6c"), (false, true, vec![]));
        assert_eq!(find(b"\x1b[?2508;4$y\x1b[?6c"), (false, true, vec![]));
        assert_eq!(find(b"\x1b[A\x1b[?6c"), (false, true, b"\x1b[A".to_vec()));
        assert_eq!(find(b"\x1b[?6c\x1b[?2508;2$y"), (false, true, vec![]));
        assert!(!find(b"\x1b[?2508;2$y\x1b[?6").1);
    }

    #[test]
    fn drains_until_the_fence_is_answered() {
        let mut input: &[u8] = b"\x1b[?508;4;0;2;1y\x1b[?62;22c";
        assert!(read_answers(&mut input, Duration::from_millis(50)).finished);
        let mut input: &[u8] = b"\x1b[?508;4;0;2;1y";
        assert!(!read_answers(&mut input, Duration::from_millis(50)).finished);
    }

    #[test]
    fn hears_the_terminal() {
        let action = |node, kind| {
            let action = Action::new("", kind);
            Some(format!("{:?}", Event::Action { node, action }))
        };
        let heard = |sequence: &[u8]| parse(sequence).map(|event| format!("{event:?}"));
        assert_eq!(
            heard(b"\x1b[?508;1;1;4;1024;10000;7y"),
            Some(format!(
                "{:?}",
                Event::Capabilities(Capabilities {
                    chunk: 4096,
                    message: 1024 * 1024,
                    nodes: 10000,
                    key: None
                })
            ))
        );
        assert_eq!(heard(b"\x1b[?508;2y"), Some("Demand(false)".into()));
        assert_eq!(heard(b"\x1b[?508;2;1y"), Some("Demand(true)".into()));
        assert_eq!(heard(b"\x1b[?508;3y"), Some("Idle".into()));
        assert_eq!(heard(b"\x1b[?508;4;0;6;1y"), action(6, ActionKind::Click));
        assert_eq!(
            heard(b"\x1b[?508;4;1;2;12;3y"),
            action(65538, ActionKind::Custom(3))
        );
        assert_eq!(
            heard(b"\x1b]508;t=action:node=2:do=set_value;eyJ2YWx1ZSI6ImNhcmdvIHQifQ\x1b\\"),
            action(2, ActionKind::SetValue("cargo t".into()))
        );
        // Later kinds, unknown codes, other sequences and chunks are left alone.
        assert_eq!(heard(b"\x1b[?508;9y"), None);
        assert_eq!(heard(b"\x1b[?508;4;0;6;99y"), None);
        assert_eq!(heard(b"\x1b[?2026;1$y"), None);
        assert_eq!(
            heard(b"\x1b]508;t=action:node=2:do=set_value:i=1:n=0:m=1;eyJ9\x1b\\"),
            None
        );
    }

    #[test]
    fn finds_the_terminals_messages_in_input_split_anywhere() {
        let input = b"j\x1b[A\x1b[?508;2y\x1b[<0;3;4M\x1b]508;t=action:node=1:do=click;\x1b\\k\x1b[?5\x1b[?508;3y";
        for size in [1, 5, input.len()] {
            let mut scanner = Scanner::default();
            let mut found = Vec::new();
            for piece in input.chunks(size) {
                let (sequences, own) = scanner.scan(piece);
                assert!(!own);
                found.extend(sequences.into_iter().filter(|sequence| is_own(sequence)));
            }
            assert_eq!(
                found,
                [
                    &b"\x1b[?508;2y"[..],
                    b"\x1b]508;t=action:node=1:do=click;\x1b\\",
                    b"\x1b[?508;3y"
                ]
            );
        }
    }

    #[test]
    fn tells_whether_input_was_only_the_protocols() {
        for (input, expected) in [
            (&b"\x1b[?508;2y"[..], true),
            (b"\x1b[?508;2y\x1b[?508;3y", true),
            (b"\x1b[?2508;2$y", true),
            (b"\x1b[?508;9y", true),
            (b"\x1b]508;t=x;\x1b\\", true),
            (b"", false),
            (b"j", false),
            (b"j\x1b[?508;2y", false),
            (b"\x1b[?508;2yj", false),
            (b"\x1b[?508;2y\x1b", false),
            (b"\x1b[?508;2yj\x1b[?508;2y", false),
            (b"\x1b\x1b[?508;2y", false),
            (b"\x1b[?62;c", false),
            (b"\x1b[?2026;2$y", false),
            (b"\x1b]11;rgb:0/0/0\x07", false),
            (b"\x1b]508;t=x;\x1b[?62;c", false),
        ] {
            let mut scanner = Scanner::default();
            // One that was cut short doesn't get in the way.
            scanner.scan(b"\x1b[?5");
            let own = scanner.scan(input).1;
            assert_eq!(own, expected, "{}", input.escape_ascii());
        }
    }

    #[test]
    fn cuts_long_updates_up() {
        let payload = "x".repeat(10_000);
        let output = sequences("t=update:f=1", &payload, 7, &Capabilities::MINIMUM);
        let chunks: Vec<&str> = output.split_inclusive("\x1b\\").collect();
        assert_eq!(chunks.len(), 4);
        let mut joined = String::new();
        for (index, chunk) in chunks.iter().enumerate() {
            assert!(chunk.len() <= 4096);
            let more = if index == 3 { "" } else { ":m=1" };
            let start = format!("\x1b]508;t=update:f=1:i=7:n={index}{more};");
            let chunk = chunk.strip_prefix(&start).unwrap();
            joined += chunk.strip_suffix("\x1b\\").unwrap();
        }
        assert_eq!(
            STANDARD_NO_PAD.decode(joined).unwrap(),
            payload.into_bytes()
        );
    }
}
