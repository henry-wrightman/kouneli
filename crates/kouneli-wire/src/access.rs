//! Interface access codes, compatible with the reference's (spec §6, ADR
//! 0017 decision 5, ADR 0004's "Interface access codes, described").
//!
//! An interface's network name, passphrase or both give a 64-byte access
//! key: SHA-256 of each value given, joined name first, hashed again, then
//! HKDF-SHA256 with a fixed salt. Its second half is an Ed25519 signing key,
//! and all of it salts every mask. Sealing a packet signs it, keeps the
//! signature's last bytes as the code, puts the code after the hop count,
//! masks everything else with HKDF-SHA256 of the code, and sets the flag.
//! Opening reverses that and checks the code by signing again.

use core::fmt;

use kouneli_crypto::{
    Ed25519Secret, SIGNATURE_LEN, Zeroizing, constant_time_eq, hkdf_sha256, sha256,
};
use kouneli_types::limits::MTU;

/// The longest code: a whole Ed25519 signature.
pub const ACCESS_CODE_MAX: usize = SIGNATURE_LEN;

/// The access code flag: the top bit of a packet's first byte (spec §6).
pub const ACCESS_FLAG: u8 = 0x80;

/// The HKDF salt that turns the hashed settings into the access key.
const KEY_SALT: [u8; 32] = [
    0xad, 0xf5, 0x4d, 0x88, 0x2c, 0x9a, 0x9b, 0x80, 0x77, 0x1e, 0xb4, 0x99, 0x5d, 0x70, 0x2d, 0x4a,
    0x3e, 0x73, 0x33, 0x91, 0xb2, 0xa0, 0xf5, 0x3f, 0x41, 0x6d, 0x9f, 0x90, 0x7e, 0x55, 0xcf, 0xf8,
];

/// The access key's length: its second half is the signing key.
const KEY_LEN: usize = 64;

/// The two bytes before the code: flags and hops.
const LEAD: usize = 2;

/// Why access code settings were refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AccessCodeError {
    /// Neither a network name nor a passphrase was given.
    NoSetting,
    /// A network name or passphrase given empty, or as `None`, which the
    /// reference reads as not given, so the two would derive different keys.
    Empty,
    /// The code's length isn't 1 to [`ACCESS_CODE_MAX`] bytes.
    Size,
}

/// Why a packet couldn't be sealed or a frame opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AccessError {
    /// Two bytes or fewer, or a frame with nothing after its code.
    Short,
    /// A packet over the MTU, or a frame over the MTU and its code. The
    /// reference allows a packet up to the MTU and the code's length after
    /// the code is removed; Kouneli's parser refuses one over the MTU anyway.
    TooLong,
    /// A frame without the flag, on an interface with a code.
    MissingFlag,
    /// A packet to seal that already has the flag.
    Flagged,
    /// A code that doesn't check: another network, passphrase or size.
    Invalid,
}

impl fmt::Display for AccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Short => "too short for an access code",
            Self::TooLong => "too long for an access code",
            Self::MissingFlag => "no access code on an interface that needs one",
            Self::Flagged => "the packet already has the access code flag",
            Self::Invalid => "the access code doesn't check",
        })
    }
}

impl core::error::Error for AccessError {}

/// One interface's access code: its keys and its length.
pub struct AccessCode {
    signing: Ed25519Secret,
    salt: Zeroizing<[u8; KEY_LEN]>,
    len: usize,
}

impl fmt::Debug for AccessCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessCode")
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

impl AccessCode {
    /// The access code for a network name, a passphrase or both, `len`
    /// bytes long. The same text as a name alone or a passphrase alone
    /// gives the same code, as the reference's does.
    ///
    /// # Errors
    ///
    /// An [`AccessCodeError`] for no setting, an empty one, or a length
    /// outside 1 to [`ACCESS_CODE_MAX`].
    pub fn new(
        network_name: Option<&str>,
        passphrase: Option<&str>,
        len: usize,
    ) -> Result<Self, AccessCodeError> {
        if !(1..=ACCESS_CODE_MAX).contains(&len) {
            return Err(AccessCodeError::Size);
        }
        let given: Vec<&str> = [network_name, passphrase].into_iter().flatten().collect();
        if given.is_empty() {
            return Err(AccessCodeError::NoSetting);
        }
        if given
            .iter()
            .any(|value| value.is_empty() || *value == "None")
        {
            return Err(AccessCodeError::Empty);
        }
        // Each value's hash, name first, side by side.
        let mut hashes = Zeroizing::new([0_u8; 64]);
        for (slot, value) in hashes.chunks_exact_mut(32).zip(&given) {
            slot.copy_from_slice(&sha256(value.as_bytes()));
        }
        let joined = hashes
            .get(..given.len().saturating_mul(32))
            .unwrap_or_default();
        let material = Zeroizing::new(sha256(joined));
        let mut key = Zeroizing::new([0_u8; KEY_LEN]);
        // 64 bytes is within what HKDF-SHA256 gives.
        hkdf_sha256(
            material.as_slice(),
            Some(KEY_SALT.as_slice()),
            &[],
            key.as_mut_slice(),
        )
        .map_err(|_| AccessCodeError::Size)?;
        let mut seed = Zeroizing::new([0_u8; 32]);
        if let Some(half) = key.get(32..) {
            seed.copy_from_slice(half);
        }
        Ok(Self {
            signing: Ed25519Secret::from_bytes(&seed),
            salt: key,
            len,
        })
    }

    /// The code's length in bytes.
    #[must_use]
    pub const fn code_len(&self) -> usize {
        self.len
    }

    /// `packet` as it goes out on this interface: flagged, coded and masked,
    /// [`AccessCode::code_len`] bytes longer.
    ///
    /// # Errors
    ///
    /// [`AccessError::Short`] for two bytes or fewer, [`AccessError::TooLong`]
    /// over the MTU, or [`AccessError::Flagged`] if it has the flag already.
    pub fn seal(&self, packet: &[u8]) -> Result<Vec<u8>, AccessError> {
        let [flags, hops, rest @ ..] = packet else {
            return Err(AccessError::Short);
        };
        if rest.is_empty() {
            return Err(AccessError::Short);
        }
        if packet.len() > MTU {
            return Err(AccessError::TooLong);
        }
        if flags & ACCESS_FLAG != 0 {
            return Err(AccessError::Flagged);
        }
        let code = self.code_of(packet);
        let mut frame = Vec::with_capacity(packet.len().saturating_add(self.len));
        frame.extend([*flags, *hops]);
        frame.extend_from_slice(&code);
        frame.extend_from_slice(rest);
        self.mask(&mut frame, &code)?;
        if let Some(first) = frame.first_mut() {
            *first |= ACCESS_FLAG;
        }
        Ok(frame)
    }

    /// The packet in `frame`, received on this interface, with the code
    /// removed and the mask undone, once its code checks.
    ///
    /// # Errors
    ///
    /// An [`AccessError`] for a frame that is too short or too long, has no
    /// flag, or carries a code that doesn't check.
    pub fn open(&self, frame: &[u8]) -> Result<Vec<u8>, AccessError> {
        let Some(&flags) = frame.first() else {
            return Err(AccessError::Short);
        };
        if frame.len() <= LEAD {
            return Err(AccessError::Short);
        }
        if flags & ACCESS_FLAG == 0 {
            return Err(AccessError::MissingFlag);
        }
        let end = LEAD.saturating_add(self.len);
        if frame.len() <= end {
            return Err(AccessError::Short);
        }
        if frame.len() > MTU.saturating_add(self.len) {
            return Err(AccessError::TooLong);
        }
        let code = frame.get(LEAD..end).ok_or(AccessError::Short)?;
        let mut unmasked = frame.to_vec();
        self.mask(&mut unmasked, code)?;
        let mut packet: Vec<u8> = unmasked.get(..LEAD).ok_or(AccessError::Short)?.to_vec();
        packet.extend_from_slice(unmasked.get(end..).ok_or(AccessError::Short)?);
        if let Some(first) = packet.first_mut() {
            *first &= !ACCESS_FLAG;
        }
        if constant_time_eq(&self.code_of(&packet), code) {
            Ok(packet)
        } else {
            Err(AccessError::Invalid)
        }
    }

    /// The last [`AccessCode::code_len`] bytes of `packet`'s signature.
    fn code_of(&self, packet: &[u8]) -> Vec<u8> {
        let signature = self.signing.sign(packet).to_bytes();
        let start = SIGNATURE_LEN.saturating_sub(self.len);
        signature
            .get(start..)
            .map(<[u8]>::to_vec)
            .unwrap_or_default()
    }

    /// XORs `frame` with the mask `code` gives, except the code itself.
    fn mask(&self, frame: &mut [u8], code: &[u8]) -> Result<(), AccessError> {
        let mut mask = vec![0_u8; frame.len()];
        // At most the MTU and a code: far within what HKDF-SHA256 gives.
        hkdf_sha256(code, Some(self.salt.as_slice()), &[], &mut mask)
            .map_err(|_| AccessError::TooLong)?;
        let end = LEAD.saturating_add(self.len);
        for (index, (byte, mask)) in frame.iter_mut().zip(&mask).enumerate() {
            if !(LEAD..end).contains(&index) {
                *byte ^= mask;
            }
        }
        Ok(())
    }
}
