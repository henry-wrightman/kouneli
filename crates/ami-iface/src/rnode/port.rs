//! Opening a serial port for an RNode (decision register D57): raw, at
//! 115,200 baud, with reads that return after [`READ_TIMEOUT`] when nothing
//! arrives, as [`super::drive`] needs. Unix only, through `nix`'s termios,
//! so Ami needs no unsafe code.

use core::time::Duration;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use nix::fcntl::OFlag;
use nix::libc;
use nix::sys::termios::{self, BaudRate, ControlFlags, FlushArg, SetArg};

/// How long a read waits for the first byte.
pub const READ_TIMEOUT: Duration = Duration::from_millis(100);

/// [`READ_TIMEOUT`] in the tenths of a second termios counts.
const READ_TIMEOUT_TENTHS: u8 = 1;

/// Opens the serial port at `path` for an RNode: raw (no echo, no line
/// editing, no signals, no flow control, every byte passed unchanged), at
/// 115,200 baud, with reads that wait at most [`READ_TIMEOUT`]. The port doesn't
/// become the process's controlling terminal. Anything already buffered is
/// discarded.
///
/// # Errors
///
/// Whatever opening or configuring the port returns.
pub fn open_port(path: &Path) -> io::Result<File> {
    let port = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(OFlag::O_NOCTTY.bits())
        .open(path)?;
    let mut settings = termios::tcgetattr(&port)?;
    termios::cfmakeraw(&mut settings);
    // *Hardware:* a pty ignores the speed, so a real RNode must confirm it.
    termios::cfsetspeed(&mut settings, BaudRate::B115200)?;
    settings
        .control_flags
        .insert(ControlFlags::CLOCAL | ControlFlags::CREAD);
    // Return as soon as one byte arrives, or after the timeout with none.
    for (index, value) in [(libc::VMIN, 0), (libc::VTIME, READ_TIMEOUT_TENTHS)] {
        let slot = settings
            .control_chars
            .get_mut(index)
            .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
        *slot = value;
    }
    termios::tcsetattr(&port, SetArg::TCSANOW, &settings)?;
    termios::tcflush(&port, FlushArg::TCIOFLUSH)?;
    Ok(port)
}
