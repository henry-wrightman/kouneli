//! Access codes on the interfaces that may take one (spec §6, §7, §13; ADR
//! 0017 decision 5, D132). TCP and UDP drivers seal what they send and open
//! what they receive with `kouneli-wire`'s codec; a frame whose code doesn't
//! check is dropped and counted.

use std::sync::Arc;

use kouneli_wire::AccessCode;

/// The code length TCP and UDP interfaces take unless set otherwise: the
/// reference's (spec §7, ADR 0004).
pub const ACCESS_CODE_LEN_IP: usize = 16;

/// An interface's access code, shared by every connection it makes. Two are
/// equal only when they are the same code, made once.
#[derive(Clone, Debug)]
pub struct Access(Arc<AccessCode>);

impl Access {
    /// Shares `code` among the interfaces that take this setting.
    #[must_use]
    pub fn new(code: AccessCode) -> Self {
        Self(Arc::new(code))
    }

    /// The code itself.
    #[must_use]
    pub fn code(&self) -> &AccessCode {
        &self.0
    }
}

impl PartialEq for Access {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Access {}
