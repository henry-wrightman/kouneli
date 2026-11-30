//! The interface's queues and access codes.

use kouneli_types::InterfaceId;

use super::{Interface, QUEUE_LEN};

#[test]
fn without_a_code_a_frame_with_the_flag_is_dropped_and_counted() {
    let (mut interface, uplink, _outgoing) =
        Interface::new(InterfaceId::new(1), InterfaceKind::Bluetooth, None);
    assert!(uplink.deliver(vec![0x81; 20]));
    assert_eq!(interface.try_recv(), None);
    assert_eq!(interface.stats().refused_access, 1);
    assert!(uplink.deliver(vec![0x01; 20]));
    assert_eq!(interface.try_recv(), Some(vec![0x01; 20]));
    assert!(uplink.deliver(Vec::new()), "an empty frame is passed on");
    assert_eq!(interface.stats().refused_access, 1);
}
use crate::{IfaceError, InterfaceKind};

#[test]
fn res_1_has_room_until_the_outbound_queue_is_full() {
    let (interface, _uplink, _outgoing) =
        Interface::new(InterfaceId::new(1), InterfaceKind::Tcp, None);
    for _ in 0..QUEUE_LEN {
        assert!(interface.has_room());
        interface.send(vec![0; 20]).unwrap();
    }
    assert!(!interface.has_room());
    assert_eq!(interface.send(vec![0; 20]), Err(IfaceError::QueueFull));
}
