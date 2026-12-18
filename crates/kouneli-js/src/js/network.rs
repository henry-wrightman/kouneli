//! `KouneliNetwork`: spec §12's API, with promises for sends.

use std::rc::Rc;
use std::time::Duration;

use bytes::Bytes;
use js_sys::{Array, Promise};
use kouneli_core::{Destination, GroupId, IdentityHash, Network as _, Priority, SendOptions};
use kouneli_types::limits::{ANNOUNCE_DATA_MAX, MTU};
use kouneli_wasm::BrowserNetwork;
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen_futures::future_to_promise;

use super::{
    Keep, KouneliAnnounces, KouneliGroupReceipt, KouneliInbound, KouneliReceipt, aspect, capped,
    error, hash, number, object, payload, size, whole,
};
use crate::kinds;

/// A node's §12 API. It keeps the node running while it is held.
#[wasm_bindgen]
#[derive(Clone, Debug)]
pub struct KouneliNetwork {
    node: Keep,
    network: BrowserNetwork,
}

impl KouneliNetwork {
    pub(super) fn new(node: Keep) -> Self {
        let network = node.network();
        Self { node, network }
    }
}

#[wasm_bindgen]
impl KouneliNetwork {
    /// This node's identity hash, 16 bytes.
    #[wasm_bindgen(js_name = localIdentity)]
    pub fn local_identity(&self) -> Vec<u8> {
        self.network.local_identity().as_bytes().to_vec()
    }

    /// The largest payload `to` accepts, in bytes.
    ///
    /// # Errors
    ///
    /// `invalid_input` if `to` isn't a 16-byte `Uint8Array`.
    #[wasm_bindgen(js_name = maxPayload)]
    pub fn max_payload(&self, to: &JsValue) -> Result<f64, JsValue> {
        let to = Destination::from_bytes(hash(to, "a destination")?);
        Ok(size(self.network.max_payload(&to)))
    }

    /// Sends `payload` to `to` in `class`, a §11 class by name. Resolves
    /// to a `KouneliReceipt`; rejects with §12's send errors, or
    /// `invalid_input` for an argument of the wrong type or size.
    pub fn send(&self, to: &JsValue, class: &JsValue, payload: &JsValue) -> Promise {
        self.send_with(to, class, payload, &JsValue::from_f64(0.0))
    }

    /// As `send`, held for up to `holdMs` milliseconds and sent again when
    /// `to` appears, until delivered or the hold ends (ADR 0012). A hold of
    /// zero is `send`; one above seven days is held to seven days.
    #[wasm_bindgen(js_name = sendWith)]
    pub fn send_with(
        &self,
        to: &JsValue,
        class: &JsValue,
        payload: &JsValue,
        hold_ms: &JsValue,
    ) -> Promise {
        let args = self.send_args(to, class, payload, hold_ms);
        let keep = self.clone();
        future_to_promise(async move {
            let (to, class, payload, hold) = args?;
            let options = SendOptions::new().hold(Duration::from_millis(hold));
            let sent = keep.network.send_with(&to, class, payload, &options).await;
            sent.map(|r| KouneliReceipt::new(r, keep.node).into())
                .map_err(|e| error(kinds::send(&e), &e.to_string()))
        })
    }

    /// Holds a group of `members`, 16-byte destinations, and returns its id,
    /// the same on every node.
    ///
    /// # Errors
    ///
    /// `invalid_input`, `empty`, `too_many_members`, `too_many_groups` or
    /// `closed`.
    #[wasm_bindgen(js_name = defineGroup)]
    pub fn define_group(&self, members: &Array) -> Result<Vec<u8>, JsValue> {
        let members = members
            .iter()
            .map(|member| Ok(Destination::from_bytes(hash(&member, "a member")?)))
            .collect::<Result<Vec<_>, JsValue>>()?;
        let group = self.network.define_group(&members);
        group
            .map(|id| id.as_bytes().to_vec())
            .map_err(|e| error(kinds::group(&e), &e.to_string()))
    }

    /// Stops holding `group`; an unknown one does nothing.
    ///
    /// # Errors
    ///
    /// `invalid_input` if `group` isn't a 16-byte `Uint8Array`.
    #[wasm_bindgen(js_name = forgetGroup)]
    pub fn forget_group(&self, group: &JsValue) -> Result<(), JsValue> {
        self.network
            .forget_group(&GroupId::from_bytes(hash(group, "a group")?));
        Ok(())
    }

    /// Sends to every member of `group` but this node's own destinations.
    /// Resolves to a `KouneliGroupReceipt`; rejects with `unknown_group`,
    /// `closed`, `payload_too_large` or `invalid_input`.
    #[wasm_bindgen(js_name = sendGroup)]
    pub fn send_group(&self, group: &JsValue, class: &JsValue, data: &JsValue) -> Promise {
        let args = (|| {
            let group = GroupId::from_bytes(hash(group, "a group")?);
            Ok::<_, JsValue>((group, super::class(class)?, payload(data, MTU)?))
        })();
        let keep = self.clone();
        future_to_promise(async move {
            let (group, class, payload) = args?;
            let sent = keep.network.send_group(&group, class, payload).await;
            sent.map(|r| KouneliGroupReceipt::new(r, keep.node).into())
                .map_err(|e| error(kinds::send(&e), &e.to_string()))
        })
    }

    /// A bounded stream of what arrives for `aspect`. It keeps the node
    /// running while it is held.
    ///
    /// # Errors
    ///
    /// `invalid_aspect`.
    pub fn subscribe(&self, name: &str) -> Result<KouneliInbound, JsValue> {
        let stream = self.network.subscribe(&aspect(name)?);
        Ok(KouneliInbound::new(stream, Rc::clone(&self.node)))
    }

    /// Sets the data the node's announces for `aspect` carry.
    ///
    /// # Errors
    ///
    /// `invalid_aspect`, `invalid_input`, or §12's announce data errors.
    #[wasm_bindgen(js_name = setAnnounceData)]
    pub fn set_announce_data(&self, name: &str, data: &JsValue) -> Result<(), JsValue> {
        let aspect = aspect(name)?;
        let data = capped(data, ANNOUNCE_DATA_MAX)?;
        let set = self.network.set_announce_data(&aspect, data);
        set.map_err(|e| error(kinds::announce(&e), &e.to_string()))
    }

    /// A bounded stream of the announces the node hears for `aspect`. It
    /// keeps the node running while it is held.
    ///
    /// # Errors
    ///
    /// `invalid_aspect`, or §12's announce data errors.
    pub fn announces(&self, name: &str) -> Result<KouneliAnnounces, JsValue> {
        let stream = self.network.announces(&aspect(name)?);
        stream
            .map(|s| KouneliAnnounces::new(s, Rc::clone(&self.node)))
            .map_err(|e| error(kinds::announce(&e), &e.to_string()))
    }

    /// `{ lossPpm, rttUs, capacityBps }` for the link to `peer`, an
    /// identity hash, or `undefined` if there is none. `capacityBps` may be
    /// `undefined`.
    ///
    /// # Errors
    ///
    /// `invalid_input` if `peer` isn't a 16-byte `Uint8Array`.
    #[wasm_bindgen(js_name = linkQuality)]
    pub fn link_quality(&self, peer: &JsValue) -> Result<JsValue, JsValue> {
        let peer = IdentityHash::from_bytes(hash(peer, "an identity")?);
        let Some(quality) = self.network.link_quality(&peer) else {
            return Ok(JsValue::UNDEFINED);
        };
        Ok(object(&[
            ("lossPpm", number(u64::from(quality.loss_ppm))),
            ("rttUs", number(quality.rtt_us)),
            (
                "capacityBps",
                quality.capacity_bps.map_or(JsValue::UNDEFINED, number),
            ),
        ]))
    }
}

type SendArgs = (Destination, Priority, Bytes, u64);

impl KouneliNetwork {
    /// The send's arguments, checked: a payload over the destination's
    /// limit isn't copied.
    fn send_args(
        &self,
        to: &JsValue,
        class: &JsValue,
        data: &JsValue,
        hold_ms: &JsValue,
    ) -> Result<SendArgs, JsValue> {
        let to = Destination::from_bytes(hash(to, "a destination")?);
        let class = super::class(class)?;
        let hold = whole(hold_ms, "holdMs")?;
        let payload = payload(data, self.network.max_payload(&to))?;
        Ok((to, class, payload, hold))
    }
}
