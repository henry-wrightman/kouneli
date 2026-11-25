//! What the binding tests share: a few lines of executor, as Kotlin's
//! coroutines poll futures, fresh data directories, and a started node.

use std::fs;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use kouneli_ffi::{KouneliNode, KouneliOptions, KouneliPriority, KouneliReceipt, KouneliSendError};

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Polls `future` to its end on this thread, as Kotlin's coroutines poll it.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        thread::park_timeout(Duration::from_millis(50));
    }
}

/// A fresh directory with `mode`, removed when dropped.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new(mode: u32) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "kouneli-ffi-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The options a node starts with unless a test says otherwise.
pub const DEFAULTS: KouneliOptions = KouneliOptions {
    transport: false,
    prove_deliveries: true,
    proof_wait_ms: 10_000,
    inbound_capacity: None,
    open_links: true,
    kouneli_mode: false,
};

/// A node with its data in `dir`.
pub fn start(dir: &Dir) -> Arc<KouneliNode> {
    KouneliNode::start(dir.path(), DEFAULTS).unwrap()
}

/// Sends `payload` once `to` has a path, for at most ten seconds.
pub fn send_when_reachable(from: &KouneliNode, to: &[u8], payload: &[u8]) -> Arc<KouneliReceipt> {
    let network = from.network();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        let sending = network.send(to.to_vec(), KouneliPriority::Payment, payload.to_vec());
        match block_on(sending) {
            Err(KouneliSendError::NoPath) => thread::sleep(Duration::from_millis(10)),
            result => return result.unwrap(),
        }
    }
    panic!("no path within ten seconds");
}
