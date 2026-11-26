//! What a KISS TNC's link may be (ADR 0015, D103): the allowance for its
//! channel access, and the configurations and software TNCs refused before
//! anything opens. Invariant RADIO-1.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::io::ErrorKind;
use std::net::SocketAddr;

use core::num::NonZeroU32;
use core::time::Duration;

use kouneli_iface::kiss::{
    CHANNEL_ACCESS_BASE, Kiss, KissConfig, KissConfigError, KissLink, TncSettings, channel_access,
    connect_tnc,
};
use kouneli_iface::radio::{ChannelSpan, Region};
use kouneli_types::limits::MTU;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn tnc(persistence: u8, slot_time: Duration) -> TncSettings {
    TncSettings {
        tx_delay: ms(300),
        persistence,
        slot_time,
        tx_tail: ms(30),
    }
}

fn config(flow_control: bool) -> KissConfig {
    KissConfig {
        region: Region::Eu868,
        channel: ChannelSpan {
            frequency_hz: 869_525_000,
            width_hz: NonZeroU32::new(25_000).unwrap(),
        },
        bits_per_second: NonZeroU32::new(9_600).unwrap(),
        tx_power_dbm: 14,
        tnc: tnc(100, ms(40)),
        flow_control,
        max_frame: MTU,
        identification: None,
    }
}

#[test]
fn radio_1_the_channel_access_allowance_covers_the_tncs_persistence() {
    // It sends at once with chance 101 in 256, else waits a slot: 9 waits
    // to have sent with 99% chance, a slot more for TNCs that wait before
    // every draw, after 50 ms for the TNC itself.
    assert_eq!(channel_access(&tnc(100, ms(40))), Some(ms(450)));
    assert_eq!(channel_access(&tnc(255, ms(40))), Some(ms(90)));
    assert_eq!(
        channel_access(&tnc(0, Duration::ZERO)),
        Some(CHANNEL_ACCESS_BASE)
    );
    // Slots count as the TNC is sent them, rounded up to 10 ms.
    assert_eq!(channel_access(&tnc(100, ms(35))), Some(ms(450)));
    // 1 in 256 a slot would need over 47 s: refused, not capped.
    assert_eq!(channel_access(&tnc(0, ms(40))), None);
    let mut slow = config(false);
    slow.tnc = tnc(0, ms(40));
    assert_eq!(
        Kiss::new(slow, KissLink::Tcp).err(),
        Some(KissConfigError::ChannelAccess)
    );
}

#[test]
fn a_configuration_the_region_refuses_or_a_remote_tnc_starts_nothing() {
    let mut amateur = config(false);
    amateur.region = Region::Amateur;
    let serial = KissLink::Serial {
        baud: NonZeroU32::new(9_600).unwrap(),
    };
    assert_eq!(
        Kiss::new(amateur, serial).err(),
        Some(KissConfigError::Amateur)
    );
    assert!(Kiss::new(config(false), serial).is_ok());
    let remote: SocketAddr = "192.0.2.1:8001".parse().unwrap();
    assert_eq!(
        connect_tnc(remote).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}
