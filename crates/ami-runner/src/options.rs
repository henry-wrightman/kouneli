//! How a [`crate::Node`] runs, beyond its keys and streams.

/// How a [`crate::Node`] runs, beyond its keys and streams. Start from
/// [`NodeOptions::default`]; more options may come.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct NodeOptions {
    /// Relay announces and forward single packets for other nodes, with the
    /// node's identity hash as its transport ID (D39, D40). Off by default:
    /// a relay spends its own bandwidth on others' traffic.
    pub transport: bool,
    /// Sign a delivery proof for each single packet the node hands to a
    /// stream (D47, D52). Off by default: each costs a signature and a
    /// packet back.
    pub prove_deliveries: bool,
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
}
