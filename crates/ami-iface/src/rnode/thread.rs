//! The RNode driver (decision register D66): a [`Session`], the
//! [`TransmitGate`] and a blocking port on a thread of their own, behind the
//! same [`Interface`] as TCP and UDP.
//!
//! Once the device is configured, packets it received go up the interface.
//! A packet to send is taken from the queue only once the radio is free,
//! then passes the gate and is written at once, so its airtime is charged
//! from when it is really written. The radio is never turned on: until
//! hardware confirms ADR 0005, a real device sends nothing. The thread stops
//! when the interface is dropped, the session fails, the port fails, or the
//! port hangs up; the interface then reads as closed.
//!
//! An [`Rnode`] keeps one airtime history and one clock for every time its
//! port is opened (D67), so reopening the port doesn't start a fresh
//! budget.

use core::time::Duration;
use std::io::{self, ErrorKind, Read, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use ami_types::InterfaceId;
use tokio::sync::mpsc::{self, error::TryRecvError};

use super::drive::{READ_LEN, retried};
use super::{
    ConfigError, DEVICE_DELAY_ALLOWANCE, Event, Output, RnodeConfig, Session, TransmitGate,
    encode_packet,
};
use crate::driver::Uplink;
use crate::radio::LoraParams;
use crate::{Interface, InterfaceKind};

/// A read that returns nothing sooner than this didn't wait: the port's
/// reads must wait for bytes, as `open_port`'s do for 100 ms.
const QUICK_READ: Duration = Duration::from_millis(5);

/// Quick, empty reads in a row that mean the port has hung up, such as a
/// USB device unplugged, whose reads return nothing at once (D57).
const HANGUP_READS: u32 = 50;

/// Starts an RNode on `port`, which must be open and whose reads must time
/// out (as `open_port`'s do, with the `serial` feature), configured as
/// `config` says. Its airtime history lasts only as long as this interface;
/// an [`Rnode`] keeps one across reopening the port.
///
/// # Errors
///
/// [`ErrorKind::InvalidInput`] wrapping a [`ConfigError`] if the region
/// refuses the configuration, before anything is written; or the error
/// starting the thread.
pub fn start<P>(id: InterfaceId, port: P, config: RnodeConfig) -> io::Result<Interface>
where
    P: Read + Write + Send + 'static,
{
    Rnode::new(config).map_err(invalid)?.start(id, port)
}

fn invalid(error: ConfigError) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, error)
}

/// One RNode: its configuration, and the airtime history and clock it keeps
/// for every time its port is opened (D67). Clones share them.
#[derive(Clone, Debug)]
pub struct Rnode {
    config: RnodeConfig,
    gate: Arc<Mutex<TransmitGate>>,
    epoch: Instant,
}

impl Rnode {
    /// An RNode configured as `config` says, with no airtime used yet.
    ///
    /// # Errors
    ///
    /// [`ConfigError`] if the region refuses the channel or the transmit
    /// power, or the device can't be set to the frequency.
    pub fn new(config: RnodeConfig) -> Result<Self, ConfigError> {
        Session::new(config)?;
        let gate = TransmitGate::new(&config)?;
        Ok(Self {
            config,
            gate: Arc::new(Mutex::new(gate)),
            epoch: Instant::now(),
        })
    }

    /// Its configuration.
    #[must_use]
    pub const fn config(&self) -> RnodeConfig {
        self.config
    }

    /// The raw bit rate of its LoRa settings, for the announce budget.
    #[must_use]
    pub fn bitrate_bps(&self) -> u64 {
        let config = self.config;
        LoraParams::new(
            config.spreading_factor,
            config.channel.bandwidth,
            config.coding_rate,
        )
        .nominal_bit_rate_bps()
    }

    /// Starts it on `port`, as [`start`] does, sharing this RNode's airtime
    /// history with every other time it was started.
    ///
    /// # Errors
    ///
    /// The error starting the thread.
    pub fn start<P>(&self, id: InterfaceId, port: P) -> io::Result<Interface>
    where
        P: Read + Write + Send + 'static,
    {
        let session = Session::new(self.config).map_err(invalid)?;
        let (mut interface, uplink, outgoing) = Interface::new(id, InterfaceKind::Rnode, None);
        if !session.rules().encryption {
            interface.refuse_encryption();
        }
        interface.set_bitrate_bps(self.bitrate_bps());
        let config = self.config;
        let lora = LoraParams::new(
            config.spreading_factor,
            config.channel.bandwidth,
            config.coding_rate,
        );
        interface.set_air(lora, session.rules().airtime);
        let mut driver = Driver {
            port,
            session,
            gate: Arc::clone(&self.gate),
            epoch: self.epoch,
            uplink,
            outgoing,
            quick_reads: 0,
            bad_frames: 0,
            started: Instant::now(),
        };
        thread::Builder::new()
            .name("ami-rnode".into())
            .spawn(move || driver.run())?;
        Ok(interface)
    }
}

/// The driver's state, owned by its thread.
struct Driver<P> {
    port: P,
    session: Session,
    /// Shared with every other start of the same RNode.
    gate: Arc<Mutex<TransmitGate>>,
    /// The gate's clock, which outlives this port.
    epoch: Instant,
    uplink: Uplink,
    outgoing: mpsc::Receiver<Vec<u8>>,
    /// Quick, empty reads in a row.
    quick_reads: u32,
    /// The session's malformed frames already counted.
    bad_frames: u64,
    /// When this port opened: the session's clock.
    started: Instant,
}

impl<P: Read + Write> Driver<P> {
    fn run(&mut self) {
        let mut buf = [0_u8; READ_LEN];
        while self.turn(&mut buf).unwrap_or(false) {}
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    /// One turn: the session's timers, one timed read, then sending.
    /// Returns false when the driver should stop.
    fn turn(&mut self, buf: &mut [u8]) -> io::Result<bool> {
        if self.session.has_failed() || self.outgoing.is_closed() {
            return Ok(false);
        }
        let ticked = self.session.on_tick(self.now());
        if !self.apply(ticked)? {
            return Ok(false);
        }
        let Some(len) = self.read(buf)? else {
            return Ok(false);
        };
        if let Some(bytes) = buf.get(..len).filter(|bytes| !bytes.is_empty()) {
            let read = self.session.on_read(bytes, self.now());
            if !self.apply(read)? {
                return Ok(false);
            }
        }
        let bad = self.session.bad_frames();
        self.uplink.bad_frames(bad.saturating_sub(self.bad_frames));
        self.bad_frames = bad;
        if self.session.is_configured() {
            return self.send();
        }
        Ok(true)
    }

    /// One timed read. Returns `None` once the port has hung up.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        let asked = Instant::now();
        let len = match self.port.read(buf) {
            Ok(len) => len,
            Err(error) if retried(error.kind()) => 0,
            Err(error) => return Err(error),
        };
        if len == 0 && asked.elapsed() < QUICK_READ {
            self.quick_reads = self.quick_reads.saturating_add(1);
        } else {
            self.quick_reads = 0;
        }
        Ok((self.quick_reads < HANGUP_READS).then_some(len))
    }

    /// Writes what the session asked for, and acts on its events. Returns
    /// false when the driver should stop.
    fn apply(&mut self, out: Output) -> io::Result<bool> {
        self.write(&out.write)?;
        for event in out.events {
            let going = match event {
                Event::Packet(packet) => self.uplink.deliver(packet),
                Event::Failed(_) => false,
                Event::Configured | Event::Other { .. } => true,
            };
            if !going {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Writes queued packets while the radio is free: each is admitted by
    /// the gate at the time it is written, so its charge starts then. A
    /// packet that can't be encoded, such as an empty one, is refused before
    /// the gate charges anything. Returns false once the interface is gone,
    /// or if the shared gate was poisoned by a panic elsewhere.
    fn send(&mut self) -> io::Result<bool> {
        loop {
            let next = {
                let Ok(mut gate) = self.gate.lock() else {
                    return Ok(false);
                };
                let now = self.epoch.elapsed();
                if now < gate.free_at() {
                    return Ok(true);
                }
                let packet = match self.outgoing.try_recv() {
                    Ok(packet) => packet,
                    Err(TryRecvError::Empty) => return Ok(true),
                    Err(TryRecvError::Disconnected) => return Ok(false),
                };
                let frame = encode_packet(&packet).ok();
                let slot = frame.as_ref().and_then(|_| gate.admit(&packet, now).ok());
                frame.zip(slot).map(|(frame, slot)| (packet, frame, slot))
            };
            match next {
                Some((packet, frame, slot)) => {
                    self.write(&frame)?;
                    // The gate's end, or later if the write took longer than
                    // it allowed: through the device's delay and the airtime.
                    let planned = self.epoch.checked_add(slot.end);
                    let written = Instant::now()
                        .checked_add(DEVICE_DELAY_ALLOWANCE)
                        .and_then(|at| at.checked_add(slot.airtime));
                    let ended = planned.max(written).unwrap_or_else(Instant::now);
                    self.uplink.sent(packet, ended);
                }
                None => self.uplink.refused_radio(),
            }
        }
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.port.write_all(bytes)?;
        self.port.flush()
    }
}
