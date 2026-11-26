//! A group proof (ADR 0016 decision 5): the member's signature over the
//! group packet's hash, as a single packet's implicit proof, then its rank.
//! The rank isn't signed: the sender checks the signature against the
//! identity of the member with that rank, so a wrong rank proves nothing.
//!
//! The sender keeps a [`ProofWait`] for each group packet: the members it
//! expects, by rank, with the identity each proved by accepting its key.

use std::collections::BTreeSet;

use kouneli_crypto::{SHA256_LEN, SIGNATURE_LEN, Signature};
use kouneli_types::Destination;
use kouneli_wire::{IdentityKeys, IdentityPublic};

/// A group proof's payload: a signature and a rank.
pub const GROUP_PROOF_PAYLOAD_LEN: usize = SIGNATURE_LEN + 1;

/// Expected members a sender waits for at most: a group's 64 but itself.
pub const PROOFS_MAX: usize = 63;

/// The proof of the packet with `hash`, by the member with `keys` and
/// `rank`.
#[must_use]
pub fn prove(
    keys: &IdentityKeys,
    hash: &[u8; SHA256_LEN],
    rank: u8,
) -> [u8; GROUP_PROOF_PAYLOAD_LEN] {
    let mut payload = [0; GROUP_PROOF_PAYLOAD_LEN];
    let signature = keys.ed25519().sign(hash).to_bytes();
    for (to, from) in payload.iter_mut().zip(signature.into_iter().chain([rank])) {
        *to = from;
    }
    payload
}

#[derive(Debug)]
struct Awaited {
    destination: Destination,
    identity: IdentityPublic,
    proven: bool,
}

/// A sender's wait for the proofs of one group packet.
#[derive(Debug)]
pub struct ProofWait {
    hash: [u8; SHA256_LEN],
    deadline: u64,
    awaited: Vec<Awaited>,
}

impl ProofWait {
    /// Waits until `deadline` for proofs of the packet with `hash` from
    /// `expected`, each member's destination and identity, by rank: in
    /// strictly ascending order of destination, as the map gives ranks.
    /// `None` for no member, more than [`PROOFS_MAX`], destinations out of
    /// that order, or one identity twice, whose signature would prove two
    /// ranks.
    #[must_use]
    pub fn new(
        hash: [u8; SHA256_LEN],
        deadline: u64,
        expected: Vec<(Destination, IdentityPublic)>,
    ) -> Option<Self> {
        if expected.is_empty() || expected.len() > PROOFS_MAX {
            return None;
        }
        let ascending = expected.windows(2).all(|pair| match pair {
            [a, b] => a.0 < b.0,
            _ => false,
        });
        let identities: BTreeSet<_> = expected.iter().map(|(_, id)| id.hash()).collect();
        if !ascending || identities.len() != expected.len() {
            return None;
        }
        let awaited = expected
            .into_iter()
            .map(|(destination, identity)| Awaited {
                destination,
                identity,
                proven: false,
            })
            .collect();
        Some(Self {
            hash,
            deadline,
            awaited,
        })
    }

    /// The hash of the packet whose proofs it waits for.
    #[must_use]
    pub const fn hash(&self) -> &[u8; SHA256_LEN] {
        &self.hash
    }

    /// Sets when it stops waiting: when the packet has left, and its end and
    /// the slots are known.
    pub fn set_deadline(&mut self, deadline: u64) {
        self.deadline = deadline;
    }

    /// When it stops waiting.
    #[must_use]
    pub const fn deadline(&self) -> u64 {
        self.deadline
    }

    /// Takes a proof's `payload` arriving at `now`: the member it proves,
    /// the first time that member's proof checks out by the deadline. One
    /// signature check at most, and none after the deadline, for a rank no
    /// one has, or for a member already proven. The caller charges each
    /// call to the arrival interface's budget.
    pub fn take(&mut self, now: u64, payload: &[u8]) -> Option<Destination> {
        if now > self.deadline {
            return None;
        }
        let (signature, rank) = payload.split_first_chunk::<SIGNATURE_LEN>()?;
        let [rank] = rank else {
            return None;
        };
        let awaited = self.awaited.get_mut(usize::from(*rank))?;
        if awaited.proven {
            return None;
        }
        let signature = Signature::from_bytes(*signature);
        awaited
            .identity
            .ed25519()
            .verify(&self.hash, &signature)
            .ok()?;
        awaited.proven = true;
        Some(awaited.destination)
    }

    /// Whether every expected member has proven the packet.
    #[must_use]
    pub fn all_proven(&self) -> bool {
        self.awaited.iter().all(|a| a.proven)
    }

    /// The expected members that haven't proven it: those a fallback copy
    /// goes to once the deadline passes.
    #[must_use]
    pub fn missed(&self) -> Vec<Destination> {
        self.awaited
            .iter()
            .filter(|a| !a.proven)
            .map(|a| a.destination)
            .collect()
    }
}
