//! `kounelid run`'s identification flags (spec §7, D106, D111): the callsign
//! goes to whichever radios are in the amateur region, and a callsign or an
//! interval nothing takes is refused.

use core::time::Duration;

use kouneli_iface::kiss::KissConfigError;
use kouneli_iface::radio::{Callsign, Identification};
use kouneli_iface::rnode::ConfigError;

use super::{CALLSIGN, IDENTIFY_EVERY};
use crate::cli::{ArgsError, Command, RunConfig, parse};

const RNODE: &str = "--rnode /dev/ttyUSB0 --region amateur --frequency 433500000 \
                     --bandwidth 125000 --spreading-factor 7 --coding-rate 5 --tx-power 10";

const KISS: &str = "--kiss-tcp 127.0.0.1:8001 --kiss-region amateur --kiss-frequency 144800000 \
                    --kiss-width 12500 --kiss-bit-rate 1200 --kiss-tx-power 10 \
                    --kiss-max-frame 500";

fn run(flags: &str) -> Result<RunConfig, ArgsError> {
    let line = format!("run --data d {flags}");
    parse(line.split_whitespace().map(str::to_owned)).map(|command| match command {
        Command::Run(config) => config,
        _ => panic!("not run"),
    })
}

fn m0abc(minutes: u32) -> Identification {
    let callsign = Callsign::new("M0ABC").unwrap();
    let interval = Duration::from_secs(60).saturating_mul(minutes);
    Identification::new(callsign, interval).unwrap()
}

fn rnode_identification(config: &RunConfig) -> Option<Identification> {
    config.rnode.as_ref().unwrap().1.identification
}

fn kiss_identification(config: &RunConfig) -> Option<Identification> {
    config.kiss.as_deref().unwrap().1.identification
}

#[test]
fn an_amateur_radio_needs_the_operators_callsign() {
    // Spec §7: amateur use needs the operator's callsign.
    assert_eq!(
        run(RNODE).err(),
        Some(ArgsError::Refused(ConfigError::Amateur))
    );
    assert_eq!(
        run(KISS).err(),
        Some(ArgsError::KissRefused(KissConfigError::Amateur))
    );
    let rnode = run(&format!("{RNODE} --callsign M0ABC")).unwrap();
    assert_eq!(rnode_identification(&rnode), Some(m0abc(10)));
    let kiss = run(&format!("--callsign M0ABC {KISS}")).unwrap();
    assert_eq!(kiss_identification(&kiss), Some(m0abc(10)));
}

#[test]
fn the_interval_is_whole_minutes_from_1_to_10() {
    for minutes in [1, 5, 10] {
        let every = format!("{RNODE} --callsign M0ABC --identify-every {minutes}");
        let config = run(&every).unwrap();
        assert_eq!(rnode_identification(&config), Some(m0abc(minutes)));
    }
    for value in ["0", "11", "1.5", "-1", "+5", "ten"] {
        let every = format!("{RNODE} --callsign M0ABC --identify-every {value}");
        assert_eq!(
            run(&every).err(),
            Some(ArgsError::Invalid(IDENTIFY_EVERY, value.to_owned())),
            "{value}"
        );
    }
}

#[test]
fn one_callsign_goes_to_every_amateur_radio_and_no_other() {
    let both = run(&format!(
        "{RNODE} {KISS} --callsign M0ABC --identify-every 2"
    ))
    .unwrap();
    assert_eq!(rnode_identification(&both), Some(m0abc(2)));
    assert_eq!(kiss_identification(&both), Some(m0abc(2)));
    let ism_rnode = RNODE
        .replace("--region amateur", "--region eu868")
        .replace("433500000", "869525000");
    let mixed = run(&format!("{ism_rnode} {KISS} --callsign M0ABC")).unwrap();
    assert_eq!(rnode_identification(&mixed), None);
    assert_eq!(kiss_identification(&mixed), Some(m0abc(10)));
}

#[test]
fn a_callsign_no_radio_takes_is_refused() {
    let nothing = Some(ArgsError::NotAmateur(CALLSIGN));
    assert_eq!(run("--callsign M0ABC").err(), nothing);
    let ism_rnode = RNODE
        .replace("--region amateur", "--region eu868")
        .replace("433500000", "869525000");
    assert_eq!(run(&format!("{ism_rnode} --callsign M0ABC")).err(), nothing);
    assert_eq!(
        run(&format!("{RNODE} --identify-every 5")).err(),
        Some(ArgsError::Needs(IDENTIFY_EVERY, CALLSIGN))
    );
    let said = ArgsError::NotAmateur(CALLSIGN).to_string();
    assert!(said.contains("amateur"), "{said}");
}

#[test]
fn a_callsign_must_be_one_and_given_once() {
    for value in ["M0", "M0ABC!", "MOABC", "0123", "M0ABCDEFGHIJKLMN"] {
        assert_eq!(
            run(&format!("{RNODE} --callsign {value}")).err(),
            Some(ArgsError::Invalid(CALLSIGN, value.to_owned())),
            "{value}"
        );
    }
    let twice = format!("{RNODE} --callsign M0ABC --callsign M0XYZ");
    assert_eq!(run(&twice).err(), Some(ArgsError::Repeated(CALLSIGN)));
    let twice = format!("{RNODE} --callsign M0ABC --identify-every 2 --identify-every 3");
    assert_eq!(run(&twice).err(), Some(ArgsError::Repeated(IDENTIFY_EVERY)));
}
