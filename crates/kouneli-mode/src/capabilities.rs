//! The capability field that opens a node's announces (spec §11, ADR 0013):
//! 7 bytes at offset 0 of the app data, `0x00`, the ASCII bytes `ami`, a
//! version byte, and 16 bits of capabilities, most significant byte first.

/// What a node offers in Kouneli mode: version 1's 16 capability bits. A bit's
/// meaning never changes within a version, and bits a reader doesn't know
/// are kept but never asked about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Capabilities(u16);

impl Capabilities {
    /// Nothing offered: Kouneli mode is off toward this peer.
    pub const NONE: Self = Self(0);
    /// Group delivery's stage 2 (ADR 0016): sender keys, group packets and
    /// their proofs in slots. Bit 0.
    pub const GROUPS: Self = Self(1);

    /// The capabilities with these bits.
    #[must_use]
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// The bits.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Whether nothing is offered.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether every bit of `other` is offered.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// These and `other` together.
    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// The field's first 4 bytes. The leading zero keeps it unlikely in text.
const MAGIC: [u8; 4] = [0x00, b'a', b'm', b'i'];

/// The field's version. It changes only if the field's or the messages'
/// encoding does.
pub const VERSION: u8 = 1;

/// The field's length, the same in every version so readers can find what
/// follows it; a field of another length would take other magic bytes (ADR
/// 0018). Far under the 18 bytes the reference reads for a stamp, which goes
/// after it, last, if Kouneli ever stamps (ADR 0013).
pub const FIELD_LEN: usize = 7;

/// The field a node offering `offered` opens each announce's app data with.
#[must_use]
pub const fn field(offered: Capabilities) -> [u8; FIELD_LEN] {
    let [high, low] = offered.0.to_be_bytes();
    [MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], VERSION, high, low]
}

/// Whether `data` opens with the field's magic bytes, whatever follows:
/// readers would take it for the field (ADR 0018).
#[must_use]
pub fn opens_with_field(data: &[u8]) -> bool {
    data.first_chunk::<4>() == Some(&MAGIC)
}

/// What follows the field in `app_data`: an application's data (ADR 0018).
/// The field is 7 bytes in every version, so it is stripped whatever its
/// version; app data that doesn't open with it is all the application's.
#[must_use]
pub fn after_field(app_data: &[u8]) -> &[u8] {
    if opens_with_field(app_data) {
        app_data.get(FIELD_LEN..).unwrap_or_default()
    } else {
        app_data
    }
}

/// What a peer offers, from its announce's app data: none unless the app
/// data opens with the field at this version. Anything after the field is
/// left alone.
#[must_use]
pub fn read_field(app_data: &[u8]) -> Capabilities {
    let Some(head) = app_data.first_chunk::<FIELD_LEN>() else {
        return Capabilities::NONE;
    };
    let [m0, m1, m2, m3, version, high, low] = *head;
    if [m0, m1, m2, m3] != MAGIC || version != VERSION {
        return Capabilities::NONE;
    }
    Capabilities(u16::from_be_bytes([high, low]))
}
