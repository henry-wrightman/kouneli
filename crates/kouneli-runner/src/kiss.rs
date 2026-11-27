//! Opening KISS TNCs (ADR 0015, D103, D104), as RNodes are opened (D67): on
//! a serial port at its baud rate, or over TCP to a software TNC on this
//! host. The port the TNC is opened on also says how the gate charges each
//! write, so the two can't disagree.

use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use kouneli_iface::kiss::{Kiss, KissConfig, KissConfigError, KissLink, connect_tnc};

use crate::Node;

/// Where a KISS TNC is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum KissPort {
    /// A serial port, opened at `baud`. Needs the `serial` feature (Unix).
    Serial {
        /// The port's path, such as `/dev/ttyUSB0`.
        path: PathBuf,
        /// The baud rate it is opened at, and charged at.
        baud: NonZeroU32,
    },
    /// A software TNC's KISS port on this host: a loopback address.
    Tcp(SocketAddr),
}

/// Why a KISS TNC wasn't opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum KissOpenError {
    /// The region refuses the configuration (spec §7).
    Refused(KissConfigError),
    /// A baud rate a serial port can't be opened at.
    Baud(NonZeroU32),
    /// A software TNC that isn't on this host (D103).
    NotLoopback(SocketAddr),
    /// A serial port, in a build without the `serial` feature.
    NoSerial,
}

impl fmt::Display for KissOpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(error) => error.fmt(f),
            Self::Baud(baud) => write!(f, "a serial port can't be opened at {baud} baud"),
            Self::NotLoopback(addr) => write!(f, "{addr} isn't on this host"),
            Self::NoSerial => f.write_str("this build opens no serial ports"),
        }
    }
}

impl std::error::Error for KissOpenError {}

impl KissPort {
    /// Whether the port can be opened at all: a baud rate a serial port
    /// takes, in a build that opens serial ports, or a loopback address.
    ///
    /// # Errors
    ///
    /// [`KissOpenError`] saying why not.
    pub fn check(&self) -> Result<(), KissOpenError> {
        match self {
            Self::Serial { baud, .. } => serial_baud(*baud),
            Self::Tcp(addr) if addr.ip().is_loopback() => Ok(()),
            Self::Tcp(addr) => Err(KissOpenError::NotLoopback(*addr)),
        }
    }

    /// How the gate charges each write over this port.
    #[must_use]
    pub const fn link(&self) -> KissLink {
        match self {
            Self::Serial { baud, .. } => KissLink::Serial { baud: *baud },
            Self::Tcp(_) => KissLink::Tcp,
        }
    }
}

impl Node {
    /// Opens a KISS TNC configured as `config` on `port`, and hands the
    /// node its interface. Opens it again whenever it closes or can't be
    /// opened, waiting longer each time up to a minute, as
    /// [`Node::open_rnode`] does. Nothing is transmitted yet (D104).
    ///
    /// # Errors
    ///
    /// [`KissOpenError`] if the region refuses `config`, or the port can't
    /// be opened at all, before anything is opened.
    pub fn open_kiss(&self, config: KissConfig, port: KissPort) -> Result<(), KissOpenError> {
        port.check()?;
        let kiss = Kiss::new(config, port.link()).map_err(KissOpenError::Refused)?;
        let drivers = kiss.drivers();
        match port {
            KissPort::Serial { path, baud } => self.open_radio(
                drivers,
                move |id, port| kiss.start(id, port),
                move || open_serial(&path, baud),
            ),
            KissPort::Tcp(addr) => self.open_radio(
                drivers,
                move |id, port| kiss.start(id, port),
                move || connect_tnc(addr),
            ),
        }
        Ok(())
    }
}

#[cfg(all(feature = "serial", unix))]
fn serial_baud(baud: NonZeroU32) -> Result<(), KissOpenError> {
    if kouneli_iface::serial::BAUD_RATES.contains(&baud.get()) {
        Ok(())
    } else {
        Err(KissOpenError::Baud(baud))
    }
}

#[cfg(not(all(feature = "serial", unix)))]
const fn serial_baud(_baud: NonZeroU32) -> Result<(), KissOpenError> {
    Err(KissOpenError::NoSerial)
}

#[cfg(all(feature = "serial", unix))]
fn open_serial(path: &Path, baud: NonZeroU32) -> io::Result<std::fs::File> {
    kouneli_iface::serial::open_port_at(path, baud.get())
}

/// Without the `serial` feature, no serial port opens.
#[cfg(not(all(feature = "serial", unix)))]
fn open_serial(_path: &Path, _baud: NonZeroU32) -> io::Result<std::fs::File> {
    Err(io::ErrorKind::Unsupported.into())
}
