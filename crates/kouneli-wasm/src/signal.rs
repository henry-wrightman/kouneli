//! What wakes the browser node's driver: a send that queued frames, a
//! connection that opened, heard a packet or closed, or the node stopping.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::task::{Context, Poll, Waker};

/// A flag the driver waits on. Raising it any number of times before the
/// driver looks wakes it once.
#[derive(Debug, Default)]
pub(crate) struct Signal {
    raised: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl Signal {
    /// Raises the flag and wakes whoever waits on it.
    pub(crate) fn raise(&self) {
        self.raised.store(true, Ordering::Release);
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Ready, and lowered again, if the flag was raised since it was last
    /// ready; otherwise wakes `cx` when it is.
    pub(crate) fn poll_raised(&self, cx: &Context<'_>) -> Poll<()> {
        if self.raised.swap(false, Ordering::AcqRel) {
            return Poll::Ready(());
        }
        *self.waker.lock().unwrap_or_else(PoisonError::into_inner) = Some(cx.waker().clone());
        // Raised between the first look and the waker being stored.
        if self.raised.swap(false, Ordering::AcqRel) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Wake, Waker};

    use super::Signal;

    #[derive(Default)]
    struct Count(AtomicUsize);

    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn a_raise_wakes_the_waiter_once_and_is_seen_once() {
        let signal = Signal::default();
        let count = Arc::new(Count::default());
        let waker = Waker::from(Arc::clone(&count));
        let cx = Context::from_waker(&waker);
        assert_eq!(signal.poll_raised(&cx), Poll::Pending);
        signal.raise();
        signal.raise();
        assert_eq!(count.0.load(Ordering::Relaxed), 1, "woken once");
        assert_eq!(signal.poll_raised(&cx), Poll::Ready(()));
        assert_eq!(signal.poll_raised(&cx), Poll::Pending, "lowered");
    }

    #[test]
    fn a_raise_before_anyone_waits_is_kept() {
        let signal = Signal::default();
        signal.raise();
        let cx = Context::from_waker(Waker::noop());
        assert_eq!(signal.poll_raised(&cx), Poll::Ready(()));
    }
}
