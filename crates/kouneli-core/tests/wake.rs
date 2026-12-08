//! Waking waiters outside the lock (spec §12): an executor may poll a task
//! inside `wake()`, and that poll takes the streams' lock again. Waking while
//! holding the lock would deadlock it. Ithrane's review found the same risk
//! in its placeholder.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::sync::mpsc;
use std::task::{Context, Wake, Waker};
use std::thread;
use std::time::Duration;

use kouneli_core::{InboundConfig, Inboxes};
use kouneli_types::{Aspect, Destination, Priority};

/// A waker that, like an executor polling inside `wake()`, takes the
/// streams' lock as soon as it is woken.
struct Reenter(Inboxes);

impl Wake for Reenter {
    fn wake(self: Arc<Self>) {
        let _ = self.0.queued_bytes();
    }
}

fn dest() -> Destination {
    Destination::from_bytes([1; 16])
}

/// Runs `act` on another thread and fails if it doesn't finish.
fn finishes(act: impl FnOnce() + Send + 'static) {
    let (done, finished) = mpsc::sync_channel(1);
    thread::spawn(move || {
        act();
        let _ = done.send(());
    });
    assert!(
        finished.recv_timeout(Duration::from_secs(5)).is_ok(),
        "waking a waiter deadlocked on the streams' lock"
    );
}

/// Runs `act` while a `recv` waits with a waker that re-enters the lock.
/// The waiting future stays alive throughout, so `act` has a waiter to wake.
fn with_waiter(inboxes: &Inboxes, act: impl FnOnce() + Send + 'static) {
    let stream = inboxes.stream(dest(), &Aspect::new("t.wake").unwrap());
    let waker = Waker::from(Arc::new(Reenter(inboxes.clone())));
    let mut context = Context::from_waker(&waker);
    let mut recv = pin!(stream.recv());
    assert!(recv.as_mut().poll(&mut context).is_pending());
    finishes(act);
}

#[test]
fn delivering_wakes_a_waiter_outside_the_lock() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let sender = inboxes.clone();
    with_waiter(&inboxes, move || {
        sender.deliver(&dest(), None, Priority::Bulk, b"wake");
    });
}

#[test]
fn closing_wakes_a_waiter_outside_the_lock() {
    let inboxes = Inboxes::new(InboundConfig::default());
    let closer = inboxes.clone();
    with_waiter(&inboxes, move || closer.close());
}
