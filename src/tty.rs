//! The terminal the program is running in, apart from its framework's own input
//! and output.

#[cfg(unix)]
pub(crate) use unix::{Tty, open, raw};
#[cfg(not(any(unix, windows)))]
pub(crate) use unsupported::{Tty, open, raw};
#[cfg(windows)]
pub(crate) use windows::{Tty, open, raw};

#[cfg(all(test, unix))]
pub(crate) use unix::fake;
#[cfg(all(test, not(any(unix, windows))))]
pub(crate) use unsupported::fake;
#[cfg(all(test, windows))]
pub(crate) use windows::fake;

#[cfg(unix)]
mod unix {
    use rustix::termios::{OptionalActions, SpecialCodeIndex, tcgetattr, tcsetattr};
    use std::{fs::File, io};

    pub(crate) type Tty = File;

    /// A file standing in for the terminal in tests.
    #[cfg(test)]
    pub(crate) fn fake(file: File) -> Tty {
        file
    }

    /// Opens the terminal for reading and writing.
    pub(crate) fn open() -> io::Result<File> {
        File::options().read(true).write(true).open("/dev/tty")
    }

    /// Runs `read` with the tty raw, so that the terminal's answers aren't echoed
    /// and reads return within a tenth of a second whether or not there's input.
    pub(crate) fn raw<T>(tty: &File, read: impl FnOnce() -> T) -> io::Result<T> {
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
}

#[cfg(windows)]
mod windows {
    use crossterm_winapi::{Console, Handle, InputRecord};
    use std::{
        fs::File,
        io::{self, IsTerminal, Read, Write},
        thread,
        time::{Duration, Instant},
    };

    /// How long a read waits for input, as on Unix.
    const READ_TIMEOUT: Duration = Duration::from_millis(100);
    const POLL_INTERVAL: Duration = Duration::from_millis(5);

    /// The console. Its input and output are separate files here.
    #[derive(Debug)]
    pub(crate) struct Tty(File);

    /// Opens the console for writing. Everything written is ASCII, so the
    /// console's code page doesn't matter.
    pub(crate) fn open() -> io::Result<Tty> {
        Handle::current_in_handle()?; // fails without a console
        Ok(Tty(File::options()
            .read(true)
            .write(true)
            .open("CONOUT$")?))
    }

    /// Runs `read`. Input is read as records, which are neither echoed nor held
    /// back until the end of a line, so there's no mode to change.
    pub(crate) fn raw<T>(tty: &Tty, read: impl FnOnce() -> T) -> io::Result<T> {
        if !tty.0.is_terminal() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(read())
    }

    impl Tty {
        pub(crate) fn try_clone(&self) -> io::Result<Self> {
            self.0.try_clone().map(Self)
        }
    }

    /// A file standing in for the terminal in tests.
    #[cfg(test)]
    pub(crate) fn fake(file: File) -> Tty {
        Tty(file)
    }

    impl Write for Tty {
        fn write(&mut self, output: &[u8]) -> io::Result<usize> {
            self.0.write(output)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    impl Read for Tty {
        /// Reads the characters that have arrived. The terminal's messages come
        /// as key presses, one for each character.
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let console = Console::from(Handle::current_in_handle()?);
            let deadline = Instant::now() + READ_TIMEOUT;
            let mut length = 0;
            loop {
                // A character takes up to three bytes. Half a surrogate pair is
                // lost, but the terminal's messages are ASCII.
                while buffer.len() - length >= 3 && console.number_of_console_input_events()? > 0 {
                    let InputRecord::KeyEvent(key) = console.read_single_input_event()? else {
                        continue;
                    };
                    if key.key_down
                        && key.u_char != 0
                        && let Some(c) = char::from_u32(key.u_char.into())
                    {
                        length += c.encode_utf8(&mut buffer[length..]).len();
                    }
                }
                if length > 0 || Instant::now() >= deadline {
                    return Ok(length);
                }
                thread::sleep(POLL_INTERVAL);
            }
        }
    }
}

/// Other systems have no terminal as far as this library knows, so programs for
/// several systems can use it without leaving it out of some builds.
#[cfg(not(any(unix, windows)))]
mod unsupported {
    use std::{fs::File, io};

    pub(crate) type Tty = File;

    /// A file standing in for the terminal in tests.
    #[cfg(test)]
    pub(crate) fn fake(file: File) -> Tty {
        file
    }

    pub(crate) fn open() -> io::Result<File> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn raw<T>(_tty: &File, _read: impl FnOnce() -> T) -> io::Result<T> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
