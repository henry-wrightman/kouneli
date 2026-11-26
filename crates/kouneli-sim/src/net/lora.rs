//! Nodes on shared LoRa channels (D85). A node that joins a channel gets a
//! shared-medium interface there, at the channel's bit rate, and one radio:
//! its frames go out on that radio, and every frame the radio hears comes in
//! on that interface.

use core::time::Duration;
use std::collections::BTreeMap;

use kouneli_iface::radio::{AirtimeLimit, LoraParams};
use kouneli_iface::rnode::packet_airtime;
use kouneli_node::{AirTiming, GROUP_PROOF_LEN};

use kouneli_types::InterfaceId;

use super::{ConnectError, SimNet, SimNode};
use crate::{Access, Air, AirConfig, AirError, AirRadioConfig, AirStats, MAX_RADIOS, Ppm, RadioId};

/// Most shared channels in one [`SimNet`].
pub const MAX_AIRS: usize = 16;

/// Most node pairs whose range a channel remembers.
const RANGES_MAX: usize = MAX_RADIOS * MAX_RADIOS;

/// A shared LoRa channel in a [`SimNet`], valid only on the network that
/// made it: on another, it names that network's channel at the same place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AirId(usize);

/// A node's radio on a channel.
#[derive(Debug)]
pub(super) struct Tuned {
    pub(super) node: usize,
    pub(super) interface: InterfaceId,
    pub(super) radio: RadioId,
}

/// A channel, the nodes on it, and the ranges set between nodes, kept so
/// they apply to nodes that join later.
#[derive(Debug)]
pub(super) struct Shared {
    pub(super) air: Air,
    pub(super) tuned: Vec<Tuned>,
    ranges: BTreeMap<(usize, usize), Option<Ppm>>,
}

impl Shared {
    fn radio_of(&self, node: usize) -> Option<RadioId> {
        self.tuned.iter().find(|t| t.node == node).map(|t| t.radio)
    }

    /// Gives `node`'s new radio `id` the ranges set for it before it joined.
    fn set_ranges(&mut self, node: usize, id: RadioId) {
        for (&(a, b), loss) in &self.ranges {
            let other = if a == node {
                b
            } else if b == node {
                a
            } else {
                continue;
            };
            if let Some(there) = self.radio_of(other) {
                self.air.set_range(id, there, *loss);
            }
        }
    }
}

impl SimNet {
    /// Adds an empty shared LoRa channel, drawing its loss and backoff from
    /// the network's seed.
    ///
    /// # Errors
    ///
    /// [`ConnectError::NoRoom`] past [`MAX_AIRS`] channels.
    pub fn add_air(&mut self, config: AirConfig) -> Result<AirId, ConnectError> {
        if self.airs.len() >= MAX_AIRS {
            return Err(ConnectError::NoRoom);
        }
        let id = AirId(self.airs.len());
        let air = Air::new(config, self.rng.fork());
        let ranges = BTreeMap::new();
        self.airs.push(Shared {
            air,
            tuned: Vec::new(),
            ranges,
        });
        Ok(id)
    }

    /// Puts `node` on `air` with a radio set by `radio`. It is in range of
    /// the nodes [`set_air_range`](Self::set_air_range) put it in range of,
    /// and announces at once.
    ///
    /// # Errors
    ///
    /// [`ConnectError::Nodes`] if the node or channel isn't this network's,
    /// or the node is on the channel already; [`ConnectError::Config`] for a
    /// radio's settings out of range; [`ConnectError::NoRoom`] if the node or
    /// the channel has no room.
    pub fn join_air(
        &mut self,
        node: &SimNode,
        air: AirId,
        radio: AirRadioConfig,
    ) -> Result<(), ConnectError> {
        let joined = self
            .airs
            .get(air.0)
            .map(|s| s.radio_of(node.index).is_some());
        if !self.owns(node) || joined != Some(false) {
            return Err(ConnectError::Nodes);
        }
        let bitrate = self
            .airs
            .get(air.0)
            .map_or(0, |s| s.air.lora().nominal_bit_rate_bps());
        let interface = self.open(node, bitrate, true)?;
        let shared = self.airs.get_mut(air.0).ok_or(ConnectError::Nodes)?;
        if let Some(timing) = air_timing(&shared.air.lora(), shared.air.access(), &radio) {
            let _ = node
                .network
                .backend()
                .engine()
                .set_air_timing(interface, timing);
        }
        let id = match shared.air.add_radio(radio) {
            Ok(id) => id,
            Err(error) => {
                node.network.backend().engine().close_interface(interface);
                return Err(match error {
                    AirError::Config(config) => ConnectError::Config(config),
                    _ => ConnectError::NoRoom,
                });
            }
        };
        shared.set_ranges(node.index, id);
        let tuned = Tuned {
            node: node.index,
            interface,
            radio: id,
        };
        shared.tuned.push(tuned);
        Ok(())
    }

    /// Puts `a` and `b` in range of each other on `air` with `loss`, or out
    /// of range with `None`, both ways, whether or not they have joined yet.
    /// False if either node or the channel isn't this network's, they are the
    /// same node, or the channel remembers as many pairs as it may.
    pub fn set_air_range(
        &mut self,
        air: AirId,
        a: &SimNode,
        b: &SimNode,
        loss: Option<Ppm>,
    ) -> bool {
        if a.index == b.index || !self.owns(a) || !self.owns(b) {
            return false;
        }
        let Some(shared) = self.airs.get_mut(air.0) else {
            return false;
        };
        let key = (a.index.min(b.index), a.index.max(b.index));
        if !shared.ranges.contains_key(&key) && shared.ranges.len() >= RANGES_MAX {
            return false;
        }
        shared.ranges.insert(key, loss);
        if let (Some(x), Some(y)) = (shared.radio_of(a.index), shared.radio_of(b.index)) {
            shared.air.set_range(x, y, loss);
        }
        true
    }

    /// The counters of `node`'s radio on `air`, if it has joined.
    #[must_use]
    pub fn air_stats(&self, air: AirId, node: &SimNode) -> Option<AirStats> {
        if !self.owns(node) {
            return None;
        }
        let shared = self.airs.get(air.0)?;
        shared.air.stats(shared.radio_of(node.index)?)
    }
}

/// The engine's timing for a radio on a channel (D90), worked out as the
/// runner works out an RNode's: a group proof's airtime, the radio's
/// turnaround, the access rule's longest backoff, and the duty cycle's share
/// of an hour.
fn air_timing(lora: &LoraParams, access: Access, radio: &AirRadioConfig) -> Option<AirTiming> {
    let proof = packet_airtime(lora, GROUP_PROOF_LEN).ok()?;
    let backoff = match access {
        Access::Aloha => Duration::ZERO,
        Access::ListenFirst {
            slot,
            max_backoff_slots,
        } => slot.checked_mul(max_backoff_slots)?,
    };
    let allowance = radio.duty_cycle.map(|limit| {
        let limit = AirtimeLimit {
            window: limit.window,
            max_share_ppm: limit.max_share.get(),
        };
        limit.per_hour()
    });
    AirTiming::new(proof, radio.turnaround, backoff, allowance).ok()
}
