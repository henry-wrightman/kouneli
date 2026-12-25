//! Sending (decision register D30, D31, D42): on an open link this node
//! started to the destination, or else as a single packet, which also starts
//! a link to it, through relays if it is beyond a hop.

use kouneli_crypto::SHA256_LEN;
use kouneli_link::{LinkPacket, seal_single};
use kouneli_route::Millis;
use kouneli_transfer::Frame;
use kouneli_types::TRUNCATED_HASH_LEN;
use kouneli_types::limits::MTU;
use kouneli_types::{Destination, InterfaceId, Priority, SendError, SendReceipt};
use kouneli_wire::{
    DestinationType, Flags, IdentityPublic, Packet, PacketType, Propagation, TransportId,
    packet_hash,
};

use super::{Engine, SINGLE_PAYLOAD_MAX, micros};
use crate::links::{Arrival, LinkSend, Produced};

/// The interface a packet leaves by, and the relay it goes through.
pub(super) type Route = (InterfaceId, Option<TransportId>);

/// What a send went out as.
pub(super) enum Sent {
    /// A message on the link to the destination, with its receipt.
    Link(SendReceipt),
    /// A single packet with this hash, sealed for this identity, by this
    /// route.
    Single([u8; SHA256_LEN], Box<IdentityPublic>, Route),
}

impl Engine {
    /// Sends `payload` to `to` in `class`, on the interface its path came
    /// from: on the link this node opened to `to` if it is open and can take
    /// it, or else as a single packet sealed for `to`'s identity. A first
    /// single packet to a destination starts a link to it, through relays if
    /// it is beyond a hop, unless links are turned off.
    ///
    /// # Errors
    ///
    /// [`SendError::NoPath`] until `to` has announced on an open interface,
    /// [`SendError::PayloadTooLarge`], [`SendError::QueueFull`], or
    /// [`SendError::NotPermitted`] if the path's interface may not carry
    /// encrypted traffic or sealing failed. A send refused for
    /// want of a path asks for one (D44), so a later send can succeed
    /// without waiting for `to`'s next announce.
    pub fn send(
        &mut self,
        to: &Destination,
        class: Priority,
        payload: &[u8],
        now: Millis,
    ) -> Result<SendReceipt, SendError> {
        let sent = self.send_routed(to, class, payload, now);
        if matches!(sent, Err(SendError::NoPath)) {
            self.request_path(to, now);
        }
        sent
    }

    fn send_routed(
        &mut self,
        to: &Destination,
        class: Priority,
        payload: &[u8],
        now: Millis,
    ) -> Result<SendReceipt, SendError> {
        match self.route_send(to, class, payload, now)? {
            Sent::Link(receipt) => Ok(receipt),
            Sent::Single(hash, identity, route) => {
                let (receipt, resolver) = SendReceipt::tracked();
                self.receipts.expect(hash, *identity, resolver, now);
                if self.open_links && !self.links.has_link_to(to) {
                    self.start_link(to, &identity, route, now);
                }
                Ok(receipt)
            }
        }
    }

    /// Sends `payload` along `to`'s path: on the link this node opened to
    /// `to` if it is on that route, or as a single packet. Opens no link.
    pub(super) fn route_send(
        &mut self,
        to: &Destination,
        class: Priority,
        payload: &[u8],
        now: Millis,
    ) -> Result<Sent, SendError> {
        if payload.len() > SINGLE_PAYLOAD_MAX {
            return Err(SendError::PayloadTooLarge {
                max: SINGLE_PAYLOAD_MAX,
            });
        }
        let route = self.usable_route(to, class, now)?;
        let (interface, next_hop) = route;
        if let Some(receipt) = self.send_on_link(to, route, class, payload, now) {
            return Ok(Sent::Link(receipt));
        }
        let identity = self.router.identity(to).ok_or(SendError::NoPath)?;
        let hash = self.send_single(to, &identity, next_hop, class, payload, interface)?;
        Ok(Sent::Single(hash, Box::new(identity), route))
    }

    /// `to`'s path, if it is on an open interface that may carry encrypted
    /// traffic and has room in `class`'s queue.
    pub(super) fn usable_route(
        &self,
        to: &Destination,
        class: Priority,
        now: Millis,
    ) -> Result<Route, SendError> {
        let path = self.router.path(to, now).ok_or(SendError::NoPath)?;
        let route = (path.interface(), path.next_hop());
        let interface = route.0;
        // Routing keeps paths through a closed interface until they expire.
        if !self.interfaces.contains(&interface) {
            return Err(SendError::NoPath);
        }
        // Everything the node sends to a destination is encrypted (D65).
        if !self.outbound.encryption_allowed(interface) {
            return Err(SendError::NotPermitted);
        }
        // Checked first, so a message the link takes is never refused after.
        if !self.outbound.has_room(class, interface) {
            return Err(SendError::QueueFull { class });
        }
        Ok(route)
    }

    /// Sends on the link this node started to `to`, if it is open, still on
    /// `to`'s path, and can take the message, and returns its receipt, which
    /// the link's acknowledgement settles (D61). A link that can't take more
    /// is closed so a new one can start.
    ///
    /// A link whose path has moved to another interface or another next
    /// relay is left as it is (D86): the message goes as a single packet on
    /// the path, and no new link starts while this one is open. A path that
    /// moved and came back, as one does when a longer copy of an announce
    /// arrives before a shorter one, finds the link still up; a destination
    /// that really moved leaves it carrying nothing, so it closes once idle
    /// (D43).
    fn send_on_link(
        &mut self,
        to: &Destination,
        route: Route,
        class: Priority,
        payload: &[u8],
        now: Millis,
    ) -> Option<SendReceipt> {
        if self.links.route_to(to)? != route {
            return None;
        }
        let id = self.links.established_to(to)?;
        match self.links.send(id, class, payload, micros(now)) {
            LinkSend::Sent(on, packet, sequence) => {
                if !self.queue_link(class, on, &packet) {
                    return None;
                }
                let (receipt, resolver) = SendReceipt::tracked();
                self.links.expect(id, sequence, resolver);
                Some(receipt)
            }
            LinkSend::Busy => None,
            LinkSend::Closed(closing) => {
                self.queue_control(closing);
                None
            }
        }
    }

    /// Starts a link to `to`. Beyond a hop, the request goes through the
    /// path's next relay, which records the link (D42). A request that can't
    /// be queued is abandoned, or it would block another until the handshake
    /// timed out.
    pub(super) fn start_link(
        &mut self,
        to: &Destination,
        identity: &IdentityPublic,
        route: Route,
        now: Millis,
    ) {
        let Some((on, request)) = self.links.start(*to, identity, route, micros(now)) else {
            return;
        };
        let mut packet = request.packet();
        if let Some(relay) = route.1 {
            packet.transport_id = Some(relay);
            packet.flags.propagation = Propagation::Transport;
        }
        let queued = packet
            .encode(MTU)
            .is_ok_and(|bytes| self.outbound.push(Priority::Control, (on, bytes)));
        if !queued {
            let _ = self.links.close_to(to);
        }
    }

    pub(super) fn queue_control(&mut self, frame: Option<(InterfaceId, LinkPacket)>) {
        if let Some((on, packet)) = frame {
            self.queue_link(Priority::Control, on, &packet);
        }
    }

    pub(super) fn send_single(
        &mut self,
        to: &Destination,
        identity: &IdentityPublic,
        next_hop: Option<[u8; TRUNCATED_HASH_LEN]>,
        class: Priority,
        payload: &[u8],
        interface: InterfaceId,
    ) -> Result<[u8; SHA256_LEN], SendError> {
        let mut plaintext = Vec::with_capacity(payload.len().saturating_add(1));
        plaintext.push(class.rank());
        plaintext.extend_from_slice(payload);
        // The payload's size was checked first, so sealing fails only on
        // a bad key or no randomness.
        let sealed = seal_single(identity, &plaintext).map_err(|_| SendError::NotPermitted)?;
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
        let hash = packet_hash(&packet);
        if !self.outbound.push(class, (interface, bytes)) {
            return Err(SendError::QueueFull { class });
        }
        Ok(hash)
    }

    /// Queues a link's packet in `class`. Returns false if it was dropped;
    /// the link sends it again if it needs to.
    pub(super) fn queue_link(
        &mut self,
        class: Priority,
        interface: InterfaceId,
        packet: &LinkPacket,
    ) -> bool {
        packet
            .packet()
            .encode(MTU)
            .is_ok_and(|bytes| self.outbound.push(class, (interface, bytes)))
    }

    /// Queues what the links produced, and delivers what arrived on them. A
    /// retry goes in the highest class of the messages waiting on it;
    /// handshake, acknowledgement, keepalive and close packets in `control`
    /// (D31, D60).
    pub(super) fn apply(&mut self, produced: Produced, now: Millis) {
        for (interface, packet) in produced.frames {
            let class = packet
                .tag()
                .and_then(|rank| Priority::ALL.get(usize::from(rank)).copied())
                .unwrap_or(Priority::Control);
            self.queue_link(class, interface, &packet);
        }
        for arrival in produced.arrivals {
            self.take_arrival(&arrival, now);
        }
        for (link, answer) in produced.answers {
            if self.transfers.answer(link, answer) {
                // Its receiver takes the usual window again (ADR 0020).
                self.links.narrow(link);
            }
        }
    }

    /// Delivers a message or transfer from a link, and tells a transfer's
    /// sender whether the destination's stream took it (D137, D138).
    fn take_arrival(&mut self, arrival: &Arrival, now: Millis) {
        // Kouneli-mode messages come as single packets, never on a link.
        let queued = if self.is_kouneli_node(&arrival.destination) {
            self.drop_kouneli_message();
            false
        } else {
            self.inboxes
                .deliver(&arrival.destination, None, arrival.class, &arrival.payload)
        };
        let Some((link, id)) = arrival.transfer else {
            return;
        };
        let answer = if queued {
            Frame::Received { id }
        } else {
            Frame::Refuse { id }
        };
        if let Some((interface, packet)) = self.links.reply(link, &answer, micros(now)) {
            self.queue_link(Priority::Control, interface, &packet);
        }
    }
}
