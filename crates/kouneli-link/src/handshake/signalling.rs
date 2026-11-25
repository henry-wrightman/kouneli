//! Link signalling (decision register D50): 3 bytes the reference appends to
//! link requests and proofs, a 3-bit mode and then a 21-bit MTU, big-endian
//! (*inferred* from the interop rig's captures). Kouneli takes mode 1, the token
//! format it speaks, with an MTU of at least 500, and keeps its links at 500
//! bytes. It answers a request that carries signalling with its own.

use crate::LinkError;

/// Length of the signalling bytes.
pub const SIGNALLING_LEN: usize = 3;

/// The mode of AES-256-CBC tokens, the only one Kouneli speaks (spec §9).
const MODE: u32 = 1;

/// The MTU Kouneli's links keep (spec §6, D23).
const LINK_MTU: u32 = 500;

const MTU_BITS: u32 = 21;
const MTU_MASK: u32 = (1 << MTU_BITS) - 1;

/// Kouneli's own signalling: mode 1 in the top 3 bits, then an MTU of 500.
pub(super) const OWN: [u8; SIGNALLING_LEN] = [0x20, 0x01, 0xf4];

/// A payload's body and its signalling, if any.
type Split<'a> = (&'a [u8], Option<[u8; SIGNALLING_LEN]>);

/// Splits a payload that is `base` bytes, or `base` plus signalling, into
/// its body and the signalling, if any, whatever the signalling says. A
/// relay checks only this much: the mode and MTU are for the ends (D42).
///
/// # Errors
///
/// [`LinkError::Malformed`] for any other length.
pub(super) fn split_shape(payload: &[u8], base: usize) -> Result<Split<'_>, LinkError> {
    if payload.len() == base {
        return Ok((payload, None));
    }
    let (body, signalling) = payload.split_at_checked(base).ok_or(LinkError::Malformed)?;
    let signalling = signalling.try_into().map_err(|_| LinkError::Malformed)?;
    Ok((body, Some(signalling)))
}

/// As [`split_shape`], and then checks that an end can honour the
/// signalling.
///
/// # Errors
///
/// [`LinkError::Malformed`] for any other length, a mode other than 1, or
/// an MTU below 500.
pub(super) fn split(payload: &[u8], base: usize) -> Result<Split<'_>, LinkError> {
    let (body, signalling) = split_shape(payload, base)?;
    if let Some([high, middle, low]) = signalling {
        let value = u32::from_be_bytes([0, high, middle, low]);
        if value >> MTU_BITS != MODE || value & MTU_MASK < LINK_MTU {
            return Err(LinkError::Malformed);
        }
    }
    Ok((body, signalling))
}

/// The bytes of a request's payload its link ID covers: all but the last
/// 3 of a payload `base` plus 3 bytes long, whatever they say, so a relay
/// names the link as both ends do (D42). Others are covered whole.
#[must_use]
pub(crate) fn without_signalling(payload: &[u8], base: usize) -> &[u8] {
    if payload.len() == base.saturating_add(SIGNALLING_LEN) {
        payload.get(..base).unwrap_or(payload)
    } else {
        payload
    }
}

#[cfg(test)]
mod tests {
    use super::{OWN, split};

    #[test]
    fn amis_signalling_is_mode_1_and_500_bytes() {
        let [high, middle, low] = OWN;
        let value = u32::from_be_bytes([0, high, middle, low]);
        assert_eq!((value >> 21, value & 0x1f_ffff), (1, 500));
        assert!(split(&[0, high, middle, low], 1).is_ok());
    }

    #[test]
    fn the_largest_mtu_and_exactly_500_pass() {
        assert!(split(&[0, 0x3f, 0xff, 0xff], 1).is_ok());
        assert!(split(&[0, 0x20, 0x01, 0xf4], 1).is_ok());
        assert!(split(&[0, 0x20, 0x01, 0xf3], 1).is_err());
        assert_eq!(split(&[7], 1).unwrap(), (&[7][..], None));
    }
}
