//! The table's timers (decision register D25): handshake timeouts, retries,
//! keepalives and closing links that went quiet.

use crate::channel::retry_wait;
use crate::{LinkError, LinkId};

use super::{CloseReason, Entry, LinkEvent, LinkTable, Open, Output};

/// How long a handshake may take before it is dropped (*provisional*).
pub const HANDSHAKE_TIMEOUT_US: u64 = 60_000_000;

/// How long a link may be quiet before the initiator sends a keepalive
/// (*observe*).
pub const KEEPALIVE_US: u64 = 360_000_000;

/// How long a link may go without a new authenticated packet from the peer
/// before it is closed (*observe*).
pub const STALE_US: u64 = 2 * KEEPALIVE_US;

/// What one link's timers decided.
enum Step {
    Keep,
    /// Remove the link without a close: it has no confirmed peer to tell.
    Drop(CloseReason),
    /// Remove the link and send the peer a close.
    Close(CloseReason),
}

impl LinkTable {
    /// Runs every timer due at `now_us`: retries, keepalives, and closing
    /// links that timed out or failed. Every link removed is reported once
    /// as [`LinkEvent::Closed`], including one that never opened.
    pub fn poll(&mut self, now_us: u64) -> Output {
        let mut output = Output::default();
        let ids: Vec<LinkId> = self.entries.keys().copied().collect();
        for id in ids {
            let step = match self.entries.get_mut(&id) {
                Some(Entry::Pending { started_us, .. }) => {
                    if now_us >= started_us.saturating_add(HANDSHAKE_TIMEOUT_US) {
                        Step::Drop(CloseReason::Timeout)
                    } else {
                        Step::Keep
                    }
                }
                Some(Entry::Open(open)) => open.poll(now_us, &mut output),
                None => Step::Keep,
            };
            let reason = match step {
                Step::Keep => continue,
                Step::Drop(reason) => reason,
                Step::Close(reason) => {
                    if let Some(Entry::Open(open)) = self.entries.get(&id) {
                        output.send.extend(open.link.close_packet().ok());
                    }
                    reason
                }
            };
            self.forget(id);
            output.events.push(LinkEvent::Closed(id, reason));
        }
        output
    }

    /// When [`LinkTable::poll`] next has something to do, if anything.
    #[must_use]
    pub fn next_deadline(&self) -> Option<u64> {
        self.entries
            .values()
            .map(|entry| match entry {
                Entry::Pending { started_us, .. } => {
                    started_us.saturating_add(HANDSHAKE_TIMEOUT_US)
                }
                Entry::Open(open) => open.next_deadline(),
            })
            .min()
    }
}

impl Open {
    /// When the initiator next sends a keepalive: once the link has been
    /// quiet for [`KEEPALIVE_US`], then again on the retry wait until the
    /// responder answers or the link goes stale.
    fn keepalive_deadline(&self) -> u64 {
        if self.keepalive_tries == 0 {
            return self
                .last_heard_us
                .max(self.last_keepalive_us)
                .saturating_add(KEEPALIVE_US);
        }
        let rtt_us = self.link.rtt_us().unwrap_or(0);
        self.last_keepalive_us
            .saturating_add(retry_wait(rtt_us, self.keepalive_tries))
    }

    fn stale_deadline(&self) -> u64 {
        self.last_heard_us.saturating_add(STALE_US)
    }

    fn poll(&mut self, now_us: u64, output: &mut Output) -> Step {
        if !self.link.is_established() {
            if now_us >= self.started_us.saturating_add(HANDSHAKE_TIMEOUT_US) {
                return Step::Drop(CloseReason::Timeout);
            }
            return Step::Keep;
        }
        let gap_over = self.link.gap_deadline().is_some_and(|at| now_us >= at);
        if gap_over || now_us >= self.stale_deadline() {
            return Step::Close(CloseReason::Timeout);
        }
        match self.link.poll(now_us) {
            Ok(retries) => output.send.extend(retries),
            Err(LinkError::Unacknowledged) => return Step::Close(CloseReason::Unacknowledged),
            Err(_) => return Step::Drop(CloseReason::Failed),
        }
        if self.link.is_initiator() && now_us >= self.keepalive_deadline() {
            let Ok(keepalive) = self.link.keepalive() else {
                return Step::Drop(CloseReason::Failed);
            };
            output.send.push(keepalive);
            self.last_keepalive_us = now_us;
            self.keepalive_tries = self.keepalive_tries.saturating_add(1);
        }
        Step::Keep
    }

    fn next_deadline(&self) -> u64 {
        if !self.link.is_established() {
            return self.started_us.saturating_add(HANDSHAKE_TIMEOUT_US);
        }
        let mut deadline = self.stale_deadline();
        if let Some(retry) = self.link.next_deadline() {
            deadline = deadline.min(retry);
        }
        if let Some(gap) = self.link.gap_deadline() {
            deadline = deadline.min(gap);
        }
        if self.link.is_initiator() {
            deadline = deadline.min(self.keepalive_deadline());
        }
        deadline
    }
}
