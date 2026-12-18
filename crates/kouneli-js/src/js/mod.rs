//! The JavaScript classes, and the helpers that build what they hand out
//! and check what they take: errors with a `kind`, plain objects, byte
//! arrays and whole numbers.

mod network;
mod node;
mod receipts;
mod streams;

use std::rc::Rc;

use bytes::Bytes;
use js_sys::{Error, Object, Reflect, Uint8Array};
use kouneli_core::{Aspect, Priority};
use kouneli_wasm::BrowserNode;
use wasm_bindgen::{JsCast, JsValue};

use crate::kinds::{self, Extra, Kind};

pub use network::KouneliNetwork;
pub use node::KouneliNode;
pub use receipts::{KouneliGroupReceipt, KouneliReceipt};
pub use streams::{KouneliAnnounces, KouneliInbound};

/// The node, shared by every object that came from it: it runs while any
/// of them is held (D140).
type Keep = Rc<BrowserNode>;

/// An `Error` named `KouneliError` whose `kind` is `kind`, with what it
/// carries as `max` or `class`.
fn error((kind, extra): Kind, message: &str) -> JsValue {
    let error = Error::new(message);
    error.set_name("KouneliError");
    set(&error, "kind", &JsValue::from_str(kind));
    match extra {
        Extra::None => {}
        Extra::Max(max) => set(&error, "max", &JsValue::from_f64(size(max))),
        Extra::Class(class) => set(&error, "class", &JsValue::from_str(class.name())),
    }
    error.into()
}

/// An `invalid_input` error: an argument JavaScript passed was malformed.
fn invalid(message: &str) -> JsValue {
    error(("invalid_input", Extra::None), message)
}

/// Sets `key` on `target`; a plain object always takes it.
fn set(target: &JsValue, key: &str, value: &JsValue) {
    let _ = Reflect::set(target, &JsValue::from_str(key), value);
}

/// A plain object with `fields`.
fn object(fields: &[(&str, JsValue)]) -> JsValue {
    let object = JsValue::from(Object::new());
    for (key, value) in fields {
        set(&object, key, value);
    }
    object
}

fn bytes(bytes: &[u8]) -> JsValue {
    Uint8Array::from(bytes).into()
}

fn number(n: u64) -> JsValue {
    JsValue::from_f64(kinds::number(n))
}

fn size(n: usize) -> f64 {
    kinds::number(u64::try_from(n).unwrap_or(u64::MAX))
}

/// A copy of `value`, which must be a `Uint8Array`: a new array of its
/// own, so a subclass or proxy can't change its length under the copy.
fn array(value: &JsValue, what: &str) -> Result<Uint8Array, JsValue> {
    if value.has_type::<Uint8Array>() {
        Ok(Uint8Array::new(value))
    } else {
        Err(invalid(&format!("{what} is a Uint8Array")))
    }
}

/// `value` as a 16-byte hash.
fn hash(value: &JsValue, what: &str) -> Result<[u8; 16], JsValue> {
    let array = array(value, what)?;
    if array.length() != 16 {
        return Err(invalid(&format!("{what} is 16 bytes")));
    }
    let mut hash = [0; 16];
    array.copy_to(&mut hash);
    Ok(hash)
}

/// `value` as bytes, or `payload_too_large` past `max`.
fn payload(value: &JsValue, max: usize) -> Result<Bytes, JsValue> {
    let array = array(value, "a payload")?;
    if usize::try_from(array.length()).map_or(true, |len| len > max) {
        return Err(error(
            ("payload_too_large", Extra::Max(max)),
            "payload too large",
        ));
    }
    Ok(Bytes::from(array.to_vec()))
}

/// `value` as bytes, but no more than `cap` and one: enough for the node
/// to refuse it as too large, in its own order of checks.
fn capped(value: &JsValue, cap: usize) -> Result<Bytes, JsValue> {
    let array = array(value, "data")?;
    let end = u32::try_from(cap.saturating_add(1)).unwrap_or(u32::MAX);
    Ok(Bytes::from(array.subarray(0, end).to_vec()))
}

/// `value` as a whole number from 0 to 2^53 - 1.
fn whole(value: &JsValue, what: &str) -> Result<u64, JsValue> {
    value
        .as_f64()
        .and_then(kinds::whole)
        .ok_or_else(|| invalid(&format!("{what} is a whole number")))
}

fn class(value: &JsValue) -> Result<Priority, JsValue> {
    value
        .as_string()
        .and_then(|name| kinds::priority(&name))
        .ok_or_else(|| invalid("a class is control, consensus, payment, sync or bulk"))
}

fn aspect(name: &str) -> Result<Aspect, JsValue> {
    Aspect::new(name).map_err(|e| error(("invalid_aspect", Extra::None), &e.to_string()))
}
