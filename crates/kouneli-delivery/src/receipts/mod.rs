//! Single packets this node sent and awaits delivery proofs for (spec §10,
//! §12, decision register D47, D61): each packet's hash, the identity that
//! must sign for it and its receipt's resolver, keyed by where its proof is
//! addressed, the hash cut to 16 bytes. Bounded: at most [`RECEIPTS_MAX`]
//! wait, and the oldest goes first when full, so a node's own sends never
//! block. Each waits the proof wait ([`PROOF_WAIT`] by default) from when
//! its frame leaves the queue, so time spent queued behind a slow link
//! doesn't count; one that never leaves waits [`QUEUE_WAIT_MAX`] from when
//! it was queued. Where the driver reports when each frame ended on the air
//! (D93), the wait counts from that report instead, so time queued in the
//! driver doesn't count either (D97). A proof settles the receipt as
//! delivered; one that expires or is pushed out leaves it unconfirmed.

mod stage;

use std::collections::BTreeMap;

use kouneli_crypto::SHA256_LEN;
use kouneli_link::ProofPacket;
use kouneli_route::Millis;
use kouneli_types::limits::MTU;
use kouneli_types::{Destination, InterfaceId, ReceiptResolver, TRUNCATED_HASH_LEN};
use kouneli_wire::{IdentityPublic, Packet, packet_hash};
use stage::{Awaiting, Pending, Stage};

/// Single packets awaiting their proofs at once (*provisional*).
pub const RECEIPTS_MAX: usize = 1_024;

/// How long a single packet's proof is awaited by default (spec §12).
pub const PROOF_WAIT: Millis = Millis(10_000);

/// How long a single packet may wait in the queue, unsent, before its
/// receipt is unconfirmed (*provisional*, D61): the frame was lost with its
/// interface, or a slow link never got to it.
pub const QUEUE_WAIT_MAX: Millis = Millis(60_000);

/// Where a proof of the packet with `hash` is addressed.
pub(crate) fn proof_destination(hash: &[u8; SHA256_LEN]) -> Destination {
    let mut bytes = [0; TRUNCATED_HASH_LEN];
    for (to, from) in bytes.iter_mut().zip(hash) {
        *to = *from;
    }
    Destination::from_bytes(bytes)
}

#[derive(Debug)]
pub struct Receipts {
    awaiting: BTreeMap<Destination, Awaiting>,
    pending: Pending,
    proven: u64,
    wait: Millis,
}

impl Default for Receipts {
    fn default() -> Self {
        Self {
            awaiting: BTreeMap::new(),
            pending: Pending::default(),
            proven: 0,
            wait: PROOF_WAIT,
        }
    }
}

impl Receipts {
    /// Awaits each proof for `wait` from when its packet leaves, for packets
    /// that leave from now on.
    pub const fn set_wait(&mut self, wait: Millis) {
        self.wait = wait;
    }

    /// Awaits a proof, signed by `signer`, of the packet with `hash`, queued
    /// at `now`, to settle `resolver`. Expired entries go first, then, when
    /// full, the oldest queued. Its wait starts when it leaves
    /// ([`Receipts::left`]).
    pub fn expect(
        &mut self,
        hash: [u8; SHA256_LEN],
        signer: IdentityPublic,
        resolver: ReceiptResolver,
        now: Millis,
    ) {
        self.expire(now);
        if self.awaiting.len() >= RECEIPTS_MAX
            && let Some(oldest) = self
                .awaiting
                .iter()
                .min_by_key(|(_, awaiting)| awaiting.queued)
                .map(|(key, _)| *key)
        {
            self.remove(&oldest);
        }
        let awaiting = Awaiting {
            hash,
            signer,
            queued: now,
            stage: Stage::Queued,
            resolver,
        };
        let key = proof_destination(&hash);
        self.remove(&key);
        self.awaiting.insert(key, awaiting);
        self.pending.add(Stage::Queued);
    }

    /// Starts the proof wait of the packet in `frame`, which left at `now`,
    /// if it is one awaited and its wait hasn't started: from now, or, if
    /// it was handed to `reports`' driver, which reports when each frame
    /// ends on the air, from that report ([`Receipts::aired`], D97). Frames
    /// are hashed only while some awaited packet hasn't left; the hash tells
    /// any other frame apart.
    pub fn left(&mut self, frame: &[u8], reports: Option<InterfaceId>, now: Millis) {
        let left = Stage::left(reports, now, self.wait);
        if self.pending.queued != 0 {
            self.restage(frame, |stage| (stage == Stage::Queued).then_some(left));
        }
    }

    /// Notes that `frame` ended on `interface`'s air at `ended`. Its packet's
    /// proof wait, if it awaits this report, counts from then. So does each
    /// wait still running then on that interface: the node's own frames
    /// kept the channel busy, so a proof couldn't come back meanwhile.
    pub fn aired(&mut self, interface: InterfaceId, frame: &[u8], ended: Millis) {
        if self.pending.unaired != 0 {
            self.restage(frame, |stage| stage.reported(interface, ended));
        }
        for awaiting in self.awaiting.values_mut() {
            awaiting.extend(interface, ended);
        }
    }

    /// Notes that `interface` closed: the waits of packets handed there
    /// count from their last report, or else from their handover (D61),
    /// as no more reports will come.
    pub fn closed(&mut self, interface: InterfaceId) {
        for awaiting in self.awaiting.values_mut() {
            awaiting.stage = awaiting.stage.closed(interface);
        }
        self.pending = Pending::of(self.awaiting.values());
    }

    /// Moves the packet awaited in `frame`, if any, to the stage `next`
    /// gives for its current one, if it gives one.
    fn restage(&mut self, frame: &[u8], next: impl FnOnce(Stage) -> Option<Stage>) {
        let Ok(packet) = Packet::parse(frame, MTU) else {
            return;
        };
        let key = proof_destination(&packet_hash(&packet));
        let Some(awaiting) = self.awaiting.get_mut(&key) else {
            return;
        };
        if let Some(stage) = next(awaiting.stage) {
            let was = core::mem::replace(&mut awaiting.stage, stage);
            self.pending.remove(was);
            self.pending.add(stage);
        }
    }

    /// Forgets the packet awaited at `key`, keeping the pending counts.
    fn remove(&mut self, key: &Destination) -> Option<Awaiting> {
        let awaiting = self.awaiting.remove(key)?;
        self.pending.remove(awaiting.stage);
        Some(awaiting)
    }

    /// Whether a proof addressed to `destination` is awaited at `now`: a
    /// cheap check before any signature work.
    pub fn awaits(&self, destination: &Destination, now: Millis) -> bool {
        self.awaiting
            .get(destination)
            .is_some_and(|awaiting| awaiting.is_live(now))
    }

    /// Whether `proof` is an explicit proof claiming another hash than the
    /// packet it is addressed to: forged, which needs no signature check to
    /// tell (D52).
    pub fn claims_other(&self, proof: &ProofPacket) -> bool {
        self.awaiting
            .get(&proof.destination())
            .is_some_and(|awaiting| proof.claims_other_than(&awaiting.hash))
    }

    /// Takes `proof` if it proves an awaited packet, signed by the identity
    /// sent to, and counts the delivery. A proof that doesn't verify leaves
    /// the packet awaited, so a forged one can't cancel the real one.
    pub fn prove(&mut self, proof: &ProofPacket, now: Millis) -> bool {
        let key = proof.destination();
        let proven = self.awaiting.get(&key).is_some_and(|awaiting| {
            awaiting.is_live(now) && proof.verify(&awaiting.signer, &awaiting.hash).is_ok()
        });
        if proven && let Some(awaiting) = self.remove(&key) {
            awaiting.resolver.delivered();
            self.proven = self.proven.saturating_add(1);
        }
        proven
    }

    /// Forgets the packets whose wait has run out at `now`, leaving their
    /// receipts unconfirmed.
    pub fn expire(&mut self, now: Millis) {
        self.awaiting.retain(|_, awaiting| awaiting.is_live(now));
        self.pending = Pending::of(self.awaiting.values());
    }

    /// Forgets every awaited packet, leaving their receipts unconfirmed, as
    /// when the node stops.
    pub fn clear(&mut self) {
        self.awaiting.clear();
        self.pending = Pending::default();
    }

    /// When the next wait runs out, if any packet is awaited.
    pub fn next_expiry(&self) -> Option<Millis> {
        self.awaiting.values().map(Awaiting::deadline).min()
    }

    /// Single packets whose proofs are awaited, counting any that expired
    /// since the last send or tick.
    pub fn len(&self) -> usize {
        self.awaiting.len()
    }

    /// Whether no proof is awaited.
    pub fn is_empty(&self) -> bool {
        self.awaiting.is_empty()
    }

    /// Deliveries proven so far.
    pub const fn proven(&self) -> u64 {
        self.proven
    }
}

#[cfg(test)]
mod tests {
    use kouneli_types::{Delivery, SendReceipt};
    use kouneli_wire::IdentityKeys;

    use super::{Millis, QUEUE_WAIT_MAX, Receipts};

    fn awaited(receipts: &mut Receipts, byte: u8, now: Millis) -> SendReceipt {
        let signer = IdentityKeys::generate().unwrap().public();
        let (receipt, resolver) = SendReceipt::tracked();
        receipts.expect([byte; 32], signer, resolver, now);
        receipt
    }

    /// An explicit proof of `claimed`, with any signature.
    fn explicit(claimed: [u8; 32]) -> kouneli_link::ProofPacket {
        let mut bytes = claimed.to_vec();
        bytes.extend_from_slice(&[0; 64]);
        kouneli_link::ProofPacket::explicit(&kouneli_link::DeliveryProof::parse(&bytes).unwrap())
    }

    #[test]
    fn an_explicit_proof_of_another_hash_at_an_awaited_address_is_forged() {
        let mut receipts = Receipts::default();
        let _receipt = awaited(&mut receipts, 7, Millis(0));
        // The same first 16 bytes, so the same address, but another hash.
        let mut other = [7; 32];
        other[31] = 8;
        assert!(receipts.claims_other(&explicit(other)));
        assert!(!receipts.claims_other(&explicit([7; 32])));
        assert!(
            !receipts.claims_other(&explicit([9; 32])),
            "nothing awaited there"
        );
    }

    #[test]
    fn expiring_forgets_a_packet_once_its_deadline_passes() {
        let mut receipts = Receipts::default();
        receipts.set_wait(Millis(2_000));
        let unsent = awaited(&mut receipts, 1, Millis(0));
        receipts.expire(Millis(QUEUE_WAIT_MAX.0.saturating_sub(1)));
        assert_eq!((receipts.len(), unsent.delivery()), (1, Delivery::Pending));
        assert!(!receipts.is_empty());
        receipts.expire(QUEUE_WAIT_MAX);
        assert!(receipts.is_empty());
        assert_eq!(
            (receipts.len(), unsent.delivery()),
            (0, Delivery::Unconfirmed)
        );
        assert_eq!(receipts.pending.queued, 0);
    }

    /// The frame of a single packet carrying `body`, awaited by `receipts`.
    fn sent(receipts: &mut Receipts, body: &[u8]) -> Vec<u8> {
        use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};
        let flags = Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Data,
        };
        let destination = kouneli_types::Destination::from_bytes([3; 16]);
        let (transport_id, context, payload) = (None, 0, body);
        let packet = Packet {
            flags,
            hops: 0,
            transport_id,
            destination,
            context,
            payload,
        };
        let signer = IdentityKeys::generate().unwrap().public();
        let (_, resolver) = SendReceipt::tracked();
        receipts.expect(super::packet_hash(&packet), signer, resolver, Millis(0));
        packet.encode(super::MTU).unwrap()
    }

    #[test]
    fn the_pending_counts_follow_each_packet_through_its_stages() {
        let mut receipts = Receipts::default();
        let air = super::InterfaceId::new(1);
        let (first, second) = (sent(&mut receipts, b"1"), sent(&mut receipts, b"2"));
        let counts = |r: &Receipts| (r.pending.queued, r.pending.unaired);
        assert_eq!(counts(&receipts), (2, 0));
        receipts.left(&first, Some(air), Millis(1));
        assert_eq!(counts(&receipts), (1, 1));
        receipts.left(&second, None, Millis(1));
        assert_eq!(counts(&receipts), (0, 1));
        // Awaited again, the packet is queued again.
        let _ = sent(&mut receipts, b"1");
        assert_eq!(counts(&receipts), (1, 0));
        receipts.left(&first, Some(air), Millis(2));
        receipts.aired(air, &first, Millis(3));
        assert_eq!(counts(&receipts), (0, 0));
    }
}
