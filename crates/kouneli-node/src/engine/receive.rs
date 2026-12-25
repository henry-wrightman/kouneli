//! Receiving (decision register D30, D31, D39): announces, single packets to
//! the node's destinations or through it, link requests to them, and packets
//! for its links.

use kouneli_link::open_single;
use kouneli_route::Millis;
use kouneli_types::limits::MTU;
use kouneli_types::{InterfaceId, Priority};
use kouneli_wire::{Announce, DestinationType, Packet, PacketType, packet_hash};

use crate::budget::Flow;

use super::{Engine, micros};

impl Engine {
    /// Takes a packet that arrived on `interface` at `now`. Packets from an
    /// interface that isn't open are ignored.
    pub fn receive(&mut self, interface: InterfaceId, bytes: &[u8], now: Millis) {
        if !self.interfaces.contains(&interface) {
            return;
        }
        let Ok(packet) = Packet::parse(bytes, MTU) else {
            return;
        };
        let to_link = packet.flags.destination_type == DestinationType::Link;
        match packet.flags.packet_type {
            PacketType::Announce => self.take_announce(&packet, interface, now),
            PacketType::Data | PacketType::Proof if to_link => {
                if self.links.holds(&packet.destination) {
                    self.take_link_packet(&packet, interface, now);
                } else {
                    self.relay_link_packet(&packet, interface, now);
                }
            }
            PacketType::Data if packet.flags.destination_type == DestinationType::Plain => {
                self.take_path_request(&packet, interface, now);
            }
            // Group packets are taken or dropped here, never forwarded.
            PacketType::Data if packet.flags.destination_type == DestinationType::Group => {
                self.take_group_packet(&packet, interface, now);
            }
            PacketType::Data if self.destinations.contains_key(&packet.destination) => {
                self.take_data(&packet, interface, now);
            }
            PacketType::Data => self.forward(&packet, interface, now),
            PacketType::LinkRequest if self.destinations.contains_key(&packet.destination) => {
                self.take_link_request(&packet, interface, now);
            }
            PacketType::LinkRequest => self.forward(&packet, interface, now),
            PacketType::Proof => self.take_proof(&packet, interface, now),
        }
    }

    fn take_announce(&mut self, packet: &Packet<'_>, interface: InterfaceId, now: Millis) {
        if !self.router.admit_for_verification(interface, now) {
            return;
        }
        let verified = Announce::parse(packet).and_then(|announce| announce.verify());
        match verified {
            // The node's own announces, heard back, give it no path to itself.
            Ok(announce) if announce.identity_hash() == self.identity => {}
            Ok(announce) => {
                let outcome = self.router.on_announce(&announce, interface, now);
                self.observe_capabilities(&announce, now);
                self.hear_announce(&announce);
                let to = announce.destination();
                self.answer_waiting(&to, now);
                self.release_held(&to, (outcome, announce.emission_time()), now);
            }
            Err(_) => self.router.report_bad_announce(interface, now),
        }
    }

    /// Opens a single packet to one of the node's destinations and delivers
    /// it. Cheap checks come first: the destination, the context byte (the
    /// encryption doesn't cover it, so a copy with another context would
    /// otherwise pass duplicate suppression), the duplicate cache, then the
    /// interface's budget, which guards only decryption. A hash is
    /// remembered only once the packet opens, so junk can't flush the cache.
    fn take_data(&mut self, packet: &Packet<'_>, interface: InterfaceId, now: Millis) {
        let ours = packet.flags.destination_type == DestinationType::Single
            && packet.context == 0
            && self.destinations.contains_key(&packet.destination);
        if !ours {
            return;
        }
        let hash = packet_hash(packet);
        if self.seen.contains(&hash) || !self.budget.allow(interface, Flow::Anonymous, now) {
            return;
        }
        let Ok(plaintext) = open_single(&self.keys, packet.payload) else {
            return;
        };
        self.seen.insert(hash);
        let Some((&rank, payload)) = plaintext.split_first() else {
            return;
        };
        let Some(&class) = Priority::ALL.get(usize::from(rank)) else {
            return;
        };
        // Messages to ami.node never reach an application stream (ADR 0013).
        if self.is_kouneli_node(&packet.destination) {
            self.take_kouneli_message(payload, interface, now);
            return;
        }
        if self
            .inboxes
            .deliver(&packet.destination, None, class, payload)
        {
            self.prove_delivery(packet, interface);
        }
    }

    /// Answers a request for a link to one of the node's destinations,
    /// within the interface's budget, as the key work is costly.
    /// The caller hands over only requests for one of the node's
    /// destinations, and parsing takes link requests only to single ones.
    fn take_link_request(&mut self, packet: &Packet<'_>, interface: InterfaceId, now: Millis) {
        // The link's proof couldn't go back on an interface that takes
        // nothing encrypted, so no key work is done for it (D65).
        if self.refuses_encryption(interface) {
            return;
        }
        if !self.budget.allow(interface, Flow::Anonymous, now) {
            return;
        }
        let produced = self.links.accept_request(
            &self.keys,
            packet.destination,
            packet,
            interface,
            micros(now),
        );
        self.apply(produced, now);
    }

    /// Hands a packet for one of the node's links to it, within the
    /// interface's budget. A proof answering a link the node started, or an
    /// acknowledgement of a message it awaits, also spends a check from the
    /// interface's proofs budget and the own links' node budget before its
    /// signature is checked (spec §8, D63), unless the node's own sending
    /// covers it (ADR 0020); anything else costs no signature check. Such a
    /// proof or acknowledgement counts only on the link's own interface, the
    /// way its packets travel (D42): one arriving on another is dropped
    /// before it spends anything.
    fn take_link_packet(&mut self, packet: &Packet<'_>, interface: InterfaceId, now: Millis) {
        let flow = Flow::Link(packet.destination);
        if !self.links.holds(&packet.destination) || !self.budget.allow(interface, flow, now) {
            return;
        }
        if self.links.needs_signature_check(packet)
            && (!self.links.uses(&packet.destination, interface)
                || (!self.links.check_is_covered(packet)
                    && !self.router.admit_own_link_verification(interface, now)))
        {
            return;
        }
        let produced = self.links.handle(packet, micros(now));
        self.apply(produced, now);
        self.settle_held_links();
    }
}
