//! The three-packet link handshake (spec §9, ADR 0004, decision register
//! D23).
//!
//! 1. **Request**, initiator to destination: a fresh X25519 key, then a
//!    fresh Ed25519 key. The link ID is the request's truncated hash.
//! 2. **Proof**, responder to link: an Ed25519 signature by the destination's
//!    identity over the link ID, the responder's fresh X25519 key and the
//!    identity's Ed25519 key, then that X25519 key.
//! 3. **RTT**, initiator to link: the measured round trip, sealed on the link.
//!
//! Both ends derive the link key with HKDF-SHA256 over the shared secret of
//! the two fresh keys, salted with the link ID. The identity key only signs,
//! so a leaked identity key doesn't expose past links. Every layout and the
//! derivation are *observe*.

use ami_crypto::{
    Ed25519Public, Ed25519Secret, KEY_LEN, SIGNATURE_LEN, SharedKey, Signature, TokenKey,
    X25519Public, X25519Secret,
};
use ami_types::Destination;
use ami_wire::{DestinationType, IdentityKeys, IdentityPublic, Packet, PacketType};

use crate::packet::{CONTEXT_LINK_PROOF, CONTEXT_LINK_RTT, CONTEXT_NONE, is_addressed, unrouted};
use crate::{Link, LinkError, LinkId, LinkPacket};

/// Length of a link request's payload: two public keys.
pub const LINK_REQUEST_LEN: usize = 2 * KEY_LEN;

/// Length of a link proof's payload: a signature and a public key.
pub const LINK_PROOF_LEN: usize = SIGNATURE_LEN + KEY_LEN;

/// MessagePack's marker for a 64-bit float (*observe*).
const MSGPACK_FLOAT64: u8 = 0xcb;

/// The initiator's side of a handshake, waiting for the proof. It is spent
/// once a proof is accepted, and its secret is dropped then.
#[derive(Debug)]
pub struct PendingLink {
    secret: Option<X25519Secret>,
    destination: Destination,
    identity: IdentityPublic,
    request: Vec<u8>,
    id: LinkId,
    sent_at_us: u64,
}

impl PendingLink {
    /// Starts a link to `destination`, whose identity is `identity`, with a
    /// request sent at `now_us`.
    ///
    /// # Errors
    ///
    /// [`LinkError::Random`] if no fresh key can be drawn.
    pub fn initiate(
        destination: Destination,
        identity: &IdentityPublic,
        now_us: u64,
    ) -> Result<Self, LinkError> {
        let secret = X25519Secret::generate().map_err(LinkError::from)?;
        let signing = Ed25519Secret::generate().map_err(LinkError::from)?;
        Ok(Self::with_keys(
            secret,
            &signing.public_key(),
            destination,
            identity,
            now_us,
        ))
    }

    /// A request carrying these keys. Only tests choose the keys.
    fn with_keys(
        secret: X25519Secret,
        signing: &Ed25519Public,
        destination: Destination,
        identity: &IdentityPublic,
        now_us: u64,
    ) -> Self {
        let mut request = Vec::with_capacity(LINK_REQUEST_LEN);
        request.extend_from_slice(secret.public_key().as_bytes());
        request.extend_from_slice(&signing.to_bytes());
        let id = LinkId::of_request(&request_packet(destination, &request));
        Self {
            secret: Some(secret),
            destination,
            identity: *identity,
            request,
            id,
            sent_at_us: now_us,
        }
    }

    /// The request packet to send.
    #[must_use]
    pub fn request(&self) -> Packet<'_> {
        request_packet(self.destination, &self.request)
    }

    /// The ID of the link this request opens.
    #[must_use]
    pub const fn link_id(&self) -> LinkId {
        self.id
    }

    /// Checks the responder's proof, received at `now_us`, and opens the
    /// link. Returns it with the RTT packet to send, which the caller resends
    /// until something arrives from the responder, in case it was lost. A
    /// proof that fails leaves this handshake waiting for the real one; once
    /// one succeeds, every later proof is refused.
    ///
    /// # Errors
    ///
    /// [`LinkError::Malformed`] if the packet isn't this link's proof, its
    /// key isn't canonical or a proof was already accepted,
    /// [`LinkError::BadProof`] if the destination's
    /// identity didn't sign it, [`LinkError::InvalidKey`] for a low-order
    /// key, or [`LinkError::Random`] or [`LinkError::Internal`].
    pub fn accept_proof(
        &mut self,
        proof: &Packet<'_>,
        now_us: u64,
    ) -> Result<(Link, LinkPacket), LinkError> {
        let destination = self.id.destination();
        let Some(secret) = &self.secret else {
            return Err(LinkError::Malformed);
        };
        if !is_addressed(
            proof,
            PacketType::Proof,
            DestinationType::Link,
            destination,
            CONTEXT_LINK_PROOF,
        ) {
            return Err(LinkError::Malformed);
        }
        let (signature, key) = split_proof(proof.payload)?;
        let signer = self.identity.ed25519();
        signer
            .verify(&signed_by_proof(self.id, &key, signer), &signature)
            .map_err(|_| LinkError::BadProof)?;
        let shared = secret
            .diffie_hellman(&key)
            .map_err(|_| LinkError::InvalidKey)?;
        let rtt_us = now_us.saturating_sub(self.sent_at_us);
        let mut link = Link::established(self.id, link_key(&shared, self.id)?, rtt_us);
        let rtt = link.seal_with_context(&rtt_plaintext(rtt_us), CONTEXT_LINK_RTT)?;
        link.remember_rtt(rtt.packet().payload);
        self.secret = None;
        Ok((link, rtt))
    }
}

/// Answers a link request to `destination`, one of `keys`' destinations,
/// at `now_us`. Returns the responder's link, which waits for the RTT
/// packet, and the proof to send. Shape and key encodings are checked before
/// any key operation.
///
/// A replayed request gets a second link with the same ID and a different
/// key, so the caller refuses a request whose link ID it already holds, or
/// resends that link's stored proof if it is still waiting.
///
/// # Errors
///
/// [`LinkError::Malformed`] if the packet isn't a request to `destination`
/// or a key is badly encoded, [`LinkError::InvalidKey`] for a low-order key,
/// or [`LinkError::Random`] or [`LinkError::Internal`].
pub fn respond(
    keys: &IdentityKeys,
    destination: Destination,
    request: &Packet<'_>,
    now_us: u64,
) -> Result<(Link, LinkPacket), LinkError> {
    if !is_addressed(
        request,
        PacketType::LinkRequest,
        DestinationType::Single,
        destination,
        CONTEXT_NONE,
    ) {
        return Err(LinkError::Malformed);
    }
    let initiator = parse_request(request.payload)?;
    let secret = X25519Secret::generate().map_err(LinkError::from)?;
    answer(
        keys,
        LinkId::of_request(request),
        &initiator,
        secret,
        now_us,
    )
}

/// The responder's link and proof for a checked request. Only tests choose
/// the secret.
fn answer(
    keys: &IdentityKeys,
    id: LinkId,
    initiator: &X25519Public,
    secret: X25519Secret,
    now_us: u64,
) -> Result<(Link, LinkPacket), LinkError> {
    let shared = secret
        .diffie_hellman(initiator)
        .map_err(|_| LinkError::InvalidKey)?;
    let key = secret.public_key();
    let signer = keys.ed25519();
    let signature = signer.sign(&signed_by_proof(id, &key, &signer.public_key()));
    let mut payload = Vec::with_capacity(LINK_PROOF_LEN);
    payload.extend_from_slice(&signature.to_bytes());
    payload.extend_from_slice(key.as_bytes());
    let link = Link::awaiting_rtt(id, link_key(&shared, id)?, now_us);
    let proof = LinkPacket::new(
        PacketType::Proof,
        DestinationType::Link,
        id.destination(),
        CONTEXT_LINK_PROOF,
        payload,
    );
    Ok((link, proof))
}

const fn request_packet(destination: Destination, payload: &[u8]) -> Packet<'_> {
    unrouted(
        PacketType::LinkRequest,
        DestinationType::Single,
        destination,
        CONTEXT_NONE,
        payload,
    )
}

/// The initiator's X25519 key from a request, after checking the length and
/// both keys' encodings. The Ed25519 key is checked and not yet kept.
fn parse_request(payload: &[u8]) -> Result<X25519Public, LinkError> {
    let (encryption, signing) = payload
        .split_first_chunk::<KEY_LEN>()
        .ok_or(LinkError::Malformed)?;
    let signing: &[u8; KEY_LEN] = signing.try_into().map_err(|_| LinkError::Malformed)?;
    let encryption = X25519Public::from_bytes(*encryption);
    if !encryption.is_canonical() {
        return Err(LinkError::Malformed);
    }
    Ed25519Public::from_bytes(*signing).map_err(|_| LinkError::Malformed)?;
    Ok(encryption)
}

/// The signature and responder key from a proof, after checking the length
/// and the key's encoding.
fn split_proof(payload: &[u8]) -> Result<(Signature, X25519Public), LinkError> {
    let (signature, key) = payload
        .split_first_chunk::<SIGNATURE_LEN>()
        .ok_or(LinkError::Malformed)?;
    let key: &[u8; KEY_LEN] = key.try_into().map_err(|_| LinkError::Malformed)?;
    let key = X25519Public::from_bytes(*key);
    if !key.is_canonical() {
        return Err(LinkError::Malformed);
    }
    Ok((Signature::from_bytes(*signature), key))
}

/// What a link proof signs (*observe*): 80 bytes, a length no other Ami
/// signature has, so a proof can't be passed off as anything else.
fn signed_by_proof(id: LinkId, key: &X25519Public, signer: &Ed25519Public) -> Vec<u8> {
    let mut signed = Vec::with_capacity(id.as_bytes().len().saturating_add(2 * KEY_LEN));
    signed.extend_from_slice(id.as_bytes());
    signed.extend_from_slice(key.as_bytes());
    signed.extend_from_slice(&signer.to_bytes());
    signed
}

fn link_key(shared: &SharedKey, id: LinkId) -> Result<TokenKey, LinkError> {
    TokenKey::derive(shared.as_bytes(), Some(id.as_bytes()), &[]).map_err(LinkError::from)
}

/// The RTT packet's plaintext (*observe*): the round trip in seconds as a
/// MessagePack 64-bit float. Times beyond `u32::MAX` microseconds, about 71
/// minutes, are sent as that.
fn rtt_plaintext(rtt_us: u64) -> Vec<u8> {
    let micros = u32::try_from(rtt_us).unwrap_or(u32::MAX);
    let seconds = f64::from(micros) / 1_000_000.0;
    let mut plaintext = Vec::with_capacity(9);
    plaintext.push(MSGPACK_FLOAT64);
    plaintext.extend_from_slice(&seconds.to_be_bytes());
    plaintext
}

#[cfg(test)]
mod tests {
    use ami_crypto::{Ed25519Secret, TokenKey, X25519Secret, decrypt_token};
    use ami_types::Destination;
    use ami_wire::IdentityKeys;

    use super::{PendingLink, answer, parse_request, rtt_plaintext};

    fn secret(byte: u8) -> X25519Secret {
        X25519Secret::from_bytes([byte; 32])
    }

    #[test]
    fn the_link_key_is_hkdf_over_the_fresh_keys_salted_with_the_link_id() {
        let identity = IdentityKeys::from_secrets(secret(1), Ed25519Secret::from_bytes(&[2; 32]));
        let signing = Ed25519Secret::from_bytes(&[5; 32]).public_key();
        let destination = Destination::from_bytes([6; 16]);
        let mut pending =
            PendingLink::with_keys(secret(3), &signing, destination, &identity.public(), 0);
        let initiator = parse_request(pending.request().payload).unwrap();
        let id = pending.link_id();
        let (_, proof) = answer(&identity, id, &initiator, secret(4), 0).unwrap();
        let (_, rtt) = pending.accept_proof(&proof.packet(), 1_500_000).unwrap();
        let shared = secret(3).diffie_hellman(&secret(4).public_key()).unwrap();
        let key = TokenKey::derive(shared.as_bytes(), Some(id.as_bytes()), &[]).unwrap();
        let plaintext = decrypt_token(&key, rtt.packet().payload).unwrap();
        assert_eq!(plaintext, rtt_plaintext(1_500_000));
    }

    fn float(bytes: &[u8]) -> f64 {
        assert_eq!(bytes.len(), 9);
        assert_eq!(bytes[0], 0xcb);
        f64::from_be_bytes(bytes[1..].try_into().unwrap())
    }

    #[test]
    fn the_rtt_is_sent_in_seconds() {
        assert_eq!(
            float(&rtt_plaintext(1_500_000)).to_bits(),
            1.5_f64.to_bits()
        );
        assert_eq!(float(&rtt_plaintext(0)).to_bits(), 0.0_f64.to_bits());
    }

    #[test]
    fn a_huge_rtt_is_clamped() {
        let max = f64::from(u32::MAX) / 1_000_000.0;
        assert_eq!(float(&rtt_plaintext(u64::MAX)).to_bits(), max.to_bits());
    }
}
