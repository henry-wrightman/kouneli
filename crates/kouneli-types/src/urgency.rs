//! How much a chunked transfer matters (spec §12, §13, decision register
//! D137): low-bandwidth interfaces carry only the necessary ones.

/// Whether a transfer may use a low-bandwidth interface, one under
/// 1 Mbit/s (spec §13).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Urgency {
    /// Refused on low-bandwidth interfaces.
    #[default]
    Normal,
    /// Sent on them too.
    Necessary,
}
