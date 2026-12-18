//! The conversion rules, natively.

use kouneli_core::{AnnounceDataError, Delivery, GroupError, Priority, SendError};

use super::{Extra, announce, delivery, group, number, priority, send, whole};

#[test]
fn send_errors_are_named_as_the_vectors_name_them() {
    let cases = [
        (
            SendError::PayloadTooLarge { max: 383 },
            "payload_too_large",
            Extra::Max(383),
        ),
        (SendError::NoPath, "no_path", Extra::None),
        (
            SendError::QueueFull {
                class: Priority::Bulk,
            },
            "queue_full",
            Extra::Class(Priority::Bulk),
        ),
        (SendError::RateLimited, "rate_limited", Extra::None),
        (SendError::NotPermitted, "not_permitted", Extra::None),
        (SendError::Closed, "closed", Extra::None),
        (SendError::Unsupported, "unsupported", Extra::None),
        (SendError::UnknownGroup, "unknown_group", Extra::None),
        (SendError::HoldFull, "hold_full", Extra::None),
    ];
    for (error, kind, extra) in cases {
        assert_eq!(send(&error), (kind, extra), "{error:?}");
    }
}

#[test]
fn group_and_announce_errors_are_named_as_the_vectors_name_them() {
    assert_eq!(group(&GroupError::Empty), ("empty", Extra::None));
    assert_eq!(
        group(&GroupError::TooManyMembers { max: 64 }),
        ("too_many_members", Extra::Max(64))
    );
    assert_eq!(
        group(&GroupError::TooManyGroups { max: 32 }),
        ("too_many_groups", Extra::Max(32))
    );
    assert_eq!(group(&GroupError::Closed), ("closed", Extra::None));
    let cases = [
        (
            AnnounceDataError::TooLarge { max: 128 },
            "too_large",
            Extra::Max(128),
        ),
        (AnnounceDataError::Reserved, "reserved", Extra::None),
        (
            AnnounceDataError::ReservedAspect,
            "reserved_aspect",
            Extra::None,
        ),
        (
            AnnounceDataError::TooManyAspects,
            "too_many_aspects",
            Extra::None,
        ),
        (
            AnnounceDataError::TooManyStreams,
            "too_many_streams",
            Extra::None,
        ),
        (AnnounceDataError::Closed, "closed", Extra::None),
        (AnnounceDataError::Unsupported, "unsupported", Extra::None),
    ];
    for (error, kind, extra) in cases {
        assert_eq!(announce(&error), (kind, extra), "{error:?}");
    }
}

#[test]
fn classes_and_states_go_by_their_names() {
    for class in Priority::ALL {
        assert_eq!(priority(class.name()), Some(class));
    }
    assert_eq!(priority("Bulk"), None);
    assert_eq!(priority(""), None);
    assert_eq!(delivery(Delivery::Pending), "pending");
    assert_eq!(delivery(Delivery::Delivered), "delivered");
    assert_eq!(delivery(Delivery::Unconfirmed), "unconfirmed");
}

#[test]
fn only_safe_whole_numbers_are_taken() {
    assert_eq!(whole(0.0), Some(0));
    assert_eq!(whole(604_800_000.0), Some(604_800_000));
    assert_eq!(whole(9_007_199_254_740_991.0), Some(9_007_199_254_740_991));
    for refused in [-1.0, 0.5, f64::NAN, f64::INFINITY, 9_007_199_254_740_992.0] {
        assert_eq!(whole(refused), None, "{refused}");
    }
    assert!((number(1_000) - 1_000.0).abs() < f64::EPSILON);
}
