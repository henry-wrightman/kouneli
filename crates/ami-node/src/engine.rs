//! The node engine (decision register D30): identity, destinations,
//! announces, single packets, duplicate suppression and outbound priority,
//! with no I/O. The caller hands it packets with the interface and time they
//! arrived, and takes frames to send.

use std::collections::{BTreeMap, BTreeSet};

use ami_core::Inboxes;
use ami_crypto::fill_random;
use ami_link::{LinkError, open_single, seal_single};
use ami_route::{Medium, Millis, Router, RouterConfig};
use ami_types::limits::{ENCRYPTED_MDU, MTU, SEEN_PACKETS_MAX};
use ami_types::{Aspect, Destination, IdentityHash, InterfaceId, Priority, SendError, SendReceipt};
use ami_wire::{
    Announce, DestinationType, Flags, IdentityKeys, NameHash, Packet, PacketType, Propagation,
    RANDOM_HASH_LEN, destination_hash, packet_hash, sign_announce,
};

use crate::outbound::Outbound;
use crate::seen::SeenPackets;

/// How often the node announces each destination again (*provisional*).
pub const ANNOUNCE_INTERVAL: Millis = Millis(10 * 60 * 1000);

/// The largest application payload in a single packet: the encrypted limit
/// less the class byte (D29).
pub const SINGLE_PAYLOAD_MAX: usize = ENCRYPTED_MDU - 1;

/// Why an engine couldn't be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NodeError {
    /// The routing settings were out of range.
    Config,
}

/// A node, with no I/O.
#[derive(Debug)]
pub struct Engine {
    keys: IdentityKeys,
    identity: IdentityHash,
    router: Router,
    inboxes: Inboxes,
    destinations: BTreeMap<Destination, NameHash>,
    interfaces: BTreeSet<InterfaceId>,
    next_announce: Millis,
    seen: SeenPackets,
    outbound: Outbound,
}

impl Engine {
    /// A node with these keys and routing settings, delivering into
    /// `inboxes`.
    ///
    /// # Errors
    ///
    /// [`NodeError::Config`] if the routing settings are out of range.
    pub fn new(
        keys: IdentityKeys,
        router: RouterConfig,
        inboxes: Inboxes,
    ) -> Result<Self, NodeError> {
        let identity = keys.public().hash();
        Ok(Self {
            keys,
            identity,
            router: Router::new(router).map_err(|_| NodeError::Config)?,
            inboxes,
            destinations: BTreeMap::new(),
            interfaces: BTreeSet::new(),
            next_announce: Millis(0),
            seen: SeenPackets::new(SEEN_PACKETS_MAX),
            outbound: Outbound::default(),
        })
    }

    /// The node's identity.
    #[must_use]
    pub const fn identity(&self) -> IdentityHash {
        self.identity
    }

    /// The node's destination for `aspect`, announced now on every interface.
    pub fn register(&mut self, aspect: &Aspect) -> Destination {
        let name = NameHash::of(aspect);
        let destination = destination_hash(&name, &self.identity);
        if self.destinations.insert(destination, name).is_none() {
            let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
            for interface in interfaces {
                self.announce(name, interface);
            }
        }
        destination
    }

    /// Opens an interface of `bitrate_bps`, `shared` for broadcast media,
    /// and announces every destination on it. Returns false if routing has
    /// no room for another interface.
    pub fn open_interface(
        &mut self,
        interface: InterfaceId,
        bitrate_bps: u64,
        shared: bool,
        now: Millis,
    ) -> bool {
        let medium = if shared {
            Medium::Shared
        } else {
            Medium::PointToPoint
        };
        if !self
            .router
            .open_interface(interface, bitrate_bps, medium, now)
        {
            return false;
        }
        self.interfaces.insert(interface);
        let names: Vec<NameHash> = self.destinations.values().copied().collect();
        for name in names {
            self.announce(name, interface);
        }
        true
    }

    /// Forgets an interface that has closed, and anything queued for it.
    pub fn close_interface(&mut self, interface: InterfaceId) {
        self.interfaces.remove(&interface);
        self.router.remove_interface(interface);
        self.outbound.forget(interface);
    }

    /// The largest payload a destination accepts (D29).
    #[must_use]
    pub const fn max_payload(&self) -> usize {
        SINGLE_PAYLOAD_MAX
    }

    /// Sends `payload` to `to` in `class`, sealed for its identity, on the
    /// interface its path came from.
    ///
    /// # Errors
    ///
    /// [`SendError::NoPath`] until `to` has announced on an open interface,
    /// [`SendError::PayloadTooLarge`], [`SendError::QueueFull`], or
    /// [`SendError::NotPermitted`] if sealing failed.
    pub fn send(
        &mut self,
        to: &Destination,
        class: Priority,
        payload: &[u8],
        now: Millis,
    ) -> Result<SendReceipt, SendError> {
        let path = self.router.path(to, now).ok_or(SendError::NoPath)?;
        let (interface, next_hop) = (path.interface(), path.next_hop());
        // Routing keeps paths through a closed interface until they expire.
        if !self.interfaces.contains(&interface) {
            return Err(SendError::NoPath);
        }
        let identity = self.router.identity(to).ok_or(SendError::NoPath)?;
        let mut plaintext = Vec::with_capacity(payload.len().saturating_add(1));
        plaintext.push(class.rank());
        plaintext.extend_from_slice(payload);
        let sealed = seal_single(&identity, &plaintext).map_err(|error| match error {
            LinkError::TooLarge { .. } => SendError::PayloadTooLarge {
                max: SINGLE_PAYLOAD_MAX,
            },
            _ => SendError::NotPermitted,
        })?;
        let propagation = if next_hop.is_some() {
            Propagation::Transport
        } else {
            Propagation::Broadcast
        };
        let packet = Packet {
            flags: Flags {
                context_flag: false,
                propagation,
                destination_type: DestinationType::Single,
                packet_type: PacketType::Data,
            },
            hops: 0,
            transport_id: next_hop,
            destination: *to,
            context: 0,
            payload: sealed.as_bytes(),
        };
        let bytes = packet.encode(MTU).map_err(|_| SendError::NotPermitted)?;
        if !self.outbound.push(class, (interface, bytes)) {
            return Err(SendError::QueueFull { class });
        }
        // Heard back over a broadcast medium, it is dropped as a duplicate.
        self.seen.insert(packet_hash(&packet));
        Ok(SendReceipt::accepted())
    }

    /// Takes a packet that arrived on `interface` at `now`.
    pub fn receive(&mut self, interface: InterfaceId, bytes: &[u8], now: Millis) {
        let Ok(packet) = Packet::parse(bytes, MTU) else {
            return;
        };
        match packet.flags.packet_type {
            PacketType::Announce => self.take_announce(&packet, interface, now),
            PacketType::Data => self.take_data(&packet),
            PacketType::LinkRequest | PacketType::Proof => {}
        }
    }

    /// Queues announces due by `now` and expires old paths. Call it when
    /// [`Engine::next_wake`] passes.
    pub fn tick(&mut self, now: Millis) {
        self.router.expire(now);
        if now < self.next_announce {
            return;
        }
        self.next_announce = now.saturating_add(ANNOUNCE_INTERVAL);
        let names: Vec<NameHash> = self.destinations.values().copied().collect();
        let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
        for interface in interfaces {
            for name in &names {
                self.announce(*name, interface);
            }
        }
    }

    /// When [`Engine::tick`] next has something to do.
    #[must_use]
    pub const fn next_wake(&self) -> Millis {
        self.next_announce
    }

    /// The next frame to send: the node's announces, then relayed announces
    /// within each interface's budget, then data by class.
    pub fn next_frame(&mut self, now: Millis) -> Option<(InterfaceId, Vec<u8>)> {
        if let Some(frame) = self.outbound.pop() {
            return Some(frame);
        }
        let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
        interfaces.into_iter().find_map(|interface| {
            self.router
                .next_announce(interface, now)
                .map(|bytes| (interface, bytes))
        })
    }

    /// Frames waiting to be sent.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.outbound.len()
    }

    /// Packets remembered for duplicate suppression.
    #[must_use]
    pub fn seen(&self) -> usize {
        self.seen.len()
    }

    fn announce(&mut self, name: NameHash, interface: InterfaceId) {
        let mut random = [0_u8; RANDOM_HASH_LEN];
        if fill_random(&mut random).is_err() {
            return;
        }
        let Ok(signed) = sign_announce(&self.keys, &name, &random, None, &[]) else {
            return;
        };
        if let Ok(bytes) = signed.packet().encode(MTU) {
            self.outbound.push_announce((interface, bytes));
        }
    }

    fn take_announce(&mut self, packet: &Packet<'_>, interface: InterfaceId, now: Millis) {
        if !self.router.admit_for_verification(interface, now) {
            return;
        }
        let verified = Announce::parse(packet).and_then(|announce| announce.verify());
        match verified {
            Ok(announce) => {
                self.router.on_announce(&announce, interface, now);
            }
            Err(_) => self.router.report_bad_announce(interface, now),
        }
    }

    /// Opens a single packet to one of the node's destinations and delivers
    /// it. Anything else, and any repeat, is dropped.
    fn take_data(&mut self, packet: &Packet<'_>) {
        let ours = packet.flags.destination_type == DestinationType::Single
            && self.destinations.contains_key(&packet.destination);
        if !ours || !self.seen.insert(packet_hash(packet)) {
            return;
        }
        let Ok(plaintext) = open_single(&self.keys, packet.payload) else {
            return;
        };
        let Some((&rank, payload)) = plaintext.split_first() else {
            return;
        };
        let Some(&class) = Priority::ALL.get(usize::from(rank)) else {
            return;
        };
        self.inboxes
            .deliver(&packet.destination, None, class, payload);
    }
}
