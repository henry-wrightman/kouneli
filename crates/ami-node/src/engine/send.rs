//! Sending (decision register D30, D31): on an open link this node started
//! to the destination, or else as a single packet, which also starts a link
//! to a neighbour.

use ami_link::{LinkError, LinkPacket, seal_single};
use ami_route::Millis;
use ami_types::TRUNCATED_HASH_LEN;
use ami_types::limits::MTU;
use ami_types::{Destination, InterfaceId, Priority, SendError, SendReceipt};
use ami_wire::{DestinationType, Flags, IdentityPublic, Packet, PacketType, Propagation};

use super::{Engine, SINGLE_PAYLOAD_MAX, micros};
use crate::links::{LinkSend, Produced};

impl Engine {
    /// Sends `payload` to `to` in `class`, on the interface its path came
    /// from: on the link this node opened to `to` if it is open and can take
    /// it, or else as a single packet sealed for `to`'s identity. A first
    /// single packet to a neighbour starts a link to it, unless links are
    /// turned off.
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
        if payload.len() > SINGLE_PAYLOAD_MAX {
            return Err(SendError::PayloadTooLarge {
                max: SINGLE_PAYLOAD_MAX,
            });
        }
        let path = self.router.path(to, now).ok_or(SendError::NoPath)?;
        let (interface, next_hop) = (path.interface(), path.next_hop());
        // Routing keeps paths through a closed interface until they expire.
        if !self.interfaces.contains(&interface) {
            return Err(SendError::NoPath);
        }
        // Checked first, so a message the link takes is never refused after.
        if !self.outbound.has_room(class) {
            return Err(SendError::QueueFull { class });
        }
        let neighbour = next_hop.is_none();
        if self.send_on_link(to, interface, neighbour, class, payload, now) {
            return Ok(SendReceipt::accepted());
        }
        let identity = self.router.identity(to).ok_or(SendError::NoPath)?;
        self.send_single(to, &identity, next_hop, class, payload, interface)?;
        if self.open_links && neighbour && !self.links.has_link_to(to) {
            self.start_link(to, &identity, interface, now);
        }
        Ok(SendReceipt::accepted())
    }

    /// Sends on the link this node started to `to`, if it is open, still on
    /// `to`'s path, and can take the message. A link whose neighbour has
    /// moved, or that can't take more, is closed so a new one can start.
    fn send_on_link(
        &mut self,
        to: &Destination,
        interface: InterfaceId,
        neighbour: bool,
        class: Priority,
        payload: &[u8],
        now: Millis,
    ) -> bool {
        let Some(on) = self.links.interface_to(to) else {
            return false;
        };
        if !neighbour || on != interface {
            let closing = self.links.close_to(to);
            self.queue_control(closing);
            return false;
        }
        let Some(id) = self.links.established_to(to) else {
            return false;
        };
        match self.links.send(id, class, payload, micros(now)) {
            LinkSend::Sent(on, packet) => self.queue_link(class, on, &packet),
            LinkSend::Busy => false,
            LinkSend::Closed(closing) => {
                self.queue_control(closing);
                false
            }
        }
    }

    /// Starts a link to `to`. A request that can't be queued is abandoned,
    /// or it would block another until the handshake timed out.
    fn start_link(
        &mut self,
        to: &Destination,
        identity: &IdentityPublic,
        interface: InterfaceId,
        now: Millis,
    ) {
        let Some((on, request)) = self.links.start(*to, identity, interface, micros(now)) else {
            return;
        };
        if !self.queue_link(Priority::Control, on, &request) {
            let _ = self.links.close_to(to);
        }
    }

    fn queue_control(&mut self, frame: Option<(InterfaceId, LinkPacket)>) {
        if let Some((on, packet)) = frame {
            self.queue_link(Priority::Control, on, &packet);
        }
    }

    fn send_single(
        &mut self,
        to: &Destination,
        identity: &IdentityPublic,
        next_hop: Option<[u8; TRUNCATED_HASH_LEN]>,
        class: Priority,
        payload: &[u8],
        interface: InterfaceId,
    ) -> Result<(), SendError> {
        let mut plaintext = Vec::with_capacity(payload.len().saturating_add(1));
        plaintext.push(class.rank());
        plaintext.extend_from_slice(payload);
        let sealed = seal_single(identity, &plaintext).map_err(|error| match error {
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
        Ok(())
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

    /// Queues what the links produced, frames in the `control` class (D31),
    /// and delivers their messages.
    pub(super) fn apply(&mut self, produced: Produced) {
        for (interface, packet) in produced.frames {
            self.queue_link(Priority::Control, interface, &packet);
        }
        for (destination, class, payload) in produced.deliveries {
            self.inboxes.deliver(&destination, None, class, &payload);
        }
    }
}
