//! How a [`crate::Node`] runs, beyond its keys and streams.

use core::time::Duration;

/// How a [`crate::Node`] runs, beyond its keys and streams. Start from
/// [`NodeOptions::default`]; more options may come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NodeOptions {
    /// Relay announces and forward single packets for other nodes, with the
    /// node's identity hash as its transport ID (D39, D40). Off by default:
    /// a relay spends its own bandwidth on others' traffic.
    pub transport: bool,
    /// Sign a delivery proof for each single packet the node hands to a
    /// stream (D47, D52), which settles the sender's receipt (spec §12,
    /// D61). On by default; each costs a signature and a packet back.
    pub prove_deliveries: bool,
    /// How long to wait for the proof of a single packet this node sent
    /// before its receipt is unconfirmed, counted from when the packet
    /// leaves the node's queue (spec §12, D61). 10 seconds by default.
    pub proof_wait: Duration,
    /// Open a link to a destination on the first send to it, and send on
    /// the link from then on (D31, D43). On by default. Off, every message
    /// is a single packet, settled only by the recipient's proof, so it
    /// suits only recipients that prove deliveries; `link_quality` then has
    /// no link to report. On LoRa a link's handshake is costly (D85).
    pub open_links: bool,
    /// Offer Kouneli mode's *groups* (ADR 0013, ADR 0016, D90): announce
    /// `ami.node` and the capability field, exchange group keys with the
    /// members of each group the application defines that offer it too, and
    /// send a group to the members a LoRa radio reaches as one packet, with
    /// a copy for the rest. Off by default. The node's emission times are
    /// stored, as every node this crate starts stores them, so the keys'
    /// counters keep rising across restarts.
    pub kouneli_mode: bool,
}

impl Default for NodeOptions {
    fn default() -> Self {
        Self {
            transport: false,
            prove_deliveries: true,
            proof_wait: Duration::from_secs(10),
            open_links: true,
            kouneli_mode: false,
        }
    }
}

impl NodeOptions {
    /// These options, relaying for others if `on`.
    #[must_use]
    pub const fn transport(mut self, on: bool) -> Self {
        self.transport = on;
        self
    }

    /// These options, proving deliveries if `on`.
    #[must_use]
    pub const fn prove_deliveries(mut self, on: bool) -> Self {
        self.prove_deliveries = on;
        self
    }

    /// These options, waiting `wait` for each single packet's proof.
    #[must_use]
    pub const fn proof_wait(mut self, wait: Duration) -> Self {
        self.proof_wait = wait;
        self
    }

    /// These options, opening links if `on`.
    #[must_use]
    pub const fn open_links(mut self, on: bool) -> Self {
        self.open_links = on;
        self
    }

    /// These options, offering Kouneli mode's *groups* if `on`.
    #[must_use]
    pub const fn kouneli_mode(mut self, on: bool) -> Self {
        self.kouneli_mode = on;
        self
    }
}
