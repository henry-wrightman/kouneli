//! A node on a thread of its own (ADR 0006), for callers with no Tokio
//! runtime, such as the Android bindings. The thread runs a current-thread
//! runtime with the node's driver and its listening and dialling tasks until
//! the node stops. The section 12 API needs no runtime (ADR 0003 rule 5), so
//! the caller polls it on its own executor.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use kouneli_core::{Aspect, Destination, InboundConfig};
use kouneli_iface::{BluetoothConfig, BluetoothLink, BluetoothLinks, TcpConfig, open_udp};
use kouneli_node::IdentityKeys;
use tokio::runtime::{Builder, Handle};

use crate::emission::EmissionStore;
use crate::{NetworkHandle, Node, NodeOptions, NodeWatch};

/// The node's thread's name, as debuggers and crash reports show it.
const THREAD_NAME: &str = "kouneli-node";

/// A running node on a thread of its own. Dropping it shuts the node down
/// and waits for the thread to end, which closes every interface.
#[derive(Debug)]
pub struct NodeThread {
    node: Arc<Node>,
    runtime: Handle,
    thread: Option<JoinHandle<()>>,
    bluetooth: BluetoothLinks,
}

impl NodeThread {
    /// Starts a node as [`Node::start_with`] does, on a new thread that
    /// runs until the node stops.
    ///
    /// # Errors
    ///
    /// If the runtime or the thread can't be made, or with
    /// [`io::ErrorKind::InvalidInput`] if the routing settings are out of
    /// range.
    pub fn start(
        keys: IdentityKeys,
        inbound: InboundConfig,
        options: NodeOptions,
        store: EmissionStore,
    ) -> io::Result<Self> {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let node = {
            let _entered = runtime.enter();
            Node::start_with(keys, inbound, options, store)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?
        };
        let node = Arc::new(node);
        let handle = runtime.handle().clone();
        let shared = node.parts().0;
        let thread = thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .spawn(move || {
                runtime.block_on(shared.unless_stopped(std::future::pending::<()>()));
            })?;
        Ok(Self {
            node,
            runtime: handle,
            thread: Some(thread),
            bluetooth: BluetoothLinks::new(BluetoothConfig::default()),
        })
    }

    /// The section 12 API.
    #[must_use]
    pub fn network(&self) -> NetworkHandle {
        self.node.network()
    }

    /// The node's destination for `aspect`, as [`Node::register`].
    pub fn register(&self, aspect: &Aspect) -> Destination {
        self.node.register(aspect)
    }

    /// Listens on `addr`, as [`Node::listen`], on the node's thread.
    ///
    /// # Errors
    ///
    /// Whatever binding returns, or [`io::ErrorKind::NotConnected`] once the
    /// node has stopped.
    pub async fn listen(&self, addr: SocketAddr, config: TcpConfig) -> io::Result<SocketAddr> {
        let node = Arc::clone(&self.node);
        let listening = self
            .runtime
            .spawn(async move { node.listen(addr, config).await });
        listening
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::NotConnected.into()))
    }

    /// Opens a UDP interface bound to `bind` that sends to `broadcast`, as
    /// `kouneli_iface::open_udp`, and hands it to the node, on the node's thread.
    ///
    /// # Errors
    ///
    /// Whatever binding returns, or [`io::ErrorKind::NotConnected`] once the
    /// node has stopped or too many interfaces are waiting to be added.
    pub async fn open_udp(&self, bind: SocketAddr, broadcast: SocketAddr) -> io::Result<()> {
        let node = Arc::clone(&self.node);
        let opening = self.runtime.spawn(async move {
            if node.is_stopped() {
                return Err(io::ErrorKind::NotConnected.into());
            }
            let interface = open_udp(node.interface_id(), bind, broadcast).await?;
            node.add_interface(interface)
                .map_err(|_| io::Error::from(io::ErrorKind::NotConnected))
        });
        opening
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::NotConnected.into()))
    }

    /// Opens a Bluetooth LE link for one new connection and hands its
    /// interface to the node (ADR 0007). The caller moves the link's chunks
    /// over GATT with `push` and `pull`, which need no runtime.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::NotConnected`] once the node has stopped or too many
    /// interfaces are waiting to be added, and [`io::ErrorKind::Other`] when
    /// the most Bluetooth links are already open.
    pub fn open_bluetooth(&self) -> io::Result<BluetoothLink> {
        if self.node.is_stopped() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let opened = {
            let _entered = self.runtime.enter();
            self.bluetooth.open(self.node.interface_id())
        };
        let (interface, link) =
            opened.ok_or_else(|| io::Error::other("the most Bluetooth links are open"))?;
        self.node
            .add_interface(interface)
            .map_err(|_| io::Error::from(io::ErrorKind::NotConnected))?;
        Ok(link)
    }

    /// Dials `addr` and keeps dialling, as [`Node::dial`], on the node's
    /// thread.
    pub fn dial(&self, addr: SocketAddr, config: TcpConfig) {
        let _entered = self.runtime.enter();
        self.node.dial(addr, config);
    }

    /// Whether the node knows a path to `to`.
    #[must_use]
    pub fn knows_path(&self, to: &Destination) -> bool {
        self.node.knows_path(to)
    }

    /// Interfaces open.
    #[must_use]
    pub fn interfaces(&self) -> usize {
        self.node.interfaces()
    }

    /// Frames sent and received so far, as [`Node::traffic`].
    #[must_use]
    pub fn traffic(&self) -> (u64, u64) {
        self.node.traffic()
    }

    /// Links open or opening.
    #[must_use]
    pub fn links(&self) -> usize {
        self.node.inspect(|engine| engine.links())
    }

    /// Sent messages whose delivery proofs have arrived.
    #[must_use]
    pub fn deliveries_proven(&self) -> u64 {
        self.node.inspect(|engine| engine.deliveries_proven())
    }

    /// Whether the node has no frame waiting to be sent and no link waiting
    /// on an acknowledgement or a retry.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.node
            .inspect(|engine| engine.queued() == 0 && !engine.links_busy())
    }

    /// Whether the node offers Kouneli mode ([`NodeOptions::kouneli_mode`]).
    #[must_use]
    pub fn offers_kouneli_mode(&self) -> bool {
        self.node
            .inspect(|engine| !engine.kouneli_mode().is_empty())
    }

    /// Whether the node relays and forwards for others.
    #[must_use]
    pub fn is_transport(&self) -> bool {
        self.node.is_transport()
    }

    /// Starts or stops relaying, as [`Node::set_transport`].
    pub fn set_transport(&self, on: bool) {
        self.node.set_transport(on);
    }

    /// Whether the node has stopped.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.node.is_stopped()
    }

    /// Stops the node, as [`Node::shutdown`]; its thread then ends.
    pub fn shutdown(&self) {
        self.node.shutdown();
    }

    /// A view of the node that doesn't keep it running.
    #[must_use]
    pub fn watch(&self) -> NodeWatch {
        self.node.watch()
    }
}

impl Drop for NodeThread {
    fn drop(&mut self) {
        self.node.shutdown();
        let Some(thread) = self.thread.take() else {
            return;
        };
        // Joining from the node's own thread would wait forever.
        if thread.thread().id() != thread::current().id() {
            let _ = thread.join();
        }
    }
}
