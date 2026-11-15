//! Listening and dialling (decision register D12, D28, D34): tasks on the
//! caller's runtime that hand the node each connection, and stop with it.

use std::future::{Future, poll_fn};
use std::io;
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::Arc;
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
    /// Hands `interface` to the node. False once the node has gone.
    fn add(&self, interface: Interface) -> bool {
        self.adding
            .upgrade()
            .is_some_and(|adding| self.shared.add(&adding, interface).is_ok())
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
        let acceptor = listen_tcp(addr, config).await?;
        let bound = acceptor.local_addr()?;
        let (shared, adding) = self.parts();
        shared.listening_on(bound);
        tokio::spawn(accept(acceptor, Tasks { shared, adding }));
        Ok(bound)
    }

    /// Dials `addr`, and dials again whenever the connection closes or
    /// can't be made, waiting longer each time up to a minute.
    pub fn dial(&self, addr: SocketAddr, config: TcpConfig) {
        let (shared, adding) = self.parts();
        tokio::spawn(redial(addr, config, Tasks { shared, adding }));
    }
}

async fn accept(acceptor: TcpAcceptor, tasks: Tasks) {
    loop {
        let id = tasks.shared.next_id();
        match tasks.unless_stopped(acceptor.accept(id)).await {
            None => return,
            Some(Ok(interface)) => {
                if !tasks.add(interface) {
                    return;
                }
            }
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
