//! The driver against a real engine at the gateway's end, over a fake
//! connection the tests open, close and fill.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use bytes::Bytes;
use kouneli_core::{
    Aspect, Backend as _, Delivery, Destination, Inbound, InboundConfig, Inboxes, Kouneli,
    Network as _, Priority, SendReceipt,
};
use kouneli_node::{Engine, IdentityKeys, Millis, NodeBackend, RouterConfig};
use kouneli_types::InterfaceId;

use super::{BITRATE_BPS, Connection, ConnectionState, Counts, Driver};

const LINK: InterfaceId = InterfaceId::new(1);
const PEER_LINK: InterfaceId = InterfaceId::new(9);
const NOW: Millis = Millis(1_000);

fn clock() -> Millis {
    NOW
}

type Browser = Kouneli<NodeBackend<fn() -> Millis>>;

/// The fake connection's state, shared with the test.
#[derive(Default)]
struct Pipe {
    open: Cell<bool>,
    closed: Cell<bool>,
    room: Cell<bool>,
    closes: Cell<u32>,
    overflowed: Cell<u64>,
    out: RefCell<Vec<Vec<u8>>>,
    inbox: RefCell<VecDeque<Vec<u8>>>,
}

struct Fake(InterfaceId, Rc<Pipe>);

impl Connection for Fake {
    fn id(&self) -> InterfaceId {
        self.0
    }
    fn is_open(&self) -> bool {
        self.1.open.get()
    }
    fn is_closed(&self) -> bool {
        self.1.closed.get()
    }
    fn has_room(&self) -> bool {
        self.1.room.get()
    }
    fn send(&self, frame: &[u8]) -> bool {
        self.1.out.borrow_mut().push(frame.to_vec());
        true
    }
    fn take(&self) -> Vec<Vec<u8>> {
        self.1.inbox.borrow_mut().drain(..).collect()
    }
    fn overflowed(&self) -> u64 {
        self.1.overflowed.get()
    }
    fn close(&self) {
        self.1.closes.set(self.1.closes.get().saturating_add(1));
        self.1.closed.set(true);
    }
}

fn open_pipe() -> Rc<Pipe> {
    let pipe = Rc::new(Pipe::default());
    pipe.open.set(true);
    pipe.room.set(true);
    pipe
}

fn aspect() -> Aspect {
    Aspect::new("ithrane.zone").unwrap()
}

/// The browser node, its driver, and a gateway engine with a destination
/// and its stream.
struct Rig {
    browser: Browser,
    /// The browser's destination.
    own: Destination,
    driver: Driver,
    gateway: Engine,
    served: Destination,
    stream: Inbound,
}

fn rig(router: RouterConfig) -> Rig {
    let inboxes = Inboxes::new(InboundConfig::default());
    let engine = Engine::new(IdentityKeys::generate().unwrap(), router, inboxes.clone()).unwrap();
    let clock: fn() -> Millis = clock;
    let browser = Kouneli::new(NodeBackend::new(engine, clock), inboxes);
    let own = browser.backend().register(&aspect());
    let inboxes = Inboxes::new(InboundConfig::default());
    let keys = IdentityKeys::generate().unwrap();
    let mut gateway = Engine::new(keys, RouterConfig::default(), inboxes.clone()).unwrap();
    assert!(gateway.open_interface(PEER_LINK, BITRATE_BPS, false, NOW));
    let served = gateway.register(&aspect(), NOW);
    let stream = inboxes.stream(served, &aspect());
    Rig {
        browser,
        own,
        driver: Driver::default(),
        gateway,
        served,
        stream,
    }
}

impl Rig {
    fn step(&mut self) -> Millis {
        let mut engine = self.browser.backend().engine();
        self.driver.step(&mut engine, NOW, None)
    }

    /// The gateway's frames into the pipe, and the pipe's out to the
    /// gateway, until neither has any.
    fn settle(&mut self, pipe: &Pipe) {
        loop {
            self.step();
            let out: Vec<Vec<u8>> = pipe.out.borrow_mut().drain(..).collect();
            for frame in &out {
                self.gateway.receive(PEER_LINK, frame, NOW);
            }
            let mut back = 0_usize;
            while let Some((_, frame)) = self.gateway.next_frame(NOW) {
                pipe.inbox.borrow_mut().push_back(frame);
                back = back.saturating_add(1);
            }
            if out.is_empty() && back == 0 {
                return;
            }
        }
    }

    fn send(&self, payload: &'static [u8]) -> SendReceipt {
        let send = self
            .browser
            .send(&self.served, Priority::Payment, Bytes::from_static(payload));
        now(send).unwrap()
    }
}

/// The value of a future that is ready at once.
fn now<F: Future>(future: F) -> F::Output {
    let mut cx = Context::from_waker(Waker::noop());
    match pin!(future).poll(&mut cx) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("not ready at once"),
    }
}

#[test]
fn a_connection_is_announced_on_once_it_opens() {
    let mut rig = rig(RouterConfig::default());
    let pipe = Rc::new(Pipe::default());
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&pipe))));
    rig.step();
    assert!(pipe.out.borrow().is_empty(), "frames wait while it opens");
    assert!(!rig.driver.is_connected());
    pipe.open.set(true);
    pipe.room.set(true);
    rig.settle(&pipe);
    assert!(rig.driver.is_connected());
    assert!(
        rig.gateway.knows_path(&rig.own, NOW),
        "the gateway heard the announce"
    );
}

#[test]
fn a_message_reaches_the_gateway_and_its_proof_comes_back() {
    let mut rig = rig(RouterConfig::default());
    let pipe = open_pipe();
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&pipe))));
    rig.settle(&pipe);
    let receipt = rig.send(b"spend");
    rig.settle(&pipe);
    let got = rig.stream.try_recv().unwrap();
    assert_eq!(got.payload.as_ref(), b"spend");
    assert_eq!(receipt.delivery(), Delivery::Delivered);
    let counts = rig.driver.counts();
    assert!(counts.sent > 0 && counts.received > 0);
    assert_eq!((counts.dropped, counts.refused), (0, 0));
}

#[test]
fn a_closed_connection_takes_no_more_frames() {
    let mut rig = rig(RouterConfig::default());
    let pipe = open_pipe();
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&pipe))));
    rig.settle(&pipe);
    pipe.closed.set(true);
    rig.step();
    assert!(!rig.driver.is_connected());
    let _ = now(rig.browser.send(&rig.served, Priority::Bulk, Bytes::new()));
    rig.step();
    assert!(pipe.out.borrow().is_empty());
    assert_eq!(pipe.closes.get(), 0, "it closed itself");
}

#[test]
fn a_new_connection_replaces_the_open_one() {
    let mut rig = rig(RouterConfig::default());
    let first = open_pipe();
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&first))));
    rig.settle(&first);
    let second = open_pipe();
    let next = InterfaceId::new(2);
    rig.driver.connect(Box::new(Fake(next, Rc::clone(&second))));
    rig.step();
    assert_eq!(first.closes.get(), 1);
    assert!(!second.out.borrow().is_empty(), "announced on the new one");
    assert!(rig.driver.is_connected());
}

#[test]
fn a_connection_routing_has_no_room_for_is_closed_and_counted() {
    let mut router = RouterConfig::default();
    router.admission.max_interfaces = 1;
    let mut rig = rig(router);
    let taken = InterfaceId::new(5);
    assert!(
        rig.browser
            .backend()
            .engine()
            .open_interface(taken, BITRATE_BPS, false, NOW)
    );
    let pipe = open_pipe();
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&pipe))));
    rig.step();
    assert_eq!(pipe.closes.get(), 1);
    assert!(!rig.driver.is_connected());
    assert_eq!(
        rig.driver.counts(),
        Counts {
            refused: 1,
            ..Counts::default()
        }
    );
}

#[test]
fn the_driver_looks_again_soon_while_frames_wait_for_room() {
    let mut rig = rig(RouterConfig::default());
    let pipe = open_pipe();
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&pipe))));
    rig.settle(&pipe);
    let idle = rig.step();
    let timers = {
        let engine = rig.browser.backend().engine();
        engine.next_wake().0.saturating_sub(NOW.0)
    };
    assert_eq!(idle.0, timers, "nothing waits: the next timer");
    pipe.room.set(false);
    let _ = rig.send(b"later");
    let busy = rig.step();
    assert!(busy < idle, "frames wait for room");
    assert!(pipe.out.borrow().is_empty());
}

#[test]
fn stopping_closes_the_connection_and_leaves_receipts_unconfirmed() {
    let mut rig = rig(RouterConfig::default());
    let pipe = open_pipe();
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&pipe))));
    rig.settle(&pipe);
    let receipt = rig.send(b"spend");
    assert_eq!(receipt.delivery(), Delivery::Pending);
    {
        let mut engine = rig.browser.backend().engine();
        rig.driver.stop(&mut engine);
    }
    assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
    assert_eq!(pipe.closes.get(), 1);
    assert!(!rig.driver.is_connected());
}

#[test]
fn packets_a_connection_dropped_stay_counted_after_it_goes() {
    let mut rig = rig(RouterConfig::default());
    let first = open_pipe();
    first.overflowed.set(3);
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&first))));
    rig.step();
    assert_eq!(rig.driver.overflowed(), 3);
    first.closed.set(true);
    rig.step();
    let second = open_pipe();
    second.overflowed.set(2);
    rig.driver
        .connect(Box::new(Fake(InterfaceId::new(2), Rc::clone(&second))));
    rig.step();
    assert_eq!(rig.driver.overflowed(), 5);
}

#[test]
fn a_connection_still_opening_isnt_in_the_engine_or_polled() {
    let mut rig = rig(RouterConfig::default());
    let pipe = Rc::new(Pipe::default());
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&pipe))));
    let wait = rig.step();
    let timers = rig
        .browser
        .backend()
        .engine()
        .next_wake()
        .0
        .saturating_sub(NOW.0);
    assert_eq!(wait.0, timers, "no looking again for room meanwhile");
    assert_eq!(rig.driver.state(), ConnectionState::Connecting);
    assert!(rig.browser.backend().engine().look_again_within().is_none());
}

#[test]
fn a_replacement_that_fails_keeps_the_open_connection() {
    let mut rig = rig(RouterConfig::default());
    let first = open_pipe();
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&first))));
    rig.settle(&first);
    let second = Rc::new(Pipe::default());
    rig.driver
        .connect(Box::new(Fake(InterfaceId::new(2), Rc::clone(&second))));
    rig.step();
    assert_eq!(
        rig.driver.state(),
        ConnectionState::Open,
        "the first, still"
    );
    second.closed.set(true);
    rig.step();
    assert_eq!(first.closes.get(), 0);
    assert_eq!(rig.driver.state(), ConnectionState::Open);
    assert_eq!(rig.driver.counts().failed, 1);
    let receipt = rig.send(b"still");
    rig.settle(&first);
    assert_eq!(receipt.delivery(), Delivery::Delivered, "paths kept");
}

#[test]
fn with_nothing_opening_or_open_the_state_is_none() {
    let mut rig = rig(RouterConfig::default());
    assert_eq!(rig.driver.state(), ConnectionState::None);
    let pipe = open_pipe();
    rig.driver.connect(Box::new(Fake(LINK, Rc::clone(&pipe))));
    rig.step();
    pipe.closed.set(true);
    rig.step();
    assert_eq!(rig.driver.state(), ConnectionState::None);
}
