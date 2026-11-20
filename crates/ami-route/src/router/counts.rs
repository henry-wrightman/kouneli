//! How full the router's bounded tables are, for tests and status (RES-1).

use super::Router;

impl Router {
    /// Paths held.
    #[must_use]
    pub fn path_count(&self) -> usize {
        self.paths.len()
    }

    /// Relayed announce copies kept to answer path requests with (D45).
    #[must_use]
    pub fn answer_count(&self) -> usize {
        self.answers.len()
    }

    /// Destinations whose keys are known.
    #[must_use]
    pub fn identity_count(&self) -> usize {
        self.identities.len()
    }

    /// Announces remembered for duplicate suppression.
    #[must_use]
    pub fn seen_count(&self) -> usize {
        self.seen.len()
    }

    /// Interfaces with admission state.
    #[must_use]
    pub fn interface_count(&self) -> usize {
        self.admission.interface_count()
    }

    /// Identities with rate-limit state.
    #[must_use]
    pub fn rate_limit_count(&self) -> usize {
        self.admission.rate_limit_count()
    }
}
