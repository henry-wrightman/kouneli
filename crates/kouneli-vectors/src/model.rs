//! What a vector says: its cases, their steps, and the payloads they name
//! (`spec/vectors/README.md`).

use std::collections::BTreeMap;
use std::time::Duration;

use kouneli_core::{Aspect, Priority};

/// A payload as a vector states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Payload {
    pub(crate) len: Len,
    /// The value every byte holds.
    pub byte: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Len {
    Exact(usize),
    Max,
    MaxPlusOne,
}

/// Lengths each send used, by destination node, aspect and byte, so an
/// expectation of `max` means what the sender's `max_payload` gave.
pub(crate) type Sent = BTreeMap<(String, String, u8), usize>;

impl Payload {
    /// The bytes, given the sender's `max_payload` for the destination.
    ///
    /// # Errors
    ///
    /// If `max + 1` doesn't fit a `usize`.
    pub fn bytes(&self, max: usize) -> Result<Vec<u8>, String> {
        let len = match self.len {
            Len::Exact(len) => len,
            Len::Max => max,
            Len::MaxPlusOne => max.checked_add(1).ok_or("max_payload + 1 overflows")?,
        };
        Ok(vec![self.byte; len])
    }

    /// The bytes an expectation names: an exact length, or the length the
    /// matching send worked out.
    pub(crate) fn expected(
        &self,
        to: &str,
        aspect: &Aspect,
        sent: &Sent,
    ) -> Result<Vec<u8>, String> {
        let len = match self.len {
            Len::Exact(len) => len,
            Len::Max | Len::MaxPlusOne => {
                let key = (to.to_owned(), aspect.to_string(), self.byte);
                *sent
                    .get(&key)
                    .ok_or_else(|| format!("expects a payload of byte {} never sent", self.byte))?
            }
        };
        Ok(vec![self.byte; len])
    }
}

/// One step of a case.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Step {
    Subscribe {
        node: String,
        aspect: Aspect,
    },
    Send {
        from: String,
        to: String,
        aspect: Aspect,
        class: Priority,
        payload: Payload,
        hold: Duration,
        times: usize,
        expect: Result<(), String>,
    },
    Settle,
    ExpectInbound {
        node: String,
        aspect: Aspect,
        payloads: Vec<Payload>,
        dropped: u64,
    },
    ExpectLinkQuality {
        node: String,
        peer: String,
        present: bool,
    },
    DefineGroup {
        node: String,
        group: String,
        aspect: Aspect,
        members: Vec<String>,
        expect: Result<(), String>,
    },
    ForgetGroup {
        node: String,
        group: String,
    },
    SendGroup {
        from: String,
        group: String,
        class: Priority,
        payload: Payload,
        tried: Vec<String>,
        expect: Result<(), String>,
    },
    SetAnnounceData {
        node: String,
        aspect: Aspect,
        data: Vec<u8>,
        expect: Result<(), String>,
    },
    Announces {
        node: String,
        aspect: Aspect,
        expect: Result<(), String>,
    },
    ExpectAnnounces {
        node: String,
        aspect: Aspect,
        heard: Vec<(String, Vec<u8>)>,
        dropped: u64,
    },
}

/// One case: its nodes, their stream capacity, and its steps.
#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub nodes: Vec<String>,
    pub inbound_capacity: Option<usize>,
    pub steps: Vec<Step>,
}
