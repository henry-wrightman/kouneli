//! The table's timers (decision register D25): handshake timeouts, RTT
//! resends, retries, keepalives and closing links that went quiet.

use crate::channel::retry_wait;
use crate::{LinkError, LinkId};

use super::{CloseReason, Entry, LinkEvent, LinkTable, Open, Output};

/// How long a handshake may take before it is dropped (*provisional*).
pub const HANDSHAKE_TIMEOUT_US: u64 = 60_000_000;

/// How long a link may be quiet before the initiator sends a keepalive
/// (*observe*).
pub const KEEPALIVE_US: u64 = 360_000_000;

/// How long a link may go without an authenticated packet from the peer
/// before it is closed (*observe*).
pub const STALE_US: u64 = 2 * KEEPALIVE_US;

/// What one link's timers decided.
enum Step {
    Keep,
    Drop(CloseReason),
    Close(CloseReason),
}

impl LinkTable {
    /// Runs every timer due at `now_us`: retries, RTT resends, keepalives,
    /// and closing links that timed out or failed.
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
            self.entries.remove(&id);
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
    fn handshake_deadline(&self) -> u64 {
        self.started_us.saturating_add(HANDSHAKE_TIMEOUT_US)
    }

    /// Whether the handshake is still unfinished: the responder waiting for
    /// the RTT packet, or the initiator not yet having heard the responder.
    const fn is_handshaking(&self) -> bool {
        !self.link.is_established() || self.rtt_sent_us.is_some()
    }

    fn keepalive_deadline(&self) -> u64 {
        self.last_heard_us
            .max(self.last_keepalive_us)
            .saturating_add(KEEPALIVE_US)
    }

    fn rtt_resend_deadline(&self, sent_us: u64) -> u64 {
        let rtt_us = self.link.rtt_us().unwrap_or(0);
        sent_us.saturating_add(retry_wait(rtt_us, 1))
    }

    fn poll(&mut self, now_us: u64, output: &mut Output) -> Step {
        if self.is_handshaking() && now_us >= self.handshake_deadline() {
            return Step::Drop(CloseReason::Timeout);
        }
        if !self.link.is_established() {
            return Step::Keep;
        }
        if now_us >= self.last_heard_us.saturating_add(STALE_US) {
            return Step::Close(CloseReason::Timeout);
        }
        match self.link.poll(now_us) {
            Ok(retries) => output.send.extend(retries),
            Err(LinkError::Unacknowledged) => return Step::Close(CloseReason::Unacknowledged),
            Err(_) => {}
        }
        if let Some(sent_us) = self.rtt_sent_us {
            if now_us >= self.rtt_resend_deadline(sent_us)
                && let Ok(rtt) = self.link.reseal_rtt()
            {
                output.send.push(rtt);
                self.rtt_sent_us = Some(now_us);
            }
        } else if self.link.is_initiator()
            && now_us >= self.keepalive_deadline()
            && let Ok(keepalive) = self.link.keepalive()
        {
            output.send.push(keepalive);
            self.last_keepalive_us = now_us;
        }
        Step::Keep
    }

    fn next_deadline(&self) -> u64 {
        let mut deadline = self.last_heard_us.saturating_add(STALE_US);
        if self.is_handshaking() {
            deadline = deadline.min(self.handshake_deadline());
        }
        if let Some(retry) = self.link.next_deadline() {
            deadline = deadline.min(retry);
        }
        if let Some(sent_us) = self.rtt_sent_us {
            deadline = deadline.min(self.rtt_resend_deadline(sent_us));
        } else if self.link.is_initiator() && self.link.is_established() {
            deadline = deadline.min(self.keepalive_deadline());
        }
        deadline
    }
}
