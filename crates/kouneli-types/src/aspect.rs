//! Application names with aspects (spec §5), such as `ithrane.zone.ab12`.
//!
//! The name itself never goes on the wire: `kouneli-wire` hashes it into a
//! destination. Names are checked when an application builds one, so a typo
//! fails at once instead of producing an address nobody listens on.

use core::fmt;

/// Longest application name with aspects, in bytes, dots included. An Kouneli
/// limit, not a protocol one.
pub const ASPECT_MAX_LEN: usize = 128;

/// An application name followed by zero or more aspects, joined by dots.
///
/// Each part is non-empty and uses only ASCII letters, digits, `_` and `-`.
/// That is stricter than the reference implementation, which mainly forbids
/// dots inside a part. Names of other applications that use other bytes can't
/// be built here; widen the set if interop needs it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Aspect(Box<str>);

/// Why a name was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AspectError {
    /// The name is empty.
    Empty,
    /// The name is longer than [`ASPECT_MAX_LEN`] bytes.
    TooLong,
    /// The name starts or ends with a dot, or has two dots in a row.
    EmptyComponent,
    /// The name has a byte other than an ASCII letter, digit, `_`, `-` or `.`.
    InvalidByte,
}

impl Aspect {
    /// Checks and wraps `name`.
    ///
    /// # Errors
    ///
    /// Returns an [`AspectError`] if `name` is empty, too long, has an empty
    /// part or a byte outside the allowed set.
    pub fn new(name: &str) -> Result<Self, AspectError> {
        if name.is_empty() {
            return Err(AspectError::Empty);
        }
        if name.len() > ASPECT_MAX_LEN {
            return Err(AspectError::TooLong);
        }
        for part in name.split('.') {
            if part.is_empty() {
                return Err(AspectError::EmptyComponent);
            }
            if !part.bytes().all(is_allowed) {
                return Err(AspectError::InvalidByte);
            }
        }
        Ok(Self(name.into()))
    }

    /// The whole name, dots included.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The application name: the part before the first dot.
    #[must_use]
    pub fn app_name(&self) -> &str {
        self.0.split('.').next().unwrap_or_default()
    }

    /// The aspects after the application name, in order.
    pub fn aspects(&self) -> impl Iterator<Item = &str> {
        self.0.split('.').skip(1)
    }
}

const fn is_allowed(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

impl fmt::Display for Aspect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for AspectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the name is empty"),
            Self::TooLong => write!(f, "the name is longer than {ASPECT_MAX_LEN} bytes"),
            Self::EmptyComponent => f.write_str("the name has an empty part between dots"),
            Self::InvalidByte => {
                f.write_str("the name may use only ASCII letters, digits, '_', '-' and '.'")
            }
        }
    }
}

impl std::error::Error for AspectError {}
