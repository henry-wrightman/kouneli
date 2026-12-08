//! Priority classes (spec §11), send errors and receipts (spec §12), and link
//! quality reports (spec §11, decision register D14).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};

use kouneli_types::{
    ALL_LOST_PPM, Delivery, Destination, GroupError, GroupReceipt, LinkQuality, Priority,
    SendError, SendReceipt,
};

#[test]
fn classes_run_from_highest_to_lowest() {
    assert_eq!(
        Priority::ALL,
        [
            Priority::Control,
            Priority::Consensus,
            Priority::Payment,
            Priority::Sync,
            Priority::Bulk,
        ]
    );
}

#[test]
fn higher_classes_outrank_lower_ones() {
    assert!(Priority::Control.is_higher_than(Priority::Consensus));
    assert!(Priority::Payment.is_higher_than(Priority::Bulk));
    assert!(!Priority::Sync.is_higher_than(Priority::Sync));
    assert!(!Priority::Bulk.is_higher_than(Priority::Control));
}

#[test]
fn every_class_outranks_exactly_the_ones_after_it() {
    for (i, high) in Priority::ALL.iter().enumerate() {
        for (j, low) in Priority::ALL.iter().enumerate() {
            assert_eq!(high.is_higher_than(*low), i < j, "{high} vs {low}");
        }
    }
}

#[test]
fn classes_print_their_spec_names() {
    let names: Vec<String> = Priority::ALL.iter().map(ToString::to_string).collect();
    assert_eq!(names, ["control", "consensus", "payment", "sync", "bulk"]);
}

#[test]
fn send_errors_have_messages() {
    let errors = [
        SendError::PayloadTooLarge { max: 383 },
        SendError::NoPath,
        SendError::QueueFull {
            class: Priority::Bulk,
        },
        SendError::RateLimited,
        SendError::NotPermitted,
        SendError::Closed,
        SendError::Unsupported,
        SendError::UnknownGroup,
        SendError::HoldFull,
    ];
    for error in &errors {
        assert!(!error.to_string().is_empty(), "{error:?}");
    }
    assert!(errors[0].to_string().contains("383"));
    assert!(errors[2].to_string().contains("bulk"));
    assert!(errors[7].to_string().contains("group"));
}

#[test]
fn group_errors_have_messages() {
    let errors = [
        GroupError::Empty,
        GroupError::TooManyMembers { max: 64 },
        GroupError::TooManyGroups { max: 16 },
        GroupError::Closed,
    ];
    for error in &errors {
        assert!(!error.to_string().is_empty(), "{error:?}");
    }
    assert!(errors[1].to_string().contains("64"));
    assert!(errors[2].to_string().contains("16"));
}

#[test]
fn send_error_is_a_std_error() {
    fn takes_error(_: &dyn std::error::Error) {}
    takes_error(&SendError::Unsupported);
}

#[test]
fn receipts_record_acceptance() {
    // Nothing tracks a plain accepted receipt, so no answer is coming.
    assert_eq!(SendReceipt::accepted().delivery(), Delivery::Unconfirmed);
}

/// Polls `future` once with a waker that counts its wakes.
fn poll_once<F: Future>(future: Pin<&mut F>, wakes: &Arc<Wakes>) -> Poll<F::Output> {
    let waker = Waker::from(Arc::clone(wakes));
    future.poll(&mut Context::from_waker(&waker))
}

#[derive(Default)]
struct Wakes(AtomicUsize);

impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn a_tracked_receipt_is_pending_until_its_resolver_settles_it() {
    let (receipt, resolver) = SendReceipt::tracked();
    let copy = receipt.clone();
    assert_eq!(receipt.delivery(), Delivery::Pending);
    let wakes = Arc::new(Wakes::default());
    let mut waiting = pin!(receipt.delivered());
    assert_eq!(poll_once(waiting.as_mut(), &wakes), Poll::Pending);
    resolver.delivered();
    // The waiter is woken once, and every clone sees the same answer.
    assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
    assert_eq!(poll_once(waiting, &wakes), Poll::Ready(Delivery::Delivered));
    assert_eq!(copy.delivery(), Delivery::Delivered);
}

#[test]
fn a_resolver_dropped_unresolved_leaves_its_receipt_unconfirmed() {
    let (receipt, resolver) = SendReceipt::tracked();
    let wakes = Arc::new(Wakes::default());
    let mut waiting = pin!(receipt.delivered());
    assert_eq!(poll_once(waiting.as_mut(), &wakes), Poll::Pending);
    drop(resolver);
    assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        poll_once(waiting, &wakes),
        Poll::Ready(Delivery::Unconfirmed)
    );
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
}

#[test]
fn a_dropped_wait_leaves_no_waker_behind() {
    let (receipt, resolver) = SendReceipt::tracked();
    let kept = Arc::new(Wakes::default());
    let mut waiting = pin!(receipt.delivered());
    assert_eq!(poll_once(waiting.as_mut(), &kept), Poll::Pending);
    // Many waits, each polled once with its own waker and then dropped.
    let dropped = Arc::new(Wakes::default());
    for _ in 0..1_000 {
        let mut gone = pin!(receipt.delivered());
        assert_eq!(poll_once(gone.as_mut(), &dropped), Poll::Pending);
    }
    // Only the waker still waiting holds a reference: the test's, and its.
    assert_eq!(Arc::strong_count(&dropped), 1);
    assert_eq!(Arc::strong_count(&kept), 2);
    resolver.delivered();
    assert_eq!(kept.0.load(Ordering::SeqCst), 1);
    assert_eq!(dropped.0.load(Ordering::SeqCst), 0);
    assert_eq!(poll_once(waiting, &kept), Poll::Ready(Delivery::Delivered));
}

#[test]
fn an_untracked_receipt_needs_no_waiting() {
    let wakes = Arc::new(Wakes::default());
    let receipt = SendReceipt::accepted();
    let waiting = pin!(receipt.delivered());
    assert_eq!(
        poll_once(waiting, &wakes),
        Poll::Ready(Delivery::Unconfirmed)
    );
}

#[test]
fn link_quality_may_lack_a_capacity_estimate() {
    let quality = LinkQuality::from_rtt(1_500, 250_000);
    assert_eq!(quality.loss_ppm, 1_500);
    assert_eq!(quality.rtt_us, 250_000);
    assert_eq!(quality.capacity_bps, None);
    assert_eq!(quality.with_capacity(1_200).capacity_bps, Some(1_200));
}

#[test]
fn link_quality_clamps_loss_to_all_lost() {
    assert_eq!(LinkQuality::from_rtt(u32::MAX, 1).loss_ppm, ALL_LOST_PPM);
    assert_eq!(
        LinkQuality::from_rtt(ALL_LOST_PPM, 1).loss_ppm,
        ALL_LOST_PPM
    );
}

#[test]
fn ranks_count_down_from_control() {
    let ranks: Vec<u8> = Priority::ALL.iter().map(|class| class.rank()).collect();
    assert_eq!(ranks, [0, 1, 2, 3, 4]);
}

#[test]
fn derived_order_puts_the_highest_class_first() {
    // Ithrane's inbound queue relies on min() being the highest class.
    assert_eq!(Priority::ALL.iter().min(), Some(&Priority::Control));
    assert_eq!(Priority::ALL.iter().max(), Some(&Priority::Bulk));
}

#[test]
fn interface_ids_keep_their_number() {
    let id = kouneli_types::InterfaceId::new(7);
    assert_eq!(id.get(), 7);
    assert_eq!(id.to_string(), "if7");
    assert!(kouneli_types::InterfaceId::new(1) < id);
}

#[test]
fn a_group_receipt_counts_each_members_fate() {
    let (pending, resolver) = SendReceipt::tracked();
    let receipt = GroupReceipt::new(vec![
        (
            Destination::from_bytes([1; 16]),
            Ok(SendReceipt::accepted()),
        ),
        (Destination::from_bytes([2; 16]), Err(SendError::NoPath)),
        (Destination::from_bytes([3; 16]), Ok(pending)),
    ]);
    let tried: Vec<Destination> = receipt.members().iter().map(|(to, _)| *to).collect();
    assert_eq!(
        tried,
        [[1; 16], [2; 16], [3; 16]].map(Destination::from_bytes)
    );
    let now = receipt.clone().delivery();
    assert_eq!(
        (now.delivered, now.unconfirmed, now.pending, now.not_sent),
        (0, 1, 1, 1)
    );
    resolver.delivered();
    let mut settled = pin!(receipt.delivered());
    let Poll::Ready(done) = poll_once(settled.as_mut(), &Arc::new(Wakes::default())) else {
        panic!("every receipt has settled");
    };
    assert_eq!(
        (
            done.delivered,
            done.unconfirmed,
            done.pending,
            done.not_sent
        ),
        (1, 1, 0, 1)
    );
}
