//! The terminal the program is running in, apart from its framework's own input
//! and output.

#[cfg(unix)]
pub(crate) use unix::{open, raw};
#[cfg(not(unix))]
pub(crate) use unsupported::{open, raw};

#[cfg(unix)]
mod unix {
    use rustix::termios::{OptionalActions, SpecialCodeIndex, tcgetattr, tcsetattr};
    use std::{fs::File, io};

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

/// Other systems have no terminal as far as this library knows, so programs for
/// several systems can use it without leaving it out of some builds.
#[cfg(not(unix))]
mod unsupported {
    use std::{fs::File, io};

    pub(crate) fn open() -> io::Result<File> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn raw<T>(_tty: &File, _read: impl FnOnce() -> T) -> io::Result<T> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
