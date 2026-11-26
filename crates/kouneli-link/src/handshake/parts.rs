//! The shapes of the handshake's packets (decision register D23, D50): the
//! keys in a request, the parts of a proof, and what a proof signs. Lengths,
//! signalling and key encodings are checked here, before any key work.

use kouneli_crypto::{Ed25519Public, KEY_LEN, SIGNATURE_LEN, Signature, X25519Public};

use super::signalling::{SIGNALLING_LEN, split, split_shape};
use super::{LINK_PROOF_LEN, LINK_REQUEST_LEN};
use crate::{LinkError, LinkId};

/// The initiator's public keys from a request.
#[derive(Debug)]
pub(super) struct InitiatorKeys {
    pub(super) x25519: X25519Public,
    pub(super) ed25519: Ed25519Public,
    pub(super) signalling: Option<[u8; SIGNALLING_LEN]>,
}

/// The initiator's keys from a request, after checking the length, any
/// signalling (D50) and both keys' encodings.
pub(super) fn parse_request(payload: &[u8]) -> Result<InitiatorKeys, LinkError> {
    let (payload, signalling) = split(payload, LINK_REQUEST_LEN)?;
    let (encryption, signing) = payload
        .split_first_chunk::<KEY_LEN>()
        .ok_or(LinkError::Malformed)?;
    let signing: &[u8; KEY_LEN] = signing.try_into().map_err(|_| LinkError::Malformed)?;
    let encryption = X25519Public::from_bytes(*encryption);
    if !encryption.is_canonical() {
        return Err(LinkError::Malformed);
    }
    let signing = Ed25519Public::from_bytes(*signing).map_err(|_| LinkError::Malformed)?;
    Ok(InitiatorKeys {
        x25519: encryption,
        ed25519: signing,
        signalling,
    })
}

/// A proof's signature, responder key and signalling, if any.
pub(super) type ProofParts = (Signature, X25519Public, Option<[u8; SIGNALLING_LEN]>);

/// The parts of a proof, after checking the length, the signalling an end
/// can honour (D50) and the key's encoding.
pub(super) fn split_proof(payload: &[u8]) -> Result<ProofParts, LinkError> {
    let (payload, signalling) = split(payload, LINK_PROOF_LEN)?;
    proof_parts(payload, signalling)
}

/// As [`split_proof`], but with any signalling: a relay checks only that
/// the destination signed it (D42).
pub(super) fn split_proof_shape(payload: &[u8]) -> Result<ProofParts, LinkError> {
    let (payload, signalling) = split_shape(payload, LINK_PROOF_LEN)?;
    proof_parts(payload, signalling)
}

fn proof_parts(
    payload: &[u8],
    signalling: Option<[u8; SIGNALLING_LEN]>,
) -> Result<ProofParts, LinkError> {
    let (signature, key) = payload
        .split_first_chunk::<SIGNATURE_LEN>()
        .ok_or(LinkError::Malformed)?;
    let key: &[u8; KEY_LEN] = key.try_into().map_err(|_| LinkError::Malformed)?;
    let key = X25519Public::from_bytes(*key);
    if !key.is_canonical() {
        return Err(LinkError::Malformed);
    }
    Ok((Signature::from_bytes(*signature), key, signalling))
}

/// What a link proof signs: the link ID, the responder's key, the signer's
/// key and any signalling (confirmed by the interop rig, D50). That is 80 or
/// 83 bytes, lengths no other Kouneli signature has, so a proof can't be passed
/// off as anything else.
pub(super) fn signed_by_proof(
    id: LinkId,
    key: &X25519Public,
    signer: &Ed25519Public,
    signalling: Option<[u8; SIGNALLING_LEN]>,
) -> Vec<u8> {
    let mut signed = Vec::with_capacity(
        id.as_bytes()
            .len()
            .saturating_add(2 * KEY_LEN + SIGNALLING_LEN),
    );
    signed.extend_from_slice(id.as_bytes());
    signed.extend_from_slice(key.as_bytes());
    signed.extend_from_slice(&signer.to_bytes());
    if let Some(signalling) = signalling {
        signed.extend_from_slice(&signalling);
    }
    signed
}
