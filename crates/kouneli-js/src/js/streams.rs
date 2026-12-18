//! `KouneliInbound` and `KouneliAnnounces`: bounded streams, read now or
//! awaited. Each keeps the node running while it is held.

use std::rc::Rc;

use js_sys::Promise;
use kouneli_core::{HeardAnnounce, InboundMessage};
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen_futures::future_to_promise;

use super::{Keep, bytes, number, object, size};

/// What arrives for one aspect: `{ from, class, payload }`, higher classes
/// first. `from` is `undefined` unless a link identified the sender.
#[wasm_bindgen]
#[derive(Debug)]
pub struct KouneliInbound {
    stream: Rc<kouneli_core::Inbound>,
    _node: Keep,
}

impl KouneliInbound {
    pub(super) fn new(stream: kouneli_core::Inbound, node: Keep) -> Self {
        Self {
            stream: Rc::new(stream),
            _node: node,
        }
    }
}

#[wasm_bindgen]
impl KouneliInbound {
    /// The next message, or `undefined` if none is waiting.
    #[wasm_bindgen(js_name = tryRecv)]
    pub fn try_recv(&self) -> JsValue {
        self.stream.try_recv().map_or(JsValue::UNDEFINED, message)
    }

    /// Resolves to the next message; once the node stops, to what is still
    /// queued and then `undefined`.
    pub fn recv(&self) -> Promise {
        let stream = Rc::clone(&self.stream);
        future_to_promise(
            async move { Ok(stream.recv().await.map_or(JsValue::UNDEFINED, message)) },
        )
    }

    /// Messages waiting.
    #[wasm_bindgen(getter)]
    pub fn queued(&self) -> f64 {
        size(self.stream.len())
    }

    /// Messages dropped because the stream was full.
    #[wasm_bindgen(getter)]
    pub fn dropped(&self) -> f64 {
        crate::kinds::number(self.stream.dropped())
    }
}

/// The announces a node hears for one aspect: `{ destination, identity,
/// emissionTime, data }`.
#[wasm_bindgen]
#[derive(Debug)]
pub struct KouneliAnnounces {
    stream: Rc<kouneli_core::Announces>,
    _node: Keep,
}

impl KouneliAnnounces {
    pub(super) fn new(stream: kouneli_core::Announces, node: Keep) -> Self {
        Self {
            stream: Rc::new(stream),
            _node: node,
        }
    }
}

#[wasm_bindgen]
impl KouneliAnnounces {
    /// The next announce, or `undefined` if none is waiting.
    #[wasm_bindgen(js_name = tryRecv)]
    pub fn try_recv(&self) -> JsValue {
        self.stream.try_recv().map_or(JsValue::UNDEFINED, heard)
    }

    /// Resolves to the next announce; once the node stops, to what is still
    /// queued and then `undefined`.
    pub fn recv(&self) -> Promise {
        let stream = Rc::clone(&self.stream);
        future_to_promise(async move { Ok(stream.recv().await.map_or(JsValue::UNDEFINED, heard)) })
    }

    /// Announces waiting.
    #[wasm_bindgen(getter)]
    pub fn queued(&self) -> f64 {
        size(self.stream.len())
    }

    /// Announces dropped because the stream was full.
    #[wasm_bindgen(getter)]
    pub fn dropped(&self) -> f64 {
        crate::kinds::number(self.stream.dropped())
    }
}

fn message(message: InboundMessage) -> JsValue {
    let from = message
        .from
        .map_or(JsValue::UNDEFINED, |from| bytes(from.as_bytes()));
    object(&[
        ("from", from),
        ("class", JsValue::from_str(message.class.name())),
        ("payload", bytes(&message.payload)),
    ])
}

fn heard(announce: HeardAnnounce) -> JsValue {
    object(&[
        ("destination", bytes(announce.destination.as_bytes())),
        ("identity", bytes(announce.identity.as_bytes())),
        ("emissionTime", number(announce.emission_time)),
        ("data", bytes(&announce.data)),
    ])
}
