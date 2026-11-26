//! Opening radios, RNodes and KISS TNCs (decision register D67, D104): a
//! task on the caller's runtime that opens the port on the blocking pool,
//! hands the node the interface, and opens it again whenever it closes, such
//! as after the device was unplugged, waiting as dialling does. Every
//! opening shares the radio's airtime history, so reopening never starts a
//! fresh budget.

use std::io::{self, Read, Write};
use std::sync::Arc;

use kouneli_iface::radio::{AirtimeLimit, LoraParams};
use kouneli_iface::rnode::{LISTEN_BACKOFF_MAX, Rnode, packet_airtime, start_delay};
use kouneli_iface::{Interface, InterfaceId};
use kouneli_node::{AirTiming, Engine, GROUP_PROOF_LEN};

use std::time::Instant as StdInstant;

use crate::clock;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep};

use crate::Node;
use crate::connect::{REDIAL_MIN, Tasks, after_close, backoff, held};

impl Node {
    /// Opens `rnode` on the port `open` gives, whose reads must time out,
    /// and hands the node its interface. Opens it again whenever it closes
    /// or can't be opened, waiting longer each time up to a minute. Stops
    /// with the node, though an `open` already running on the blocking pool
    /// runs to its end, so `open` must return promptly, as opening a
    /// serial port does.
    pub fn open_rnode<P, F>(&self, rnode: Rnode, open: F)
    where
        P: Read + Write + Send + 'static,
        F: Fn() -> io::Result<P> + Send + Sync + 'static,
    {
        self.open_radio(move |id, port| rnode.start(id, port), open);
    }

    /// Opens a radio on the port `open` gives, as [`Node::open_rnode`]
    /// does, starting each opening's interface with `start`.
    pub(crate) fn open_radio<P, S, F>(&self, start: S, open: F)
    where
        P: Read + Write + Send + 'static,
        S: Fn(InterfaceId, P) -> io::Result<Interface> + Send + Sync + 'static,
        F: Fn() -> io::Result<P> + Send + Sync + 'static,
    {
        let (shared, adding) = self.parts();
        tokio::spawn(reopen(start, Arc::new(open), Tasks { shared, adding }));
    }

    /// Opens `rnode` on the serial port at `path`, as
    /// [`Node::open_rnode`] does. Needs the `serial` feature (Unix).
    #[cfg(all(feature = "serial", unix))]
    pub fn open_rnode_at(&self, rnode: Rnode, path: std::path::PathBuf) {
        self.open_rnode(rnode, move || kouneli_iface::rnode::open_port(&path));
    }
}

async fn reopen<P, S, F>(start: S, open: Arc<F>, tasks: Tasks)
where
    P: Read + Write + Send + 'static,
    S: Fn(InterfaceId, P) -> io::Result<Interface> + Send + Sync + 'static,
    F: Fn() -> io::Result<P> + Send + Sync + 'static,
{
    let mut wait = REDIAL_MIN;
    loop {
        let id = tasks.shared.next_id();
        let opening = Arc::clone(&open);
        match tasks
            .unless_stopped(spawn_blocking(move || opening()))
            .await
        {
            None => return,
            Some(Ok(Ok(port))) => {
                if let Ok(interface) = start(id, port) {
                    let since = Instant::now();
                    if !tasks.add(interface) || !held(&tasks, id).await {
                        return;
                    }
                    wait = after_close(wait, since.elapsed());
                }
            }
            Some(_) => {}
        }
        if tasks.unless_stopped(sleep(wait)).await.is_none() {
            return;
        }
        wait = backoff(wait);
    }
}

/// The engine's timing for a LoRa radio's interface (D90): a group proof's
/// airtime at its settings, how long the RNode takes to start sending one
/// (the serial write and the device's delay), its longest backoff, and the
/// airtime its region allows in an hour. `None` where a proof can't be sent
/// there, or the region's allowance can't pay for one (D90).
pub(crate) fn air_timing(lora: &LoraParams, limit: Option<AirtimeLimit>) -> Option<AirTiming> {
    let proof = packet_airtime(lora, GROUP_PROOF_LEN).ok()?;
    let allowance = limit.map(|limit| limit.per_hour());
    let turnaround = start_delay(GROUP_PROOF_LEN);
    AirTiming::new(proof, turnaround, LISTEN_BACKOFF_MAX, allowance).ok()
}

/// Tells the engine when each packet its radios reported on the air ended
/// (D93), before anything that arrived with the reports.
pub(crate) fn report_sent(engine: &mut Engine, sent: &[(InterfaceId, Vec<u8>, StdInstant)]) {
    for (id, packet, ended) in sent {
        engine.frame_sent(*id, packet, clock::at(*ended));
    }
}
