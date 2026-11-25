//! Reads from a radio device's port, which must time out when nothing
//! arrives (as `serial::open_port`'s and `kiss::connect_tnc`'s do), and
//! telling a port that has hung up from one that is only quiet (D57). The
//! RNode and KISS drivers share it.

use core::time::Duration;
use std::io::{self, ErrorKind, Read};
use std::time::Instant;

/// A read that returns nothing sooner than this didn't wait.
const QUICK_READ: Duration = Duration::from_millis(5);

/// Quick, empty reads in a row that mean the port has hung up, such as a
/// USB device unplugged, whose reads return nothing at once, or a TCP
/// connection closed.
const HANGUP_READS: u32 = 50;

/// A read error that only means nothing arrived in time.
pub(crate) const fn retried(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
    )
}

/// Counts quick, empty reads to notice a port that has hung up.
#[derive(Debug, Default)]
pub(crate) struct HangupWatch {
    quick_reads: u32,
}

impl HangupWatch {
    /// One timed read into `buf`. Returns `None` once the port has hung up.
    pub(crate) fn read<P: Read>(
        &mut self,
        port: &mut P,
        buf: &mut [u8],
    ) -> io::Result<Option<usize>> {
        let asked = Instant::now();
        let len = match port.read(buf) {
            Ok(len) => len,
            Err(error) if retried(error.kind()) => 0,
            Err(error) => return Err(error),
        };
        if len == 0 && asked.elapsed() < QUICK_READ {
            self.quick_reads = self.quick_reads.saturating_add(1);
        } else {
            self.quick_reads = 0;
        }
        Ok((self.quick_reads < HANGUP_READS).then_some(len))
    }
}
