//! Probes a real RNode for the facts ADR 0005 marks *Hardware*, with the
//! radio left off (decision register D57). Run by a human, never in CI:
//!
//! ```text
//! cargo run -p kouneli-iface --features serial --example rnode_probe -- \
//!     PORT REGION FREQUENCY_HZ BANDWIDTH_HZ SF CR TX_POWER_DBM [LISTEN_S]
//! ```
//!
//! For example `/dev/cu.usbserial-0001 eu868 869525000 125000 8 5 0`; on
//! macOS use the `/dev/cu.*` name, not `/dev/tty.*`. `REGION` is `eu868`,
//! `us915`, or `amateur:CALLSIGN`, since an amateur configuration needs the
//! operator's callsign (D110), though the probe sends nothing to identify.
//! It
//! detects the device, turns its radio off, writes each setting and checks
//! the echo, listens for anything the device sends unprompted, then writes
//! the reference's three other detect queries (`0x50`, `0x48`, `0x49`) and
//! listens for `LISTEN_S` seconds (10 by default). Every byte each way is
//! printed with its time, for the ADR. Nothing here can turn the radio on.

use std::error::Error;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use core::time::Duration;

use kouneli_iface::Framing;
use kouneli_iface::radio::{
    Bandwidth, Callsign, Channel, CodingRate, Identification, Region, SpreadingFactor,
};
use kouneli_iface::rnode::{
    ANSWER_TIMEOUT, OPEN_DELAY, Record, RnodeConfig, Session, drive, open_port,
};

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

/// The queries the reference writes with its detect request (ADR 0005).
const QUERIES: [u8; 3] = [0x50, 0x48, 0x49];

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [port, region, frequency, bandwidth, sf, cr, power, rest @ ..] = args.as_slice() else {
        return Err(
            "usage: PORT REGION FREQUENCY_HZ BANDWIDTH_HZ SF CR TX_POWER_DBM [LISTEN_S]".into(),
        );
    };
    let (region, identification) = parse_region(region)?;
    let config = RnodeConfig {
        region,
        channel: Channel {
            frequency_hz: frequency.parse()?,
            bandwidth: parse_bandwidth(bandwidth)?,
        },
        spreading_factor: SpreadingFactor::new(sf.parse()?).ok_or("SF must be 7 to 12")?,
        coding_rate: parse_coding_rate(cr)?,
        tx_power_dbm: power.parse()?,
        identification,
    };
    let listen = match rest {
        [] => Duration::from_secs(10),
        [seconds] => Duration::from_secs(seconds.parse()?),
        _ => return Err("too many arguments".into()),
    };
    let mut session = Session::new(config)?;
    let mut port = open_port(Path::new(port))?;
    let start = Instant::now();
    let mut now = || start.elapsed();
    // Detection and every setting, each with its full answer time.
    let setup = OPEN_DELAY.saturating_add(ANSWER_TIMEOUT.saturating_mul(8));
    drive(&mut port, &mut session, &mut now, setup, &mut print)?;
    if !session.is_configured() {
        return Err("the device wasn't configured; see above".into());
    }
    for command in QUERIES {
        let bytes = Framing::Kiss.encode(&[command, 0x00]);
        port.write_all(&bytes)?;
        print(Record::Wrote { at: now(), bytes });
    }
    drive(
        &mut port,
        &mut session,
        &mut now,
        setup.saturating_add(listen),
        &mut print,
    )?;
    Ok(())
}

fn print(record: Record) {
    let at = record.at().as_secs_f64();
    match record {
        Record::Wrote { bytes, .. } => println!("{at:8.3} wrote {}", hex(&bytes)),
        Record::Read { bytes, .. } => println!("{at:8.3} read  {}", hex(&bytes)),
        Record::Event { event, .. } => println!("{at:8.3} event {event:?}"),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_region(text: &str) -> Result<(Region, Option<Identification>), Box<dyn Error>> {
    match text.split_once(':') {
        None if text == "eu868" => Ok((Region::Eu868, None)),
        None if text == "us915" => Ok((Region::Us915, None)),
        Some(("amateur", callsign)) => {
            let callsign = Callsign::new(callsign)?;
            Ok((
                Region::Amateur,
                Some(Identification::with_default_interval(callsign)),
            ))
        }
        _ => Err("REGION must be eu868, us915 or amateur:CALLSIGN".into()),
    }
}

fn parse_bandwidth(text: &str) -> Result<Bandwidth, Box<dyn Error>> {
    let hz: u32 = text.parse()?;
    BANDWIDTHS
        .into_iter()
        .find(|bandwidth| bandwidth.hz() == hz)
        .ok_or_else(|| "BANDWIDTH_HZ must be a LoRa bandwidth, such as 125000".into())
}

fn parse_coding_rate(text: &str) -> Result<CodingRate, Box<dyn Error>> {
    [
        CodingRate::Cr4_5,
        CodingRate::Cr4_6,
        CodingRate::Cr4_7,
        CodingRate::Cr4_8,
    ]
    .into_iter()
    .find(|rate| rate.denominator().to_string() == text)
    .ok_or_else(|| "CR must be 5 to 8".into())
}
