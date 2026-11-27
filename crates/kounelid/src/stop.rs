//! Stopping `kounelid run` (spec §7, D111). The first SIGINT or SIGTERM
//! stops the daemon cleanly, so each radio that has transmitted since the
//! station last identified can identify it before the process ends. That
//! waits out the last frame on air, minutes on the slowest settings, so a
//! second signal ends the process at once.
//!
//! The signals are blocked on every thread and taken on one thread of
//! their own, so no handler runs inside another thread's code.

use std::io::{self, Write};
use std::process;
use std::thread;

use nix::sys::signal::{SigSet, Signal};
use tokio::sync::oneshot;

/// Blocks SIGINT and SIGTERM on this thread, and so on every thread it
/// starts afterwards, then takes them on a thread of its own. Call it before
/// any other thread starts, such as the runtime's, or a thread started
/// earlier would still die of them. The receiver completes with the first;
/// a second ends the process with 128 plus its number, as the shell reports
/// a process a signal ended.
///
/// # Errors
///
/// The error blocking the signals or starting the thread. The signals are
/// unblocked again, but `kounelid` doesn't run without a clean stop.
pub fn on_signal() -> io::Result<oneshot::Receiver<Signal>> {
    let mut signals = SigSet::empty();
    signals.add(Signal::SIGINT);
    signals.add(Signal::SIGTERM);
    signals.thread_block().map_err(io::Error::from)?;
    let (first, stop) = oneshot::channel();
    let watching = thread::Builder::new()
        .name("kounelid-signals".into())
        .spawn(move || watch(signals, first));
    if let Err(error) = watching {
        let _ = signals.thread_unblock();
        return Err(error);
    }
    Ok(stop)
}

/// Takes the first signal to `first`, and ends the process on the second.
fn watch(signals: SigSet, first: oneshot::Sender<Signal>) {
    let Ok(signal) = signals.wait() else {
        // Kept, so the daemon isn't stopped.
        let _first = first;
        restore(signals);
    };
    let _ = first.send(signal);
    let Ok(signal) = signals.wait() else {
        restore(signals);
    };
    let _ = writeln!(io::stderr(), "kounelid: {signal} again: stopping at once");
    process::exit(at_once(signal));
}

/// The exit code for a process `signal` ended: 128 plus its number, which
/// for the two taken here is the same on Linux and macOS.
const fn at_once(signal: Signal) -> i32 {
    match signal {
        Signal::SIGINT => 130,
        _ => 143,
    }
}

/// If the signals can't be waited for, lets them end the process as they
/// would have: unblocked on this thread, which lives on so the kernel has
/// one to deliver them to.
fn restore(signals: SigSet) -> ! {
    let _ = signals.thread_unblock();
    loop {
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use nix::sys::signal::Signal;

    #[test]
    fn a_second_signal_exits_as_the_shell_reports_a_signal() {
        assert_eq!(super::at_once(Signal::SIGINT), 130);
        assert_eq!(super::at_once(Signal::SIGTERM), 143);
    }
}
