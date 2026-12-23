//! The protocol on the wire (§3): escape sequences on the terminal itself.

use crate::{
    client::Action,
    element::{ActionName, Selection},
};
use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use serde::Deserialize;
use std::{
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
/// Says that there's no tree right now (§4).
pub(crate) const CLEAR: &[u8] = b"\x1b]508;t=clear\x1b\\";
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
}

impl Capabilities {
    /// What every terminal has to accept (§13).
    pub(crate) const MINIMUM: Self = Self {
        chunk: 4 * 1024,
        message: 256 * 1024,
        nodes: 2000,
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
            [1, _version, chunk, message, nodes, _flags, ..] => {
                Some(Event::Capabilities(Capabilities {
                    chunk: Capabilities::MINIMUM
                        .chunk
                        .max((*chunk as usize).saturating_mul(1024)),
                    message: Capabilities::MINIMUM
                        .message
                        .max((*message as usize).saturating_mul(1024)),
                    nodes: Capabilities::MINIMUM.nodes.max(*nodes as usize),
                }))
            }
            [2] => Some(Event::Demand(false)),
            [2, reason, ..] => Some(Event::Demand(*reason == 1)),
            [3, ..] => Some(Event::Idle),
            [4, high, low, code, rest @ ..] => {
                let mut action = Action::new("", numeric_action(*code)?);
                if action.name == ActionName::Custom {
                    let id = u16::try_from(*rest.first()?).ok().filter(|id| *id != 0)?;
                    action.custom_id = Some(id);
                }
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
            ("do", value) => name = serde_json::from_value(value.into()).ok(),
            ("n", index) => first = index == "0",
            ("m", more) => last = more != "1",
            _ => {}
        }
    }
    if kind != Some("action") || !first || !last {
        return None;
    }
    let payload = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let data: ActionData = serde_json::from_slice(&payload).ok()?;
    let mut action = Action::new("", name?);
    match action.name {
        ActionName::SetValue if data.value.is_some() => action.value = data.value,
        ActionName::SetValue => action.num = Some(data.num?),
        ActionName::SetSelection => {
            action.selection = Some(Selection {
                anchor: offset(data.anchor?)?,
                focus: offset(data.focus?)?,
            });
        }
        _ => return None,
    }
    Some(Event::Action {
        node: node?,
        action,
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

/// The action a numeric code stands for (§9.1).
fn numeric_action(code: u32) -> Option<ActionName> {
    Some(match code {
        1 => ActionName::Click,
        2 => ActionName::Focus,
        3 => ActionName::Expand,
        4 => ActionName::Collapse,
        5 => ActionName::Increment,
        6 => ActionName::Decrement,
        7 => ActionName::ScrollIntoView,
        8 => ActionName::ScrollUp,
        9 => ActionName::ScrollDown,
        10 => ActionName::ShowContextMenu,
        11 => ActionName::Dismiss,
        12 => ActionName::Custom,
        _ => return None,
    })
}

/// A message as escape sequences no longer than `chunk` (§3.3).
pub(crate) fn sequences(parameters: &str, payload: &str, group: u32, chunk: usize) -> String {
    const END: &str = "\x1b\\";
    let start = format!("\x1b]508;{parameters}");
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
        let action = |node, name, id, value: Option<&str>| {
            let mut action = Action::new("", name);
            action.custom_id = id;
            action.value = value.map(Into::into);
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
                    nodes: 10000
                })
            ))
        );
        assert_eq!(heard(b"\x1b[?508;2y"), Some("Demand(false)".into()));
        assert_eq!(heard(b"\x1b[?508;2;1y"), Some("Demand(true)".into()));
        assert_eq!(heard(b"\x1b[?508;3y"), Some("Idle".into()));
        assert_eq!(
            heard(b"\x1b[?508;4;0;6;1y"),
            action(6, ActionName::Click, None, None)
        );
        assert_eq!(
            heard(b"\x1b[?508;4;1;2;12;3y"),
            action(65538, ActionName::Custom, Some(3), None)
        );
        assert_eq!(
            heard(b"\x1b]508;t=action:node=2:do=set_value;eyJ2YWx1ZSI6ImNhcmdvIHQifQ\x1b\\"),
            action(2, ActionName::SetValue, None, Some("cargo t"))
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

    /// The spec's shared examples of what a terminal sends. The file is a copy
    /// of <https://github.com/osc508/spec/blob/main/tests/replies.json>.
    #[test]
    fn follows_the_shared_examples() {
        use serde_json::{Value, json};
        let examples: Vec<Value> =
            serde_json::from_str(include_str!("../tests/replies.json")).unwrap();
        let mut wrong = Vec::new();
        for example in &examples {
            let lines = example["node"]["multiline"] == true;
            let mut scanner = Scanner::default();
            let mut found = Vec::new();
            for read in example["reads"].as_array().unwrap() {
                let (sequences, _) = scanner.scan(read.as_str().unwrap().as_bytes());
                found.extend(sequences.iter().filter_map(|sequence| parse(sequence)));
            }
            let found: Vec<Value> = found
                .into_iter()
                .map(|event| match event {
                    Event::Supported(supported) => json!({"supported": supported}),
                    Event::Capabilities(limits) => json!({
                        "kind": "capabilities",
                        "chunk": limits.chunk,
                        "message": limits.message,
                        "nodes": limits.nodes,
                    }),
                    Event::Demand(resync) => json!({"kind": "demand", "reason": u8::from(resync)}),
                    Event::Idle => json!({"kind": "idle"}),
                    Event::Action { node, action } => {
                        let mut found =
                            json!({"kind": "action", "node": node, "action": action.name});
                        if let Some(id) = action.custom_id {
                            found["custom_id"] = id.into();
                        }
                        if let Some(value) = action.value {
                            found["value"] = crate::tree::typed(&value, lines).into();
                        }
                        if let Some(num) = action.num {
                            found["num"] = num.into();
                        }
                        if let Some(selection) = action.selection {
                            found["anchor"] = selection.anchor.into();
                            found["focus"] = selection.focus.into();
                        }
                        found
                    }
                })
                .collect();
            // Every number as a float, so that 42 and 42.0 are the same.
            let same = |value: &Value| {
                let mut value = value.clone();
                for message in value.as_array_mut().unwrap() {
                    for field in message.as_object_mut().unwrap().values_mut() {
                        if let Some(number) = field.as_f64() {
                            *field = number.into();
                        }
                    }
                }
                value
            };
            let found = Value::from(found);
            if same(&found) != same(&example["expect"]) {
                wrong.push(format!("{}: {found}", example["name"]));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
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
        let output = sequences("t=update:f=1", &payload, 7, 4096);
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
