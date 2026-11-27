//! `kounelid run`'s KISS flags (D104): the port, every setting that decides what
//! is legal given once, the TNC's settings with their defaults, and the
//! region's rules checked before anything starts.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::time::Duration;

use kouneli_iface::kiss::{KissConfig, KissConfigError, TncSettings};
use kouneli_iface::radio::{ChannelSpan, Region, RegionError};
use kouneli_runner::KissPort;

use super::{
    BAUD, BIT_RATE, FLAGS, FREQUENCY, KISS, KISS_TCP, MAX_FRAME, PERSISTENCE, REGION, REQUIRED,
    SLOT_TIME, TX_DELAY, TX_POWER, WIDTH,
};
use crate::cli::{ArgsError, Command, parse};

const SERIAL: &str = "--kiss /dev/ttyUSB1 --kiss-baud 9600 --kiss-region eu868 \
                      --kiss-frequency 869525000 --kiss-width 25000 --kiss-bit-rate 9600 \
                      --kiss-tx-power 14 --kiss-max-frame 500";

fn run(flags: &str) -> Result<Option<(KissPort, KissConfig)>, ArgsError> {
    let line = format!("run --data d {flags}");
    parse(line.split_whitespace().map(str::to_owned)).map(|command| match command {
        Command::Run(config) => config.kiss.map(|kiss| *kiss),
        _ => panic!("not run"),
    })
}

fn nonzero(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

#[test]
fn a_kiss_tnc_takes_every_setting_and_the_tncs_defaults() {
    let (port, config) = run(SERIAL).unwrap().unwrap();
    assert_eq!(
        port,
        KissPort::Serial {
            path: PathBuf::from("/dev/ttyUSB1"),
            baud: nonzero(9_600),
        }
    );
    assert_eq!(
        config,
        KissConfig {
            region: Region::Eu868,
            channel: ChannelSpan {
                frequency_hz: 869_525_000,
                width_hz: nonzero(25_000),
            },
            bits_per_second: nonzero(9_600),
            tx_power_dbm: 14,
            tnc: TncSettings {
                tx_delay: Duration::from_millis(300),
                persistence: 63,
                slot_time: Duration::from_millis(100),
                tx_tail: Duration::from_millis(30),
            },
            flow_control: false,
            max_frame: 500,
            identification: None,
        }
    );
    assert_eq!(run("").unwrap(), None, "no TNC without --kiss");
}

#[test]
fn a_software_tnc_and_the_tncs_settings_and_flow_control_can_be_given() {
    let tcp = SERIAL.replace(
        "--kiss /dev/ttyUSB1 --kiss-baud 9600",
        "--kiss-tcp 127.0.0.1:8001",
    );
    let flags = format!(
        "{tcp} --kiss-tx-delay 250 --kiss-persistence 127 --kiss-slot-time 50 \
         --kiss-tx-tail 20 --kiss-flow-control"
    );
    let (port, config) = run(&flags).unwrap().unwrap();
    assert_eq!(port, KissPort::Tcp("127.0.0.1:8001".parse().unwrap()));
    assert_eq!(
        config.tnc,
        TncSettings {
            tx_delay: Duration::from_millis(250),
            persistence: 127,
            slot_time: Duration::from_millis(50),
            tx_tail: Duration::from_millis(20),
        }
    );
    assert!(config.flow_control);
}

#[test]
fn every_setting_that_decides_what_is_legal_must_be_given() {
    for missing in REQUIRED {
        let flags: Vec<&str> = SERIAL.split_whitespace().collect();
        let kept: Vec<&str> = flags
            .chunks(2)
            .filter(|pair| pair[0] != missing)
            .flatten()
            .copied()
            .collect();
        assert_eq!(
            run(&kept.join(" ")),
            Err(ArgsError::KissNeeds(missing)),
            "{missing}"
        );
    }
}

#[test]
fn settings_without_a_tnc_are_refused() {
    assert_eq!(run("--kiss-region eu868"), Err(ArgsError::NoKiss(REGION)));
    assert_eq!(
        run("--kiss-flow-control"),
        Err(ArgsError::NoKiss("--kiss-flow-control"))
    );
}

#[test]
fn values_that_dont_parse_or_cant_be_used_are_refused() {
    for (flag, value) in [
        (KISS_TCP, "localhost:8001"),
        (KISS_TCP, "192.0.2.1:8001"),
        (BAUD, "12345"),
        (BAUD, "0"),
        (REGION, "eu433"),
        (FREQUENCY, "869.525"),
        (WIDTH, "0"),
        (BIT_RATE, "0"),
        (BIT_RATE, "fast"),
        (TX_POWER, "300"),
        (MAX_FRAME, "-1"),
        (TX_DELAY, "0.3"),
        (PERSISTENCE, "256"),
        (SLOT_TIME, "-5"),
    ] {
        assert_eq!(
            run(&format!("{flag} {value}")),
            Err(ArgsError::Invalid(flag, value.to_owned())),
            "{flag} {value}"
        );
    }
}

#[test]
fn each_setting_once_and_one_kind_of_port() {
    for (flag, value) in [(KISS, "/dev/a"), (REGION, "us915"), (TX_DELAY, "10")] {
        let twice = format!("{SERIAL} {flag} {value} {flag} {value}");
        assert_eq!(run(&twice), Err(ArgsError::Repeated(flag)), "{flag}");
    }
    let both = format!("{SERIAL} --kiss-tcp 127.0.0.1:8001");
    assert_eq!(run(&both), Err(ArgsError::Conflict(KISS, KISS_TCP)));
    let tcp = SERIAL.replace("--kiss /dev/ttyUSB1", "--kiss-tcp 127.0.0.1:8001");
    assert_eq!(run(&tcp), Err(ArgsError::Conflict(BAUD, KISS_TCP)));
}

#[test]
fn radio_1_crypto_1_settings_the_region_refuses_stop_kounelid_before_it_starts() {
    let amateur = SERIAL.replace("--kiss-region eu868", "--kiss-region amateur");
    assert_eq!(
        run(&amateur),
        Err(ArgsError::KissRefused(KissConfigError::Amateur))
    );
    let loud = SERIAL.replace("--kiss-tx-power 14", "--kiss-tx-power 27");
    assert_eq!(
        run(&loud),
        Err(ArgsError::KissRefused(KissConfigError::TxPower {
            dbm: 27,
            max_dbm: 26
        }))
    );
    let elsewhere = SERIAL.replace("869525000", "915000000");
    assert_eq!(
        run(&elsewhere),
        Err(ArgsError::KissRefused(KissConfigError::Region(
            RegionError::OutsideBand {
                frequency_hz: 915_000_000
            }
        )))
    );
    let small = SERIAL.replace("--kiss-max-frame 500", "--kiss-max-frame 256");
    assert_eq!(
        run(&small),
        Err(ArgsError::KissRefused(KissConfigError::FrameTooSmall {
            max_frame: 256
        }))
    );
    let slow = format!("{SERIAL} --kiss-persistence 0 --kiss-slot-time 40");
    assert_eq!(
        run(&slow),
        Err(ArgsError::KissRefused(KissConfigError::ChannelAccess))
    );
    assert!(FLAGS.iter().all(|flag| flag.starts_with("--kiss")));
}

#[test]
fn an_rnode_and_a_kiss_tnc_cant_share_a_port() {
    let both = format!(
        "{SERIAL} --rnode /dev/ttyUSB1 --region eu868 --frequency 869525000 \
         --bandwidth 125000 --spreading-factor 8 --coding-rate 5 --tx-power 14"
    );
    assert_eq!(
        run(&both),
        Err(ArgsError::Conflict(crate::rnode_args::RNODE, KISS))
    );
    // The same device by another path, once links are followed.
    let dir = std::env::temp_dir().join(format!("kounelid-same-port-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    let device = dir.join("ttyUSB1");
    std::fs::write(&device, b"").unwrap();
    let link = dir.join("by-id");
    std::os::unix::fs::symlink(&device, &link).unwrap();
    let linked = SERIAL.replace("/dev/ttyUSB1", &device.display().to_string());
    let linked = format!(
        "{linked} --rnode {} --region eu868 --frequency 869525000 --bandwidth 125000 \
         --spreading-factor 8 --coding-rate 5 --tx-power 14",
        link.display()
    );
    assert_eq!(
        run(&linked),
        Err(ArgsError::Conflict(crate::rnode_args::RNODE, KISS))
    );
    std::fs::remove_dir_all(&dir).unwrap();
    let apart = both.replace("--rnode /dev/ttyUSB1", "--rnode /dev/ttyUSB0");
    assert!(run(&apart).unwrap().is_some());
}
