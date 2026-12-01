//! The browser gateway's interfaces (spec §7, ADR 0014, decision register
//! D117): their signature checks, proof checks and new destinations also
//! draw on budgets they share, so a crowd of browsers can't take what the
//! node's peers need. Their announces aren't relayed onto radios (D135).
//! The router keeps the budgets and the relays; the driver says which
//! interfaces are the gateway's and which are radios.

use kouneli_route::Millis;
use kouneli_types::InterfaceId;

use super::Engine;

impl Engine {
    /// Makes an open interface one of the browser gateway's. Closing the
    /// interface forgets this, so a driver marks it again after each open,
    /// before it takes any frame. Returns false, changing nothing, for an
    /// interface that isn't open or that routing has no room to track.
    #[must_use]
    pub fn mark_gateway(&mut self, interface: InterfaceId, now: Millis) -> bool {
        self.interfaces.contains(&interface) && self.router.mark_gateway(interface, now)
    }

    /// Whether `interface` is one of the browser gateway's.
    #[must_use]
    pub fn is_gateway(&self, interface: InterfaceId) -> bool {
        self.router.is_gateway(interface)
    }

    /// Marks an open interface as a radio, such as LoRa or Bluetooth, which
    /// browsers' announces aren't relayed onto (spec §7, D135). Closing the
    /// interface forgets this, so a driver marks it again after each open.
    /// Returns false, changing nothing, for an interface that isn't open.
    #[must_use]
    pub fn mark_radio(&mut self, interface: InterfaceId) -> bool {
        self.interfaces.contains(&interface) && self.router.mark_radio(interface)
    }

    /// Whether `interface` is marked as a radio.
    #[must_use]
    pub fn is_radio(&self, interface: InterfaceId) -> bool {
        self.router.is_radio(interface)
    }
}
