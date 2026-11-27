//! What a driver does between the engine's timers (ADR 0014 decision 2).
//! The runner's driver and the browser's take frames the same way, so the
//! rule for when to look again while frames wait is here, once.

use kouneli_route::Millis;

use super::Engine;

/// How soon a driver looks again while frames or a relay wait for an
/// interface with room (D40). Interfaces don't say when they have room.
pub const ROOM_RETRY: Millis = Millis(5);

/// How soon a driver tries again to store an emission time after a write
/// failed (D58). Frames wait meanwhile, so looking for room sooner is no use.
pub const EMISSION_RETRY: Millis = Millis(1_000);

impl Engine {
    /// How soon its driver looks again, whatever [`Engine::next_wake`] says,
    /// once it has ticked the engine, stored what it asks to and taken every
    /// frame it could:
    /// - [`EMISSION_RETRY`] while an emission time is still to be stored,
    ///   since no frame leaves until it is;
    /// - [`ROOM_RETRY`] while frames or a relay wait for an interface with
    ///   room;
    /// - `None` when nothing waits, and the timers say when.
    #[must_use]
    pub fn look_again_within(&self) -> Option<Millis> {
        if self.emission_to_store().is_some() {
            Some(EMISSION_RETRY)
        } else if self.queued() > 0 || self.relays_held() {
            Some(ROOM_RETRY)
        } else {
            None
        }
    }
}
