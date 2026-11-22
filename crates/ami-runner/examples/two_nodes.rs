//! Two nodes in one process, talking over TCP on the loopback address: the
//! steps `docs/using-ami.md` walks through. Run it with
//!
//! ```text
//! cargo run -p ami-runner --example two_nodes
//! ```
//!
//! `cargo test -p ami-runner` runs it too, so it keeps up with the API.
//!
//! Alice listens and Bob dials. Bob knows Alice's destination before he has
//! a path to it, as an application that learned it out of band would. He
//! sends once with a hold, which waits for Alice's announce instead of
//! failing with `NoPath`, then once more without, and waits for each
//! delivery proof.

use std::error::Error;
use std::fmt::Debug;
use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ami_core::{
    Aspect, Delivery, Destination, InboundConfig, Network, Priority, SendOptions, SendReceipt,
};
use ami_iface::TcpConfig;
use ami_runner::emission::EmissionStore;
use ami_runner::{Node, NodeOptions, keys};
use bytes::Bytes;
use tokio::time::timeout;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// How long the example waits for each message and each proof.
const WAIT: Duration = Duration::from_secs(20);

fn main() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(run())
}

async fn run() -> Result<()> {
    // Declared first, so they are dropped last.
    let (alice_dir, bob_dir) = (DataDir::new("alice")?, DataDir::new("bob")?);
    let alice = start(alice_dir.path())?;
    let bob = start(bob_dir.path())?;

    let at = alice
        .listen("127.0.0.1:0".parse()?, TcpConfig::default())
        .await?;
    bob.dial(at, TcpConfig::default());

    // Subscribing starts Alice accepting and announcing the aspect;
    // `register` gives the destination she would share with Bob.
    let chat = Aspect::new("example.chat")?;
    let inbox = alice.network().subscribe(&chat);
    let alice_chat = alice.register(&chat);

    let network = bob.network();
    let hold = SendOptions::new().hold(Duration::from_secs(60));
    let first = network
        .send_with(
            &alice_chat,
            Priority::Sync,
            Bytes::from_static(b"hello"),
            &hold,
        )
        .await?;
    receive(&inbox, b"hello").await?;
    confirm(&first).await?;

    let second = send(&network, &alice_chat, b"again").await?;
    receive(&inbox, b"again").await?;
    confirm(&second).await?;
    println!("Bob's two messages reached Alice, and both were proven");
    bob.shutdown();
    alice.shutdown();
    Ok(())
}

/// Starts a node whose identity and announce times live in `dir`.
fn start(dir: &Path) -> Result<Node> {
    let identity = keys::load_or_create(dir).map_err(debug)?;
    let store = EmissionStore::open(dir).map_err(debug)?;
    let node = Node::start_with(
        identity,
        InboundConfig::default(),
        NodeOptions::default(),
        store,
    )
    .map_err(debug)?;
    Ok(node)
}

/// The startup errors implement `Debug` but not `Error`, so they are
/// reported by their `Debug` form.
fn debug(error: impl Debug) -> Box<dyn Error> {
    format!("{error:?}").into()
}

/// A plain send, which needs a path now.
async fn send(
    network: &impl Network,
    to: &Destination,
    text: &'static [u8],
) -> Result<SendReceipt> {
    let receipt = network
        .send(to, Priority::Sync, Bytes::from_static(text))
        .await?;
    Ok(receipt)
}

async fn receive(inbox: &ami_core::Inbound, text: &[u8]) -> Result<()> {
    let message = timeout(WAIT, inbox.recv())
        .await?
        .ok_or("Alice's stream ended")?;
    if message.payload != text {
        return Err(format!("Alice got {:?}", message.payload).into());
    }
    println!("Alice got {:?}", message.payload);
    Ok(())
}

async fn confirm(receipt: &SendReceipt) -> Result<()> {
    match timeout(WAIT, receipt.delivered()).await? {
        Delivery::Delivered => Ok(()),
        other => Err(format!("the receipt ended {other:?}").into()),
    }
}

/// A fresh data directory only this user can use, as `keys` requires,
/// removed when dropped.
struct DataDir(PathBuf);

impl DataDir {
    fn new(name: &str) -> Result<Self> {
        let path = std::env::temp_dir().join(format!("ami-example-{}-{name}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for DataDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_example_runs() {
        super::main().unwrap();
    }
}
