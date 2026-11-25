//! Time on a shared LoRa channel (D82, D85): packets longer than a LoRa
//! frame take the airtime of their parts, and a radio's turnaround lets a
//! listener sense what starts meanwhile.

// Marks the helpers below as test code, so Clippy lets them unwrap and index.
#![cfg(test)]

use kouneli_sim::{Access, AirError, AirRadioConfig, SendError, SimInstant};

mod air_common;

use air_common::{FRAME, LISTEN, after, air, at_ms, heard, lora, mesh, radios, send, stats};

#[test]
fn a_packet_longer_than_a_lora_frame_takes_the_airtime_of_its_parts() {
    // As an RNode sends it: parts of at most one LoRa frame, each with room
    // for the device's header (D85).
    let mut air = air(Access::Aloha, 1);
    let ids = radios(&mut air, 2);
    mesh(&mut air, &ids);
    air.send_packet(ids[0], at_ms(0), vec![7; 400]).unwrap();
    let parts = lora().time_on_air(255).unwrap() + lora().time_on_air(4 + 400 - 251).unwrap();
    assert_eq!(stats(&air, ids[0]).airtime, parts);
    let end = SimInstant::from_start(parts);
    assert_eq!(heard(&mut air, ids[1], end), vec![(ids[0], 7, end)]);
    let too_long = air.send_packet(ids[0], end, vec![0; 501]);
    assert!(matches!(
        too_long,
        Err(AirError::Send(SendError::FrameTooLarge { .. }))
    ));
    assert!(matches!(
        air.send(ids[0], end, vec![0; 256]),
        Err(AirError::Send(_))
    ));
}

#[test]
fn a_turnaround_lets_a_listener_sense_a_frame_that_starts_meanwhile() {
    // b answers a's first frame the moment it ends, as a's second starts.
    // With no turnaround the two start together and collide at c; with an
    // RNode's, b senses a's second frame and waits (D85).
    for (config, collided) in [
        (AirRadioConfig::new(4, 4), 2),
        (AirRadioConfig::rnode(4, 4), 0),
    ] {
        let mut air = air(LISTEN, 1);
        let ids: Vec<_> = (0..3).map(|_| air.add_radio(config).unwrap()).collect();
        mesh(&mut air, &ids);
        send(&mut air, ids[0], 0, 1);
        send(&mut air, ids[0], 0, 2);
        // a's first frame ends one airtime after its turnaround.
        let first_end = after(1).checked_add(config.turnaround).unwrap();
        air.send(ids[1], first_end, vec![3; FRAME]).unwrap();
        heard(&mut air, ids[2], after(6));
        assert_eq!(stats(&air, ids[2]).collided, collided);
        // With a turnaround, b sensed a's second frame and waited.
        assert_eq!(stats(&air, ids[1]).deferred, u64::from(collided == 0));
    }
}
