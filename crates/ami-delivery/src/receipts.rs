//! Single packets this node sent and awaits delivery proofs for (spec §10,
//! §12, decision register D47, D61): each packet's hash, the identity that
//! must sign for it and its receipt's resolver, keyed by where its proof is
//! addressed, the hash cut to 16 bytes. Bounded: at most [`RECEIPTS_MAX`]
//! wait, and the oldest goes first when full, so a node's own sends never
//! block. Each waits the proof wait ([`PROOF_WAIT`] by default) from when
//! its frame leaves the queue, so time spent queued behind a slow link
//! doesn't count; one that never leaves waits [`QUEUE_WAIT_MAX`] from when
//! it was queued. A proof settles the receipt as delivered; one that
//! expires or is pushed out leaves it unconfirmed.

use std::collections::BTreeMap;

use ami_crypto::SHA256_LEN;
use ami_link::ProofPacket;
use ami_route::Millis;
use ami_types::limits::MTU;
use ami_types::{Destination, ReceiptResolver, TRUNCATED_HASH_LEN};
use ami_wire::{IdentityPublic, Packet, packet_hash};

/// Single packets awaiting their proofs at once (*provisional*).
pub const RECEIPTS_MAX: usize = 1_024;

/// How long a single packet's proof is awaited by default (spec §12).
pub const PROOF_WAIT: Millis = Millis(10_000);

/// How long a single packet may wait in the queue, unsent, before its
/// receipt is unconfirmed (*provisional*, D61): the frame was lost with its
/// interface, or a slow link never got to it.
pub const QUEUE_WAIT_MAX: Millis = Millis(60_000);

#[derive(Debug)]
struct Awaiting {
    hash: [u8; SHA256_LEN],
    signer: IdentityPublic,
    /// When it was queued.
    queued: Millis,
    /// When the wait for its proof runs out, once its frame has left.
    until: Option<Millis>,
    /// Settles the send's receipt; dropped unresolved, it is unconfirmed.
    resolver: ReceiptResolver,
}

impl Awaiting {
    /// When the wait runs out: the proof wait after the frame left, or the
    /// queue limit after it was queued while it hasn't.
    fn deadline(&self) -> Millis {
        self.until
            .unwrap_or_else(|| self.queued.saturating_add(QUEUE_WAIT_MAX))
    }

    fn is_live(&self, now: Millis) -> bool {
        now < self.deadline()
    }
}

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
    /// Entries whose frame hasn't left yet.
    unsent: usize,
    proven: u64,
    wait: Millis,
}

impl Default for Receipts {
    fn default() -> Self {
        Self {
            awaiting: BTreeMap::new(),
            unsent: 0,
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
            until: None,
            resolver,
        };
        let key = proof_destination(&hash);
        self.remove(&key);
        self.awaiting.insert(key, awaiting);
        self.unsent = self.unsent.saturating_add(1);
    }

    /// Starts the proof wait of the packet in `frame`, which left at `now`,
    /// if it is one awaited and its wait hasn't started. Frames are hashed
    /// only while some awaited packet hasn't left; the hash tells any other
    /// frame apart.
    pub fn left(&mut self, frame: &[u8], now: Millis) {
        if self.unsent == 0 {
            return;
        }
        let Ok(packet) = Packet::parse(frame, MTU) else {
            return;
        };
        let key = proof_destination(&packet_hash(&packet));
        if let Some(awaiting) = self.awaiting.get_mut(&key)
            && awaiting.until.is_none()
        {
            awaiting.until = Some(now.saturating_add(self.wait));
            self.unsent = self.unsent.saturating_sub(1);
        }
    }

    /// Forgets the packet awaited at `key`, keeping the count of unsent ones.
    fn remove(&mut self, key: &Destination) -> Option<Awaiting> {
        let awaiting = self.awaiting.remove(key)?;
        if awaiting.until.is_none() {
            self.unsent = self.unsent.saturating_sub(1);
        }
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
        self.unsent = self
            .awaiting
            .values()
            .filter(|awaiting| awaiting.until.is_none())
            .count();
    }

    /// Forgets every awaited packet, leaving their receipts unconfirmed, as
    /// when the node stops.
    pub fn clear(&mut self) {
        self.awaiting.clear();
        self.unsent = 0;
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
    use ami_types::{Delivery, SendReceipt};
    use ami_wire::IdentityKeys;

    use super::{Millis, QUEUE_WAIT_MAX, Receipts};

    fn awaited(receipts: &mut Receipts, byte: u8, now: Millis) -> SendReceipt {
        let signer = IdentityKeys::generate().unwrap().public();
        let (receipt, resolver) = SendReceipt::tracked();
        receipts.expect([byte; 32], signer, resolver, now);
        receipt
    }

    /// An explicit proof of `claimed`, with any signature.
    fn explicit(claimed: [u8; 32]) -> ami_link::ProofPacket {
        let mut bytes = claimed.to_vec();
        bytes.extend_from_slice(&[0; 64]);
        ami_link::ProofPacket::explicit(&ami_link::DeliveryProof::parse(&bytes).unwrap())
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
        assert_eq!(receipts.unsent, 0);
    }
}
