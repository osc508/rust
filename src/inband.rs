//! The in-band transport (§3): escape sequences on the terminal itself.
//!
//! The terminal's answer to the support query is read from the tty before the
//! program's framework starts reading. After that this only writes, because
//! crossterm has no way to pass on what the terminal sends, until the session
//! ends and the terminal's last messages are read and dropped (§6.6).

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
/// Starts a session. Actions can't be heard, so they aren't asked for.
const ENABLE: &[u8] = b"\x1b[?2508h";
/// Ends a session.
const DISABLE: &[u8] = b"\x1b[?2508l";
/// Asked after ending a session, so that the program knows when the terminal
/// has stopped sending (§6.6).
const FENCE: &[u8] = b"\x1b[c";
/// How long to wait for the terminal to answer the fence (§6.6).
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
/// The largest escape sequence every terminal accepts (§14).
const CHUNK: usize = 4096;
/// How long to wait for a terminal that answers neither question.
const TIMEOUT: Duration = Duration::from_millis(500);

/// A terminal that takes trees in-band.
#[derive(Debug)]
pub struct Terminal<W = File> {
    /// The tty.
    out: W,
    /// Whether the session has started.
    enabled: bool,
    /// The last chunked message's group (§3.3).
    group: u32,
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
            enabled: false,
            group: 0,
        }
    }

    /// Sends a full update, starting the session if it's the first. It doesn't
    /// start sooner because it belongs to the screen it starts on (§6.5), which
    /// the program may not have switched to when it asks for support. Returns
    /// whether the terminal could be written to.
    pub(crate) fn update(&mut self, payload: &str) -> bool {
        let mut output = Vec::new();
        if !self.enabled {
            output.extend_from_slice(ENABLE);
            self.enabled = true;
        }
        self.group = (self.group + 1) & 0x7fff_ffff;
        output.extend_from_slice(sequences(payload, self.group).as_bytes());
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
    /// Ends the session, then reads what the terminal sent until it answers a
    /// fence, so that nothing it sent for the session reaches whatever reads
    /// the tty next (§6.6). Gives up after [`DRAIN_TIMEOUT`].
    pub(crate) fn drain(&mut self) {
        if !self.enabled {
            return;
        }
        self.enabled = false;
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

/// A full update as escape sequences no longer than [`CHUNK`].
fn sequences(payload: &str, group: u32) -> String {
    const START: &str = "\x1b]508;t=update:f=1";
    const END: &str = "\x1b\\";
    let payload = STANDARD_NO_PAD.encode(payload);
    if START.len() + 1 + payload.len() + END.len() <= CHUNK {
        return format!("{START};{payload}{END}");
    }
    // The longest parameters there can be leave this much room.
    let room = CHUNK - START.len() - END.len() - ":i=2147483647:n=4294967295:m=1;".len();
    let mut output = String::new();
    let mut rest = payload.as_str();
    let mut index = 0;
    while !rest.is_empty() {
        // Base64 is ASCII, so it can be cut anywhere.
        let (chunk, after) = rest.split_at(room.min(rest.len()));
        let more = if after.is_empty() { "" } else { ":m=1" };
        let parameters = format!(":i={group}:n={index}{more};");
        output.extend([START, &parameters, chunk, END]);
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
        assert!(terminal.update("{}"));
        assert!(terminal.update("{}"));
        terminal.disable();
        terminal.disable();
        assert_eq!(
            terminal.out,
            b"\x1b[?2508h\x1b]508;t=update:f=1;e30\x1b\\\x1b]508;t=update:f=1;e30\x1b\\\x1b[?2508l"
        );
    }

    #[test]
    fn cuts_long_updates_up() {
        let payload = "x".repeat(10_000);
        let output = sequences(&payload, 7);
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
