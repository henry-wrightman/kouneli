//! Running a case's steps against a backend, as `spec/vectors/README.md`
//! defines them.

use std::fmt::Debug;
use std::future::Future;
use std::time::Duration;

use kouneli_core::{
    AnnounceDataError, Announces, Aspect, Destination, GroupError, GroupId, HeardAnnounce,
    IdentityHash, Inbound, Priority, SendError,
};

use crate::model::{Case, Sent, Step};
use crate::{announces, groups};

/// What a backend offers the runner. Node names are a case's.
pub trait Harness {
    /// Subscribes `node` to `aspect`, keeping the stream for later steps.
    fn subscribe(&mut self, node: &str, aspect: &Aspect);
    /// `node`'s destination for `aspect`, registered, and once registered
    /// first, announced to every other node before the future is ready.
    fn destination(&mut self, node: &str, aspect: &Aspect) -> impl Future<Output = Destination>;
    /// `from`'s `max_payload` for `to`.
    fn max_payload(&self, from: &str, to: &Destination) -> usize;
    /// Sends from `from`, held for `hold`: zero is a plain send.
    ///
    /// # Errors
    ///
    /// The node's [`SendError`].
    fn send(
        &mut self,
        from: &str,
        to: &Destination,
        class: Priority,
        payload: Vec<u8>,
        hold: Duration,
    ) -> Result<(), SendError>;
    /// Ready once every message sent has been delivered or dropped.
    fn settle(&mut self) -> impl Future<Output = ()>;
    /// Takes what `node`'s stream for `aspect` holds, and its drop count.
    fn drain(&mut self, node: &str, aspect: &Aspect) -> (Vec<Vec<u8>>, u64);
    /// Whether `node` reports link quality for `peer`.
    fn link_quality(&self, node: &str, peer: &str) -> bool;
    /// Defines a group on `node`.
    ///
    /// # Errors
    ///
    /// The node's [`GroupError`].
    fn define_group(&mut self, node: &str, members: &[Destination]) -> Result<GroupId, GroupError>;
    /// Forgets a group on `node`.
    fn forget_group(&mut self, node: &str, group: &GroupId);
    /// Sends to a group from `from`: each member tried, and whether its
    /// send went out.
    ///
    /// # Errors
    ///
    /// The node's [`SendError`] for the whole send.
    fn send_group(
        &mut self,
        from: &str,
        group: &GroupId,
        class: Priority,
        payload: Vec<u8>,
    ) -> Result<Vec<(Destination, bool)>, SendError>;
    /// Sets `node`'s announce data for `aspect`.
    ///
    /// # Errors
    ///
    /// The node's [`AnnounceDataError`].
    fn set_announce_data(
        &mut self,
        node: &str,
        aspect: &Aspect,
        data: Vec<u8>,
    ) -> Result<(), AnnounceDataError>;
    /// Opens `node`'s announce stream for `aspect`, kept for later steps.
    ///
    /// # Errors
    ///
    /// The node's [`AnnounceDataError`].
    fn announces(&mut self, node: &str, aspect: &Aspect) -> Result<(), AnnounceDataError>;
    /// Takes what `node`'s announce stream for `aspect` holds, and its drop
    /// count.
    fn drain_announces(&mut self, node: &str, aspect: &Aspect) -> (Vec<HeardAnnounce>, u64);
    /// `node`'s identity.
    fn identity(&self, node: &str) -> IdentityHash;
}

/// Runs `case` against `harness`.
///
/// # Errors
///
/// The first mismatch, naming the case and step.
pub async fn run(case: &Case, harness: &mut impl Harness) -> Result<(), String> {
    let mut sent = Sent::new();
    let mut groups = groups::Groups::default();
    for (index, step) in case.steps.iter().enumerate() {
        let at = format!("{} step {index}", case.name);
        match step {
            Step::Subscribe { node, aspect } => {
                harness.subscribe(node, aspect);
                harness.destination(node, aspect).await;
                Ok(())
            }
            Step::Send { .. } => send(step, harness, &mut sent).await,
            Step::Settle => {
                harness.settle().await;
                Ok(())
            }
            Step::ExpectInbound {
                node,
                aspect,
                payloads,
                dropped,
            } => {
                let expected = payloads
                    .iter()
                    .map(|p| p.expected(node, aspect, &sent))
                    .collect::<Result<Vec<_>, _>>()?;
                same(harness.drain(node, aspect), (expected, *dropped))
            }
            Step::ExpectLinkQuality {
                node,
                peer,
                present,
            } => same(harness.link_quality(node, peer), *present),
            Step::DefineGroup { .. } | Step::ForgetGroup { .. } | Step::SendGroup { .. } => {
                groups::run(step, harness, &mut groups, &mut sent).await
            }
            Step::SetAnnounceData { .. }
            | Step::Announces { .. }
            | Step::ExpectAnnounces { .. } => announces::run(step, harness).await,
        }
        .map_err(|error| format!("{at}: {error}"))?;
    }
    Ok(())
}

async fn send(step: &Step, harness: &mut impl Harness, sent: &mut Sent) -> Result<(), String> {
    let Step::Send {
        from,
        to,
        aspect,
        class,
        payload,
        hold,
        times,
        expect,
    } = step
    else {
        return Ok(());
    };
    let destination = harness.destination(to, aspect).await;
    let bytes = payload.bytes(harness.max_payload(from, &destination))?;
    sent.insert((to.clone(), aspect.to_string(), payload.byte), bytes.len());
    for time in 0..*times {
        let result = harness
            .send(from, &destination, *class, bytes.clone(), *hold)
            .map_err(|error| kind(&error));
        same(&result, expect).map_err(|error| format!("send {time}: {error}"))?;
    }
    Ok(())
}

/// `Ok` if `got` is `want`, otherwise both.
pub(crate) fn same<T: PartialEq + Debug>(got: T, want: T) -> Result<(), String> {
    if got == want {
        Ok(())
    } else {
        Err(format!("got {got:?}, expected {want:?}"))
    }
}

/// A send error in the vectors' snake case (`spec/vectors/README.md`).
pub(crate) fn kind(error: &SendError) -> String {
    match error {
        SendError::PayloadTooLarge { .. } => "payload_too_large",
        SendError::NoPath => "no_path",
        SendError::QueueFull { .. } => "queue_full",
        SendError::RateLimited => "rate_limited",
        SendError::NotPermitted => "not_permitted",
        SendError::Closed => "closed",
        SendError::UnknownGroup => "unknown_group",
        SendError::HoldFull => "hold_full",
        _ => "unsupported",
    }
    .to_owned()
}

/// The output of `future` if it is ready when first polled, as a node's
/// sends are, and as [`run`] is over a harness that never waits.
pub fn ready<F: Future>(future: F) -> Option<F::Output> {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(output) => Some(output),
        std::task::Poll::Pending => None,
    }
}

/// Every payload `stream` holds, in the order it yields them, and its drop
/// count.
pub fn drain(stream: &Inbound) -> (Vec<Vec<u8>>, u64) {
    let payloads = std::iter::from_fn(|| stream.try_recv())
        .map(|message| message.payload.to_vec())
        .collect();
    (payloads, stream.dropped())
}

/// Every announce `stream` holds, in the order it yields them, and its drop
/// count.
pub fn drain_announces(stream: &Announces) -> (Vec<HeardAnnounce>, u64) {
    let heard = std::iter::from_fn(|| stream.try_recv()).collect();
    (heard, stream.dropped())
}
