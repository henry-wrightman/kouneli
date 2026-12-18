//! The browser node in WebAssembly, under Node or a browser: its clock and
//! timers, two nodes joined by a pipe through their real driving tasks, and
//! a gateway that isn't there.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Waker};

use bytes::Bytes;
use kouneli_core::{Aspect, Delivery, InboundConfig, Network as _, Priority};
use kouneli_node::Millis;
use kouneli_types::InterfaceId;
use wasm_bindgen::JsValue;
use wasm_bindgen_test::wasm_bindgen_test;

use super::{BrowserNode, ConnectError, time};
use crate::ConnectionState;
use crate::drive::Connection;
use crate::signal::Signal;

/// Waits `ms`, with a timer of its own.
async fn sleep(ms: u32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        let set = js_sys::Reflect::get(&js_sys::global(), &"setTimeout".into()).unwrap();
        let set: js_sys::Function = set.into();
        set.call2(&JsValue::NULL, &resolve, &ms.into()).unwrap();
    });
    wasm_bindgen_futures::JsFuture::from(promise).await.unwrap();
}

/// Waits up to `ms` for `done`, looking every 10 ms.
async fn until(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = time::now().0.saturating_add(ms);
    while !done() {
        if time::now().0 >= end {
            return false;
        }
        sleep(10).await;
    }
    true
}

#[wasm_bindgen_test]
async fn the_clock_goes_forward() {
    let before = time::now();
    sleep(30).await;
    let after = time::now();
    assert!(
        after.0 >= before.0.saturating_add(25),
        "{before:?} {after:?}"
    );
    let unix = time::unix_now().unwrap();
    assert!(unix > 1_700_000_000, "the Unix time: {unix}");
}

/// One end of a pipe between two nodes: what it sends lands in the other
/// end's queue, and wakes that end's node.
struct End {
    id: InterfaceId,
    out: Rc<RefCell<VecDeque<Vec<u8>>>>,
    inbox: Rc<RefCell<VecDeque<Vec<u8>>>>,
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
        !self.closed.get()
    }
    fn send(&self, frame: &[u8]) -> bool {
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

/// Joins `a` and `b` with a pipe.
fn join(a: &BrowserNode, b: &BrowserNode) {
    let (ab, ba) = (Rc::default(), Rc::default());
    let closed = Rc::new(Cell::new(false));
    let ends = [
        (
            a,
            Rc::clone(&ab),
            Rc::clone(&ba),
            Arc::clone(&b.inner.signal),
        ),
        (b, ba, ab, Arc::clone(&a.inner.signal)),
    ];
    for (node, out, inbox, peer) in ends {
        let closed = Rc::clone(&closed);
        node.attach(|id, _| {
            Ok(Box::new(End {
                id,
                out,
                inbox,
                peer,
                closed,
            }))
        })
        .unwrap();
    }
}

#[wasm_bindgen_test]
async fn two_nodes_joined_by_a_pipe_deliver_and_prove() {
    let a = BrowserNode::start(InboundConfig::default()).unwrap();
    let b = BrowserNode::start(InboundConfig::default()).unwrap();
    let aspect = Aspect::new("ithrane.zone").unwrap();
    let stream = b.network().subscribe(&aspect);
    let to = b.register(&aspect);
    join(&a, &b);
    assert!(until(2_000, || a.knows_path(&to)).await, "b's announce");
    assert!(a.is_connected() && b.is_connected());
    let receipt = a
        .network()
        .send(&to, Priority::Payment, Bytes::from_static(b"spend"))
        .await
        .unwrap();
    assert!(until(2_000, || !stream.is_empty()).await, "the message");
    assert_eq!(stream.try_recv().unwrap().payload.as_ref(), b"spend");
    let proven = until(2_000, || receipt.delivery() == Delivery::Delivered).await;
    assert!(proven, "the proof came back");
    let (sent, received) = a.traffic();
    assert!(sent > 0 && received > 0);
}

#[wasm_bindgen_test]
async fn a_gateway_that_isnt_there_leaves_the_node_running() {
    let node = BrowserNode::start(InboundConfig::default()).unwrap();
    assert_eq!(node.connect("not a url"), Err(ConnectError::Url));
    // Port 9 (discard) is closed on test machines: the connection fails.
    node.connect("ws://127.0.0.1:9/").unwrap();
    assert_eq!(node.connection(), ConnectionState::Connecting);
    let failed = until(2_000, || node.connection() == ConnectionState::None).await;
    assert!(failed && !node.is_stopped());
    assert_eq!(node.connection_losses(), (0, 1, 0));
    node.connect("ws://127.0.0.1:9/").unwrap();
}

#[wasm_bindgen_test]
async fn a_stopped_node_refuses_sends_and_connections() {
    let node = BrowserNode::start(InboundConfig::default()).unwrap();
    let to = node.register(&Aspect::new("ithrane.zone").unwrap());
    node.shutdown();
    assert!(node.is_stopped());
    let sent = node
        .network()
        .send(&to, Priority::Bulk, Bytes::from_static(b"late"))
        .await;
    assert!(sent.is_err());
    assert_eq!(
        node.connect("ws://127.0.0.1:9/"),
        Err(ConnectError::Stopped)
    );
}

#[wasm_bindgen_test]
async fn the_driver_keeps_one_timer_however_often_it_is_woken() {
    let signal = Arc::new(Signal::default());
    let timer = time::Timer::new(&signal);
    for _ in 0..1_000 {
        timer.arm(Millis(60_000));
    }
    assert_eq!(timer.set_count(), 1, "a later time changes nothing");
    timer.arm(Millis(20));
    assert_eq!(timer.set_count(), 2, "an earlier one replaces it");
    let cx = Context::from_waker(Waker::noop());
    assert!(signal.poll_raised(&cx).is_pending());
    sleep(60).await;
    assert!(signal.poll_raised(&cx).is_ready(), "it fired");
    timer.arm(Millis(60_000));
    assert_eq!(timer.set_count(), 3, "fired: set again");
}
