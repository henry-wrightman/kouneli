//! `KouneliReceipt` and `KouneliGroupReceipt`: what became of a send. Each
//! keeps the node running while it is held, so its answer can come.

use js_sys::{Array, Promise};
use kouneli_core::{GroupDelivery, GroupReceipt, SendReceipt};
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen_futures::future_to_promise;

use super::{Keep, bytes, error, object, size};
use crate::kinds;

/// What became of one send.
#[wasm_bindgen]
#[derive(Clone, Debug)]
pub struct KouneliReceipt {
    receipt: SendReceipt,
    /// Held, with every clone, until the answer comes.
    _node: Keep,
}

impl KouneliReceipt {
    pub(super) const fn new(receipt: SendReceipt, node: Keep) -> Self {
        Self {
            receipt,
            _node: node,
        }
    }
}

#[wasm_bindgen]
impl KouneliReceipt {
    /// `"pending"`, `"delivered"` or `"unconfirmed"`, now.
    pub fn delivery(&self) -> String {
        kinds::delivery(self.receipt.delivery()).to_owned()
    }

    /// Resolves to `"delivered"` or `"unconfirmed"` once the send has one.
    pub fn delivered(&self) -> Promise {
        let keep = self.clone();
        future_to_promise(async move {
            let state = keep.receipt.delivered().await;
            Ok(JsValue::from_str(kinds::delivery(state)))
        })
    }
}

/// What became of a send to a group: each member's own send.
#[wasm_bindgen]
#[derive(Clone, Debug)]
pub struct KouneliGroupReceipt {
    receipt: GroupReceipt,
    node: Keep,
}

impl KouneliGroupReceipt {
    pub(super) const fn new(receipt: GroupReceipt, node: Keep) -> Self {
        Self { receipt, node }
    }
}

#[wasm_bindgen]
impl KouneliGroupReceipt {
    /// Each member tried: `{ destination, receipt }` for a send that went
    /// out, `{ destination, error }` for one that didn't, its error as a
    /// rejected send's.
    pub fn members(&self) -> Array {
        self.receipt
            .members()
            .iter()
            .map(|(to, sent)| {
                let to = ("destination", bytes(to.as_bytes()));
                match sent {
                    Ok(r) => {
                        let receipt = KouneliReceipt::new(r.clone(), self.node.clone());
                        object(&[to, ("receipt", receipt.into())])
                    }
                    Err(e) => object(&[to, ("error", error(kinds::send(e), &e.to_string()))]),
                }
            })
            .collect()
    }

    /// `{ delivered, unconfirmed, pending, notSent }`: members by state, now.
    pub fn delivery(&self) -> JsValue {
        counts(self.receipt.delivery())
    }

    /// Resolves to the counts once no member is pending.
    pub fn delivered(&self) -> Promise {
        let keep = self.clone();
        future_to_promise(async move { Ok(counts(keep.receipt.delivered().await)) })
    }
}

fn counts(state: GroupDelivery) -> JsValue {
    let count = |n| JsValue::from_f64(size(n));
    object(&[
        ("delivered", count(state.delivered)),
        ("unconfirmed", count(state.unconfirmed)),
        ("pending", count(state.pending)),
        ("notSent", count(state.not_sent)),
    ])
}
