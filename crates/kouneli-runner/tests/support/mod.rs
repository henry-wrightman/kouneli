//! A node for tests, with its own private directory for its emission-time
//! file (D58), removed once the node is gone.

use std::fs;
use std::ops::Deref;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use kouneli_core::InboundConfig;
use kouneli_node::IdentityKeys;
use kouneli_runner::emission::EmissionStore;
use kouneli_runner::{Node, NodeOptions};

/// A fresh directory with mode 0700, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "kouneli-node-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A running node and its directory. Fields drop in order, so the node
/// stops before its directory goes.
pub struct TestNode {
    node: Node,
    _dir: Dir,
}

impl Deref for TestNode {
    type Target = Node;

    fn deref(&self) -> &Node {
        &self.node
    }
}

/// Starts a node with fresh keys, `inbound` streams and `options`, on the
/// current Tokio runtime.
pub fn start_with(inbound: InboundConfig, options: NodeOptions) -> TestNode {
    let dir = Dir::new();
    let store = EmissionStore::open(&dir.0).unwrap();
    let keys = IdentityKeys::generate().unwrap();
    TestNode {
        node: Node::start_with(keys, inbound, options, store).unwrap(),
        _dir: dir,
    }
}
