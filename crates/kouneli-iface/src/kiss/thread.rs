//! The KISS driver (ADR 0015 decision 3, D103): a [`KissSession`], the
//! [`TransmitGate`] and a blocking port on a thread of their own, behind the
//! same [`Interface`] as TCP and UDP.
//!
//! The port is a serial port to a TNC (`serial::open_port_at`, with the
//! `serial` feature) or a TCP connection to a software TNC
//! ([`connect_tnc`]). A packet to send is taken from the queue only once the
//! session may hand one over and the gate's last frame is over; it then
//! passes the gate and is written at once, so its airtime is charged from
//! when it is really written. The thread stops when the interface is
//! dropped, the port fails or hangs up; the interface then reads as closed.
//!
//! A [`Kiss`] keeps one airtime history and one clock for every time its
//! port is opened, as an RNode does (D67).
//!
//! On an amateur channel the gate sends no packet until the station has
//! identified (D106). The driver identifies, as a data frame of the
//! callsign, whenever the gate wants it: before a packet, on the interval
//! while it sends, and once more as it stops if it has sent since.
//!
//! **Nothing transmits yet.** A TNC sends whatever data frame it is given,
//! so until item 8 settles the regulations the interface is held both ways,
//! as the RNode's radio stays off (D69, D104): every packet to send is
//! refused and counted, and every packet received is dropped and counted,
//! so the node learns no path it can't use. The TNC is still set up.

use core::num::NonZeroU32;
use core::time::Duration;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use kouneli_types::InterfaceId;
use tokio::sync::mpsc::{self, error::TryRecvError};

use super::{
    CHANNEL_ACCESS_MAX, KissConfig, KissConfigError, KissOutput, KissSession, TncSettings,
    channel_access,
};
use crate::driver::Uplink;
use crate::radio::{CALLSIGN_FRAME_LEN, HostLink, Slot, TransmitGate};
use crate::rnode::READ_LEN;
use crate::timed_read::HangupWatch;
use crate::{Interface, InterfaceKind};

/// A software TNC over TCP is charged for its writes as a 115,200 baud port
/// would be, which over-charges a local connection rather than under-charge
/// it (*provisional*).
pub const TCP_LINK_BAUD: NonZeroU32 = match NonZeroU32::new(115_200) {
    Some(baud) => baud,
    None => NonZeroU32::MIN,
};

/// How long a read from a TNC over TCP waits, as a serial port's does.
const TCP_READ_TIMEOUT: Duration = Duration::from_millis(100);
/// How long connecting to a software TNC, or a write to one, may take.
const TCP_TIMEOUT: Duration = Duration::from_secs(5);

/// How the host reaches the TNC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KissLink {
    /// A serial port at this baud rate, the one it is opened at.
    Serial {
        /// The port's baud rate.
        baud: NonZeroU32,
    },
    /// A TCP connection to a software TNC.
    Tcp,
}

impl KissLink {
    /// The link as the gate charges it, with the TNC's channel access.
    fn host_link(self, tnc: &TncSettings) -> HostLink {
        let bits_per_second = match self {
            Self::Serial { baud } => baud,
            Self::Tcp => TCP_LINK_BAUD,
        };
        HostLink {
            bits_per_second,
            // A configuration whose allowance is over the cap is refused.
            device_delay: channel_access(tnc).unwrap_or(CHANNEL_ACCESS_MAX),
        }
    }
}

/// Connects to a software TNC's KISS port at `addr`, on this host, with
/// reads that wait at most 100 ms, as the driver needs, and writes that
/// give up after 5 s. Only a loopback address is taken: across a network,
/// a frame could reach the TNC any time after the gate's charge (D103).
///
/// # Errors
///
/// [`ErrorKind::InvalidInput`] for an address that isn't loopback, before
/// connecting; otherwise whatever connecting or setting up the socket
/// returns.
pub fn connect_tnc(addr: SocketAddr) -> io::Result<TcpStream> {
    if !addr.ip().is_loopback() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "a software TNC must be on this host",
        ));
    }
    let stream = TcpStream::connect_timeout(&addr, TCP_TIMEOUT)?;
    stream.set_read_timeout(Some(TCP_READ_TIMEOUT))?;
    stream.set_write_timeout(Some(TCP_TIMEOUT))?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

/// One KISS TNC: its configuration and link, and the airtime history and
/// clock it keeps for every time its port is opened. Clones share them.
#[derive(Clone, Debug)]
pub struct Kiss {
    config: KissConfig,
    link: HostLink,
    gate: Arc<Mutex<TransmitGate>>,
    epoch: Instant,
    /// Whether packets may reach the TNC, and packets from it the node: off
    /// until item 8 settles the regulations (D104).
    transmit: bool,
}

impl Kiss {
    /// A TNC configured as `config` says, reached over `link`, with no
    /// airtime used yet.
    ///
    /// # Errors
    ///
    /// [`KissConfigError`] if the region refuses the configuration, the TNC
    /// can't take a whole packet, a setting is too long, or its channel
    /// access could take longer than [`CHANNEL_ACCESS_MAX`].
    pub fn new(config: KissConfig, link: KissLink) -> Result<Self, KissConfigError> {
        let link = link.host_link(&config.tnc);
        let gate = config.gate(link)?;
        Ok(Self {
            config,
            link,
            gate: Arc::new(Mutex::new(gate)),
            epoch: Instant::now(),
            transmit: false,
        })
    }

    /// Lets packets reach the TNC, and packets from it the node. Only this
    /// crate can, and only its tests do: a TNC sends what it is given, so transmission waits for item 8
    /// to settle the regulations, as the RNode's radio stays off (D69,
    /// D104).
    #[cfg(test)]
    pub(crate) const fn transmitting(mut self) -> Self {
        self.transmit = true;
        self
    }

    /// Its configuration.
    #[must_use]
    pub const fn config(&self) -> &KissConfig {
        &self.config
    }

    /// Starts it on `port`, whose reads must time out, sharing this TNC's
    /// airtime history with every other time it was started.
    ///
    /// # Errors
    ///
    /// The error starting the thread.
    pub fn start<P>(&self, id: InterfaceId, port: P) -> io::Result<Interface>
    where
        P: Read + Write + Send + 'static,
    {
        let invalid = |error| io::Error::new(ErrorKind::InvalidInput, error);
        let session = KissSession::new(self.config).map_err(invalid)?;
        let rules = self.config.rules().map_err(invalid)?;
        let (mut interface, uplink, outgoing) = Interface::new(id, InterfaceKind::Kiss, None);
        if !rules.encryption {
            interface.refuse_encryption();
        }
        interface.set_bitrate_bps(u64::from(self.config.bits_per_second.get()));
        let mut driver = Driver {
            port,
            session,
            link: self.link,
            gate: Arc::clone(&self.gate),
            epoch: self.epoch,
            uplink,
            outgoing,
            hangup: HangupWatch::default(),
            transmit: self.transmit,
            malformed: 0,
            started: Instant::now(),
        };
        thread::Builder::new()
            .name("kouneli-kiss".into())
            .spawn(move || driver.run())?;
        Ok(interface)
    }
}

/// What the driver hands the TNC next.
enum Next {
    /// Nothing yet.
    Wait,
    /// The interface is gone, or the gate poisoned: the driver stops.
    Stop,
    /// The station's identification, the callsign padded.
    Identify([u8; CALLSIGN_FRAME_LEN]),
    /// A packet the gate admitted: it, its frame and its slot.
    Packet(Vec<u8>, Vec<u8>, Slot),
    /// A packet refused, counted.
    Refused,
}

/// The driver's state, owned by its thread.
struct Driver<P> {
    port: P,
    session: KissSession,
    link: HostLink,
    /// Shared with every other start of the same TNC.
    gate: Arc<Mutex<TransmitGate>>,
    /// The gate's clock, which outlives this port.
    epoch: Instant,
    uplink: Uplink,
    outgoing: mpsc::Receiver<Vec<u8>>,
    hangup: HangupWatch,
    /// Whether packets may reach the TNC, and packets from it the node
    /// (D104).
    transmit: bool,
    /// The session's malformed frames already counted.
    malformed: u64,
    /// When this port opened: the session's clock.
    started: Instant,
}

impl<P: Read + Write> Driver<P> {
    fn run(&mut self) {
        let mut buf = [0_u8; READ_LEN];
        while self.turn(&mut buf).unwrap_or(false) {}
        self.sign_off();
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    /// One turn: the session's timers, one timed read, then sending.
    /// Returns false when the driver should stop.
    fn turn(&mut self, buf: &mut [u8]) -> io::Result<bool> {
        if self.outgoing.is_closed() {
            return Ok(false);
        }
        let ticked = self.session.on_tick(self.now());
        if !self.apply(ticked)? {
            return Ok(false);
        }
        let Some(len) = self.hangup.read(&mut self.port, buf)? else {
            return Ok(false);
        };
        if let Some(bytes) = buf.get(..len).filter(|bytes| !bytes.is_empty()) {
            let read = self.session.on_read(bytes, self.now());
            // Counted before the packets go up, so a frame's count is in
            // before anything read after it.
            let malformed = self.session.stats().malformed;
            self.uplink
                .bad_frames(malformed.saturating_sub(self.malformed));
            self.malformed = malformed;
            if !self.apply(read)? {
                return Ok(false);
            }
        }
        self.send()
    }

    /// Writes what the session asked for, and hands its packets up. Returns
    /// false once the interface is gone.
    fn apply(&mut self, out: KissOutput) -> io::Result<bool> {
        self.write(&out.writes)?;
        if !self.transmit {
            // Held both ways, as the RNode's radio is off: no path is
            // learned over an interface that can't send (D104).
            let count = u64::try_from(out.packets.len()).unwrap_or(u64::MAX);
            self.uplink.dropped_incoming(count);
            return Ok(true);
        }
        Ok(out
            .packets
            .into_iter()
            .all(|packet| self.uplink.deliver(packet)))
    }

    /// Writes queued packets while the session may hand one over and the
    /// radio is free: each is admitted by the gate at the time it is
    /// written, so its charge starts then. A packet that can't be framed,
    /// such as an empty one, is refused before the gate charges anything.
    /// Returns false once the interface is gone, or if the shared gate was
    /// poisoned by a panic elsewhere.
    fn send(&mut self) -> io::Result<bool> {
        while self.session.can_send(self.now()) {
            match self.next() {
                Next::Wait => return Ok(true),
                Next::Stop => return Ok(false),
                Next::Identify(callsign) => self.identification(&callsign)?,
                Next::Refused => self.uplink.refused_radio(),
                Next::Packet(packet, frame, slot) => {
                    self.write(&frame)?;
                    self.session.sent(self.now());
                    // The gate's end, or later if the write took longer than
                    // it allowed: through the TNC's channel access and the
                    // airtime.
                    let planned = self.epoch.checked_add(slot.end);
                    let written = Instant::now()
                        .checked_add(self.link.device_delay)
                        .and_then(|at| at.checked_add(slot.airtime));
                    let ended = planned.max(written).unwrap_or_else(Instant::now);
                    self.uplink.sent(packet, ended);
                }
            }
        }
        Ok(true)
    }

    /// What goes next, decided under one lock of the gate at one time: the
    /// station's identification if the gate wants one, else the next queued
    /// packet, admitted or refused. Nothing while the radio is busy.
    fn next(&mut self) -> Next {
        let Ok(mut gate) = self.gate.lock() else {
            return Next::Stop;
        };
        let now = self.epoch.elapsed();
        if now < gate.free_at() {
            return Next::Wait;
        }
        if self.transmit && gate.wants_identification(now, !self.outgoing.is_empty()) {
            return gate
                .identify(now)
                .map_or(Next::Wait, |(_, callsign)| Next::Identify(callsign));
        }
        let packet = match self.outgoing.try_recv() {
            Ok(packet) => packet,
            Err(TryRecvError::Empty) => return Next::Wait,
            Err(TryRecvError::Disconnected) => return Next::Stop,
        };
        // Until transmission is on, every packet is refused, before the gate
        // charges anything (D104).
        let frame = KissSession::frame(&packet).ok().filter(|_| self.transmit);
        let slot = frame.as_ref().and_then(|_| gate.admit(&packet, now).ok());
        frame.zip(slot).map_or(Next::Refused, |(frame, slot)| {
            Next::Packet(packet, frame, slot)
        })
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.port.write_all(bytes)?;
        self.port.flush()
    }
}

mod identify;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_identify;
