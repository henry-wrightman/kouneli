//! The link table (decision register D25): every link a node has, open or
//! opening, bounded and keyed by link ID.
//!
//! It does no I/O and reads no clock. Callers pass link packets and the time
//! in microseconds, send the packets in each [`Output`], and call
//! [`LinkTable::poll`] when [`LinkTable::next_deadline`] passes.

mod checks;
mod output;
mod timers;
mod window;

use std::collections::BTreeMap;

use kouneli_types::Destination;
use kouneli_types::limits::LINK_TABLE_MAX;
use kouneli_wire::{IdentityKeys, IdentityPublic, Packet, PacketType};

use crate::channel::CONTEXT_CHANNEL;
use crate::control::{CONTEXT_KEEPALIVE, CONTEXT_LINK_CLOSE};
use crate::packet::{CONTEXT_LINK_RTT, CONTEXT_NONE};
use crate::{Link, LinkError, LinkId, LinkPacket, PendingLink, respond};

pub use output::{CloseReason, LinkEvent, Output};
pub use timers::{HANDSHAKE_TIMEOUT_US, KEEPALIVE_US, STALE_US};
pub use window::EARLY_AHEAD_MAX;

/// Reads the tag of a link message (D60): the node's class for it, which
/// the message and its retries carry. A lower tag is a higher class, and an
/// untagged message counts as the highest when a retry's tag is chosen.
pub type Classifier = fn(&[u8]) -> Option<u8>;

/// The classifier of a table given none: nothing is tagged.
pub(crate) const fn untagged(_message: &[u8]) -> Option<u8> {
    None
}

/// Every link a node has, open or opening.
#[derive(Debug)]
pub struct LinkTable {
    entries: BTreeMap<LinkId, Entry>,
    capacity: usize,
    classify: Classifier,
    /// Messages waiting for an earlier one, over every link (ADR 0020).
    early: usize,
}

#[derive(Debug)]
enum Entry {
    /// A link this node asked for, waiting for the proof.
    Pending {
        pending: Box<PendingLink>,
        started_us: u64,
    },
    Open(Box<Open>),
}

#[derive(Debug)]
struct Open {
    link: Link,
    started_us: u64,
    /// When the peer last sent something new that authenticated.
    last_heard_us: u64,
    last_keepalive_us: u64,
    /// Keepalives sent since the peer was last heard.
    keepalive_tries: u8,
    /// The responder's proof, for a replayed request, until the link is
    /// established.
    proof: Option<LinkPacket>,
}

impl LinkTable {
    /// A table holding at most `capacity` links, and never more than
    /// [`LINK_TABLE_MAX`].
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            capacity: capacity.min(LINK_TABLE_MAX),
            classify: untagged,
            early: 0,
        }
    }

    /// This table, tagging each link's messages and their retries with what
    /// `classify` reads from the messages (D60).
    #[must_use]
    pub fn with_classifier(mut self, classify: Classifier) -> Self {
        self.classify = classify;
        self
    }

    /// The most links the table holds.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Links held, open or opening.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the table holds no links.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether any link is still opening, or has sent a message not yet
    /// acknowledged: whether the table's timers may still send something a
    /// peer is waiting for.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.entries.values().any(|entry| match entry {
            Entry::Pending { .. } => true,
            Entry::Open(open) => open.link.outstanding() > 0,
        })
    }

    /// The link with this ID, once it is past its request.
    #[must_use]
    pub fn link(&self, id: LinkId) -> Option<&Link> {
        match self.entries.get(&id)? {
            Entry::Open(open) => Some(&open.link),
            Entry::Pending { .. } => None,
        }
    }

    /// Starts a link to `destination`, whose identity is `identity`.
    /// Returns its ID and the request to send.
    ///
    /// # Errors
    ///
    /// [`LinkError::TableFull`], or [`LinkError::Random`].
    pub fn initiate(
        &mut self,
        destination: Destination,
        identity: &IdentityPublic,
        now_us: u64,
    ) -> Result<(LinkId, LinkPacket), LinkError> {
        self.check_room(false)?;
        let pending = PendingLink::initiate(destination, identity, now_us)?;
        let id = pending.link_id();
        let request = pending.request_packet();
        let entry = Entry::Pending {
            pending: Box::new(pending),
            started_us: now_us,
        };
        self.entries.insert(id, entry);
        Ok((id, request))
    }

    /// Answers a request to `destination`, one of `keys`' destinations. A
    /// request the table already holds is refused before any key work,
    /// unless its link is still waiting, when its proof is sent again.
    ///
    /// Links peers start may fill at most three quarters of the table, and
    /// unfinished ones at most a quarter (at least one), so a quarter is
    /// always left for links this node opens.
    ///
    /// # Errors
    ///
    /// [`LinkError::TableFull`] when the table or a share is full;
    /// [`LinkError::Malformed`] for a request already answered; or whatever
    /// [`respond`] returns.
    pub fn accept_request(
        &mut self,
        keys: &IdentityKeys,
        destination: Destination,
        request: &Packet<'_>,
        now_us: u64,
    ) -> Result<Output, LinkError> {
        let id = LinkId::of_request(request);
        if let Some(entry) = self.entries.get(&id) {
            return match entry {
                Entry::Open(open) => open.proof.clone().map(Output::sending),
                Entry::Pending { .. } => None,
            }
            .ok_or(LinkError::Malformed);
        }
        self.check_room(true)?;
        let (mut link, proof) = respond(keys, destination, request, now_us)?;
        link.set_classifier(self.classify);
        let open = Open::new(link, now_us, now_us, Some(proof.clone()));
        self.entries.insert(id, Entry::Open(Box::new(open)));
        Ok(Output::sending(proof))
    }

    /// Takes a packet addressed to a link: a proof, an acknowledgement, an
    /// RTT packet, a message, a keepalive or a close.
    ///
    /// # Errors
    ///
    /// [`LinkError::NoLink`] for a link the table doesn't hold,
    /// [`LinkError::Malformed`] for a packet of a kind the link doesn't
    /// expect, or whatever the link returns for it.
    pub fn handle(&mut self, packet: &Packet<'_>, now_us: u64) -> Result<Output, LinkError> {
        let id = LinkId::from_destination(packet.destination);
        let entry = self.entries.get_mut(&id).ok_or(LinkError::NoLink)?;
        match entry {
            Entry::Pending {
                pending,
                started_us,
            } => {
                let (mut link, rtt) = pending.accept_proof(packet, now_us)?;
                link.set_classifier(self.classify);
                let open = Open::new(link, *started_us, now_us, None);
                *entry = Entry::Open(Box::new(open));
                Ok(Output {
                    send: vec![rtt],
                    events: vec![LinkEvent::Established(id)],
                })
            }
            Entry::Open(open) => {
                let before = open.link.early_len();
                open.link
                    .channel_mut()
                    .set_far(self.early < EARLY_AHEAD_MAX);
                let output = open.handle(id, packet, now_us);
                let after = open.link.early_len();
                self.early = self.early.saturating_add(after).saturating_sub(before);
                let output = output?;
                if output
                    .events
                    .contains(&LinkEvent::Closed(id, CloseReason::Remote))
                {
                    self.forget(id);
                }
                Ok(output)
            }
        }
    }

    /// The sequence number the next message sent on link `id` will take,
    /// which [`LinkEvent::Acknowledged`] reports when the peer has it, or
    /// `None` for a link that isn't open.
    #[must_use]
    pub fn next_sequence(&self, id: LinkId) -> Option<u32> {
        match self.entries.get(&id)? {
            Entry::Open(open) => Some(open.link.next_sequence()),
            Entry::Pending { .. } => None,
        }
    }

    /// Sends `message` on link `id`.
    ///
    /// # Errors
    ///
    /// [`LinkError::NoLink`], [`LinkError::NotEstablished`], or whatever
    /// [`Link::send`] returns.
    pub fn send(
        &mut self,
        id: LinkId,
        message: &[u8],
        now_us: u64,
    ) -> Result<LinkPacket, LinkError> {
        match self.entries.get_mut(&id).ok_or(LinkError::NoLink)? {
            Entry::Open(open) => open.link.send(message, now_us),
            Entry::Pending { .. } => Err(LinkError::NotEstablished),
        }
    }

    /// Sends `message` on link `id` with `tag` in place of what the
    /// classifier would read from it, for a message whose bytes don't name
    /// its class, such as a transfer's chunk (D60, D137). Retries count it
    /// as they count a classified message's tag.
    ///
    /// # Errors
    ///
    /// As [`LinkTable::send`].
    pub fn send_tagged(
        &mut self,
        id: LinkId,
        message: &[u8],
        tag: Option<u8>,
        now_us: u64,
    ) -> Result<LinkPacket, LinkError> {
        match self.entries.get_mut(&id).ok_or(LinkError::NoLink)? {
            Entry::Open(open) => open.link.send_tagged(message, tag, now_us),
            Entry::Pending { .. } => Err(LinkError::NotEstablished),
        }
    }

    /// Closes link `id` and returns the close to send, if the link has a
    /// key yet. No [`LinkEvent::Closed`] is reported: the caller asked.
    ///
    /// # Errors
    ///
    /// [`LinkError::NoLink`].
    pub fn close(&mut self, id: LinkId) -> Result<Option<LinkPacket>, LinkError> {
        match self.forget(id).ok_or(LinkError::NoLink)? {
            Entry::Open(open) => Ok(open.link.close_packet().ok()),
            Entry::Pending { .. } => Ok(None),
        }
    }

    fn check_room(&self, peer_started: bool) -> Result<(), LinkError> {
        if self.entries.len() >= self.capacity {
            return Err(LinkError::TableFull);
        }
        if !peer_started {
            return Ok(());
        }
        let quarter = self.capacity / 4;
        let mut theirs = 0_usize;
        let mut waiting = 0_usize;
        for entry in self.entries.values() {
            if let Entry::Open(open) = entry
                && !open.link.is_initiator()
            {
                theirs = theirs.saturating_add(1);
                waiting = waiting.saturating_add(usize::from(open.proof.is_some()));
            }
        }
        if theirs >= self.capacity.saturating_sub(quarter) || waiting >= quarter.max(1) {
            return Err(LinkError::TableFull);
        }
        Ok(())
    }
}

impl Open {
    const fn new(link: Link, started_us: u64, heard_us: u64, proof: Option<LinkPacket>) -> Self {
        Self {
            link,
            started_us,
            last_heard_us: heard_us,
            last_keepalive_us: heard_us,
            keepalive_tries: 0,
            proof,
        }
    }

    /// Takes a packet for this open link, by type and context. Only a new
    /// packet that authenticates counts as hearing from the peer.
    fn handle(
        &mut self,
        id: LinkId,
        packet: &Packet<'_>,
        now_us: u64,
    ) -> Result<Output, LinkError> {
        let mut output = Output::default();
        let was_established = self.link.is_established();
        let mut fresh = true;
        match (packet.flags.packet_type, packet.context) {
            (PacketType::Proof, CONTEXT_NONE) => {
                let sequence = self.link.accept_ack_numbered(packet, now_us)?;
                output.events.push(LinkEvent::Acknowledged(id, sequence));
            }
            (PacketType::Data, CONTEXT_LINK_RTT) => self.link.accept_rtt(packet, now_us)?,
            (PacketType::Data, CONTEXT_CHANNEL) => {
                let received = self.link.receive(packet, now_us)?;
                fresh = !received.duplicate;
                output.send.push(received.proof);
                if !received.messages.is_empty() {
                    output
                        .events
                        .push(LinkEvent::Messages(id, received.messages));
                }
            }
            (PacketType::Data, CONTEXT_KEEPALIVE) => {
                output.send.extend(self.link.take_keepalive(packet)?);
            }
            (PacketType::Data, CONTEXT_LINK_CLOSE) => {
                self.link.check_close(packet)?;
                output
                    .events
                    .push(LinkEvent::Closed(id, CloseReason::Remote));
            }
            _ => return Err(LinkError::Malformed),
        }
        if !was_established && self.link.is_established() {
            self.proof = None;
            output.events.insert(0, LinkEvent::Established(id));
        }
        if fresh {
            self.last_heard_us = self.last_heard_us.max(now_us);
            self.keepalive_tries = 0;
        }
        Ok(output)
    }
}
