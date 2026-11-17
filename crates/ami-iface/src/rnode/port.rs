//! Opening a serial port for an RNode (decision register D57): raw, at
//! 115,200 baud, with reads that return after [`READ_TIMEOUT`] when nothing
//! arrives, as [`super::drive`] needs. Unix only, through `nix`'s termios,
//! so Ami needs no unsafe code.

use core::time::Duration;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::libc;
use nix::sys::termios::{self, BaudRate, ControlFlags, FlushArg, InputFlags, SetArg, Termios};

/// How long a read waits for the first byte.
pub const READ_TIMEOUT: Duration = Duration::from_millis(100);

/// [`READ_TIMEOUT`] in the tenths of a second termios counts.
const READ_TIMEOUT_TENTHS: u8 = 1;

/// Opens the serial port at `path` for an RNode: raw (no echo, no line
/// editing, no signals, no flow control, every byte passed unchanged), at
/// 115,200 baud and 8N1, with reads that wait at most [`READ_TIMEOUT`].
/// Opening doesn't wait for a carrier, and the port doesn't become the
/// process's controlling terminal. Anything already buffered is discarded.
///
/// # Errors
///
/// Whatever opening or configuring the port returns.
pub fn open_port(path: &Path) -> io::Result<File> {
    // Non-blocking only while opening, so a port without a carrier opens.
    let port = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags((OFlag::O_NOCTTY | OFlag::O_NONBLOCK).bits())
        .open(path)?;
    let mut settings = termios::tcgetattr(&port)?;
    set_raw(&mut settings)?;
    termios::tcsetattr(&port, SetArg::TCSANOW, &settings)?;
    fcntl(&port, FcntlArg::F_SETFL(OFlag::empty()))?;
    termios::tcflush(&port, FlushArg::TCIOFLUSH)?;
    Ok(port)
}

/// Raw 8N1 at 115,200 baud with timed reads. `cfmakeraw` leaves hardware
/// and some software flow control as they were, so those are cleared too.
fn set_raw(settings: &mut Termios) -> io::Result<()> {
    termios::cfmakeraw(settings);
    // *Hardware:* a pty ignores the speed, so a real RNode must confirm it.
    termios::cfsetspeed(settings, BaudRate::B115200)?;
    settings
        .control_flags
        .remove(ControlFlags::CRTSCTS | ControlFlags::CSTOPB);
    settings.control_flags.insert(ControlFlags::CLOCAL);
    settings.control_flags.insert(ControlFlags::CREAD);
    settings
        .input_flags
        .remove(InputFlags::IXOFF | InputFlags::IXANY);
    // Return as soon as one byte arrives, or after the timeout with none.
    for (index, value) in [(libc::VMIN, 0), (libc::VTIME, READ_TIMEOUT_TENTHS)] {
        let slot = settings
            .control_chars
            .get_mut(index)
            .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
        *slot = value;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use super::{READ_TIMEOUT, READ_TIMEOUT_TENTHS};

    #[test]
    fn the_termios_timeout_is_the_read_timeout() {
        let tenths = Duration::from_millis(100);
        assert_eq!(tenths * u32::from(READ_TIMEOUT_TENTHS), READ_TIMEOUT);
    }
}
