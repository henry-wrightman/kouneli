//! The KISS session (ADR 0015 decision 3, D101, D102), with no I/O: the
//! configuration a region must allow, the TNC settings written at start,
//! one data frame on port 0 per packet, READY flow control, and what is
//! dropped and counted from the TNC. The bytes are those the reference was
//! observed to send (ADR 0015, "Observed"). Invariants RADIO-1 and
//! CRYPTO-1.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::num::NonZeroU32;
use core::time::Duration;

use kouneli_iface::kiss::{
    KissConfig, KissConfigError, KissSendError, KissSession, OPEN_DELAY, READY_TIMEOUT, TncSettings,
};
use kouneli_iface::radio::{
    Callsign, ChannelSpan, DutyCycleError, HostLink, Identification, Refusal, Region, RegionError,
};
use kouneli_types::limits::MTU;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// A 12.5 kHz channel in the EU's 10% sub-band, at 1,200 baud, with the
/// TNC settings the reference was observed with.
fn config(flow_control: bool) -> KissConfig {
    KissConfig {
        region: Region::Eu868,
        channel: ChannelSpan {
            frequency_hz: 869_525_000,
            width_hz: NonZeroU32::new(12_500).unwrap(),
        },
        bits_per_second: NonZeroU32::new(1_200).unwrap(),
        tx_power_dbm: 14,
        tnc: TncSettings {
            tx_delay: ms(300),
            persistence: 100,
            slot_time: ms(40),
            tx_tail: ms(30),
        },
        flow_control,
        max_frame: MTU,
        identification: None,
    }
}

/// A session past its start, with what it wrote then.
fn started(flow_control: bool) -> (KissSession, Vec<u8>) {
    let mut session = KissSession::new(config(flow_control)).unwrap();
    let written = session.on_tick(OPEN_DELAY).writes;
    assert!(session.is_configured());
    (session, written)
}

fn hex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn radio_1_a_configuration_the_region_refuses_is_refused() {
    let mut outside = config(false);
    outside.channel.frequency_hz = 915_000_000;
    assert_eq!(
        KissSession::new(outside).err(),
        Some(KissConfigError::Region(RegionError::OutsideBand {
            frequency_hz: 915_000_000
        }))
    );
    // §7's 500 mW at 869.4–869.65 MHz is 26 whole dBm. Kouneli can't set a
    // TNC's power, so the operator's declaration is what is checked.
    let mut loud = config(false);
    loud.tx_power_dbm = 27;
    assert_eq!(
        KissSession::new(loud).err(),
        Some(KissConfigError::TxPower {
            dbm: 27,
            max_dbm: 26
        })
    );
}

#[test]
fn crypto_1_the_amateur_region_is_refused_without_a_callsign() {
    let mut amateur = config(false);
    amateur.region = Region::Amateur;
    assert_eq!(
        KissSession::new(amateur).err(),
        Some(KissConfigError::Amateur)
    );
}

#[test]
fn an_amateur_tnc_needs_a_callsign_and_a_licence_free_one_takes_none() {
    let call = Identification::with_default_interval(Callsign::new("M0ABC").unwrap());
    let mut amateur = config(false);
    amateur.region = Region::Amateur;
    amateur.identification = Some(call);
    assert!(KissSession::new(amateur).is_ok());
    let link = HostLink {
        bits_per_second: NonZeroU32::new(9_600).unwrap(),
        device_delay: ms(50),
    };
    assert!(
        amateur
            .gate(link)
            .unwrap()
            .wants_identification(ms(0), true)
    );
    // A callsign on a licence-free channel is a mistake, not identification.
    let mut eu = config(false);
    eu.identification = Some(call);
    assert_eq!(
        KissSession::new(eu).err(),
        Some(KissConfigError::CallsignOutsideAmateur)
    );
    assert_eq!(
        eu.gate(link).err(),
        Some(KissConfigError::CallsignOutsideAmateur)
    );
    assert!(
        KissConfigError::CallsignOutsideAmateur
            .to_string()
            .contains("amateur")
    );
    assert!(KissConfigError::Amateur.to_string().contains("callsign"));
}

#[test]
fn a_tnc_that_cant_take_a_whole_packet_or_settings_it_cant_hold_are_refused() {
    let mut small = config(false);
    small.max_frame = 330;
    assert_eq!(
        KissSession::new(small).err(),
        Some(KissConfigError::FrameTooSmall { max_frame: 330 })
    );
    // Delays go in 10 ms units, at most 255 of them.
    let mut slow = config(false);
    slow.tnc.tx_delay = ms(2_551);
    assert_eq!(
        KissSession::new(slow).err(),
        Some(KissConfigError::Setting { setting: 0x01 })
    );
    let mut tail = config(false);
    tail.tnc.tx_tail = ms(2_600);
    assert_eq!(
        KissSession::new(tail).err(),
        Some(KissConfigError::Setting { setting: 0x04 })
    );
    let mut longest = config(false);
    longest.tnc.slot_time = ms(2_550);
    // Sending at once, so its channel access stays within the cap (D103).
    longest.tnc.persistence = 255;
    assert!(KissSession::new(longest).is_ok());
}

#[test]
fn the_tnc_settings_go_once_the_tnc_has_woken_with_full_duplex_off() {
    let mut session = KissSession::new(config(false)).unwrap();
    let before = OPEN_DELAY.checked_sub(ms(1)).unwrap();
    assert!(session.on_tick(before).writes.is_empty());
    assert_eq!(session.next_wake(), Some(OPEN_DELAY));
    assert!(!session.is_configured());
    let written = session.on_tick(OPEN_DELAY).writes;
    // TX delay, persistence, slot time, TX tail, full duplex off.
    assert_eq!(written, hex("c0011ec0c00264c0c00304c0c00403c0c00500c0"));
    assert!(
        session
            .on_tick(OPEN_DELAY.checked_mul(2).unwrap())
            .writes
            .is_empty()
    );
}

#[test]
fn with_flow_control_the_ready_command_follows_the_settings() {
    let (_, written) = started(true);
    assert_eq!(
        written,
        hex("c0011ec0c00264c0c00304c0c00403c0c00500c0c00f01c0")
    );
}

#[test]
fn radio_1_delays_round_up_to_the_next_10_ms_and_are_charged_as_sent() {
    let mut odd = config(false);
    odd.tnc.tx_delay = ms(301);
    odd.tnc.tx_tail = Duration::from_micros(500);
    let mut session = KissSession::new(odd).unwrap();
    let written = session.on_tick(OPEN_DELAY).writes;
    assert_eq!(&written[..4], hex("c0011fc0"), "310 ms");
    assert_eq!(&written[12..16], hex("c00401c0"), "10 ms, not 0");
    // The TNC keys for what it is sent, so that is what is charged.
    assert_eq!(odd.airtime().keying, ms(320));
    let mut over = config(false);
    over.tnc.tx_delay = ms(2_550).checked_add(Duration::from_micros(1)).unwrap();
    assert_eq!(
        KissSession::new(over).err(),
        Some(KissConfigError::Setting { setting: 0x01 })
    );
}

#[test]
fn each_packet_is_one_escaped_data_frame_on_port_0() {
    let packet = [0x01, 0xC0, 0x00, 0xDB, 0x07];
    let frame = KissSession::frame(&packet).unwrap();
    assert_eq!(frame, hex("c00001dbdc00dbdd07c0"));
    let framed = KissSession::frame(&[0x01; MTU]).unwrap();
    assert_eq!(framed.len(), MTU.checked_add(3).unwrap());
    let over = MTU.checked_add(1).unwrap();
    assert_eq!(
        KissSession::frame(&vec![0x01; over]),
        Err(KissSendError::TooLong { len: over })
    );
    assert_eq!(KissSession::frame(&[]), Err(KissSendError::Empty));
    // Without flow control, nothing holds the next: the gate spaces them.
    let (mut session, _) = started(false);
    session.sent(OPEN_DELAY);
    assert!(session.can_send(OPEN_DELAY));
    assert_eq!(session.next_wake(), None);
}

#[test]
fn nothing_is_sent_before_the_settings_but_packets_come_up_from_the_start() {
    let mut session = KissSession::new(config(false)).unwrap();
    assert!(!session.can_send(Duration::ZERO));
    let mut frame = hex("c000");
    frame.extend([0x01; 40]);
    frame.push(0xC0);
    // The TNC is in KISS mode already, whatever it's been set.
    assert_eq!(session.on_read(&frame, Duration::ZERO).packets.len(), 1);
}

#[test]
fn with_flow_control_one_frame_waits_for_the_tncs_ready() {
    let (mut session, _) = started(true);
    let now = OPEN_DELAY;
    assert!(session.can_send(now));
    session.sent(now);
    assert!(!session.can_send(now));
    // The TNC's READY, as the observed rig sent it, in two reads.
    let later = now.checked_add(ms(200)).unwrap();
    assert!(session.on_read(&hex("c00f"), later).packets.is_empty());
    assert!(!session.can_send(later));
    session.on_read(&hex("01c0"), later);
    assert!(session.can_send(later));
    assert_eq!(session.next_wake(), None);
    // On another port too, as the reference takes it; but not empty.
    session.sent(later);
    session.on_read(&hex("c00fc0"), later);
    assert!(!session.can_send(later), "an empty READY releases nothing");
    session.on_read(&hex("c01f01c0"), later);
    assert!(session.can_send(later));
    let stats = session.stats();
    assert_eq!(
        (stats.ready, stats.commands, stats.ready_timeouts),
        (2, 1, 0)
    );
}

#[test]
fn a_ready_that_never_comes_releases_the_next_frame_after_the_timeout() {
    let (mut session, _) = started(true);
    let now = OPEN_DELAY;
    session.sent(now);
    let deadline = now.checked_add(READY_TIMEOUT).unwrap();
    assert_eq!(session.next_wake(), Some(deadline));
    let just_before = deadline.checked_sub(ms(1)).unwrap();
    session.on_tick(just_before);
    assert!(!session.can_send(just_before));
    // At the deadline, with no tick first.
    assert!(session.can_send(deadline));
    session.on_tick(deadline);
    assert_eq!(session.stats().ready_timeouts, 1);
    assert_eq!(session.next_wake(), None);
}

#[test]
fn a_late_ready_ends_its_wait_as_a_timeout_first() {
    let (mut session, _) = started(true);
    session.sent(OPEN_DELAY);
    let late = OPEN_DELAY.checked_add(READY_TIMEOUT).unwrap();
    session.on_read(&hex("c00f01c0"), late);
    let stats = session.stats();
    assert_eq!((stats.ready_timeouts, stats.ready), (1, 1));
    assert!(session.can_send(late));
}

#[test]
fn a_late_ready_for_one_frame_releases_the_next() {
    // READY carries no sequence, so it can't tell which frame it answers.
    let (mut session, _) = started(true);
    session.sent(OPEN_DELAY);
    let late = OPEN_DELAY.checked_add(READY_TIMEOUT).unwrap();
    assert!(session.can_send(late));
    session.sent(late);
    assert!(!session.can_send(late));
    session.on_read(&hex("c00f01c0"), late);
    assert!(session.can_send(late));
}

#[test]
fn a_ready_not_awaited_doesnt_release_the_next_frame() {
    let (mut session, _) = started(true);
    session.on_read(&hex("c00f01c0"), OPEN_DELAY);
    assert_eq!(session.stats().ready, 1);
    session.sent(OPEN_DELAY);
    assert!(!session.can_send(OPEN_DELAY), "the wait is still armed");
}

#[test]
fn data_on_port_0_goes_up_and_everything_else_is_counted() {
    let (mut session, _) = started(false);
    let packet: Vec<u8> = (0..40_u8).collect();
    let mut stream = Vec::new();
    // A packet on port 0, split by a read below.
    stream.extend(hex("c000"));
    stream.extend(&packet);
    stream.push(0xC0);
    // Data on port 1, a command, and another station's identification:
    // "AMI0TST" padded with zeros to 15 bytes, as the reference sends it.
    stream.extend(hex("c0100102030405060708090a0b0c0d0e0f101112131415c0"));
    stream.extend(hex("c00605c0"));
    stream.extend(hex("c000414d49305453540000000000000000c0"));
    // A short frame that is no identification, and a bad escape.
    stream.extend(hex("c000fffefdc0"));
    stream.extend(hex("c00001dbffc0"));
    let (first, rest) = stream.split_at(10);
    let mut packets = session.on_read(first, OPEN_DELAY).packets;
    packets.extend(session.on_read(rest, OPEN_DELAY).packets);
    assert_eq!(packets, [packet]);
    let stats = session.stats();
    assert_eq!(stats.packets, 1);
    assert_eq!(stats.other_ports, 1);
    assert_eq!(stats.commands, 1);
    assert_eq!(stats.identifications, 1);
    assert_eq!(stats.malformed, 2, "the short frame and the bad escape");
}

#[test]
fn callsigns_long_unpadded_or_with_spaces_are_identifications_too() {
    let (mut session, _) = started(false);
    // "AMI0TESTSTATION", 15 bytes, as the reference sent it unpadded.
    session.on_read(&hex("c000414d49305445535453544154494f4ec0"), OPEN_DELAY);
    // "AMI 0 ÅS", UTF-8, padded.
    session.on_read(&hex("c000414d49203020c38553000000c0"), OPEN_DELAY);
    // A control character makes it malformed.
    session.on_read(&hex("c000414d490a3000c0"), OPEN_DELAY);
    let stats = session.stats();
    assert_eq!((stats.identifications, stats.malformed), (2, 1));
}

#[test]
fn radio_1_airtime_comes_from_the_bit_rate_and_the_tncs_keying() {
    let airtime = config(false).airtime();
    // TX delay and tail key the transmitter around every frame.
    assert_eq!(airtime.keying, ms(330));
    // (96 + 4) bytes, 960 bits with a fifth for stuffing, at 1,200 baud.
    assert_eq!(airtime.time_on_air(96), ms(1_130));
}

#[test]
fn radio_1_the_tncs_gate_keeps_the_regions_airtime_limit() {
    let link = HostLink {
        bits_per_second: NonZeroU32::new(9_600).unwrap(),
        device_delay: ms(50),
    };
    let mut gate = config(false).gate(link).unwrap();
    let packet = vec![0x01; 96];
    // Each frame is charged its write at 9,600 baud (195 bytes, 203.125
    // ms), the 50 ms allowance and 1,130 ms on air: 1.383125 s. The 10%
    // sub-band allows 360 s an hour: 260 frames.
    let mut admitted = 0_u32;
    let refused = loop {
        match gate.admit(&packet, gate.free_at()) {
            Ok(_) => admitted = admitted.checked_add(1).unwrap(),
            Err(refusal) => break refusal,
        }
        assert!(admitted < 1_000, "never refused");
    };
    assert_eq!(refused, Refusal::Airtime(DutyCycleError::Exceeded));
    assert_eq!(admitted, 260);
    // A configuration the session refuses gets no gate either.
    let mut small = config(false);
    small.max_frame = 256;
    assert_eq!(
        small.gate(link).err(),
        Some(KissConfigError::FrameTooSmall { max_frame: 256 })
    );
}
