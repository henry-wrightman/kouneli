//! The Web Lock on a kept identity (ADR 0014 decision 5, D141): one engine
//! at a time runs an identity, across the origin's tabs and workers, so
//! its emission times still increase (spec §8). The browser releases it
//! when the holder lets go or its page closes.
//!
//! `web-sys` offers Web Locks only behind an unstable flag, so this calls
//! `navigator.locks.request` by name.

use js_sys::{Function, Object, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use super::store::promise_parts;

/// Why the lock wasn't taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LockError {
    /// The page has no Web Locks.
    Missing,
    /// Another tab or worker holds it, and the caller wouldn't wait.
    Held,
    /// The browser refused the request.
    Failed,
}

/// A Web Lock held until this is dropped.
pub(crate) struct IdentityLock {
    release: Function,
}

impl IdentityLock {
    /// Takes the exclusive lock `name`. With `wait`, waits for whoever
    /// holds it to let go; without, fails at once if anyone does.
    pub(crate) async fn take(name: &str, wait: bool) -> Result<Self, LockError> {
        let navigator =
            Reflect::get(&js_sys::global(), &"navigator".into()).map_err(|_| LockError::Missing)?;
        let locks = Reflect::get(&navigator, &"locks".into())
            .ok()
            .filter(JsValue::is_object)
            .ok_or(LockError::Missing)?;
        let request = Reflect::get(&locks, &"request".into())
            .ok()
            .and_then(|f| f.dyn_into::<Function>().ok())
            .ok_or(LockError::Missing)?;
        // Held while the promise the callback returns is pending.
        let (held, release, _) = promise_parts().ok_or(LockError::Failed)?;
        let (granted, grant, refuse) = promise_parts().ok_or(LockError::Failed)?;
        let callback = Closure::once_into_js(move |lock: JsValue| -> JsValue {
            let got = !lock.is_null();
            let _ = grant.call1(&JsValue::NULL, &JsValue::from_bool(got));
            if got { held.into() } else { JsValue::UNDEFINED }
        });
        let options = Object::new();
        Reflect::set(&options, &"ifAvailable".into(), &JsValue::from_bool(!wait))
            .map_err(|_| LockError::Failed)?;
        let requested = request
            .call3(&locks, &name.into(), &options, &callback)
            .map_err(|_| LockError::Failed)?;
        // A request the browser refuses rejects without calling back.
        let catch = Reflect::get(&requested, &"catch".into())
            .ok()
            .and_then(|f| f.dyn_into::<Function>().ok())
            .ok_or(LockError::Failed)?;
        catch
            .call1(&requested, &refuse)
            .map_err(|_| LockError::Failed)?;
        // Dropped unheld, it lets go at once, even if the browser grants
        // the lock after a caller has stopped waiting.
        let lock = Self { release };
        let got = JsFuture::from(granted)
            .await
            .map_err(|_| LockError::Failed)?;
        if got.as_bool() == Some(true) {
            Ok(lock)
        } else {
            Err(LockError::Held)
        }
    }
}

impl Drop for IdentityLock {
    fn drop(&mut self) {
        let _ = self.release.call0(&JsValue::NULL);
    }
}
