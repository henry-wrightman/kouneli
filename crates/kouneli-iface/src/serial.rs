//! Opening a serial port for a radio device (decision register D57, ADR
//! 0015): raw, at the baud rate its configuration gives (115,200 for an
//! RNode), with reads that return after [`READ_TIMEOUT`] when nothing
//! arrives, as [`crate::rnode::drive()`] needs. Unix only, through `nix`'s
//! termios, so Kouneli needs no unsafe code.

use core::time::Duration;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::libc;
use nix::sys::termios::{self, BaudRate, ControlFlags, FlushArg, InputFlags, SetArg, Termios};

use crate::rnode::RNODE_BAUD;

/// How long a read waits for the first byte.
pub const READ_TIMEOUT: Duration = Duration::from_millis(100);

/// [`READ_TIMEOUT`] in the tenths of a second termios counts.
const READ_TIMEOUT_TENTHS: u8 = 1;

/// The baud rates a port opens at.
pub const BAUD_RATES: [u32; 8] = [1_200, 2_400, 4_800, 9_600, 19_200, 38_400, 57_600, 115_200];

/// Opens the serial port at `path` for an RNode, at 115,200 baud, as
/// [`open_port_at`] does.
///
/// # Errors
///
/// Whatever opening or configuring the port returns.
pub fn open_port(path: &Path) -> io::Result<File> {
    open_port_at(path, RNODE_BAUD)
}

/// Opens the serial port at `path`: raw (no echo, no line editing, no
/// signals, no flow control, every byte passed unchanged), at `baud`, one of
/// [`BAUD_RATES`], and 8N1, with reads that wait at most [`READ_TIMEOUT`].
/// Opening doesn't wait for a carrier, and the port doesn't become the
/// process's controlling terminal. Anything already buffered is discarded.
///
/// # Errors
///
/// [`io::ErrorKind::InvalidInput`] for a baud rate not in [`BAUD_RATES`],
/// before the port is opened; otherwise whatever opening or configuring the
/// port returns.
pub fn open_port_at(path: &Path, baud: u32) -> io::Result<File> {
    let speed = speed(baud).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    // Non-blocking only while opening, so a port without a carrier opens.
    let port = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags((OFlag::O_NOCTTY | OFlag::O_NONBLOCK).bits())
        .open(path)?;
    let mut settings = termios::tcgetattr(&port)?;
    set_raw(&mut settings, speed)?;
    termios::tcsetattr(&port, SetArg::TCSANOW, &settings)?;
    fcntl(&port, FcntlArg::F_SETFL(OFlag::empty()))?;
    termios::tcflush(&port, FlushArg::TCIOFLUSH)?;
    Ok(port)
}

/// The termios speed for `baud`, if it is one of [`BAUD_RATES`].
const fn speed(baud: u32) -> Option<BaudRate> {
    match baud {
        1_200 => Some(BaudRate::B1200),
        2_400 => Some(BaudRate::B2400),
        4_800 => Some(BaudRate::B4800),
        9_600 => Some(BaudRate::B9600),
        19_200 => Some(BaudRate::B19200),
        38_400 => Some(BaudRate::B38400),
        57_600 => Some(BaudRate::B57600),
        115_200 => Some(BaudRate::B115200),
        _ => None,
    }
}

/// Raw 8N1 at `speed` with timed reads. `cfmakeraw` leaves hardware and
/// some software flow control as they were, so those are cleared too.
fn set_raw(settings: &mut Termios, speed: BaudRate) -> io::Result<()> {
    termios::cfmakeraw(settings);
    // *Hardware:* a pty ignores the speed, so a real device must confirm it.
    termios::cfsetspeed(settings, speed)?;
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

    use super::{BAUD_RATES, READ_TIMEOUT, READ_TIMEOUT_TENTHS, speed};
    use crate::rnode::RNODE_BAUD;

    #[test]
    fn the_termios_timeout_is_the_read_timeout() {
        let tenths = Duration::from_millis(100);
        assert_eq!(tenths * u32::from(READ_TIMEOUT_TENTHS), READ_TIMEOUT);
    }

    #[test]
    fn every_listed_baud_rate_has_a_speed_and_others_none() {
        assert!(BAUD_RATES.iter().all(|baud| speed(*baud).is_some()));
        assert!(BAUD_RATES.contains(&RNODE_BAUD));
        for baud in [0, 300, 9_601, 230_400, u32::MAX] {
            assert_eq!(speed(baud), None, "{baud}");
        }
    }
}
