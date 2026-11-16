//! Single packets this node sent and awaits delivery proofs for (spec §10,
//! decision register D47): each packet's hash and the identity that must
//! sign for it, keyed by where its proof is addressed, the hash cut to 16
//! bytes. Bounded: at most [`RECEIPTS_MAX`] wait, for [`PROOF_WAIT`] each,
//! and the oldest goes first when full, so a node's own sends never block.

use std::collections::BTreeMap;

use ami_crypto::SHA256_LEN;
use ami_link::ProofPacket;
use ami_route::Millis;
use ami_types::{Destination, TRUNCATED_HASH_LEN};
use ami_wire::IdentityPublic;

/// Single packets awaiting their proofs at once (*provisional*).
pub const RECEIPTS_MAX: usize = 1_024;

/// How long a single packet's proof is awaited (*provisional*).
pub const PROOF_WAIT: Millis = Millis(60_000);

#[derive(Debug)]
struct Awaiting {
    hash: [u8; SHA256_LEN],
    signer: IdentityPublic,
    sent: Millis,
}

impl Awaiting {
    fn is_live(&self, now: Millis) -> bool {
        now < self.sent.saturating_add(PROOF_WAIT)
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

#[derive(Debug, Default)]
pub(crate) struct Receipts {
    awaiting: BTreeMap<Destination, Awaiting>,
    proven: u64,
}

impl Receipts {
    /// Awaits a proof, signed by `signer`, of the packet with `hash`, sent
    /// at `now`. Expired entries go first, then, when full, the oldest.
    pub(crate) fn expect(&mut self, hash: [u8; SHA256_LEN], signer: IdentityPublic, now: Millis) {
        self.awaiting.retain(|_, awaiting| awaiting.is_live(now));
        if self.awaiting.len() >= RECEIPTS_MAX
            && let Some(oldest) = self
                .awaiting
                .iter()
                .min_by_key(|(_, awaiting)| awaiting.sent)
                .map(|(key, _)| *key)
        {
            self.awaiting.remove(&oldest);
        }
        let awaiting = Awaiting {
            hash,
            signer,
            sent: now,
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
        if proven {
            self.awaiting.remove(&key);
            self.proven = self.proven.saturating_add(1);
        }
        proven
    }

    /// Single packets whose proofs are awaited, counting any that expired
    /// since the last send.
    pub(crate) fn len(&self) -> usize {
        self.awaiting.len()
    }

    /// Deliveries proven so far.
    pub(crate) const fn proven(&self) -> u64 {
        self.proven
    }
}
