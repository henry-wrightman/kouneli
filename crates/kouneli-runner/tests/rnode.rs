//! RNodes in the runner (decision register D67): opened on the blocking
//! pool, handed to the node with the bitrate of their LoRa settings, marked
//! when the channel keeps encryption out (D65), and opened again after a
//! hangup. An in-memory device answers as the ADR 0005 captures did; the
//! radio is never turned on.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::collections::VecDeque;
use std::future::Future;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use kouneli_core::{Aspect, InboundConfig};
use kouneli_iface::radio::{
    Bandwidth, Callsign, Channel, CodingRate, Identification, LoraParams, Region, SpreadingFactor,
};
use kouneli_iface::rnode::{Rnode, RnodeConfig, packet_airtime, start_delay};
use kouneli_iface::{FrameDecoder, Framing, InterfaceId};
use kouneli_node::GROUP_PROOF_LEN;
use kouneli_runner::{Node, NodeOptions};
use tokio::time::{Instant, sleep};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// A device that answers detection and echoes every setting, or, if
/// `hung_up`, one whose reads return nothing at once, as an unplugged one's
/// do. Reads with nothing to give otherwise wait 20 ms.
struct Device {
    to_host: VecDeque<u8>,
    decoder: FrameDecoder,
    hung_up: bool,
    /// Where the data frames written to it go, without their command byte.
    sent: Option<Sent>,
}

type Sent = Arc<Mutex<Vec<Vec<u8>>>>;

impl Device {
    fn new(hung_up: bool) -> Self {
        Self {
            to_host: VecDeque::new(),
            decoder: FrameDecoder::with_framing(Framing::Kiss, usize::MAX),
            hung_up,
            sent: None,
        }
    }

    /// A device that keeps every data frame written to it in `sent`.
    fn recording(sent: &Sent) -> Self {
        Self {
            sent: Some(Arc::clone(sent)),
            ..Self::new(false)
        }
    }
}

impl Read for Device {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.hung_up {
            return Ok(0);
        }
        if self.to_host.is_empty() {
            thread::sleep(Duration::from_millis(20));
            return Ok(0);
        }
        let len = buf.len().min(self.to_host.len());
        for (slot, byte) in buf.iter_mut().zip(self.to_host.drain(..len)) {
            *slot = byte;
        }
        Ok(len)
    }
}

impl Write for Device {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for frame in self.decoder.push(bytes) {
            let answer = match frame[0] {
                0x00 => {
                    if let Some(sent) = &self.sent {
                        sent.lock().unwrap().push(frame[1..].to_vec());
                    }
                    continue;
                }
                0x08 => vec![0x08, 0x46],
                _ => frame,
            };
            self.to_host.extend(Framing::Kiss.encode(&answer));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn rnode(region: Region, frequency_hz: u64) -> Rnode {
    rnode_at(region, frequency_hz, 7)
}

fn rnode_at(region: Region, frequency_hz: u64, sf: u8) -> Rnode {
    Rnode::new(RnodeConfig {
        region,
        channel: Channel {
            frequency_hz,
            bandwidth: Bandwidth::Khz125,
        },
        spreading_factor: SpreadingFactor::new(sf).unwrap(),
        coding_rate: CodingRate::Cr4_5,
        tx_power_dbm: 10,
        identification: (region == Region::Amateur).then(m0abc),
    })
    .unwrap()
}

/// M0ABC, at the default interval: what an amateur channel needs.
fn m0abc() -> Identification {
    Identification::with_default_interval(Callsign::new("M0ABC").unwrap())
}

fn node() -> support::TestNode {
    support::start_with(InboundConfig::default(), NodeOptions::default())
}

/// Waits until `check` holds, for at most `limit`.
async fn soon(limit: Duration, check: impl Fn() -> bool) {
    let deadline = Instant::now().checked_add(limit).unwrap();
    while !check() {
        assert!(Instant::now() < deadline, "not within {limit:?}");
        sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn crypto_1_an_amateur_rnode_is_marked_in_the_node() {
    run(async {
        let node = node();
        let amateur = rnode(Region::Amateur, 433_775_000);
        node.open_rnode(amateur, || Ok(Device::new(false)));
        soon(Duration::from_secs(5), || node.interfaces() == 1).await;
        // The first interface the node opens takes the first ID.
        let id = InterfaceId::new(1);
        assert!(!node.inspect(|engine| engine.encryption_allowed(id)));
    });
}

#[test]
fn an_ism_rnode_carries_encryption() {
    run(async {
        let node = node();
        node.open_rnode(rnode(Region::Eu868, 868_100_000), || Ok(Device::new(false)));
        soon(Duration::from_secs(5), || node.interfaces() == 1).await;
        assert!(node.inspect(|engine| engine.encryption_allowed(InterfaceId::new(1))));
    });
}

#[test]
fn an_rnodes_air_timing_reaches_the_node_from_its_settings_and_region() {
    run(async {
        let node = node();
        node.open_rnode(rnode(Region::Eu868, 868_100_000), || Ok(Device::new(false)));
        soon(Duration::from_secs(5), || node.interfaces() == 1).await;
        let timing = node.inspect(|engine| engine.air_timing(InterfaceId::new(1)));
        let timing = timing.unwrap();
        // 84 bytes at SF7 and 125 kHz, the serial write and RNode's delay,
        // its backoff, and 0.1% of an hour at 868.1 MHz.
        let lora = LoraParams::new(
            SpreadingFactor::new(7).unwrap(),
            Bandwidth::Khz125,
            CodingRate::Cr4_5,
        );
        let proof = packet_airtime(&lora, GROUP_PROOF_LEN).unwrap();
        assert_eq!(timing.proof_airtime(), proof);
        assert_eq!(timing.turnaround(), start_delay(GROUP_PROOF_LEN));
        assert!(timing.turnaround() > Duration::from_millis(50));
        assert_eq!(timing.max_backoff(), Duration::from_millis(1_600));
        assert_eq!(
            timing.hourly_allowance(),
            Some(Duration::from_millis(3_600))
        );
        // An amateur channel gets its timing too: the engine sends group
        // packets only where encryption is allowed.
        let other = node_amateur_timing().await;
        assert!(other.is_some());
    });
}

/// The timing a node gives an amateur RNode's interface.
async fn node_amateur_timing() -> Option<kouneli_node::AirTiming> {
    let node = node();
    node.open_rnode(rnode(Region::Amateur, 433_775_000), || {
        Ok(Device::new(false))
    });
    soon(Duration::from_secs(5), || node.interfaces() == 1).await;
    node.inspect(|engine| engine.air_timing(InterfaceId::new(1)))
}

#[test]
fn an_rnode_whose_regions_allowance_cant_pay_for_a_proof_gets_no_timing() {
    run(async {
        // At SF10, a proof takes about a second; 0.1% of an hour gives proofs
        // 0.9 s.
        let node = node();
        let slow = rnode_at(Region::Eu868, 868_100_000, 10);
        node.open_rnode(slow, || Ok(Device::new(false)));
        soon(Duration::from_secs(5), || node.interfaces() == 1).await;
        let id = InterfaceId::new(1);
        assert!(node.inspect(|engine| engine.encryption_allowed(id)));
        assert_eq!(node.inspect(|engine| engine.air_timing(id)), None);
    });
}

#[test]
fn an_rnode_is_opened_again_after_it_hangs_up() {
    run(async {
        let node = node();
        let opened = Arc::new(AtomicU32::new(0));
        let counting = Arc::clone(&opened);
        node.open_rnode(rnode(Region::Eu868, 868_100_000), move || {
            // The first port hangs up at once; the next one answers.
            let first = counting.fetch_add(1, Ordering::Relaxed) == 0;
            Ok(Device::new(first))
        });
        soon(Duration::from_secs(8), || {
            opened.load(Ordering::Relaxed) >= 2 && node.interfaces() == 1
        })
        .await;
    });
}

#[test]
fn a_port_that_wont_open_is_tried_again() {
    run(async {
        let node = node();
        let tries = Arc::new(AtomicU32::new(0));
        let counting = Arc::clone(&tries);
        node.open_rnode(rnode(Region::Eu868, 868_100_000), move || {
            counting.fetch_add(1, Ordering::Relaxed);
            Err::<Device, _>(io::ErrorKind::NotFound.into())
        });
        soon(Duration::from_secs(5), || {
            tries.load(Ordering::Relaxed) >= 2
        })
        .await;
        assert_eq!(node.interfaces(), 0);
    });
}

#[test]
fn opening_stops_with_the_node() {
    run(async {
        let tries = Arc::new(AtomicU32::new(0));
        let counting = Arc::clone(&tries);
        let node: support::TestNode = node();
        let handle: &Node = &node;
        handle.open_rnode(rnode(Region::Eu868, 868_100_000), move || {
            counting.fetch_add(1, Ordering::Relaxed);
            Err::<Device, _>(io::ErrorKind::NotFound.into())
        });
        soon(Duration::from_secs(5), || {
            tries.load(Ordering::Relaxed) >= 1
        })
        .await;
        handle.shutdown();
        let after = tries.load(Ordering::Relaxed);
        // Still running, it would try again after 1 s and 3 s.
        sleep(Duration::from_millis(4_500)).await;
        assert_eq!(tries.load(Ordering::Relaxed), after);
    });
}

#[test]
fn a_node_stopping_waits_for_its_radio_to_identify_its_station() {
    // Spec §7: an amateur station identifies when it stops after
    // transmitting. Its driver does that after the node has shut down.
    run(async {
        let node = node();
        let sent = Sent::default();
        let recording = Arc::clone(&sent);
        node.open_rnode(rnode(Region::Amateur, 433_500_000), move || {
            Ok(Device::recording(&recording))
        });
        soon(Duration::from_secs(5), || node.interfaces() == 1).await;
        assert_eq!(node.radios_running(), 1);
        // The announce, after the identification the channel needs first.
        node.register(&Aspect::new("kouneli.test").unwrap());
        soon(Duration::from_secs(10), || sent.lock().unwrap().len() >= 2).await;
        node.shutdown();
        tokio::time::timeout(Duration::from_secs(10), node.radios_stopped())
            .await
            .unwrap();
        assert_eq!(node.radios_running(), 0);
        let callsign = m0abc().callsign().frame().to_vec();
        let sent = sent.lock().unwrap();
        assert_eq!(sent.first(), Some(&callsign));
        assert_eq!(sent.last(), Some(&callsign), "{} frames", sent.len());
        assert!(sent.len() >= 3);
    });
}
