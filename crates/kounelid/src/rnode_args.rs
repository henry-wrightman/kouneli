//! The RNode flags of `kounelid run` (spec §7, decision register D68): the
//! serial port, and every radio setting, each given once. The settings
//! decide what is legal to transmit, so none has a default: with `--rnode`,
//! all six must be given, and the region's rules (D53, D64) are checked
//! here, so a refused channel or power stops `kounelid` before it starts.

use std::path::PathBuf;

use kouneli_iface::radio::{
    Bandwidth, Channel, CodingRate, Identification, Region, SpreadingFactor,
};
use kouneli_iface::rnode::{Rnode, RnodeConfig};

use crate::callsign_args::for_region;
use crate::cli::ArgsError;

/// The RNode's serial port.
pub const RNODE: &str = "--rnode";
/// `eu868`, `us915` or `amateur`, which needs the operator's callsign
/// (spec §7, D111).
pub const REGION: &str = "--region";
/// The centre frequency in hertz.
pub const FREQUENCY: &str = "--frequency";
/// The bandwidth in hertz, one LoRa allows, such as 125000; within 1% is
/// taken, so the usual 7800 or 20800 work too.
pub const BANDWIDTH: &str = "--bandwidth";
/// 7 to 12, as Kouneli's LoRa airtime takes (D53).
pub const SPREADING_FACTOR: &str = "--spreading-factor";
/// The `x` in 4/x: 5 to 8.
pub const CODING_RATE: &str = "--coding-rate";
/// Transmit power in whole dBm.
pub const TX_POWER: &str = "--tx-power";

/// Every RNode flag.
pub const FLAGS: [&str; 7] = [
    RNODE,
    REGION,
    FREQUENCY,
    BANDWIDTH,
    SPREADING_FACTOR,
    CODING_RATE,
    TX_POWER,
];

/// The bandwidths LoRa allows.
const BANDWIDTHS: [Bandwidth; 10] = [
    Bandwidth::Khz7_8,
    Bandwidth::Khz10_4,
    Bandwidth::Khz15_6,
    Bandwidth::Khz20_8,
    Bandwidth::Khz31_25,
    Bandwidth::Khz41_7,
    Bandwidth::Khz62_5,
    Bandwidth::Khz125,
    Bandwidth::Khz250,
    Bandwidth::Khz500,
];

/// The RNode flags seen so far.
#[derive(Debug, Default)]
pub(crate) struct RnodeArgs {
    port: Option<PathBuf>,
    region: Option<Region>,
    frequency_hz: Option<u64>,
    bandwidth: Option<Bandwidth>,
    spreading_factor: Option<SpreadingFactor>,
    coding_rate: Option<CodingRate>,
    tx_power_dbm: Option<u8>,
}

impl RnodeArgs {
    /// Takes `value` for `flag`, one of [`FLAGS`].
    pub(crate) fn take(&mut self, flag: &'static str, value: &str) -> Result<(), ArgsError> {
        let invalid = || ArgsError::Invalid(flag, value.to_owned());
        match flag {
            RNODE => once(&mut self.port, flag, PathBuf::from(value)),
            REGION => once(&mut self.region, flag, region(value).ok_or_else(invalid)?),
            FREQUENCY => once(
                &mut self.frequency_hz,
                flag,
                value.parse().map_err(|_| invalid())?,
            ),
            BANDWIDTH => once(
                &mut self.bandwidth,
                flag,
                bandwidth(value).ok_or_else(invalid)?,
            ),
            SPREADING_FACTOR => {
                let sf = value.parse().ok().and_then(SpreadingFactor::new);
                once(&mut self.spreading_factor, flag, sf.ok_or_else(invalid)?)
            }
            CODING_RATE => once(
                &mut self.coding_rate,
                flag,
                coding_rate(value).ok_or_else(invalid)?,
            ),
            TX_POWER => once(
                &mut self.tx_power_dbm,
                flag,
                value.parse().map_err(|_| invalid())?,
            ),
            _ => Err(ArgsError::Unknown(flag.to_owned())),
        }
    }

    /// The RNode the flags describe, if `--rnode` was given: every setting
    /// must then be given too, and the region must allow them. In the
    /// amateur region it identifies as `identification` says. Settings
    /// without `--rnode` are refused, so a mistake shows.
    pub(crate) fn finish(
        self,
        identification: Option<Identification>,
    ) -> Result<Option<(PathBuf, RnodeConfig)>, ArgsError> {
        let Some(port) = self.port else {
            return match self.first_setting() {
                Some(flag) => Err(ArgsError::NoRnode(flag)),
                None => Ok(None),
            };
        };
        let need = ArgsError::RnodeNeeds;
        let region = self.region.ok_or(need(REGION))?;
        let config = RnodeConfig {
            region,
            channel: Channel {
                frequency_hz: self.frequency_hz.ok_or(need(FREQUENCY))?,
                bandwidth: self.bandwidth.ok_or(need(BANDWIDTH))?,
            },
            spreading_factor: self.spreading_factor.ok_or(need(SPREADING_FACTOR))?,
            coding_rate: self.coding_rate.ok_or(need(CODING_RATE))?,
            tx_power_dbm: self.tx_power_dbm.ok_or(need(TX_POWER))?,
            identification: for_region(identification, region),
        };
        Rnode::new(config).map_err(ArgsError::Refused)?;
        Ok(Some((port, config)))
    }

    /// The first radio setting given, if any.
    fn first_setting(&self) -> Option<&'static str> {
        [
            (self.region.is_some(), REGION),
            (self.frequency_hz.is_some(), FREQUENCY),
            (self.bandwidth.is_some(), BANDWIDTH),
            (self.spreading_factor.is_some(), SPREADING_FACTOR),
            (self.coding_rate.is_some(), CODING_RATE),
            (self.tx_power_dbm.is_some(), TX_POWER),
        ]
        .into_iter()
        .find_map(|(given, flag)| given.then_some(flag))
    }
}

pub(crate) fn once<T>(slot: &mut Option<T>, flag: &'static str, value: T) -> Result<(), ArgsError> {
    if slot.replace(value).is_some() {
        return Err(ArgsError::Repeated(flag));
    }
    Ok(())
}

pub(crate) fn region(value: &str) -> Option<Region> {
    match value {
        "eu868" => Some(Region::Eu868),
        "us915" => Some(Region::Us915),
        "amateur" => Some(Region::Amateur),
        _ => None,
    }
}

/// The LoRa bandwidth within 1% of `value` hertz: the exact values, such as
/// 7813, and the usual rounded ones, such as 7800.
fn bandwidth(value: &str) -> Option<Bandwidth> {
    let hz: u32 = value.parse().ok()?;
    BANDWIDTHS
        .into_iter()
        .find(|bandwidth| hz.abs_diff(bandwidth.hz()).saturating_mul(100) <= bandwidth.hz())
}

fn coding_rate(value: &str) -> Option<CodingRate> {
    let denominator: u8 = value.parse().ok()?;
    [
        CodingRate::Cr4_5,
        CodingRate::Cr4_6,
        CodingRate::Cr4_7,
        CodingRate::Cr4_8,
    ]
    .into_iter()
    .find(|rate| rate.denominator() == denominator)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use kouneli_iface::radio::{
        Bandwidth, Channel, CodingRate, Region, RegionError, SpreadingFactor,
    };
    use kouneli_iface::rnode::{ConfigError, RnodeConfig};

    use super::{
        BANDWIDTH, CODING_RATE, FLAGS, FREQUENCY, REGION, RNODE, SPREADING_FACTOR, TX_POWER,
    };
    use crate::cli::{ArgsError, Command, parse};

    const RADIO: &str = "--rnode /dev/ttyUSB0 --region eu868 --frequency 869525000 \
                         --bandwidth 125000 --spreading-factor 8 --coding-rate 5 --tx-power 14";

    fn run(flags: &str) -> Result<Option<(PathBuf, RnodeConfig)>, ArgsError> {
        let line = format!("run --data d {flags}");
        parse(line.split_whitespace().map(str::to_owned)).map(|command| match command {
            Command::Run(config) => config.rnode.map(|rnode| *rnode),
            _ => panic!("not run"),
        })
    }

    #[test]
    fn an_rnode_takes_every_radio_setting() {
        let (port, config) = run(RADIO).unwrap().unwrap();
        assert_eq!(port, PathBuf::from("/dev/ttyUSB0"));
        assert_eq!(
            config,
            RnodeConfig {
                region: Region::Eu868,
                channel: Channel {
                    frequency_hz: 869_525_000,
                    bandwidth: Bandwidth::Khz125,
                },
                spreading_factor: SpreadingFactor::new(8).unwrap(),
                coding_rate: CodingRate::Cr4_5,
                tx_power_dbm: 14,
                identification: None,
            }
        );
        assert_eq!(run("").unwrap(), None, "no RNode without --rnode");
    }

    #[test]
    fn every_setting_must_be_given_with_an_rnode() {
        for missing in &FLAGS[1..] {
            let flags: Vec<&str> = RADIO.split_whitespace().collect();
            let kept: Vec<&str> = flags
                .chunks(2)
                .filter(|pair| pair[0] != *missing)
                .flatten()
                .copied()
                .collect();
            assert_eq!(
                run(&kept.join(" ")),
                Err(ArgsError::RnodeNeeds(missing)),
                "{missing}"
            );
        }
    }

    #[test]
    fn settings_without_an_rnode_are_refused() {
        assert_eq!(run("--region eu868"), Err(ArgsError::NoRnode(REGION)));
        assert_eq!(run("--tx-power 10"), Err(ArgsError::NoRnode(TX_POWER)));
    }

    #[test]
    fn values_that_dont_parse_are_refused() {
        for (flag, value) in [
            (REGION, "eu433"),
            (FREQUENCY, "869.525"),
            (BANDWIDTH, "100000"),
            (BANDWIDTH, "125"),
            (BANDWIDTH, "123700"),
            (SPREADING_FACTOR, "13"),
            (SPREADING_FACTOR, "6"),
            (CODING_RATE, "4"),
            (CODING_RATE, "9"),
            (TX_POWER, "300"),
            (TX_POWER, "-3"),
        ] {
            assert_eq!(
                run(&format!("{flag} {value}")),
                Err(ArgsError::Invalid(flag, value.to_owned())),
                "{flag} {value}"
            );
        }
    }

    #[test]
    fn each_setting_may_be_given_once() {
        for (flag, value) in [(RNODE, "/dev/a"), (REGION, "us915"), (TX_POWER, "1")] {
            let twice = format!("{RADIO} {flag} {value}");
            assert_eq!(run(&twice), Err(ArgsError::Repeated(flag)), "{flag}");
        }
    }

    #[test]
    fn radio_1_settings_the_region_refuses_stop_kounelid_before_it_starts() {
        // 500 mW is the most at 869.525 MHz: 27 dBm is over it.
        let loud = RADIO.replace("--tx-power 14", "--tx-power 27");
        assert_eq!(
            run(&loud),
            Err(ArgsError::Refused(ConfigError::TxPower {
                dbm: 27,
                max_dbm: 26
            }))
        );
        let elsewhere = RADIO.replace("869525000", "915000000");
        assert_eq!(
            run(&elsewhere),
            Err(ArgsError::Refused(ConfigError::Region(
                RegionError::OutsideBand {
                    frequency_hz: 915_000_000
                }
            )))
        );
    }

    #[test]
    fn crypto_1_an_amateur_rnode_needs_a_callsign_and_takes_one() {
        // Spec §7: an amateur interface must identify with the operator's
        // callsign (D110, D111).
        let amateur = RADIO.replace("--region eu868", "--region amateur");
        assert_eq!(run(&amateur), Err(ArgsError::Refused(ConfigError::Amateur)));
        assert_eq!(run("--region amateur"), Err(ArgsError::NoRnode(REGION)));
        let twice = format!("{RADIO} --region amateur");
        assert_eq!(run(&twice), Err(ArgsError::Repeated(REGION)));
        let (_, config) = run(&format!("{amateur} --callsign M0ABC"))
            .unwrap()
            .unwrap();
        assert_eq!(config.region, Region::Amateur);
        let callsign = config.identification.unwrap().callsign();
        assert_eq!(callsign.as_str(), "M0ABC");
        assert!(!config.rules().unwrap().encryption);
    }

    #[test]
    fn every_lora_bandwidth_and_coding_rate_parses() {
        for hz in [
            7_813, 10_417, 15_625, 20_834, 31_250, 41_667, 62_500, 125_000, 250_000, 500_000,
        ] {
            assert!(super::bandwidth(&hz.to_string()).is_some(), "{hz}");
        }
        for denominator in 5..=8 {
            assert!(super::coding_rate(&denominator.to_string()).is_some());
        }
        // The usual rounded values name the same bandwidths.
        for (usual, exact) in [
            (7_800, 7_813),
            (10_400, 10_417),
            (20_800, 20_834),
            (41_700, 41_667),
        ] {
            assert_eq!(
                super::bandwidth(&usual.to_string()),
                super::bandwidth(&exact.to_string())
            );
        }
        // 7 is the smallest spreading factor Kouneli takes.
        assert!(run(&RADIO.replace("--spreading-factor 8", "--spreading-factor 7")).is_ok());
    }
}
