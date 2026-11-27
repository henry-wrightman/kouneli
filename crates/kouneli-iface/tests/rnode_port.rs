//! An RNode serial port, opened on a pseudo-terminal (decision register
//! D57): every byte passes unchanged both ways, reads time out, and a whole
//! session runs over it against a device that answers as the ADR 0005
//! captures did. Real radios are left to the hardware session.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]
#![cfg(all(feature = "serial", unix))]

use std::fs::File;
use std::io::{Read, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use core::time::Duration;

use kouneli_iface::radio::{Bandwidth, Channel, CodingRate, Region, SpreadingFactor};
use kouneli_iface::rnode::{Event, READ_TIMEOUT, Record, RnodeConfig, Session, drive, open_port};
use kouneli_iface::{FrameDecoder, Framing};
use nix::pty::openpty;
use nix::sys::termios::{ControlFlags, InputFlags, SetArg, tcgetattr, tcsetattr};
use nix::unistd::ttyname;

/// A pty opened as an RNode port, and its master end, which plays the
/// device.
fn pty() -> (File, File) {
    let pair = openpty(None, None).unwrap();
    let path = ttyname(&pair.slave).unwrap();
    let port = open_port(&path).unwrap();
    (port, File::from(pair.master))
}

/// Runs `body` on its own thread and fails if it takes over 20 s, so a
/// port left blocking fails the test instead of hanging the run.
fn within(body: fn()) {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        body();
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(20)).unwrap();
}

/// Reads `len` bytes from `from` on another thread, or panics after 5 s.
fn read_len(mut from: File, len: usize) -> Vec<u8> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut got = Vec::new();
        let mut buf = [0_u8; 512];
        // Bounded, so a failing test doesn't leave the thread reading.
        for _ in 0..100 {
            if got.len() >= len {
                break;
            }
            match from.read(&mut buf) {
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
        let _ = tx.send(got);
    });
    rx.recv_timeout(Duration::from_secs(5)).unwrap()
}

#[test]
fn every_byte_passes_unchanged_both_ways() {
    within(every_byte_passes_unchanged_both_ways_body);
}

fn every_byte_passes_unchanged_both_ways_body() {
    let (mut port, mut device) = pty();
    let all: Vec<u8> = (0..=255).collect();
    // Line editing, signals, flow control or newline mapping would each
    // change some of these.
    device.write_all(&all).unwrap();
    assert_eq!(read_len(port.try_clone().unwrap(), all.len()), all);
    port.write_all(&all).unwrap();
    assert_eq!(read_len(device, all.len()), all);
}

#[test]
fn flow_control_and_other_settings_left_on_the_port_are_cleared() {
    within(flow_control_and_other_settings_left_on_the_port_are_cleared_body);
}

fn flow_control_and_other_settings_left_on_the_port_are_cleared_body() {
    let pair = openpty(None, None).unwrap();
    let mut left = tcgetattr(&pair.slave).unwrap();
    left.control_flags
        .insert(ControlFlags::CRTSCTS | ControlFlags::CSTOPB);
    left.control_flags
        .remove(ControlFlags::CLOCAL | ControlFlags::CREAD);
    left.input_flags
        .insert(InputFlags::IXOFF | InputFlags::IXANY | InputFlags::IXON);
    tcsetattr(&pair.slave, SetArg::TCSANOW, &left).unwrap();
    let port = open_port(&ttyname(&pair.slave).unwrap()).unwrap();
    let set = tcgetattr(&port).unwrap();
    for flag in [
        ControlFlags::CRTSCTS,
        ControlFlags::CSTOPB,
        ControlFlags::PARENB,
    ] {
        assert!(!set.control_flags.contains(flag), "{flag:?}");
    }
    for flag in [ControlFlags::CLOCAL, ControlFlags::CREAD, ControlFlags::CS8] {
        assert!(set.control_flags.contains(flag), "{flag:?}");
    }
    for flag in [InputFlags::IXOFF, InputFlags::IXANY, InputFlags::IXON] {
        assert!(!set.input_flags.contains(flag), "{flag:?}");
    }
}

#[test]
fn a_read_with_nothing_to_read_returns_after_the_timeout() {
    within(a_read_with_nothing_to_read_returns_after_the_timeout_body);
}

fn a_read_with_nothing_to_read_returns_after_the_timeout_body() {
    let (mut port, _device) = pty();
    let start = Instant::now();
    assert_eq!(port.read(&mut [0_u8; 16]).unwrap(), 0);
    let waited = start.elapsed();
    assert!(waited >= READ_TIMEOUT.checked_div(2).unwrap(), "{waited:?}");
    assert!(waited < Duration::from_secs(2), "{waited:?}");
}

/// The settings of the ADR 0005 captures.
fn eu() -> RnodeConfig {
    RnodeConfig {
        region: Region::Eu868,
        channel: Channel {
            frequency_hz: 869_525_000,
            bandwidth: Bandwidth::Khz125,
        },
        spreading_factor: SpreadingFactor::new(8).unwrap(),
        coding_rate: CodingRate::Cr4_5,
        tx_power_dbm: 0,
        identification: None,
    }
}

#[test]
fn a_session_runs_over_the_port_to_a_configured_device() {
    within(a_session_runs_over_the_port_to_a_configured_device_body);
}

fn a_session_runs_over_the_port_to_a_configured_device_body() {
    let (mut port, mut device) = pty();
    // The device: answers detection and echoes every setting.
    thread::spawn(move || {
        let mut decoder = FrameDecoder::with_framing(Framing::Kiss, usize::MAX);
        let mut buf = [0_u8; 512];
        while let Ok(n @ 1..) = device.read(&mut buf) {
            for frame in decoder.push(&buf[..n]) {
                let answer = if frame == [0x08, 0x73] {
                    vec![0x08, 0x46]
                } else {
                    frame
                };
                if device.write_all(&Framing::Kiss.encode(&answer)).is_err() {
                    return;
                }
            }
        }
    });
    let mut session = Session::new(eu()).unwrap();
    let start = Instant::now();
    let mut configured = None;
    drive(
        &mut port,
        &mut session,
        &mut || start.elapsed(),
        // Detection waits 2 s; the settings then take moments, with room
        // for a loaded machine.
        Duration::from_secs(6),
        &mut |record| {
            if let Record::Event { at, event } = record {
                assert_eq!(event, Event::Configured);
                configured = Some(at);
            }
        },
    )
    .unwrap();
    assert!(session.is_configured());
    assert!(configured.is_some());
}
