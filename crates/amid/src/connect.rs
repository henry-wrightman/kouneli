//! Listening and dialling (decision register D12, D28, D34): tasks on the
//! caller's runtime that hand the node each connection, and stop with it.

use std::future::{Future, poll_fn};
use std::io;
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::Poll;
use std::time::Duration;

use ami_iface::{Interface, TcpAcceptor, TcpConfig, connect_tcp, listen_tcp};
use tokio::sync::mpsc::WeakSender;
use tokio::time::{Instant, sleep};

use crate::Node;
use crate::node::Shared;

/// The wait after an accept error (D28).
const ACCEPT_RETRY: Duration = Duration::from_secs(1);
/// The first wait before dialling again; it doubles up to [`REDIAL_MAX`].
const REDIAL_MIN: Duration = Duration::from_secs(1);
/// The longest wait before dialling again.
const REDIAL_MAX: Duration = Duration::from_secs(60);
/// A connection up this long resets the wait to [`REDIAL_MIN`].
const STABLE: Duration = Duration::from_secs(60);
/// How often a dialled connection is checked for having closed.
const CHECK: Duration = Duration::from_millis(250);

/// What a listening or dialling task holds: never the node itself, so
/// dropping the node still stops it.
struct Tasks {
    shared: Arc<Shared>,
    adding: WeakSender<Interface>,
}

impl Tasks {
    /// Hands `interface` to the node. False once the node has gone. When
    /// too many interfaces are waiting to be added, this one is closed and
    /// counted, and the task carries on.
    fn add(&self, interface: Interface) -> bool {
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
    async fn unless_stopped<F: Future>(&self, future: F) -> Option<F::Output> {
        let mut stopping = pin!(self.shared.stopping.notified());
        stopping.as_mut().enable();
        if self.shared.is_stopped() {
            return None;
        }
        let mut future = pin!(future);
        poll_fn(|cx| {
            if stopping.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            future.as_mut().poll(cx).map(Some)
        })
        .await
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
        let acceptor = listen_tcp(addr, config).await?;
        let bound = acceptor.local_addr()?;
        shared.listening_on(bound);
        tokio::spawn(async move {
            let tasks = Tasks { shared, adding };
            accept(acceptor, &tasks).await;
            tasks.shared.not_listening_on(bound);
        });
        Ok(bound)
    }

    /// Dials `addr`, and dials again whenever the connection closes or
    /// can't be made, waiting longer each time up to a minute.
    pub fn dial(&self, addr: SocketAddr, config: TcpConfig) {
        let (shared, adding) = self.parts();
        tokio::spawn(redial(addr, config, Tasks { shared, adding }));
    }
}

async fn accept(acceptor: TcpAcceptor, tasks: &Tasks) {
    loop {
        let id = tasks.shared.next_id();
        match tasks.unless_stopped(acceptor.accept(id)).await {
            None => return,
            Some(Ok(interface)) => {
                if !tasks.add(interface) {
                    return;
                }
            }
            // One connection's failure: accept the next at once.
            Some(Err(error)) if one_connection(error.kind()) => {}
            Some(Err(_)) => {
                if tasks.unless_stopped(sleep(ACCEPT_RETRY)).await.is_none() {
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
        match tasks.unless_stopped(connect_tcp(id, addr, config)).await {
            None => return,
            Some(Ok(interface)) => {
                let since = Instant::now();
                if !tasks.add(interface) || !held(&tasks, id).await {
                    return;
                }
                if since.elapsed() >= STABLE {
                    wait = REDIAL_MIN;
                }
            }
            Some(Err(_)) => {}
        }
        if tasks.unless_stopped(sleep(wait)).await.is_none() {
            return;
        }
        wait = wait.saturating_mul(2).min(REDIAL_MAX);
    }
}

/// Waits while interface `id` is live. False if the node stopped meanwhile.
async fn held(tasks: &Tasks, id: ami_iface::InterfaceId) -> bool {
    while tasks.shared.is_live(id) {
        if tasks.unless_stopped(sleep(CHECK)).await.is_none() {
            return false;
        }
    }
    true
}

/// Whether an accept error concerns only the connection being accepted,
/// such as a client that reset before it was accepted.
fn one_connection(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use ami_iface::{InterfaceId, open_udp};
    use tokio::sync::mpsc;

    use super::Tasks;
    use crate::node::Shared;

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
