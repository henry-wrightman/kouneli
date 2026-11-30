//! The RNode session (ADR 0005, decision register D56): finding the device,
//! configuring it and checking each echo, with no I/O. A fake device answers
//! as the ADR 0005 captures did. The radio is never turned on until the
//! facts ADR 0005 marks *Hardware* are confirmed.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::time::Duration;

use kouneli_iface::radio::{
    Bandwidth, Callsign, Channel, CodingRate, Identification, Region, RegionError, SpreadingFactor,
};
use kouneli_iface::rnode::{
    ANSWER_TIMEOUT, Command, ConfigError, Event, OPEN_DELAY, RnodeConfig, Session, SessionError,
    encode_command,
};

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i.saturating_add(2)).unwrap(), 16).unwrap())
        .collect()
}

/// The settings of the ADR 0005 captures.
fn config() -> RnodeConfig {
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

/// The ADR 0005 settings on 70 cm, identifying as M0ABC.
fn amateur() -> RnodeConfig {
    let callsign = Callsign::new("M0ABC").unwrap();
    RnodeConfig {
        region: Region::Amateur,
        identification: Some(Identification::with_default_interval(callsign)),
        ..config()
    }
}

/// What the session writes after detection, in order: the radio off, then
/// the settings.
const SETTINGS: [Command; 6] = [
    Command::RadioState(false),
    Command::Frequency(869_525_000),
    Command::Bandwidth(125_000),
    Command::TxPower(0),
    Command::SpreadingFactor(8),
    Command::CodingRate(5),
];

const DETECTED: &str = "c00846c0";

/// A session past its open delay, having written the detect request.
fn detecting() -> Session {
    let mut session = Session::new(config()).unwrap();
    let out = session.on_tick(OPEN_DELAY);
    assert_eq!(out.write, hex("c00873c0"));
    session
}

/// Plays a device that echoes every setting, one read per frame. Returns
/// everything the session wrote and every event.
fn echo_all(session: &mut Session, now: Duration) -> (Vec<u8>, Vec<Event>) {
    assert_eq!(now, OPEN_DELAY);
    echo_all_from(session, hex(DETECTED))
}

/// Plays a device that echoes every setting, starting with `reply`.
fn echo_all_from(session: &mut Session, mut reply: Vec<u8>) -> (Vec<u8>, Vec<Event>) {
    let mut written = Vec::new();
    let mut events = Vec::new();
    while !reply.is_empty() {
        let out = session.on_read(&reply, OPEN_DELAY);
        events.extend(out.events);
        reply.clone_from(&out.write);
        written.extend(out.write);
    }
    (written, events)
}

#[test]
fn nothing_is_written_until_the_device_has_had_time_to_start() {
    let mut session = Session::new(config()).unwrap();
    assert_eq!(session.next_wake(), Some(OPEN_DELAY));
    let early = session.on_tick(OPEN_DELAY - Duration::from_millis(1));
    assert!(early.write.is_empty() && early.events.is_empty());
    assert_eq!(session.on_tick(OPEN_DELAY).write, hex("c00873c0"));
    assert_eq!(session.next_wake(), Some(OPEN_DELAY + ANSWER_TIMEOUT));
}

#[test]
fn a_device_that_echoes_every_setting_is_configured_with_its_radio_off() {
    let mut session = detecting();
    let (written, events) = echo_all(&mut session, OPEN_DELAY);
    let expected: Vec<u8> = SETTINGS.into_iter().flat_map(encode_command).collect();
    assert_eq!(written, expected);
    assert_eq!(events, [Event::Configured]);
    assert!(session.is_configured());
    assert_eq!(session.next_wake(), None);
    // ADR 0005: no radio is turned on until hardware confirms the protocol,
    // and it is turned off before anything else, so it is off however the
    // session ends.
    assert!(written.starts_with(&encode_command(Command::RadioState(false))));
    let on = encode_command(Command::RadioState(true));
    assert!(!written.windows(on.len()).any(|w| w == on.as_slice()));
}

#[test]
fn answers_split_across_reads_are_put_back_together() {
    let mut session = detecting();
    let mut stream = hex(DETECTED);
    for command in SETTINGS {
        stream.extend(encode_command(command));
    }
    let mut events = Vec::new();
    for byte in stream.clone() {
        events.extend(session.on_read(&[byte], OPEN_DELAY).events);
    }
    assert_eq!(events, [Event::Configured]);
    // And all in one read: each echo is checked in turn.
    let mut whole = detecting();
    assert_eq!(
        whole.on_read(&stream, OPEN_DELAY).events,
        [Event::Configured]
    );
}

#[test]
fn a_device_that_answers_detection_wrongly_is_refused() {
    let mut session = detecting();
    let out = session.on_read(&hex("c00847c0"), OPEN_DELAY);
    assert!(out.write.is_empty());
    assert_eq!(out.events, [Event::Failed(SessionError::NotAnRnode)]);
    assert_eq!(session.next_wake(), None);
    // A failed session acts on nothing more.
    let after = session.on_read(&hex(DETECTED), OPEN_DELAY);
    assert!(after.write.is_empty() && after.events.is_empty());
}

#[test]
fn a_device_that_stays_silent_fails_after_the_answer_timeout() {
    let mut session = detecting();
    let deadline = OPEN_DELAY + ANSWER_TIMEOUT;
    let waiting = session.on_tick(deadline - Duration::from_millis(1));
    assert!(waiting.events.is_empty());
    let out = session.on_tick(deadline);
    assert!(out.write.is_empty());
    assert_eq!(out.events, [Event::Failed(SessionError::NoAnswer)]);
    assert!(session.on_tick(deadline * 2).events.is_empty());
}

#[test]
fn each_setting_has_its_own_answer_timeout() {
    let mut session = detecting();
    let later = OPEN_DELAY + ANSWER_TIMEOUT - Duration::from_millis(1);
    let out = session.on_read(&hex(DETECTED), later);
    assert_eq!(out.write, encode_command(SETTINGS[0]));
    assert_eq!(session.next_wake(), Some(later + ANSWER_TIMEOUT));
    assert!(
        session
            .on_tick(later + ANSWER_TIMEOUT - Duration::from_millis(1))
            .events
            .is_empty()
    );
    assert_eq!(
        session.on_tick(later + ANSWER_TIMEOUT).events,
        [Event::Failed(SessionError::NoAnswer)]
    );
}

#[test]
fn an_answer_read_after_its_deadline_is_too_late() {
    let mut session = detecting();
    let late = OPEN_DELAY + ANSWER_TIMEOUT;
    let out = session.on_read(&hex(DETECTED), late);
    assert!(out.write.is_empty());
    assert_eq!(out.events, [Event::Failed(SessionError::NoAnswer)]);
    let mut on_time = detecting();
    let just = late - Duration::from_millis(1);
    assert_eq!(
        on_time.on_read(&hex(DETECTED), just).write,
        encode_command(SETTINGS[0])
    );
}

#[test]
fn a_report_of_another_setting_is_not_taken_as_the_echo() {
    let mut session = detecting();
    session.on_read(&hex(DETECTED), OPEN_DELAY);
    let other = encode_command(Command::Frequency(1));
    let out = session.on_read(&other, OPEN_DELAY);
    assert!(out.write.is_empty());
    assert_eq!(out.events, [Event::Other { command: 0x01 }]);
    let (_, events) = echo_all_from(&mut session, encode_command(SETTINGS[0]));
    assert_eq!(events, [Event::Configured]);
}

#[test]
fn a_setting_echoed_with_another_value_fails_the_session() {
    let mut session = detecting();
    session.on_read(&hex(DETECTED), OPEN_DELAY);
    session.on_read(&encode_command(SETTINGS[0]), OPEN_DELAY);
    // Such as a device that rounds the frequency (ADR 0005).
    let wrong = Command::Frequency(869_525_100);
    let out = session.on_read(&encode_command(wrong), OPEN_DELAY);
    assert!(out.write.is_empty());
    assert_eq!(
        out.events,
        [Event::Failed(SessionError::Mismatch {
            sent: SETTINGS[1],
            got: wrong,
        })]
    );
    assert!(!session.is_configured());
}

#[test]
fn unknown_frames_are_named_and_malformed_ones_counted() {
    let mut session = detecting();
    let noise = session.on_read(&hex("c023ff01c0c00602c0c0db01c0"), OPEN_DELAY);
    assert!(noise.write.is_empty());
    assert_eq!(noise.events, [Event::Other { command: 0x23 }]);
    assert_eq!(session.bad_frames(), 2, "a bad radio state, a bad escape");
    let (_, events) = echo_all(&mut session, OPEN_DELAY);
    assert_eq!(events, [Event::Configured]);
    // A wrong detect answer is fatal only while detecting.
    let late = session.on_read(&hex("c00847c0"), OPEN_DELAY);
    assert!(late.events.is_empty());
    assert_eq!(session.bad_frames(), 3);
}

#[test]
fn packets_are_taken_only_from_a_configured_device() {
    let mut session = detecting();
    let early = session.on_read(&hex("c0000102c0"), OPEN_DELAY);
    assert_eq!(early.events, [Event::Other { command: 0x00 }]);
    echo_all(&mut session, OPEN_DELAY);
    let out = session.on_read(&hex("c0000102c0"), OPEN_DELAY);
    assert_eq!(out.events, [Event::Packet(vec![0x01, 0x02])]);
}

#[test]
fn radio_1_an_rnode_on_a_channel_outside_its_region_is_never_configured() {
    let mut outside = config();
    outside.channel.frequency_hz = 915_000_000;
    assert_eq!(
        Session::new(outside).err(),
        Some(ConfigError::Region(RegionError::OutsideBand {
            frequency_hz: 915_000_000
        }))
    );
    let mut too_high = amateur();
    too_high.channel.frequency_hz = 5_760_000_000;
    assert_eq!(
        Session::new(too_high).err(),
        Some(ConfigError::Frequency {
            frequency_hz: 5_760_000_000
        })
    );
}

#[test]
fn the_session_reports_the_rules_its_channel_gets() {
    let session = Session::new(amateur()).unwrap();
    assert!(!session.rules().encryption);
    let eu = Session::new(config()).unwrap();
    assert_eq!(eu.rules(), Region::Eu868.rules(config().channel).unwrap());
}

#[test]
fn an_amateur_rnode_needs_a_callsign_and_no_other_takes_one() {
    // Spec §7: amateur use needs the operator's callsign to identify with.
    let anonymous = RnodeConfig {
        identification: None,
        ..amateur()
    };
    assert_eq!(Session::new(anonymous).err(), Some(ConfigError::Amateur));
    assert_eq!(anonymous.gate().err(), Some(ConfigError::Amateur));
    assert!(Session::new(amateur()).is_ok());
    // Anywhere else a callsign is refused, not ignored (D106).
    let ism = RnodeConfig {
        region: Region::Eu868,
        ..amateur()
    };
    let refused = Some(ConfigError::CallsignOutsideAmateur);
    assert_eq!(Session::new(ism).err(), refused);
    assert_eq!(ism.gate().err(), refused);
}

#[test]
fn errors_say_what_went_wrong() {
    let mismatch = SessionError::Mismatch {
        sent: Command::TxPower(0),
        got: Command::TxPower(2),
    };
    for (text, word) in [
        (SessionError::NoAnswer.to_string(), "answer"),
        (SessionError::NotAnRnode.to_string(), "RNode"),
        (mismatch.to_string(), "TxPower(2)"),
        (
            ConfigError::Frequency { frequency_hz: 7 }.to_string(),
            "7 Hz",
        ),
        (ConfigError::Amateur.to_string(), "callsign"),
        (ConfigError::CallsignOutsideAmateur.to_string(), "amateur"),
        (ConfigError::IntervalTooShort.to_string(), "interval"),
    ] {
        assert!(text.contains(word), "{text}");
    }
}

#[test]
fn a_data_frame_is_at_most_a_packet_with_no_access_code() {
    let mut session = detecting();
    echo_all(&mut session, OPEN_DELAY);
    let frame = |len: usize| [&[0xc0, 0x00][..], &vec![0x41; len], &[0xc0]].concat();
    let events = session.on_read(&frame(500), OPEN_DELAY).events;
    assert_eq!(events, [Event::Packet(vec![0x41; 500])]);
    assert!(session.on_read(&frame(501), OPEN_DELAY).events.is_empty());
}
