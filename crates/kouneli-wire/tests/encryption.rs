//! Which packets carry, set up or announce encrypted traffic (spec §7,
//! invariant CRYPTO-1, decision register D65): what may not be sent on an
//! interface configured for amateur use.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_wire::{DestinationType, Flags, PacketType, Propagation};

fn flags(packet_type: PacketType, destination_type: DestinationType, context: bool) -> Flags {
    Flags {
        context_flag: context,
        propagation: Propagation::Broadcast,
        destination_type,
        packet_type,
    }
}

#[test]
fn crypto_1_only_plain_packets_and_announces_without_a_ratchet_carry_no_encryption() {
    use DestinationType::{Group, Link, Plain, Single};
    use PacketType::{Announce, Data, LinkRequest, Proof};
    let clear = [
        (Announce, Single, false),
        (Data, Plain, false),
        (Data, Plain, true),
        (Proof, Plain, false),
        (Proof, Plain, true),
    ];
    for (packet_type, destination_type, context) in clear {
        let flags = flags(packet_type, destination_type, context);
        assert!(!flags.carries_encryption(), "{flags:?}");
    }
    // An announce with a ratchet key asks others to encrypt to it; a link
    // request sets up an encrypted link.
    let encrypted = [
        (Announce, Single, true),
        (LinkRequest, Single, false),
        (LinkRequest, Plain, false),
        (Data, Single, false),
        (Data, Group, false),
        (Data, Link, false),
        (Proof, Single, false),
        (Proof, Group, false),
        (Proof, Link, false),
    ];
    for (packet_type, destination_type, context) in encrypted {
        let flags = flags(packet_type, destination_type, context);
        assert!(flags.carries_encryption(), "{flags:?}");
    }
    // The propagation type changes nothing.
    let mut relayed = flags(Data, Plain, false);
    relayed.propagation = Propagation::Transport;
    assert!(!relayed.carries_encryption());
}
