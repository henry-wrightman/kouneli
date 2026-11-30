//! Listening and dialling (decision register D12, D28, D34): tasks on the
//! caller's runtime that hand the node each connection, and stop with it.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use kouneli_iface::{Interface, InterfaceId, TcpConfig, connect_tcp, listen_tcp};
use tokio::sync::mpsc::WeakSender;
use tokio::time::{Instant, sleep};

use crate::Node;
use crate::node::Shared;

/// The wait after an accept error (D28).
const ACCEPT_RETRY: Duration = Duration::from_secs(1);
/// The first wait before dialling again; it doubles up to [`REDIAL_MAX`].
pub(crate) const REDIAL_MIN: Duration = Duration::from_secs(1);
/// The longest wait before dialling again.
const REDIAL_MAX: Duration = Duration::from_secs(60);
/// A connection up this long resets the wait to [`REDIAL_MIN`].
const STABLE: Duration = Duration::from_secs(60);
/// How often a dialled connection is checked for having closed.
const CHECK: Duration = Duration::from_millis(250);

/// What a listening or dialling task holds: never the node itself, so
/// dropping the node still stops it.
pub(crate) struct Tasks {
    pub(crate) shared: Arc<Shared>,
    pub(crate) adding: WeakSender<Interface>,
}

impl Tasks {
    /// Hands `interface` to the node. False once the node has gone. When
    /// too many interfaces are waiting to be added, this one is closed and
    /// counted, and the task carries on.
    pub(crate) fn add(&self, interface: Interface) -> bool {
        let Some(adding) = self.adding.upgrade() else {
            return false;
        };
        if self.shared.add(&adding, interface).is_ok() {
            return true;
        }
        if self.shared.is_stopped() || adding.is_closed() {
            return false;
        }
        self.shared
            .interfaces_refused
            .fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Runs `future` unless the node stops first.
    pub(crate) async fn unless_stopped<F: Future>(&self, future: F) -> Option<F::Output> {
        self.shared.unless_stopped(future).await
    }
}

impl Node {
    /// Listens on `addr`, and only there (D12), handing the node each
    /// connection accepted within `config`'s limits. Returns the address
    /// bound, which tells the port when `addr` asked for any.
    ///
    /// # Errors
    ///
    /// Whatever binding returns.
    pub async fn listen(&self, addr: SocketAddr, config: TcpConfig) -> io::Result<SocketAddr> {
        let (shared, adding) = self.parts();
        if shared.is_stopped() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let acceptor = Arc::new(listen_tcp(addr, config).await?);
        let bound = acceptor.local_addr()?;
        shared.listening_on(bound);
        let accept = move |id| {
            let acceptor = Arc::clone(&acceptor);
            async move { acceptor.accept(id).await }
        };
        tokio::spawn(async move {
            let tasks = Tasks { shared, adding };
            accept_each(accept, &tasks).await;
            tasks.shared.not_listening_on(bound);
        });
        Ok(bound)
    }

    /// Hands the node each interface `accept` gives, given each one's ID,
    /// until the node stops: the loop [`Node::listen`] runs, for a listener
    /// outside this crate, such as `kounelid`'s browser gateway (ADR 0014).
    /// After an accept error it waits as `listen` does, then accepts again.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime, as Tokio does.
    pub fn accept_from<A, F>(&self, accept: A)
    where
        A: FnMut(InterfaceId) -> F + Send + 'static,
        F: Future<Output = io::Result<Interface>> + Send,
    {
        let (shared, adding) = self.parts();
        tokio::spawn(async move { accept_each(accept, &Tasks { shared, adding }).await });
    }

    /// Dials `addr`, and dials again whenever the connection closes or
    /// can't be made, waiting longer each time up to a minute.
    pub fn dial(&self, addr: SocketAddr, config: TcpConfig) {
        let (shared, adding) = self.parts();
        tokio::spawn(redial(addr, config, Tasks { shared, adding }));
    }
}

/// Hands the node what `accept` gives until the node stops (D28).
async fn accept_each<A, F>(mut accept: A, tasks: &Tasks)
where
    A: FnMut(InterfaceId) -> F,
    F: Future<Output = io::Result<Interface>>,
{
    loop {
        let id = tasks.shared.next_id();
        match tasks.unless_stopped(accept(id)).await {
            None => return,
            Some(Ok(interface)) => {
                if !tasks.add(interface) {
                    return;
                }
            }
            Some(Err(error)) => {
                let wait = accept_retry(error.kind());
                if tasks.unless_stopped(sleep(wait)).await.is_none() {
                    return;
                }
            }
        }
    }
}

async fn redial(addr: SocketAddr, config: TcpConfig, tasks: Tasks) {
    let mut wait = REDIAL_MIN;
    loop {
        let id = tasks.shared.next_id();
        match tasks
            .unless_stopped(connect_tcp(id, addr, config.clone()))
            .await
        {
            None => return,
            Some(Ok(interface)) => {
                let since = Instant::now();
                if !tasks.add(interface) {
                    return;
                }
                if !held(&tasks, id).await {
                    return;
                }
                wait = after_close(wait, since.elapsed());
            }
            Some(Err(_)) => {}
        }
        if tasks.unless_stopped(sleep(wait)).await.is_none() {
            return;
        }
        wait = backoff(wait);
    }
}

/// Waits while interface `id` is live. False if the node stopped meanwhile.
pub(crate) async fn held(tasks: &Tasks, id: InterfaceId) -> bool {
    while tasks.shared.is_live(id) {
        if tasks.unless_stopped(sleep(CHECK)).await.is_none() {
            return false;
        }
    }
    true
}

/// How long to wait after an accept error: not at all when it concerns only
/// the connection being accepted, such as a client that reset first, and a
/// second otherwise, such as when file descriptors run out (D28).
fn accept_retry(kind: io::ErrorKind) -> Duration {
    match kind {
        io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset => Duration::ZERO,
        _ => ACCEPT_RETRY,
    }
}

/// The wait before dialling again after a connection that was up for
/// `held_for` closed: back to the shortest if it had held steady.
pub(crate) fn after_close(wait: Duration, held_for: Duration) -> Duration {
    if held_for >= STABLE { REDIAL_MIN } else { wait }
}

/// The next wait after an attempt that didn't hold: double, up to a minute.
pub(crate) fn backoff(wait: Duration) -> Duration {
    wait.saturating_mul(2).min(REDIAL_MAX)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use kouneli_iface::{InterfaceId, open_udp};
    use tokio::sync::mpsc;

    use super::Tasks;
    use crate::node::Shared;

    #[test]
    fn waits_between_attempts() {
        use std::io::ErrorKind;
        use std::time::Duration;

        use super::{
            ACCEPT_RETRY, REDIAL_MAX, REDIAL_MIN, STABLE, accept_retry, after_close, backoff,
        };

        assert_eq!(accept_retry(ErrorKind::ConnectionAborted), Duration::ZERO);
        assert_eq!(accept_retry(ErrorKind::ConnectionReset), Duration::ZERO);
        assert_eq!(accept_retry(ErrorKind::OutOfMemory), ACCEPT_RETRY);
        assert_eq!(accept_retry(ErrorKind::Other), ACCEPT_RETRY);
        let long = Duration::from_secs(32);
        assert_eq!(after_close(long, STABLE), REDIAL_MIN);
        assert_eq!(after_close(long, STABLE - Duration::from_millis(1)), long);
        assert_eq!(backoff(REDIAL_MIN), REDIAL_MIN * 2);
        assert_eq!(backoff(Duration::from_secs(40)), REDIAL_MAX);
        assert_eq!(backoff(Duration::MAX), REDIAL_MAX);
    }

    #[test]
    fn a_full_queue_closes_one_interface_but_a_gone_node_ends_the_task() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let any = "127.0.0.1:0".parse().unwrap();
            let udp = |id| open_udp(InterfaceId::new(id), any, any);
            let shared = Arc::new(Shared::default());
            let (adding, mut added) = mpsc::channel(1);
            let tasks = Tasks {
                shared: Arc::clone(&shared),
                adding: adding.downgrade(),
            };
            assert!(tasks.add(udp(1).await.unwrap()));
            assert!(tasks.add(udp(2).await.unwrap()), "full: carry on");
            assert_eq!(shared.interfaces_refused.load(Ordering::Relaxed), 1);
            assert!(!shared.is_live(InterfaceId::new(2)));
            assert!(added.recv().await.is_some());
            added.close();
            assert!(!tasks.add(udp(3).await.unwrap()), "gone: stop");
            drop(adding);
            assert!(!tasks.add(udp(4).await.unwrap()));
        });
    }
}
