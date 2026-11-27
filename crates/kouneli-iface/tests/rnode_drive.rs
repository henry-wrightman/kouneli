//! Driving an RNode session over a blocking port (decision register D57):
//! every byte each way and every event is recorded, the session's deadlines
//! are kept by timed reads, and a broken port ends the run.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};

use core::time::Duration;

use kouneli_iface::radio::{Bandwidth, Channel, CodingRate, Region, SpreadingFactor};
use kouneli_iface::rnode::{
    ANSWER_TIMEOUT, Command, Event, OPEN_DELAY, Record, RnodeConfig, Session, SessionError, drive,
    encode_command,
};
use kouneli_iface::{FrameDecoder, Framing};

/// How far the fake clock moves each time it is read.
const STEP: Duration = Duration::from_millis(100);

fn session() -> Session {
    Session::new(RnodeConfig {
        region: Region::Eu868,
        channel: Channel {
            frequency_hz: 869_525_000,
            bandwidth: Bandwidth::Khz125,
        },
        spreading_factor: SpreadingFactor::new(8).unwrap(),
        coding_rate: CodingRate::Cr4_5,
        tx_power_dbm: 0,
        identification: None,
    })
    .unwrap()
}

/// A device on the far end: answers detection and echoes settings, as the
/// ADR 0005 captures did, unless told to stay silent or fail.
#[derive(Default)]
struct FakePort {
    silent: bool,
    /// What the device answers detection with, if not 0x46.
    detect_answer: Option<u8>,
    to_host: VecDeque<u8>,
    decoder: Option<FrameDecoder>,
    read_errors: VecDeque<ErrorKind>,
    write_error: Option<ErrorKind>,
}

impl Read for FakePort {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(kind) = self.read_errors.pop_front() {
            return Err(kind.into());
        }
        let n = buf.len().min(self.to_host.len());
        for (slot, byte) in buf.iter_mut().zip(self.to_host.drain(..n)) {
            *slot = byte;
        }
        Ok(n)
    }
}

impl Write for FakePort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(kind) = self.write_error {
            return Err(kind.into());
        }
        let decoder = self
            .decoder
            .get_or_insert_with(|| FrameDecoder::with_framing(Framing::Kiss, usize::MAX));
        for frame in decoder.push(bytes) {
            let answer = if frame == [0x08, 0x73] {
                vec![0x08, self.detect_answer.unwrap_or(0x46)]
            } else {
                frame
            };
            if !self.silent {
                self.to_host.extend(Framing::Kiss.encode(&answer));
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Runs `port` until `stop`, returning the result and every record.
fn run(port: &mut FakePort, stop: Duration) -> (io::Result<()>, Vec<Record>) {
    let (result, records, _) = run_timed(port, stop);
    (result, records)
}

/// As [`run`], and the clock's last reading when the run returned.
fn run_timed(port: &mut FakePort, stop: Duration) -> (io::Result<()>, Vec<Record>, Duration) {
    let mut session = session();
    let mut time = Duration::ZERO;
    let mut now = || {
        time = time.saturating_add(STEP);
        // Every run here stops within a minute, so a loop that doesn't
        // fails rather than spins.
        assert!(time < Duration::from_secs(3_600), "the run never stopped");
        time
    };
    let mut records = Vec::new();
    let result = drive(port, &mut session, &mut now, stop, &mut |r| records.push(r));
    (result, records, time)
}

fn events(records: &[Record]) -> Vec<Event> {
    records
        .iter()
        .filter_map(|r| match r {
            Record::Event { event, .. } => Some(event.clone()),
            _ => None,
        })
        .collect()
}

fn written(records: &[Record]) -> Vec<u8> {
    records
        .iter()
        .filter_map(|r| match r {
            Record::Wrote { bytes, .. } => Some(bytes.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn an_echoing_device_is_configured_and_heard_until_the_stop_time() {
    let mut port = FakePort::default();
    let stop = Duration::from_secs(10);
    let (result, records) = run(&mut port, stop);
    result.unwrap();
    assert_eq!(events(&records), [Event::Configured]);
    let mut expected = encode_command(Command::Detect);
    for command in [
        Command::RadioState(false),
        Command::Frequency(869_525_000),
        Command::Bandwidth(125_000),
        Command::TxPower(0),
        Command::SpreadingFactor(8),
        Command::CodingRate(5),
    ] {
        expected.extend(encode_command(command));
    }
    assert_eq!(written(&records), expected);
    // Nothing is written before the device has had time to start.
    let Some(Record::Wrote { at, .. }) = records.first() else {
        panic!("the detect request is recorded first");
    };
    assert!(*at >= OPEN_DELAY);
    // What the device sent is recorded too, after what prompted it.
    let read: Vec<u8> = records
        .iter()
        .filter_map(|r| match r {
            Record::Read { bytes, .. } => Some(bytes.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(read.starts_with(&[0xC0, 0x08, 0x46, 0xC0]));
    assert!(records.iter().all(|r| r.at() < stop));
}

#[test]
fn a_silent_device_ends_the_run_when_the_session_fails() {
    let mut port = FakePort {
        silent: true,
        ..FakePort::default()
    };
    let stop = Duration::from_secs(60);
    let (result, records, ended) = run_timed(&mut port, stop);
    result.unwrap();
    assert_eq!(events(&records), [Event::Failed(SessionError::NoAnswer)]);
    let last = records.last().unwrap().at();
    assert!(last >= OPEN_DELAY + ANSWER_TIMEOUT);
    assert!(
        ended < last + Duration::from_secs(1),
        "returned at {ended:?}"
    );
}

#[test]
fn a_session_failing_on_what_it_reads_ends_the_run_at_once() {
    let mut port = FakePort {
        detect_answer: Some(0x47),
        ..FakePort::default()
    };
    let (result, records, ended) = run_timed(&mut port, Duration::from_secs(60));
    result.unwrap();
    assert_eq!(events(&records), [Event::Failed(SessionError::NotAnRnode)]);
    assert_eq!(written(&records), encode_command(Command::Detect));
    let failed = records.last().unwrap().at();
    assert!(
        ended < failed + Duration::from_secs(1),
        "returned at {ended:?}"
    );
}

#[test]
fn interrupted_and_timed_out_reads_are_retried() {
    let mut port = FakePort {
        read_errors: [
            ErrorKind::Interrupted,
            ErrorKind::TimedOut,
            ErrorKind::WouldBlock,
        ]
        .into(),
        ..FakePort::default()
    };
    let (result, records) = run(&mut port, Duration::from_secs(10));
    result.unwrap();
    assert_eq!(events(&records), [Event::Configured]);
}

#[test]
fn a_broken_port_ends_the_run_with_its_error() {
    let mut port = FakePort {
        read_errors: [ErrorKind::BrokenPipe].into(),
        ..FakePort::default()
    };
    let (result, records) = run(&mut port, Duration::from_secs(10));
    assert_eq!(result.unwrap_err().kind(), ErrorKind::BrokenPipe);
    assert!(records.is_empty());
    let mut port = FakePort {
        write_error: Some(ErrorKind::NotConnected),
        ..FakePort::default()
    };
    let (result, records) = run(&mut port, Duration::from_secs(10));
    assert_eq!(result.unwrap_err().kind(), ErrorKind::NotConnected);
    assert!(
        written(&records).is_empty(),
        "a failed write isn't recorded"
    );
}

#[test]
fn a_run_stops_at_once_if_the_stop_time_has_passed() {
    let mut port = FakePort::default();
    let (result, records) = run(&mut port, Duration::ZERO);
    result.unwrap();
    assert!(records.is_empty());
}
