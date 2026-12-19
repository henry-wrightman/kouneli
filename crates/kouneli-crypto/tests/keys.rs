//! X25519 and Ed25519, checked against RFC 7748 and RFC 8032, plus the strict
//! checks from decision register D3.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use common::hex_array;
use kouneli_crypto::{
    CryptoError, Ed25519Public, Ed25519Secret, Signature, X25519Public, X25519Secret,
};

const ALICE: &str = "77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a";
const ALICE_PUBLIC: &str = "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a";
const BOB: &str = "5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb";
const BOB_PUBLIC: &str = "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f";
const SHARED: &str = "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742";

#[test]
fn x25519_matches_rfc_7748() {
    let alice = X25519Secret::from_bytes(hex_array(ALICE));
    let bob = X25519Secret::from_bytes(hex_array(BOB));
    assert_eq!(alice.public_key().to_bytes(), hex_array(ALICE_PUBLIC));
    assert_eq!(bob.public_key().to_bytes(), hex_array(BOB_PUBLIC));
    let ab = alice.diffie_hellman(&bob.public_key()).unwrap();
    let ba = bob.diffie_hellman(&alice.public_key()).unwrap();
    assert_eq!(ab.as_bytes(), &hex_array::<32>(SHARED));
    assert_eq!(ab.as_bytes(), ba.as_bytes());
}

#[test]
fn x25519_rejects_low_order_peer_keys() {
    let alice = X25519Secret::from_bytes(hex_array(ALICE));
    let low_order = [
        // u = 0 and u = 1.
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0100000000000000000000000000000000000000000000000000000000000000",
        // The two points of order 8.
        "e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800",
        "5f9c95bca3508c24b1d0b1559c83ef5b04445cc4581c8e86d8224eddd09f1157",
        // u = p, which is u = 0 once reduced.
        "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
    ];
    for u in low_order {
        let theirs = X25519Public::from_bytes(hex_array(u));
        assert!(
            matches!(
                alice.diffie_hellman(&theirs),
                Err(CryptoError::LowOrderPoint)
            ),
            "{u}"
        );
    }
}

#[test]
fn generated_x25519_keys_agree() {
    let a = X25519Secret::generate().unwrap();
    let b = X25519Secret::generate().unwrap();
    assert_ne!(a.public_key(), b.public_key());
    let ab = a.diffie_hellman(&b.public_key()).unwrap();
    let ba = b.diffie_hellman(&a.public_key()).unwrap();
    assert_eq!(ab.as_bytes(), ba.as_bytes());
}

const ED_SECRET: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
const ED_PUBLIC: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const ED_SIGNATURE: &str = concat!(
    "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155",
    "5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
);

#[test]
fn ed25519_matches_rfc_8032_test_1() {
    let secret = Ed25519Secret::from_bytes(&hex_array(ED_SECRET));
    let public = secret.public_key();
    assert_eq!(public.to_bytes(), hex_array(ED_PUBLIC));
    let signature = secret.sign(b"");
    assert_eq!(signature.to_bytes(), hex_array::<64>(ED_SIGNATURE));
    assert_eq!(public.verify(b"", &signature), Ok(()));
}

#[test]
fn ed25519_rejects_a_changed_message_or_signature() {
    let secret = Ed25519Secret::generate().unwrap();
    let public = secret.public_key();
    let signature = secret.sign(b"announce");
    assert_eq!(public.verify(b"announce", &signature), Ok(()));
    assert_eq!(
        public.verify(b"announcf", &signature),
        Err(CryptoError::BadSignature)
    );
    let mut bytes = signature.to_bytes();
    bytes[0] ^= 1;
    assert_eq!(
        public.verify(b"announce", &Signature::from_bytes(bytes)),
        Err(CryptoError::BadSignature)
    );
}

#[test]
fn ed25519_refuses_a_small_order_public_key() {
    // The identity point: under lax rules it "verifies" forged signatures.
    let mut identity = [0u8; 32];
    identity[0] = 1;
    assert_eq!(
        Ed25519Public::from_bytes(identity),
        Err(CryptoError::InvalidKey)
    );
}

#[test]
fn ed25519_refuses_public_keys_of_order_eight() {
    // Two of the curve's points of order 8: not the identity, still weak.
    for point in [
        "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a",
        "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05",
    ] {
        assert_eq!(
            Ed25519Public::from_bytes(hex_array(point)),
            Err(CryptoError::InvalidKey),
            "{point}"
        );
    }
}

#[test]
fn ed25519_refuses_a_key_with_x_zero_and_the_sign_bit_set() {
    // y = 1 has x = 0, so the sign bit can't be 1 in a canonical encoding.
    let mut negative_zero = [0u8; 32];
    negative_zero[0] = 1;
    negative_zero[31] = 0x80;
    assert_eq!(
        Ed25519Public::from_bytes(negative_zero),
        Err(CryptoError::InvalidKey)
    );
}

#[test]
fn ed25519_rejects_a_non_canonical_r() {
    // R = p + 1, a non-canonical encoding of y = 1, with S = 0.
    let public = Ed25519Secret::from_bytes(&hex_array(ED_SECRET)).public_key();
    let mut forged = [0u8; 64];
    forged[..32].copy_from_slice(&hex_array::<32>(
        "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
    ));
    assert_eq!(
        public.verify(b"", &Signature::from_bytes(forged)),
        Err(CryptoError::BadSignature)
    );
}

#[test]
fn ed25519_refuses_a_non_canonical_public_key() {
    // y = p + 3: decodes to a valid point, but isn't its canonical encoding.
    let non_canonical: [u8; 32] =
        hex_array("f0ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f");
    assert_eq!(
        Ed25519Public::from_bytes(non_canonical),
        Err(CryptoError::InvalidKey)
    );
}

#[test]
fn ed25519_rejects_a_small_order_r_under_an_honest_key() {
    let public = Ed25519Secret::from_bytes(&hex_array(ED_SECRET)).public_key();
    // R = the identity point, S = 0.
    let mut forged = [0u8; 64];
    forged[0] = 1;
    assert_eq!(
        public.verify(b"", &Signature::from_bytes(forged)),
        Err(CryptoError::BadSignature)
    );
}

#[test]
fn ed25519_rejects_s_plus_l() {
    // Adding the group order L to S gives a second signature that lax
    // verifiers accept. Strict verification requires S < L.
    const L: [u8; 32] = [
        0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde,
        0x14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
    ];
    let secret = Ed25519Secret::from_bytes(&hex_array(ED_SECRET));
    let mut bytes = secret.sign(b"").to_bytes();
    let mut carry = 0u16;
    for (s, l) in bytes[32..].iter_mut().zip(L) {
        let sum = u16::from(*s) + u16::from(l) + carry;
        *s = sum.to_le_bytes()[0];
        carry = sum >> 8;
    }
    assert_eq!(carry, 0);
    assert_eq!(
        secret
            .public_key()
            .verify(b"", &Signature::from_bytes(bytes)),
        Err(CryptoError::BadSignature)
    );
}

/// A key with a small-order part: aB + T, for T of order 8. It isn't weak, so
/// it decodes. The vectors below were made for it; its secret isn't a seed.
const MIXED_KEY: &str = "2f9d4cea0de659f6524ffc42001d0ead59cf06df8424e4c862f221f4f3753c2f";

#[test]
fn ed25519_accepts_a_mixed_order_key_where_the_plain_equation_holds() {
    let public = Ed25519Public::from_bytes(hex_array(MIXED_KEY)).unwrap();
    let vectors = [
        // R in the prime-order group.
        (
            "kouneli 1",
            concat!(
                "41590bd70a88c4e9343b07d8273cd670853c70889c78962d79ed1992e339caee",
                "fdec549193e312cdaea752d85412a673504f2c9cdb9e0b533d99edab0ad13c06"
            ),
        ),
        // R with a small-order part that cancels the key's.
        (
            "kouneli 2",
            concat!(
                "98b932eb11039c42a06ea7c44141fb896b7c0702beeba6b348d49d2c81966f9f",
                "d0f114bf51d6981e51a914fc8e26ad2b0f6023eaeac26ea3f1c6f758c2d6fc08"
            ),
        ),
    ];
    for (message, signature) in vectors {
        let signature = Signature::from_bytes(hex_array(signature));
        assert_eq!(public.verify(message.as_bytes(), &signature), Ok(()));
    }
}

#[test]
fn ed25519_rejects_a_signature_only_the_cofactored_equation_accepts() {
    // Verifiers that multiply by the cofactor, such as ZIP 215's, accept this.
    let public = Ed25519Public::from_bytes(hex_array(MIXED_KEY)).unwrap();
    let signature = Signature::from_bytes(hex_array(concat!(
        "65d63a5f2a996affdd6e914f9f574872b031624147cccd642eb756e81775b836",
        "dcc37a2193975d97abb091f7eba458bb5676301c687fd6e28eeebb7d5e96da03"
    )));
    assert_eq!(
        public.verify(b"kouneli 0", &signature),
        Err(CryptoError::BadSignature)
    );
}

#[test]
fn x25519_ignores_a_peer_keys_top_bit() {
    // RFC 7748 section 5: the bit is masked, so the shared secret is the same.
    let alice = X25519Secret::from_bytes(hex_array(ALICE));
    let mut bob: [u8; 32] = hex_array(BOB_PUBLIC);
    bob[31] |= 0x80;
    let shared = alice
        .diffie_hellman(&X25519Public::from_bytes(bob))
        .unwrap();
    assert_eq!(shared.as_bytes(), &hex_array::<32>(SHARED));
}

#[test]
fn shared_keys_never_print_their_bytes() {
    let a = X25519Secret::from_bytes(hex_array(ALICE));
    let shared = a
        .diffie_hellman(&X25519Public::from_bytes(hex_array(BOB_PUBLIC)))
        .unwrap();
    assert_eq!(format!("{shared:?}"), "SharedKey(redacted)");
}

#[test]
fn ed25519_rejects_bytes_that_are_not_a_point() {
    // y = 2 is not on the curve.
    let mut not_a_point = [0u8; 32];
    not_a_point[0] = 2;
    assert_eq!(
        Ed25519Public::from_bytes(not_a_point),
        Err(CryptoError::InvalidKey)
    );
}

#[test]
fn secrets_never_print_their_bytes() {
    let x = X25519Secret::from_bytes(hex_array(ALICE));
    let e = Ed25519Secret::from_bytes(&hex_array(ED_SECRET));
    for text in [format!("{x:?}"), format!("{e:?}")] {
        assert!(
            !text.contains("77076d") && !text.contains("9d61b1"),
            "{text}"
        );
        assert!(text.contains("redacted"), "{text}");
    }
}

#[test]
fn only_canonical_x25519_encodings_are_canonical() {
    let alice = X25519Secret::from_bytes(hex_array(ALICE));
    assert!(alice.public_key().is_canonical());
    let mut top_bit = alice.public_key().to_bytes();
    top_bit[31] |= 0x80;
    assert!(!X25519Public::from_bytes(top_bit).is_canonical());
    let p: [u8; 32] = hex_array("edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f");
    assert!(!X25519Public::from_bytes(p).is_canonical());
    let mut below_p = p;
    below_p[0] = 0xec;
    assert!(X25519Public::from_bytes(below_p).is_canonical());
    let mut p_plus_one = p;
    p_plus_one[0] = 0xee;
    assert!(!X25519Public::from_bytes(p_plus_one).is_canonical());
    assert!(X25519Public::from_bytes([0; 32]).is_canonical());
}
