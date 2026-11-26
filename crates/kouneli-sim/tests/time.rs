//! Simulated time never goes backwards: a link, channel or radio refuses a
//! time earlier than one it has already used, and changes nothing.

// Marks the helpers below as test code, so Clippy lets them unwrap.
#![cfg(test)]

use core::time::Duration;
use kouneli_sim::{
    Channel, ChannelConfig, ClockError, Link, LinkConfig, Ppm, Radio, RadioConfig, SendError,
    SimInstant, SimRng,
};

fn at_ms(ms: u64) -> SimInstant {
    SimInstant::from_start(Duration::from_millis(ms))
}

fn backwards(now: u64, requested: u64) -> ClockError {
    ClockError::Backwards {
        now: at_ms(now),
        requested: at_ms(requested),
    }
}

#[test]
fn a_link_refuses_an_earlier_send_or_poll() {
    let mut config = LinkConfig::new(4, 8);
    config.base_delay = Duration::from_millis(5);
    let mut l = Link::new(config, SimRng::new(0)).unwrap();
    l.send(at_ms(10), vec![1]).unwrap();
    let before = l.stats();
    assert_eq!(
        l.send(at_ms(9), vec![2]),
        Err(SendError::Clock(backwards(10, 9)))
    );
    assert_eq!(l.poll(at_ms(9)), Err(backwards(10, 9)));
    assert_eq!((l.stats(), l.in_flight()), (before, 1));
    // The same time again is fine.
    l.send(at_ms(10), vec![3]).unwrap();
    assert!(l.poll(at_ms(15)).unwrap().is_some());
    assert_eq!(
        l.send(at_ms(14), vec![4]),
        Err(SendError::Clock(backwards(15, 14)))
    );
}

#[test]
fn a_refused_send_still_uses_its_time() {
    let mut l = Link::new(LinkConfig::new(1, 8), SimRng::new(0)).unwrap();
    assert!(l.send(at_ms(5), vec![0; 9]).is_err());
    assert_eq!(l.poll(at_ms(4)), Err(backwards(5, 4)));
}

fn channel() -> Channel {
    let config = ChannelConfig {
        capacity: 4,
        max_frame_bytes: 8,
        loss: Ppm::ZERO,
        base_delay: Duration::from_millis(1),
        jitter: Duration::ZERO,
    };
    Channel::new(config, SimRng::new(0)).unwrap()
}

#[test]
fn a_radio_refuses_a_time_another_channel_already_used() {
    let new_radio = || Radio::new(RadioConfig::new(4)).unwrap();
    let (mut a, mut b, mut c) = (new_radio(), new_radio(), new_radio());
    let (mut ab, mut ac, mut cb) = (channel(), channel(), channel());
    ab.send(&mut a, &mut b, at_ms(100), vec![0]).unwrap();
    assert_eq!((a.now(), b.now()), (at_ms(100), at_ms(100)));
    // A fresh channel can't take a sender or a receiver back in time.
    let refused = Err(SendError::Clock(backwards(100, 50)));
    assert_eq!(ac.send(&mut a, &mut c, at_ms(50), vec![0]), refused);
    assert_eq!(cb.send(&mut c, &mut b, at_ms(50), vec![0]), refused);
    assert_eq!(a.stats().transmitted, 1);
    assert_eq!(c.stats().transmitted, 0);
    assert_eq!(c.now(), SimInstant::ZERO, "a refused call moves nothing");
    assert_eq!((ac.in_flight(), cb.in_flight()), (0, 0));
    assert!(ac.send(&mut a, &mut c, at_ms(100), vec![0]).is_ok());
}

#[test]
fn a_delivery_moves_the_receiving_radio_in_time() {
    let new_radio = || Radio::new(RadioConfig::new(4)).unwrap();
    let (mut a, mut b) = (new_radio(), new_radio());
    let (mut ba, mut ab) = (channel(), channel());
    ba.send(&mut b, &mut a, at_ms(0), vec![0]).unwrap();
    assert!(ba.poll(&mut a, at_ms(100)).unwrap().is_some());
    assert_eq!(a.now(), at_ms(100));
    // A can't answer before it received the frame.
    let refused = Err(SendError::Clock(backwards(100, 1)));
    assert_eq!(ab.send(&mut a, &mut b, at_ms(1), vec![0]), refused);
    assert_eq!(ba.poll(&mut a, at_ms(99)), Err(backwards(100, 99)));
}
