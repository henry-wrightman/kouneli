//! Station identification on an amateur channel (spec §7, ADR 0015
//! decision 4, D106): the callsign an operator gives, the frame it goes in,
//! and the transmit gate, which sends no packet until the station has
//! identified, nor one that would end past the interval since it last did.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::num::NonZeroU32;
use core::time::Duration;

use kouneli_iface::radio::{
    AirtimeModel, BitRateAirtime, CALLSIGN_FRAME_LEN, Callsign, ChannelSpan, HostLink,
    IDENTIFICATION_INTERVAL, Identification, IdentificationError, Refusal, Region, TransmitGate,
};
use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

const MINUTE: Duration = Duration::from_secs(60);

fn callsign(text: &str) -> Callsign {
    Callsign::new(text).unwrap()
}

/// A data packet of `len` bytes: plain, which an amateur channel takes, or
/// encrypted to a single destination, which it doesn't.
fn data(destination_type: DestinationType, len: usize) -> Vec<u8> {
    let payload = vec![7; len.checked_sub(19).unwrap()];
    let flags = Flags {
        context_flag: false,
        propagation: Propagation::Broadcast,
        destination_type,
        packet_type: PacketType::Data,
    };
    let destination = Destination::from_bytes([3; 16]);
    Packet {
        flags,
        hops: 0,
        transport_id: None,
        destination,
        context: 0,
        payload: &payload,
    }
    .encode(MTU)
    .unwrap()
}

fn plain(len: usize) -> Vec<u8> {
    data(DestinationType::Plain, len)
}

/// 1,200 baud packet radio on 2 m, behind a 9,600 baud port, with no
/// callsign.
fn amateur() -> TransmitGate {
    let width_hz = NonZeroU32::new(12_500).unwrap();
    let channel = ChannelSpan {
        frequency_hz: 144_800_000,
        width_hz,
    };
    let airtime = AirtimeModel::BitRate(BitRateAirtime {
        bits_per_second: NonZeroU32::new(1_200).unwrap(),
        frame_overhead_bytes: 4,
        stuffing_percent: 20,
        keying: Duration::from_millis(300),
    });
    let link = HostLink {
        bits_per_second: NonZeroU32::new(9_600).unwrap(),
        device_delay: Duration::from_millis(50),
    };
    TransmitGate::with(Region::Amateur.rules(channel).unwrap(), airtime, link).unwrap()
}

/// The same, identifying as M0ABC every `interval`.
fn amateur_gate(interval: Duration) -> TransmitGate {
    amateur().identifying(Identification::new(callsign("M0ABC"), interval).unwrap())
}

#[test]
fn a_callsign_is_3_to_15_letters_digits_slashes_or_dashes() {
    for good in [
        "M0ABC",
        "W1AW/P",
        "G4XYZ-7",
        "k1abc",
        "EA8/DL1ABC/MM",
        "AB1",
    ] {
        assert_eq!(callsign(good).as_str(), good);
        assert_eq!(callsign(good).to_string(), good);
    }
    let fifteen = "VE3ABC/VE9-ABC1";
    assert_eq!(callsign(fifteen).as_str(), fifteen);
    let bad = [
        "",
        "AB",
        "VE3ABC/VE9-ABC12",
        "M0 ABC",
        "M0ABC\0",
        "M0ÄBC",
        "M0_ABC",
        "M0ABC\n",
    ];
    // And with no letter, or no digit.
    for bad in bad.into_iter().chain(["---", "1/2", "ABC/P"]) {
        assert_eq!(
            Callsign::new(bad),
            Err(IdentificationError::Callsign),
            "{bad:?}"
        );
    }
    let errors = [IdentificationError::Callsign, IdentificationError::Interval];
    let texts = errors.map(|error| error.to_string());
    assert!(texts[0].contains("callsign") && texts[1].contains("10 minutes"));
}

#[test]
fn the_frame_is_the_callsign_zero_padded_to_15_bytes() {
    // The reference's frame (ADR 0015, Observed), which other stations drop
    // as shorter than a packet header.
    assert_eq!(CALLSIGN_FRAME_LEN, 15);
    let mut expected = [0_u8; 15];
    expected[..5].copy_from_slice(b"M0ABC");
    assert_eq!(callsign("M0ABC").frame(), expected);
    assert_eq!(callsign("VE3ABC/VE9-ABC1").frame(), *b"VE3ABC/VE9-ABC1");
}

#[test]
fn the_interval_is_one_to_ten_minutes_ten_by_default() {
    assert_eq!(IDENTIFICATION_INTERVAL, 10 * MINUTE);
    let call = callsign("M0ABC");
    let default = Identification::with_default_interval(call);
    assert_eq!(
        (default.callsign(), default.interval()),
        (call, IDENTIFICATION_INTERVAL)
    );
    for good in [MINUTE, 5 * MINUTE, 10 * MINUTE] {
        assert_eq!(Identification::new(call, good).unwrap().interval(), good);
    }
    let millisecond = Duration::from_millis(1);
    for bad in [
        Duration::ZERO,
        MINUTE - millisecond,
        10 * MINUTE + millisecond,
    ] {
        let refused = Identification::new(call, bad);
        assert_eq!(refused, Err(IdentificationError::Interval), "{bad:?}");
    }
}

#[test]
fn no_packet_goes_before_the_station_identifies() {
    let mut gate = amateur_gate(10 * MINUTE);
    let packet = plain(100);
    // Nothing queued, nothing sent: nothing to identify for.
    assert!(!gate.wants_identification(Duration::ZERO, false));
    assert!(gate.wants_identification(Duration::ZERO, true));
    assert_eq!(
        gate.admit(&packet, Duration::ZERO),
        Err(Refusal::Unidentified)
    );
    // Refused packets, for want of identification or encrypted, aren't sent.
    let encrypted = data(DestinationType::Single, 100);
    assert_eq!(
        gate.admit(&encrypted, Duration::ZERO),
        Err(Refusal::Encrypted)
    );
    assert!(!gate.owes_identification());
    assert_eq!(gate.free_at(), Duration::ZERO);
    // The identification isn't a packet, but goes, charged its airtime.
    let (id, frame) = gate.identify(Duration::ZERO).unwrap();
    assert_eq!(frame, callsign("M0ABC").frame());
    assert_eq!(
        (id.start, id.airtime),
        (Duration::ZERO, gate.airtime(15).unwrap())
    );
    assert!(id.end > id.airtime);
    assert_eq!(gate.free_at(), id.end);
    // Then the packet, after it.
    assert!(!gate.wants_identification(id.end, true));
    assert_eq!(gate.admit(&packet, id.end).unwrap().start, id.end);
}

#[test]
fn while_active_it_identifies_on_the_interval() {
    let mut gate = amateur_gate(5 * MINUTE);
    let (id, _) = gate.identify(Duration::ZERO).unwrap();
    assert_eq!(gate.next_identification(), None);
    gate.admit(&plain(100), id.end).unwrap();
    // It has sent, so it owes an identification the interval after the
    // last, with or without more to send.
    assert_eq!(gate.next_identification(), Some(5 * MINUTE));
    let just_before = 5 * MINUTE - Duration::from_millis(1);
    assert!(!gate.wants_identification(just_before, false));
    // A queued packet could end past it, so it identifies first.
    assert!(!gate.wants_identification(4 * MINUTE, true));
    assert!(gate.wants_identification(just_before, true));
    assert_eq!(
        gate.admit(&plain(100), just_before),
        Err(Refusal::Unidentified)
    );
    assert!(gate.wants_identification(5 * MINUTE, false));
    let (again, _) = gate.identify(5 * MINUTE).unwrap();
    assert_eq!(again.start, 5 * MINUTE);
    assert_eq!(gate.next_identification(), None);
}

#[test]
fn a_packet_behind_others_must_end_by_the_interval() {
    let mut gate = amateur_gate(5 * MINUTE);
    let (id, _) = gate.identify(Duration::ZERO).unwrap();
    gate.admit(&plain(100), id.end).unwrap();
    // Booked behind each other from 10 s before the interval is out: each
    // is judged by when its booking ends, not when it is asked.
    let now = 5 * MINUTE - Duration::from_secs(10);
    let refusal = loop {
        if let Err(refusal) = gate.admit(&plain(400), now) {
            break refusal;
        }
    };
    assert_eq!(refusal, Refusal::Unidentified);
    let free_at = gate.free_at();
    assert!(free_at > now && free_at <= 5 * MINUTE);
    assert!(gate.wants_identification(now, true));
    // The identification follows the last, within the interval of the one
    // before.
    let (next, _) = gate.identify(now).unwrap();
    assert_eq!(next.start, free_at);
    assert!(!gate.wants_identification(next.end, true));
    gate.admit(&plain(400), next.end).unwrap();
}

#[test]
fn a_quiet_station_stops_identifying_and_identifies_again_before_it_sends() {
    let mut gate = amateur_gate(10 * MINUTE);
    let (id, _) = gate.identify(Duration::ZERO).unwrap();
    gate.admit(&plain(100), id.end).unwrap();
    let (last, _) = gate.identify(10 * MINUTE).unwrap();
    // Nothing sent since: no identification is owed, however long it waits.
    let hour = 6 * 10 * MINUTE;
    assert!(!gate.wants_identification(hour, false));
    assert!(!gate.owes_identification());
    assert_eq!(gate.next_identification(), None);
    // A packet after the interval waits for a fresh identification first.
    assert!(gate.wants_identification(hour, true));
    assert_eq!(gate.admit(&plain(100), hour), Err(Refusal::Unidentified));
    // Within the interval of the last, it needs none.
    let soon = last.end + MINUTE;
    assert!(!gate.wants_identification(soon, true));
    gate.admit(&plain(100), soon).unwrap();
    assert!(gate.owes_identification());
}

#[test]
fn it_owes_an_identification_at_the_end_once_it_has_transmitted() {
    let mut gate = amateur_gate(10 * MINUTE);
    assert!(!gate.owes_identification());
    let (id, _) = gate.identify(Duration::ZERO).unwrap();
    // Identifying alone isn't transmitting traffic.
    assert!(!gate.owes_identification());
    let slot = gate.admit(&plain(100), id.end).unwrap();
    assert!(gate.owes_identification());
    let (end, _) = gate.identify(slot.end).unwrap();
    assert_eq!(end.start, slot.end);
    assert!(!gate.owes_identification());
    // A gate given a callsign after it has sent owes one at once.
    let mut used = amateur();
    used.admit(&plain(100), Duration::ZERO).unwrap();
    let late = used.identifying(Identification::with_default_interval(callsign("M0ABC")));
    assert!(late.owes_identification());
}

#[test]
fn a_gate_without_a_callsign_never_identifies() {
    let mut gate = amateur();
    assert!(!gate.wants_identification(Duration::ZERO, true));
    assert_eq!(gate.identify(Duration::ZERO), Err(Refusal::NoCallsign));
    assert_eq!(gate.free_at(), Duration::ZERO);
    // Its callers refuse amateur use without one; the gate itself sends.
    gate.admit(&plain(100), Duration::ZERO).unwrap();
    assert!(!gate.owes_identification());
}

#[test]
fn a_refused_identification_changes_nothing() {
    let mut gate = amateur_gate(10 * MINUTE);
    let (id, _) = gate.identify(Duration::ZERO).unwrap();
    // Booked further ahead than the backlog allows.
    while gate.free_at() <= id.end + kouneli_iface::radio::MAX_BACKLOG {
        gate.admit(&plain(400), id.end).unwrap();
    }
    let free_at = gate.free_at();
    assert_eq!(gate.next_identification(), Some(10 * MINUTE));
    assert_eq!(gate.identify(id.end), Err(Refusal::Backlog));
    assert_eq!(gate.free_at(), free_at);
    assert!(gate.owes_identification());
    assert_eq!(gate.next_identification(), Some(10 * MINUTE));
}
