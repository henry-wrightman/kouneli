//! Link quality reports (spec §11, decision register D14).

/// Recent loss, round-trip time and capacity toward one peer.
///
/// Kouneli reports these only for peers with an open link. The time is a round
/// trip, not one way. Capacity is `None` until Kouneli can estimate it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LinkQuality {
    /// Share of recent packets lost, in parts per million: at most 1,000,000.
    pub loss_ppm: u32,
    /// Recent round-trip time, in microseconds.
    pub rtt_us: u64,
    /// Estimated capacity in bits per second, if known.
    pub capacity_bps: Option<u64>,
}

/// Loss of every packet, in parts per million.
pub const ALL_LOST_PPM: u32 = 1_000_000;

impl LinkQuality {
    /// A report from a measured round-trip time, with no capacity estimate.
    /// A loss above [`ALL_LOST_PPM`] is clamped to it.
    #[must_use]
    pub const fn from_rtt(loss_ppm: u32, rtt_us: u64) -> Self {
        let loss_ppm = if loss_ppm > ALL_LOST_PPM {
            ALL_LOST_PPM
        } else {
            loss_ppm
        };
        Self {
            loss_ppm,
            rtt_us,
            capacity_bps: None,
        }
    }

    /// The same report with a capacity estimate, in bits per second.
    #[must_use]
    pub const fn with_capacity(self, capacity_bps: u64) -> Self {
        Self {
            capacity_bps: Some(capacity_bps),
            ..self
        }
    }
}
