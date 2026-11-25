//! The three-packet link handshake (spec §9, ADR 0004, decision register
//! D23).
//!
//! 1. **Request**, initiator to destination: a fresh X25519 key, then a
//!    fresh Ed25519 key, then, from the reference, 3 signalling bytes (D50).
//!    The link ID is the request's truncated hash, without the signalling.
//! 2. **Proof**, responder to link: an Ed25519 signature by the destination's
//!    identity over the link ID, the responder's fresh X25519 key and the
//!    identity's Ed25519 key and any signalling, then that X25519 key and
//!    the signalling: Kouneli's own if the request carried some.
//! 3. **RTT**, initiator to link: the measured round trip, sealed on the link.
//!
//! Both ends derive the link key with HKDF-SHA256 over the shared secret of
//! the two fresh keys, salted with the link ID. The identity key only signs,
//! so a leaked identity key doesn't expose past links. Every layout and the
//! derivation are *observe*.
//!
//! Each end then signs acknowledgements with its own link signing key (D24):
//! the responder with its identity key, the initiator with the fresh Ed25519
//! key it sent in the request.

mod parts;
mod signalling;

use kouneli_crypto::{Ed25519Secret, KEY_LEN, SIGNATURE_LEN, SharedKey, TokenKey, X25519Secret};
use kouneli_types::Destination;
use kouneli_wire::{DestinationType, IdentityKeys, IdentityPublic, Packet, PacketType};

use crate::packet::{CONTEXT_LINK_PROOF, CONTEXT_NONE, is_addressed, unrouted};
use crate::session::LinkKeys;
use crate::{Link, LinkError, LinkId, LinkPacket};
use parts::{
    InitiatorKeys, ProofParts, parse_request, signed_by_proof, split_proof, split_proof_shape,
};
use signalling::OWN;
pub use signalling::SIGNALLING_LEN;
pub(crate) use signalling::without_signalling;

/// Length of a link request's payload: two public keys.
pub const LINK_REQUEST_LEN: usize = 2 * KEY_LEN;

/// Length of a link proof's payload: a signature and a public key.
pub const LINK_PROOF_LEN: usize = SIGNATURE_LEN + KEY_LEN;

/// MessagePack's marker for a 64-bit float (*observe*).
const MSGPACK_FLOAT64: u8 = 0xcb;

/// The initiator's side of a handshake, waiting for the proof. It is spent
/// once a proof is accepted: its X25519 secret is dropped then, and its
/// signing key moves to the link.
#[derive(Debug)]
pub struct PendingLink {
    ephemeral: Option<Ephemeral>,
    destination: Destination,
    identity: IdentityPublic,
    request: Vec<u8>,
    id: LinkId,
    sent_at_us: u64,
}

/// The initiator's fresh keys.
#[derive(Debug)]
struct Ephemeral {
    x25519: X25519Secret,
    ed25519: Ed25519Secret,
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
            signing,
            destination,
            identity,
            now_us,
        ))
    }

    /// A request carrying these keys. Only tests choose the keys.
    fn with_keys(
        secret: X25519Secret,
        signing: Ed25519Secret,
        destination: Destination,
        identity: &IdentityPublic,
        now_us: u64,
    ) -> Self {
        let mut request = Vec::with_capacity(LINK_REQUEST_LEN);
        request.extend_from_slice(secret.public_key().as_bytes());
        request.extend_from_slice(&signing.public_key().to_bytes());
        let id = LinkId::of_request(&request_packet(destination, &request));
        Self {
            ephemeral: Some(Ephemeral {
                x25519: secret,
                ed25519: signing,
            }),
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

    /// The request as a packet to keep and send.
    pub(crate) fn request_packet(&self) -> LinkPacket {
        LinkPacket::new(
            PacketType::LinkRequest,
            DestinationType::Single,
            self.destination,
            CONTEXT_NONE,
            self.request.clone(),
        )
    }

    /// The ID of the link this request opens.
    #[must_use]
    pub const fn link_id(&self) -> LinkId {
        self.id
    }

    /// Checks the responder's proof, received at `now_us`, and opens the
    /// link. Returns it with the RTT packet to send once; if it is lost, the
    /// initiator's first message confirms the link instead (D25). A proof
    /// that fails leaves this handshake waiting for the real one; once one
    /// succeeds, every later proof is refused.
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
        let ephemeral = self.ephemeral.take().ok_or(LinkError::Malformed)?;
        let token = match self.check_proof(proof, &ephemeral.x25519) {
            Ok(token) => token,
            Err(error) => {
                self.ephemeral = Some(ephemeral);
                return Err(error);
            }
        };
        let keys = LinkKeys {
            token,
            signing: ephemeral.ed25519,
            peer: *self.identity.ed25519(),
        };
        let rtt_us = now_us.saturating_sub(self.sent_at_us);
        let mut link = Link::established(self.id, keys, rtt_us);
        let rtt = link.seal_rtt(&rtt_plaintext(rtt_us))?;
        Ok((link, rtt))
    }

    /// The link's token key, if `proof` is this link's proof from the
    /// destination: shape first, then the signature, then key agreement.
    fn check_proof(
        &self,
        proof: &Packet<'_>,
        secret: &X25519Secret,
    ) -> Result<TokenKey, LinkError> {
        let (signature, key, signalling) = self.proof_in(proof)?;
        let signer = self.identity.ed25519();
        signer
            .verify(
                &signed_by_proof(self.id, &key, signer, signalling),
                &signature,
            )
            .map_err(|_| LinkError::BadProof)?;
        let shared = secret
            .diffie_hellman(&key)
            .map_err(|_| LinkError::InvalidKey)?;
        link_key(&shared, self.id)
    }

    /// Whether `proof` would reach the signature check in
    /// [`PendingLink::accept_proof`]: addressed as this link's proof and of
    /// the right shape, while the link still waits for one (D63).
    pub(crate) fn proof_needs_check(&self, proof: &Packet<'_>) -> bool {
        self.ephemeral.is_some() && self.proof_in(proof).is_ok()
    }

    /// The parts of `proof`, if it is addressed as this link's proof and has
    /// the right shape. Nothing in it is trusted yet.
    fn proof_in(&self, proof: &Packet<'_>) -> Result<ProofParts, LinkError> {
        let addressed = is_addressed(
            proof,
            PacketType::Proof,
            DestinationType::Link,
            self.id.destination(),
            CONTEXT_LINK_PROOF,
        );
        if !addressed {
            return Err(LinkError::Malformed);
        }
        split_proof(proof.payload)
    }
}

/// Whether `proof` is link `id`'s proof, signed by the destination's
/// `identity` (spec §8, D42). A transport node checks this before it trusts a
/// link it relays: it has only public keys, so it can't derive the link key,
/// but it can tell the destination answered this request. Shape and the
/// key's encoding are checked before the signature. Any signalling passes,
/// if signed: its mode and MTU are for the ends to judge (D50).
#[must_use]
pub fn proves_link(id: LinkId, identity: &IdentityPublic, proof: &Packet<'_>) -> bool {
    let addressed = is_addressed(
        proof,
        PacketType::Proof,
        DestinationType::Link,
        id.destination(),
        CONTEXT_LINK_PROOF,
    );
    if !addressed {
        return false;
    }
    let Ok((signature, key, signalling)) = split_proof_shape(proof.payload) else {
        return false;
    };
    let signer = identity.ed25519();
    signer
        .verify(&signed_by_proof(id, &key, signer, signalling), &signature)
        .is_ok()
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
    initiator: &InitiatorKeys,
    secret: X25519Secret,
    now_us: u64,
) -> Result<(Link, LinkPacket), LinkError> {
    let shared = secret
        .diffie_hellman(&initiator.x25519)
        .map_err(|_| LinkError::InvalidKey)?;
    let key = secret.public_key();
    let signer = keys.ed25519();
    // A request with signalling is answered with Kouneli's own (D50).
    let signalling = initiator.signalling.map(|_| OWN);
    let signed = signed_by_proof(id, &key, &signer.public_key(), signalling);
    let signature = signer.sign(&signed);
    let mut payload = Vec::with_capacity(LINK_PROOF_LEN.saturating_add(SIGNALLING_LEN));
    payload.extend_from_slice(&signature.to_bytes());
    payload.extend_from_slice(key.as_bytes());
    payload.extend_from_slice(signalling.as_ref().map_or(&[][..], |own| &own[..]));
    let link_keys = LinkKeys {
        token: link_key(&shared, id)?,
        signing: Ed25519Secret::from_bytes(&signer.to_bytes()),
        peer: initiator.ed25519,
    };
    let link = Link::awaiting_rtt(id, link_keys, now_us);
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
mod tests;
