//! Single packets this node sent and awaits delivery proofs for (spec §10,
//! §12, decision register D47, D61): each packet's hash, the identity that
//! must sign for it and its receipt's resolver, keyed by where its proof is
//! addressed, the hash cut to 16 bytes. Bounded: at most [`RECEIPTS_MAX`]
//! wait, for the proof wait each ([`PROOF_WAIT`] by default), and the
//! oldest goes first when full, so a node's own sends never block. A proof
//! settles the receipt as delivered; one that expires or is pushed out
//! leaves it unconfirmed.

use std::collections::BTreeMap;

use ami_crypto::SHA256_LEN;
use ami_link::ProofPacket;
use ami_route::Millis;
use ami_types::{Destination, ReceiptResolver, TRUNCATED_HASH_LEN};
use ami_wire::IdentityPublic;

/// Single packets awaiting their proofs at once (*provisional*).
pub const RECEIPTS_MAX: usize = 1_024;

/// How long a single packet's proof is awaited by default (spec §12).
pub const PROOF_WAIT: Millis = Millis(10_000);

#[derive(Debug)]
struct Awaiting {
    hash: [u8; SHA256_LEN],
    signer: IdentityPublic,
    /// When the wait for its proof runs out.
    until: Millis,
    /// Settles the send's receipt; dropped unresolved, it is unconfirmed.
    resolver: ReceiptResolver,
}

impl Awaiting {
    fn is_live(&self, now: Millis) -> bool {
        now < self.until
    }
}

/// Where a proof of the packet with `hash` is addressed.
fn proof_destination(hash: &[u8; SHA256_LEN]) -> Destination {
    let mut bytes = [0; TRUNCATED_HASH_LEN];
    for (to, from) in bytes.iter_mut().zip(hash) {
        *to = *from;
    }
    Destination::from_bytes(bytes)
}

#[derive(Debug)]
pub(crate) struct Receipts {
    awaiting: BTreeMap<Destination, Awaiting>,
    proven: u64,
    wait: Millis,
}

impl Default for Receipts {
    fn default() -> Self {
        Self {
            awaiting: BTreeMap::new(),
            proven: 0,
            wait: PROOF_WAIT,
        }
    }
}

impl Receipts {
    /// Awaits proofs for `wait` from now on.
    pub(crate) const fn set_wait(&mut self, wait: Millis) {
        self.wait = wait;
    }

    /// Awaits a proof, signed by `signer`, of the packet with `hash`, sent
    /// at `now`, to settle `resolver`. Expired entries go first, then, when
    /// full, the oldest.
    pub(crate) fn expect(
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
                .min_by_key(|(_, awaiting)| awaiting.until)
                .map(|(key, _)| *key)
        {
            self.awaiting.remove(&oldest);
        }
        let awaiting = Awaiting {
            hash,
            signer,
            until: now.saturating_add(self.wait),
            resolver,
        };
        self.awaiting.insert(proof_destination(&hash), awaiting);
    }

    /// Whether a proof addressed to `destination` is awaited at `now`: a
    /// cheap check before any signature work.
    pub(crate) fn awaits(&self, destination: &Destination, now: Millis) -> bool {
        self.awaiting
            .get(destination)
            .is_some_and(|awaiting| awaiting.is_live(now))
    }

    /// Whether `proof` is an explicit proof claiming another hash than the
    /// packet it is addressed to: forged, which needs no signature check to
    /// tell (D52).
    pub(crate) fn claims_other(&self, proof: &ProofPacket) -> bool {
        self.awaiting
            .get(&proof.destination())
            .is_some_and(|awaiting| proof.claims_other_than(&awaiting.hash))
    }

    /// Takes `proof` if it proves an awaited packet, signed by the identity
    /// sent to, and counts the delivery. A proof that doesn't verify leaves
    /// the packet awaited, so a forged one can't cancel the real one.
    pub(crate) fn prove(&mut self, proof: &ProofPacket, now: Millis) -> bool {
        let key = proof.destination();
        let proven = self.awaiting.get(&key).is_some_and(|awaiting| {
            awaiting.is_live(now) && proof.verify(&awaiting.signer, &awaiting.hash).is_ok()
        });
        if proven && let Some(awaiting) = self.awaiting.remove(&key) {
            awaiting.resolver.delivered();
            self.proven = self.proven.saturating_add(1);
        }
        proven
    }

    /// Forgets the packets whose wait has run out at `now`, leaving their
    /// receipts unconfirmed.
    pub(crate) fn expire(&mut self, now: Millis) {
        self.awaiting.retain(|_, awaiting| awaiting.is_live(now));
    }

    /// Forgets every awaited packet, leaving their receipts unconfirmed, as
    /// when the node stops.
    pub(crate) fn clear(&mut self) {
        self.awaiting.clear();
    }

    /// When the next wait runs out, if any packet is awaited.
    pub(crate) fn next_expiry(&self) -> Option<Millis> {
        self.awaiting.values().map(|awaiting| awaiting.until).min()
    }

    /// Single packets whose proofs are awaited, counting any that expired
    /// since the last send or tick.
    pub(crate) fn len(&self) -> usize {
        self.awaiting.len()
    }

    /// Deliveries proven so far.
    pub(crate) const fn proven(&self) -> u64 {
        self.proven
    }
}
