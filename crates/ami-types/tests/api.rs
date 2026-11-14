//! Priority classes (spec §11), send errors and receipts (spec §12), and link
//! quality reports (spec §11, decision register D14).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use ami_types::{ALL_LOST_PPM, GroupReceipt, LinkQuality, Priority, SendError, SendReceipt};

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
    ];
    for error in &errors {
        assert!(!error.to_string().is_empty(), "{error:?}");
    }
    assert!(errors[0].to_string().contains("383"));
    assert!(errors[2].to_string().contains("bulk"));
}

#[test]
fn send_error_is_a_std_error() {
    fn takes_error(_: &dyn std::error::Error) {}
    takes_error(&SendError::Unsupported);
}

#[test]
fn receipts_record_acceptance() {
    assert_eq!(SendReceipt::accepted(), SendReceipt::accepted());
    assert_eq!(GroupReceipt::accepted(4).members, 4);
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
    // Kizuna's inbound queue relies on min() being the highest class.
    assert_eq!(Priority::ALL.iter().min(), Some(&Priority::Control));
    assert_eq!(Priority::ALL.iter().max(), Some(&Priority::Bulk));
}

#[test]
fn interface_ids_keep_their_number() {
    let id = ami_types::InterfaceId::new(7);
    assert_eq!(id.get(), 7);
    assert_eq!(id.to_string(), "if7");
    assert!(ami_types::InterfaceId::new(1) < id);
}
