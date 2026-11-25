//! Interfaces that may not carry encrypted traffic, such as one configured
//! for amateur use (spec §7, invariant CRYPTO-1, decision register D65).
//! The outbound queues refuse what such an interface may not carry, relayed
//! announces are checked as they leave, and work toward a reply that could
//! never leave is skipped.

use kouneli_route::Millis;
use kouneli_types::InterfaceId;

use super::Engine;

impl Engine {
    /// Sets whether an open interface may carry encrypted traffic. One
    /// configured for amateur use may not (spec §7, CRYPTO-1, D65): the
    /// node's own sends routed there are refused as not permitted, and any
    /// frame that carries, sets up or announces encryption, including ones
    /// already queued, is dropped and counted. Closing the interface forgets
    /// this, so a driver sets it again after each open, before it takes
    /// any frame. Returns false, changing nothing, for an interface that
    /// isn't open.
    #[must_use]
    pub fn set_encryption_allowed(&mut self, interface: InterfaceId, allowed: bool) -> bool {
        let open = self.interfaces.contains(&interface);
        if open {
            self.outbound.set_encryption_allowed(interface, allowed);
            // Paths there rank below paths on interfaces that allow it (D74).
            self.router.set_encryption_allowed(interface, allowed);
        }
        open
    }

    /// Whether `interface` may carry encrypted traffic: true unless set
    /// otherwise since it opened.
    #[must_use]
    pub fn encryption_allowed(&self, interface: InterfaceId) -> bool {
        self.outbound.encryption_allowed(interface)
    }

    /// Frames refused so far for carrying encryption to an interface that
    /// may not carry it.
    #[must_use]
    pub const fn encrypted_refused(&self) -> u64 {
        self.outbound.refused_encrypted()
    }

    /// Whether `interface` takes nothing encrypted, counting the frame the
    /// caller then won't send. For checks before costly work, such as
    /// signing a proof that couldn't leave.
    pub(super) fn refuses_encryption(&mut self, interface: InterfaceId) -> bool {
        let refuses = !self.outbound.encryption_allowed(interface);
        if refuses {
            self.outbound.count_refused();
        }
        refuses
    }

    /// The next announce the router has relayed for `interface`, skipping
    /// and counting those it may not carry, such as one with a ratchet key
    /// on an interface that takes nothing encrypted.
    pub(super) fn next_relayed_announce(
        &mut self,
        interface: InterfaceId,
        now: Millis,
    ) -> Option<(InterfaceId, Vec<u8>)> {
        while let Some(bytes) = self.router.next_announce(interface, now) {
            let frame = (interface, bytes);
            if self.outbound.permitted(&frame) {
                return Some(frame);
            }
        }
        None
    }
}
