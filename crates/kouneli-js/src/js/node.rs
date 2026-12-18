//! `KouneliNode`: a browser node, its identity for this page load or kept
//! in the origin's storage, and its one connection to a gateway.

use std::rc::Rc;

use js_sys::Reflect;
use kouneli_core::{Destination, InboundConfig};
use kouneli_wasm::{BrowserNode, ConnectError, ConnectionState, StartError};
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen_futures::future_to_promise;

use super::{Keep, KouneliNetwork, aspect, error, hash, invalid, number, object};
use crate::kinds::{self, Extra};

/// A browser node: the engine on this page's event loop, with keys made for
/// this page load or kept in the origin's IndexedDB (ADR 0014).
#[wasm_bindgen]
#[derive(Debug)]
pub struct KouneliNode(Keep);

#[wasm_bindgen]
impl KouneliNode {
    /// Starts a node. `options` may give `inboundCapacity`, the messages
    /// each stream holds before it drops (§12), a whole number from 1; one
    /// above the default is held to the default.
    ///
    /// # Errors
    ///
    /// `invalid_input` for a bad capacity; `no_clock`, `random` or `config`
    /// if the page can't run a node.
    pub fn start(options: Option<js_sys::Object>) -> Result<Self, JsValue> {
        let inbound = inbound(options.as_ref())?;
        BrowserNode::start(inbound)
            .map(|node| Self(Rc::new(node)))
            .map_err(|e| error((start_kind(e), Extra::None), &e.to_string()))
    }

    /// Starts a node as the identity kept under `name` in the origin's
    /// IndexedDB, made the first time (ADR 0014, D141). It holds a Web Lock
    /// on the identity while it runs. `options` may give `inboundCapacity`,
    /// as `start` does, and `wait`: true to wait for another tab or worker
    /// to let go of the identity rather than fail with `held`.
    ///
    /// # Errors
    ///
    /// Rejects with `invalid_input` for bad options; `invalid_name` for a
    /// name that is empty, over 64 bytes or has a control character;
    /// `no_storage` without IndexedDB or Web Locks, as in Node; `held`;
    /// `storage` if either fails; `malformed` if what is stored isn't keys
    /// or a time, which is left as it is; or as `start`.
    #[wasm_bindgen(js_name = startKept)]
    pub fn start_kept(name: String, options: Option<js_sys::Object>) -> js_sys::Promise {
        future_to_promise(async move {
            let inbound = inbound(options.as_ref())?;
            let wait = flag(options.as_ref(), "wait")?;
            BrowserNode::start_kept(&name, wait, inbound)
                .await
                .map(|node| Self(Rc::new(node)).into())
                .map_err(|e| error((start_kind(e), Extra::None), &e.to_string()))
        })
    }

    /// The node's §12 API. It keeps the node running while it is held.
    pub fn network(&self) -> KouneliNetwork {
        KouneliNetwork::new(Rc::clone(&self.0))
    }

    /// Registers `aspect` and returns its destination, 16 bytes. The node
    /// announces it on the gateway.
    ///
    /// # Errors
    ///
    /// `invalid_aspect` for a name §5 refuses.
    pub fn register(&self, name: &str) -> Result<Vec<u8>, JsValue> {
        let aspect = aspect(name)?;
        Ok(self.0.register(&aspect).as_bytes().to_vec())
    }

    /// Connects to the gateway at `url`, `ws:` or `wss:`. It replaces the
    /// open connection once it opens; watch `connection`, and call this
    /// again if it closes.
    ///
    /// # Errors
    ///
    /// `url` for a URL the browser refuses; `closed` once stopped.
    pub fn connect(&self, url: &str) -> Result<(), JsValue> {
        self.0.connect(url).map_err(connect_error)
    }

    /// `"none"`, `"connecting"` or `"open"`.
    #[wasm_bindgen(getter)]
    pub fn connection(&self) -> String {
        match self.0.connection() {
            ConnectionState::Open => "open",
            ConnectionState::Connecting => "connecting",
            _ => "none",
        }
        .to_owned()
    }

    /// Whether the node knows a path to `destination`, 16 bytes.
    ///
    /// # Errors
    ///
    /// `invalid_input` if it isn't a 16-byte `Uint8Array`.
    #[wasm_bindgen(js_name = knowsPath)]
    pub fn knows_path(&self, destination: &JsValue) -> Result<bool, JsValue> {
        let to = Destination::from_bytes(hash(destination, "a destination")?);
        Ok(self.0.knows_path(&to))
    }

    /// Counts: `framesSent`, `framesReceived`, `framesDropped` (that a
    /// connection couldn't take), `connectionsFailed`, `connectionsRefused`
    /// and `packetsDropped` (arriving faster than the node took them).
    pub fn status(&self) -> JsValue {
        let (sent, received) = self.0.traffic();
        let (dropped, failed, refused) = self.0.connection_losses();
        object(&[
            ("framesSent", number(sent)),
            ("framesReceived", number(received)),
            ("framesDropped", number(dropped)),
            ("connectionsFailed", number(failed)),
            ("connectionsRefused", number(refused)),
            ("packetsDropped", number(self.0.packets_dropped())),
            (
                "emissionWritesFailed",
                number(self.0.emission_writes_failed()),
            ),
        ])
    }

    /// For a kept identity, whether the browser keeps the origin's storage
    /// until the user clears it, once it has answered; otherwise
    /// `undefined`. Without it the browser may clear the identity.
    #[wasm_bindgen(getter, js_name = storagePersisted)]
    pub fn storage_persisted(&self) -> Option<bool> {
        self.0.storage_persisted()
    }

    /// Whether the node has stopped.
    #[wasm_bindgen(getter, js_name = isStopped)]
    pub fn is_stopped(&self) -> bool {
        self.0.is_stopped()
    }

    /// Stops the node: sends fail with `closed`, streams end once read
    /// empty, and receipts not yet answered become `"unconfirmed"`.
    pub fn shutdown(&self) {
        self.0.shutdown();
    }

    /// Joins this node and `other` by a pipe, as if each had connected to
    /// the other. For tests only: built with the `pipe` feature.
    ///
    /// # Errors
    ///
    /// As `connect`.
    #[cfg(feature = "pipe")]
    pub fn join(&self, other: &Self) -> Result<(), JsValue> {
        self.0.join(&other.0).map_err(connect_error)
    }
}

/// The inbound settings `options` gives, or the defaults.
fn inbound(options: Option<&js_sys::Object>) -> Result<InboundConfig, JsValue> {
    let default = InboundConfig::default();
    let Some(options) = options else {
        return Ok(default);
    };
    let capacity = Reflect::get(options, &JsValue::from_str("inboundCapacity"))
        .map_err(|_| invalid("options can't be read"))?;
    if capacity.is_undefined() {
        return Ok(default);
    }
    let capacity = capacity
        .as_f64()
        .and_then(kinds::whole)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| invalid("inboundCapacity is a whole number from 1"))?;
    Ok(InboundConfig::new(capacity, default.total_bytes()))
}

const fn start_kind(error: StartError) -> &'static str {
    match error {
        StartError::NoClock => "no_clock",
        StartError::Random => "random",
        StartError::Config => "config",
        StartError::Name => "invalid_name",
        StartError::NoStorage => "no_storage",
        StartError::Held => "held",
        StartError::Storage => "storage",
        StartError::Malformed => "malformed",
        _ => "unsupported",
    }
}

fn connect_error(e: ConnectError) -> JsValue {
    let kind = match e {
        ConnectError::Url => "url",
        ConnectError::Stopped => "closed",
        ConnectError::NoIds => "no_ids",
        _ => "unsupported",
    };
    error((kind, Extra::None), &e.to_string())
}

/// The boolean `options` gives as `key`, or false.
fn flag(options: Option<&js_sys::Object>, key: &str) -> Result<bool, JsValue> {
    let Some(options) = options else {
        return Ok(false);
    };
    let value = Reflect::get(options, &JsValue::from_str(key))
        .map_err(|_| invalid("options can't be read"))?;
    if value.is_undefined() {
        return Ok(false);
    }
    value
        .as_bool()
        .ok_or_else(|| invalid(&format!("{key} is true or false")))
}
