//! The router's budgets before and after verification (spec §8, §13), and
//! the browser gateway's interfaces, which share some of them (ADR 0014,
//! D117).

use kouneli_types::InterfaceId;

use super::Router;
use crate::Millis;

impl Router {
    /// Takes one signature check from `interface`'s budget and the node's,
    /// and the gateway's for one of its interfaces (spec §8, D117). Call
    /// before verifying an announce; refuse the announce when this returns
    /// `false`.
    pub fn admit_for_verification(&mut self, interface: InterfaceId, now: Millis) -> bool {
        self.admission.admit_for_verification(interface, now)
    }

    /// Takes a signature check for a link or delivery proof that arrived on
    /// `interface`, from the proofs' own budgets (D62), so proofs passed back
    /// can't starve announce verification; and the gateway's proofs budget
    /// for one of its interfaces (D117).
    pub fn admit_proof_verification(&mut self, interface: InterfaceId, now: Millis) -> bool {
        self.admission.admit_proof_verification(interface, now)
    }

    /// Takes a signature check for a proof or acknowledgement on one of the
    /// node's own links, from the interface's proofs budget and a node
    /// budget of its own (D63), so proofs passed back can't starve them; and
    /// a gateway budget of its own for one of the gateway's interfaces
    /// (D117).
    pub fn admit_own_link_verification(&mut self, interface: InterfaceId, now: Millis) -> bool {
        self.admission.admit_own_link_verification(interface, now)
    }

    /// Records an announce from `interface` that failed to parse or verify,
    /// lowering the interface's score (spec §8).
    pub fn report_bad_announce(&mut self, interface: InterfaceId, now: Millis) {
        self.admission.report_bad(interface, now);
    }

    /// `interface`'s score: how many more failed announces it has room for
    /// before it reaches the bottom. `None` for an untracked interface.
    pub fn interface_score(&mut self, interface: InterfaceId, now: Millis) -> Option<u32> {
        self.admission.score(interface, now)
    }

    /// Makes `interface` one of the browser gateway's (ADR 0014, D117): its
    /// signature checks, proof checks and new destinations also draw on
    /// budgets every gateway interface shares, so a crowd of browsers can't
    /// take what the node's peers need. Returns `false`, changing nothing,
    /// past the interface limit. `remove_interface` forgets the mark.
    pub fn mark_gateway(&mut self, interface: InterfaceId, now: Millis) -> bool {
        self.admission.mark_gateway(interface, now)
    }

    /// Whether `interface` is one of the browser gateway's.
    #[must_use]
    pub fn is_gateway(&self, interface: InterfaceId) -> bool {
        self.admission.is_gateway(interface)
    }
}
