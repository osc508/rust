//! The in-band transport (§3): escape sequences on the terminal itself.
//!
//! A program whose framework passes on the sequences it doesn't know hands them
//! to `Client::hear`, the answer to the support query among them (see
//! [`Terminal::ask`]). For others, [`probe`] reads that answer from the tty
//! before the framework starts reading, and after that this only writes, until the session ends and the terminal's last messages are
//! read and dropped (§6.6).

use crate::{ActionData, ActionName, Capabilities, Event};
use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use rustix::termios::{OptionalActions, SpecialCodeIndex, tcgetattr, tcsetattr};
use std::{
    fs::File,
    io::{self, Read, Write},
    time::{Duration, Instant},
};

/// Asks whether the terminal supports the protocol, then asks something every
/// terminal answers, so that no answer to the first means no (§6.1).
const QUERY: &[u8] = b"\x1b[?2508$p\x1b[c";
/// Asks whether the terminal supports the protocol, for a program that hears
/// the answer whenever it comes.
const ASK: &[u8] = b"\x1b[?2508$p";
/// Starts a session. Actions can't be heard, so they aren't asked for.
const ENABLE: &[u8] = b"\x1b[?2508h";
/// Asks for numeric and text actions, after [`ENABLE`] (§6.2).
const ACTIONS: &[u8] = b"\x1b[?2509h\x1b[?2510h";
/// Ends a session.
const DISABLE: &[u8] = b"\x1b[?2508l";
/// Asked after ending a session, so that the program knows when the terminal
/// has stopped sending (§6.6).
const FENCE: &[u8] = b"\x1b[c";
/// How long to wait for the terminal to answer the fence (§6.6).
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
/// The largest escape sequence every terminal accepts (§13).
const CHUNK: usize = 4096;
/// How long to wait for a terminal that answers neither question.
const TIMEOUT: Duration = Duration::from_millis(500);

/// Whether a terminal supports the protocol.
#[derive(Debug, PartialEq, Eq)]
enum Support {
    /// It has yet to answer [`ASK`].
    Asked,
    /// It said so.
    Yes,
    /// It said that it doesn't, or the program stopped waiting.
    No,
}

/// A terminal that takes trees in-band.
#[derive(Debug)]
pub struct Terminal<W = File> {
    /// The tty.
    out: W,
    /// Whether the terminal supports the protocol, as far as it has said.
    support: Support,
    /// Whether the session has started.
    enabled: bool,
    /// The last chunked message's group (§3.3).
    group: u32,
    /// Whether the program passes what the terminal sends to `Client::hear`.
    listening: bool,
}

/// What asking the terminal found out.
#[derive(Debug, Default)]
pub struct Probe {
    /// The terminal, if it supports the protocol.
    pub terminal: Option<Terminal>,
    /// Anything else that was read. It was typed before the program started,
    /// so it belongs to the program.
    pub unread: Vec<u8>,
}

/// Asks the terminal whether it supports the protocol. Call this before
/// anything else reads the terminal's input.
#[must_use]
pub fn probe() -> Probe {
    ask().unwrap_or_default()
}

fn ask() -> io::Result<Probe> {
    let tty = File::options().read(true).write(true).open("/dev/tty")?;
    let mut reader = tty.try_clone()?;
    let mut input = Vec::new();
    let read = raw(&tty, || read_answer(&mut reader, &mut input))?;
    let answer = Answer::find(&input);
    read?;
    Ok(Probe {
        terminal: answer.supported.then(|| Terminal::new(tty)),
        unread: answer.rest,
    })
}

/// Runs `read` with the tty raw, so that the terminal's answers aren't echoed
/// and reads return within a tenth of a second whether or not there's input.
fn raw<T>(tty: &File, read: impl FnOnce() -> T) -> io::Result<T> {
    let original = tcgetattr(tty)?;
    let mut raw = original.clone();
    raw.make_raw();
    raw.special_codes[SpecialCodeIndex::VMIN] = 0;
    raw.special_codes[SpecialCodeIndex::VTIME] = 1;
    tcsetattr(tty, OptionalActions::Now, &raw)?;
    let result = read();
    tcsetattr(tty, OptionalActions::Now, &original)?;
    Ok(result)
}

/// Asks the questions, and reads until the second has been answered.
fn read_answer(tty: &mut File, input: &mut Vec<u8>) -> io::Result<()> {
    tty.write_all(QUERY)?;
    let deadline = Instant::now() + TIMEOUT;
    let mut buffer = [0; 1024];
    while !Answer::find(input).finished && Instant::now() < deadline {
        match tty.read(&mut buffer) {
            Ok(length) => input.extend_from_slice(&buffer[..length]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // What has been read still belongs to the program.
            Err(_) => break,
        }
    }
    Ok(())
}

/// The terminal's answers, among what was read from it.
#[derive(Debug, Default, PartialEq, Eq)]
struct Answer {
    /// Whether the terminal said that it supports the protocol.
    supported: bool,
    /// Whether the second question has been answered.
    finished: bool,
    /// Everything that isn't from the terminal.
    rest: Vec<u8>,
}

impl Answer {
    fn find(mut input: &[u8]) -> Self {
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

impl<W: Write> Terminal<W> {
    pub(crate) fn new(out: W) -> Self {
        Self {
            out,
            support: Support::Yes,
            enabled: false,
            group: 0,
            listening: false,
        }
    }

    /// Says that the program passes every sequence its framework reads from
    /// the terminal to `Client::hear`, as crossterm's `Event::Sequence` allows.
    /// The session then asks for actions (modes 2509 and 2510), answers
    /// `demand` and sends changes instead of whole trees (§6.3), rather than
    /// working like a program that can't hear the terminal (§6.3a).
    #[must_use]
    pub fn listen(mut self) -> Self {
        self.listening = true;
        self
    }

    /// Asks whether the terminal supports the protocol, for `Client::hear` to
    /// take the answer.
    pub(crate) fn asking(out: W) -> Self {
        let mut terminal = Self {
            support: Support::Asked,
            ..Self::new(out).listen()
        };
        terminal.write(ASK);
        terminal
    }

    /// Takes the answer to [`ASK`], if it was asked.
    pub(crate) fn answered(&mut self, supported: bool) {
        if self.support == Support::Asked {
            self.support = if supported { Support::Yes } else { Support::No };
        }
    }

    /// Whether the terminal has said that it supports the protocol.
    pub(crate) fn supported(&self) -> bool {
        self.support == Support::Yes
    }

    /// Whether the program passes on what the terminal sends.
    pub(crate) fn listening(&self) -> bool {
        self.listening
    }

    /// Whether the session has started.
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    /// Sends an update, starting the session if it's the first. It doesn't
    /// start sooner because it belongs to the screen it starts on (§6.5), which
    /// the program may not have switched to when it asks for support. Returns
    /// whether the terminal could be written to.
    pub(crate) fn update(&mut self, payload: &str, full: bool) -> bool {
        let mut output = Vec::new();
        if !self.enabled {
            output.extend_from_slice(ENABLE);
            if self.listening {
                output.extend_from_slice(ACTIONS);
            }
            self.enabled = true;
        }
        self.group = (self.group + 1) & 0x7fff_ffff;
        output.extend_from_slice(sequences(payload, self.group, full).as_bytes());
        self.write(&output)
    }

    /// Sends an announcement, if the session has started (§4).
    pub(crate) fn announce(&mut self, payload: &str) {
        if self.enabled {
            let payload = STANDARD_NO_PAD.encode(payload);
            self.write(format!("\x1b]508;t=announce;{payload}\x1b\\").as_bytes());
        }
    }

    /// Ends the session without waiting for the terminal to stop sending.
    #[cfg(test)]
    pub(crate) fn disable(&mut self) {
        if self.enabled {
            self.enabled = false;
            self.write(DISABLE);
        }
    }

    fn write(&mut self, output: &[u8]) -> bool {
        self.out
            .write_all(output)
            .and_then(|()| self.out.flush())
            .is_ok()
    }
}

impl Terminal<File> {
    /// Asks the terminal whether it supports the protocol, without waiting for
    /// the answer. The program has to pass every sequence its framework reads
    /// from the terminal to `Client::hear`, which takes the answer and starts
    /// the session. Call this once the terminal is in raw mode, or else the
    /// answer shows up on the screen. `None` without a terminal.
    #[must_use]
    pub fn ask() -> Option<Self> {
        let tty = File::options().read(true).write(true).open("/dev/tty");
        tty.ok().map(Self::asking)
    }

    /// Ends the session, then reads what the terminal sent until it answers a
    /// fence, so that nothing it sent for the session reaches whatever reads
    /// the tty next (§6.6). Gives up after [`DRAIN_TIMEOUT`].
    pub(crate) fn drain(&mut self) {
        // An answer that hasn't come yet mustn't reach the next reader either.
        if !self.enabled && self.support != Support::Asked {
            return;
        }
        self.enabled = false;
        self.answered(false);
        let Ok(tty) = self.out.try_clone() else {
            self.write(DISABLE);
            return;
        };
        let drained = raw(&tty, || {
            let mut output = DISABLE.to_vec();
            output.extend_from_slice(FENCE);
            if self.write(&output) {
                read_until_fenced(&mut self.out, DRAIN_TIMEOUT);
            }
        });
        // Not a tty, so there's nothing to read.
        if drained.is_err() {
            self.write(DISABLE);
        }
    }
}

/// Reads until the terminal has answered the fence, or until `timeout`.
/// Everything read is dropped: it was sent for the session that has ended.
fn read_until_fenced(tty: &mut impl Read, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut input = Vec::new();
    let mut buffer = [0; 1024];
    while Instant::now() < deadline {
        match tty.read(&mut buffer) {
            Ok(length) => input.extend_from_slice(&buffer[..length]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
        if Answer::find(&input).finished {
            return true;
        }
    }
    false
}

/// One of the terminal's messages (§5, §9.3), as the program's framework read
/// it: `CSI ? 508 ; … y`, or an OSC 508 text action. `None` for anything else,
/// including kinds from later revisions and chunked text actions, which this
/// doesn't put together yet.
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
            [1, _version, _chunk, message, nodes, ..] => Some(Event::Capabilities(Capabilities {
                message: Capabilities::MINIMUM
                    .message
                    .max((*message as usize).saturating_mul(1024)),
                nodes: Capabilities::MINIMUM.nodes.max(*nodes as usize),
            })),
            [2] => Some(Event::Demand(false)),
            [2, reason, ..] => Some(Event::Demand(*reason == 1)),
            [3, ..] => Some(Event::Idle),
            [4, high, low, code, rest @ ..] => {
                let name = numeric_action(*code)?;
                let id = match name {
                    ActionName::Custom => Some(u16::try_from(*rest.first()?).ok()?),
                    _ => None,
                };
                Some(Event::Action {
                    node: high.checked_mul(65536)?.checked_add(*low)?,
                    name,
                    data: ActionData {
                        id,
                        ..ActionData::default()
                    },
                })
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
    let (mut kind, mut node, mut name, mut chunked) = (None, None, None, false);
    for parameter in parameters.split(':') {
        match parameter.split_once('=')? {
            ("t", value) => kind = Some(value),
            ("node", value) => node = value.parse().ok(),
            ("do", value) => name = serde_json::from_value(value.into()).ok(),
            ("i" | "n" | "m", _) => chunked = true,
            _ => {}
        }
    }
    if kind != Some("action") || chunked {
        return None;
    }
    let payload = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    Some(Event::Action {
        node: node?,
        name: name?,
        data: serde_json::from_slice(&payload).ok()?,
    })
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

/// An update as escape sequences no longer than [`CHUNK`].
fn sequences(payload: &str, group: u32, full: bool) -> String {
    const END: &str = "\x1b\\";
    let start = if full {
        "\x1b]508;t=update:f=1"
    } else {
        "\x1b]508;t=update"
    };
    let payload = STANDARD_NO_PAD.encode(payload);
    if start.len() + 1 + payload.len() + END.len() <= CHUNK {
        return format!("{start};{payload}{END}");
    }
    // The longest parameters there can be leave this much room.
    let room = CHUNK - start.len() - END.len() - ":i=2147483647:n=4294967295:m=1;".len();
    let mut output = String::new();
    let mut rest = payload.as_str();
    let mut index = 0;
    while !rest.is_empty() {
        // Base64 is ASCII, so it can be cut anywhere.
        let (chunk, after) = rest.split_at(room.min(rest.len()));
        let more = if after.is_empty() { "" } else { ":m=1" };
        let parameters = format!(":i={group}:n={index}{more};");
        output.extend([start, &parameters, chunk, END]);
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
        assert!(read_until_fenced(&mut input, Duration::from_millis(50)));
        let mut input: &[u8] = b"\x1b[?508;4;0;2;1y";
        assert!(!read_until_fenced(&mut input, Duration::from_millis(50)));
    }

    #[test]
    fn writes_short_updates_whole() {
        let mut terminal = Terminal::new(Vec::new());
        assert!(terminal.update("{}", true));
        assert!(terminal.update("{}", true));
        terminal.disable();
        terminal.disable();
        assert_eq!(
            terminal.out,
            b"\x1b[?2508h\x1b]508;t=update:f=1;e30\x1b\\\x1b]508;t=update:f=1;e30\x1b\\\x1b[?2508l"
        );
    }

    #[test]
    fn asks_for_actions_and_sends_changes_when_listening() {
        let mut terminal = Terminal::new(Vec::new()).listen();
        assert!(terminal.update("{}", true));
        assert!(terminal.update("{}", false));
        assert_eq!(
            terminal.out,
            b"\x1b[?2508h\x1b[?2509h\x1b[?2510h\x1b]508;t=update:f=1;e30\x1b\\\x1b]508;t=update;e30\x1b\\"
        );
    }

    #[test]
    fn hears_the_terminal() {
        let action = |node, name, id, value: Option<&str>| {
            Some(format!(
                "{:?}",
                Event::Action {
                    node,
                    name,
                    data: ActionData {
                        id,
                        value: value.map(Into::into),
                        ..ActionData::default()
                    },
                }
            ))
        };
        let heard = |sequence: &[u8]| parse(sequence).map(|event| format!("{event:?}"));
        assert_eq!(
            heard(b"\x1b[?508;1;1;4;1024;10000;7y"),
            Some(format!(
                "{:?}",
                Event::Capabilities(Capabilities {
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

    #[test]
    fn cuts_long_updates_up() {
        let payload = "x".repeat(10_000);
        let output = sequences(&payload, 7, true);
        let chunks: Vec<&str> = output.split_inclusive("\x1b\\").collect();
        assert_eq!(chunks.len(), 4);
        let mut joined = String::new();
        for (index, chunk) in chunks.iter().enumerate() {
            assert!(chunk.len() <= CHUNK);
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
