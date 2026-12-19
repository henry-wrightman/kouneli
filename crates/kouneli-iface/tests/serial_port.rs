//! A serial port at the baud rate its configuration gives (ADR 0015
//! decision 2), opened on a pseudo-terminal. The RNode's port is this one at
//! 115,200 baud; its own tests are in `rnode_port.rs`.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]
#![cfg(all(feature = "serial", unix))]

use std::fmt::Debug;
use std::io::ErrorKind;

use kouneli_iface::serial::{BAUD_RATES, open_port_at};
use nix::pty::openpty;
use nix::sys::termios::{BaudRate, cfgetispeed, cfgetospeed, tcgetattr};
use nix::unistd::ttyname;

#[test]
fn a_port_opens_at_each_baud_rate_it_takes() {
    for (baud, speed) in [
        (1_200, BaudRate::B1200),
        (9_600, BaudRate::B9600),
        (38_400, BaudRate::B38400),
        (115_200, BaudRate::B115200),
    ] {
        assert!(BAUD_RATES.contains(&baud));
        let pair = openpty(None, None).unwrap();
        let path = ttyname(&pair.slave).unwrap();
        let port = open_port_at(&path, baud).unwrap();
        let settings = tcgetattr(&port).unwrap();
        assert_speed(cfgetospeed(&settings), speed, baud);
        assert_speed(cfgetispeed(&settings), speed, baud);
    }
}

/// nix reads a speed back as a `BaudRate` on Linux and as a number on macOS.
fn assert_speed<T: From<BaudRate> + PartialEq + Debug>(read: T, set: BaudRate, baud: u32) {
    assert_eq!(read, T::from(set), "{baud}");
}

#[test]
fn a_baud_rate_the_port_cant_take_is_refused_before_it_opens() {
    let pair = openpty(None, None).unwrap();
    let path = ttyname(&pair.slave).unwrap();
    for baud in [0, 1_000, 12_345, 4_000_000] {
        assert!(!BAUD_RATES.contains(&baud));
        let refused = open_port_at(&path, baud).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::InvalidInput, "{baud}");
    }
    let missing = std::path::Path::new("/dev/kouneli-no-such-port");
    assert_eq!(
        open_port_at(missing, 12_345).unwrap_err().kind(),
        ErrorKind::InvalidInput,
        "checked before the path"
    );
}
