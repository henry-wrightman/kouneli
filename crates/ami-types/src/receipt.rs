//! What a successful send returns (spec §12, decision register D61).
//!
//! A [`SendReceipt`] starts [`Delivery::Pending`] and changes once, to
//! [`Delivery::Delivered`] or [`Delivery::Unconfirmed`], never back. The
//! backend holds the matching [`ReceiptResolver`] until it knows: a signed
//! proof or a link's acknowledgement resolves it as delivered, and dropping
//! it unresolved, when the wait runs out, the link closes or the node
//! stops, makes the receipt unconfirmed. Waiting needs no async runtime.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

/// What became of a sent message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Delivery {
    /// Sent; no answer yet.
    Pending,
    /// The destination's node took it for its application: a signed proof,
    /// or the link's acknowledgement. The application may not have read it.
    Delivered,
    /// No answer is coming: the wait ran out, the link closed, or the node
    /// stopped. The message may still have arrived.
    Unconfirmed,
}

#[derive(Debug)]
struct State {
    delivery: Delivery,
    /// Each future waiting in [`SendReceipt::delivered`] keeps one slot,
    /// freed when it is dropped, so the map holds only live waiters.
    wakers: BTreeMap<u64, Waker>,
    next_slot: u64,
}

type Shared = Arc<Mutex<State>>;

fn lock(state: &Shared) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A single-destination send was accepted. Clones share one status.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SendReceipt {
    /// `None` for a receipt nothing tracks, which is unconfirmed.
    state: Option<Shared>,
}

impl SendReceipt {
    /// A receipt for an accepted send that nothing tracks: already
    /// [`Delivery::Unconfirmed`]. For backends and tests that can't tell.
    #[must_use]
    pub const fn accepted() -> Self {
        Self { state: None }
    }

    /// A pending receipt, and the resolver that settles it.
    #[must_use]
    pub fn tracked() -> (Self, ReceiptResolver) {
        let state = Arc::new(Mutex::new(State {
            delivery: Delivery::Pending,
            wakers: BTreeMap::new(),
            next_slot: 0,
        }));
        let receipt = Self {
            state: Some(Arc::clone(&state)),
        };
        (receipt, ReceiptResolver { state })
    }

    /// What has become of the message so far. Never waits, and is cheap
    /// enough to poll on every step of a loop: one short lock and a copy.
    #[must_use]
    pub fn delivery(&self) -> Delivery {
        self.state
            .as_ref()
            .map_or(Delivery::Unconfirmed, |state| lock(state).delivery)
    }

    /// Waits until the message is no longer [`Delivery::Pending`], and
    /// says what became of it. Works on any async runtime, or none.
    pub async fn delivered(&self) -> Delivery {
        Settled {
            receipt: self,
            slot: None,
        }
        .await
    }
}

/// The future [`SendReceipt::delivered`] waits on, with its waker's slot
/// once it has one.
struct Settled<'a> {
    receipt: &'a SendReceipt,
    slot: Option<u64>,
}

impl Future for Settled<'_> {
    type Output = Delivery;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Delivery> {
        let this = self.get_mut();
        let Some(state) = &this.receipt.state else {
            return Poll::Ready(Delivery::Unconfirmed);
        };
        let mut state = lock(state);
        if state.delivery != Delivery::Pending {
            return Poll::Ready(state.delivery);
        }
        let slot = this.slot.unwrap_or(state.next_slot);
        if this.slot.is_none() {
            state.next_slot = state.next_slot.wrapping_add(1);
            this.slot = Some(slot);
        }
        state.wakers.insert(slot, cx.waker().clone());
        Poll::Pending
    }
}

impl Drop for Settled<'_> {
    fn drop(&mut self) {
        if let (Some(state), Some(slot)) = (&self.receipt.state, self.slot) {
            lock(state).wakers.remove(&slot);
        }
    }
}

/// Settles one [`SendReceipt`]. Dropping it unresolved makes the receipt
/// [`Delivery::Unconfirmed`], so a backend that forgets a send, for any
/// reason, never leaves its receipt pending.
#[derive(Debug)]
pub struct ReceiptResolver {
    state: Shared,
}

impl ReceiptResolver {
    /// The destination's node took the message.
    pub fn delivered(self) {
        self.settle(Delivery::Delivered);
    }

    fn settle(&self, delivery: Delivery) {
        let wakers = {
            let mut state = lock(&self.state);
            if state.delivery != Delivery::Pending {
                return;
            }
            state.delivery = delivery;
            core::mem::take(&mut state.wakers)
        };
        // Woken after the lock is released, so a waiter can take it at once.
        for waker in wakers.into_values() {
            waker.wake();
        }
    }
}

impl Drop for ReceiptResolver {
    fn drop(&mut self) {
        self.settle(Delivery::Unconfirmed);
    }
}

/// A group send was accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GroupReceipt {
    /// Members the payload was handed to, not counting the sender.
    pub members: usize,
}

impl GroupReceipt {
    /// A receipt for a group send handed to `members` members.
    #[must_use]
    pub const fn accepted(members: usize) -> Self {
        Self { members }
    }
}
