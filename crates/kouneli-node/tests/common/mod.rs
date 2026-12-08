//! Two engines wired to each other over one interface.

use kouneli_core::{InboundConfig, Inboxes};
use kouneli_crypto::{Ed25519Secret, X25519Secret};
use kouneli_node::Engine;
use kouneli_route::{Millis, RouterConfig};
use kouneli_types::{Aspect, InterfaceId};
use kouneli_wire::IdentityKeys;

pub const LINK: InterfaceId = InterfaceId::new(1);
pub const NOW: Millis = Millis(1_000);

pub fn keys(seed: u8) -> IdentityKeys {
    IdentityKeys::from_secrets(
        X25519Secret::from_bytes([seed; 32]),
        Ed25519Secret::from_bytes(&[seed.wrapping_add(1); 32]),
    )
}

pub fn engine(seed: u8) -> (Engine, Inboxes) {
    engine_with(seed, RouterConfig::default())
}

/// As `engine`, with the router configured by the caller.
pub fn engine_with(seed: u8, config: RouterConfig) -> (Engine, Inboxes) {
    let inboxes = Inboxes::new(InboundConfig::default());
    let mut engine = Engine::new(keys(seed), config, inboxes.clone()).unwrap();
    assert!(engine.open_interface(LINK, 10_000_000, false, NOW));
    (engine, inboxes)
}

/// Delivers every frame `from` has waiting to `to`, and returns how many.
pub fn pump(from: &mut Engine, to: &mut Engine) -> usize {
    std::iter::from_fn(|| from.next_frame(NOW))
        .map(|(interface, bytes)| {
            assert_eq!(interface, LINK);
            to.receive(LINK, &bytes, NOW);
        })
        .count()
}

pub fn aspect() -> Aspect {
    Aspect::new("ithrane.zone").unwrap()
}
