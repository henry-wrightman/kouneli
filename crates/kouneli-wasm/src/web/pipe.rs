//! Two nodes on one page joined by a pipe, for tests: the JavaScript
//! bindings' tests under Node, which has no WebSocket server, and this
//! crate's own (D140). Behind the `pipe` feature, which no release build
//! turns on.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use kouneli_types::InterfaceId;

use super::{BrowserNode, ConnectError};
use crate::drive::Connection;
use crate::signal::Signal;

/// Frames a pipe holds each way before its sender waits.
const PIPE_MAX: usize = 256;

type Queue = Rc<RefCell<VecDeque<Vec<u8>>>>;

/// One end of a pipe: what it sends lands in the other end's queue, and
/// wakes that end's node.
struct End {
    id: InterfaceId,
    out: Queue,
    inbox: Queue,
    peer: Arc<Signal>,
    closed: Rc<Cell<bool>>,
}

impl Connection for End {
    fn id(&self) -> InterfaceId {
        self.id
    }
    fn is_open(&self) -> bool {
        !self.closed.get()
    }
    fn is_closed(&self) -> bool {
        self.closed.get()
    }
    fn has_room(&self) -> bool {
        !self.closed.get() && self.out.borrow().len() < PIPE_MAX
    }
    fn send(&self, frame: &[u8]) -> bool {
        if !self.has_room() {
            return false;
        }
        self.out.borrow_mut().push_back(frame.to_vec());
        self.peer.raise();
        true
    }
    fn take(&self) -> Vec<Vec<u8>> {
        self.inbox.borrow_mut().drain(..).collect()
    }
    fn overflowed(&self) -> u64 {
        0
    }
    fn close(&self) {
        self.closed.set(true);
        self.peer.raise();
    }
}

impl BrowserNode {
    /// Joins this node and `other` by a pipe, in place of any connection
    /// either has, as if each had connected to the other. For tests only.
    ///
    /// # Errors
    ///
    /// [`ConnectError::Stopped`] or [`ConnectError::NoIds`] if either
    /// node can't take a connection; the other may then have taken its end,
    /// which stays closed.
    pub fn join(&self, other: &Self) -> Result<(), ConnectError> {
        let (ab, ba): (Queue, Queue) = (Rc::default(), Rc::default());
        let closed = Rc::new(Cell::new(false));
        let ends = [
            (self, Rc::clone(&ab), Rc::clone(&ba), other),
            (other, ba, ab, self),
        ];
        for (node, out, inbox, peer) in ends {
            let peer = Arc::clone(&peer.inner.signal);
            let closed = Rc::clone(&closed);
            let attached = node.attach(|id, _| {
                Ok(Box::new(End {
                    id,
                    out,
                    inbox,
                    peer,
                    closed: Rc::clone(&closed),
                }))
            });
            if attached.is_err() {
                closed.set(true);
                return attached;
            }
        }
        Ok(())
    }
}
