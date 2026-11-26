//! Matching delivery proofs to held messages' attempts (spec §10, D47,
//! D52): by the address a proof is sent to, the first 16 bytes of the
//! attempt's hash, while the hold lasts.

use kouneli_crypto::SHA256_LEN;
use kouneli_link::ProofPacket;
use kouneli_route::Millis;
use kouneli_types::Destination;
use kouneli_wire::IdentityPublic;

use super::{Held, HeldId, Holds};
use crate::receipts::proof_destination;

impl Holds {
    /// The held message and attempt hash a proof addressed to `destination`
    /// is for.
    fn attempt(&self, destination: &Destination) -> Option<(HeldId, &Held, [u8; SHA256_LEN])> {
        let id = *self.proofs.get(destination)?;
        let held = self.held.get(&id)?;
        let hash = *held
            .hashes
            .iter()
            .find(|hash| proof_destination(hash) == *destination)?;
        Some((id, held, hash))
    }

    /// As [`Holds::attempt`], while the hold lasts, with the signer.
    fn awaited(
        &self,
        destination: &Destination,
        now: Millis,
    ) -> Option<(HeldId, [u8; SHA256_LEN], IdentityPublic)> {
        let (id, held, hash) = self.attempt(destination)?;
        (now < held.until).then_some(())?;
        Some((id, hash, held.signer?))
    }

    /// Whether a proof addressed to `destination` would settle a held
    /// message at `now`: a cheap check before any signature work.
    pub fn awaits(&self, destination: &Destination, now: Millis) -> bool {
        self.awaited(destination, now).is_some()
    }

    /// Whether `proof` is an explicit proof claiming another hash than the
    /// attempt it is addressed to: forged (D52).
    pub fn claims_other(&self, proof: &ProofPacket) -> bool {
        self.attempt(&proof.destination())
            .is_some_and(|(_, _, hash)| proof.claims_other_than(&hash))
    }

    /// Takes `proof` if it proves an attempt at a held message, signed by
    /// the recipient, and settles the message as delivered. One that doesn't
    /// verify leaves the message held.
    pub fn prove(&mut self, proof: &ProofPacket, now: Millis) -> bool {
        let Some((id, hash, signer)) = self.awaited(&proof.destination(), now) else {
            return false;
        };
        let proven = proof.verify(&signer, &hash).is_ok();
        if proven {
            self.settle(id, true);
        }
        proven
    }
}
