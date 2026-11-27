//! The RNode driver over ports that misbehave (decision register D66): one
//! that hangs up, one whose reads fail, and ones that wait and find nothing
//! or give junk. No pseudo-terminal is needed, and the radio is never
//! turned on.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::io::{self, ErrorKind, Read, Write};
use std::thread;
use std::time::Instant;

use core::time::Duration;

use kouneli_iface::InterfaceId;
use kouneli_iface::radio::{Bandwidth, Channel, CodingRate, Region, SpreadingFactor};
use kouneli_iface::rnode::{RnodeConfig, start};

const ID: InterfaceId = InterfaceId::new(7);

fn us() -> RnodeConfig {
    RnodeConfig {
        region: Region::Us915,
        channel: Channel {
            frequency_hz: 915_000_000,
            bandwidth: Bandwidth::Khz500,
        },
        spreading_factor: SpreadingFactor::new(7).unwrap(),
        coding_rate: CodingRate::Cr4_5,
        tx_power_dbm: 10,
        identification: None,
    }
}

/// Polls `check` until it holds, or panics after `limit`.
fn soon(limit: Duration, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now().checked_add(limit).unwrap();
    while !check() {
        assert!(Instant::now() < deadline, "not within {limit:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// A port whose reads return nothing at once, as an unplugged USB serial
/// device's do.
struct HungUp;

impl Read for HungUp {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
}

impl Write for HungUp {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_port_that_hung_up_closes_the_interface_without_spinning() {
    let interface = start(ID, HungUp, us()).unwrap();
    // Well before detection would time out.
    soon(Duration::from_secs(1), || interface.is_closed());
}

/// A port whose every read waits 10 ms, then gives `answer`.
struct Slow(fn() -> io::Result<usize>);

impl Read for Slow {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        thread::sleep(Duration::from_millis(10));
        let len = (self.0)()?;
        buf.iter_mut().take(len).for_each(|byte| *byte = 0xff);
        Ok(len)
    }
}

impl Write for Slow {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_read_that_fails_closes_the_interface_at_once() {
    let interface = start(ID, Slow(|| Err(ErrorKind::BrokenPipe.into())), us()).unwrap();
    soon(Duration::from_millis(500), || interface.is_closed());
}

#[test]
fn reads_that_wait_and_find_nothing_or_junk_keep_it_open() {
    let nothing = start(ID, Slow(|| Err(ErrorKind::WouldBlock.into())), us()).unwrap();
    let junk = start(ID, JunkAtOnce, us()).unwrap();
    thread::sleep(Duration::from_millis(500));
    assert!(!nothing.is_closed());
    assert!(!junk.is_closed());
}

/// A port that gives junk at once on every read, as a noisy device might:
/// quick reads, but not empty ones, so not a hangup.
struct JunkAtOnce;

impl Read for JunkAtOnce {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        thread::sleep(Duration::from_micros(200));
        buf.iter_mut().take(1).for_each(|byte| *byte = 0x01);
        Ok(buf.len().min(1))
    }
}

impl Write for JunkAtOnce {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
