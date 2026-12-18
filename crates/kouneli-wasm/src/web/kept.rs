//! A kept identity in the page (ADR 0014 decision 5, D141): its Web Lock
//! taken first, then its keys read or made, then the emission time each
//! announce waits for written before it leaves (spec §8).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use js_sys::Reflect;
use kouneli_node::{EMISSION_RETRY, Engine, IdentityKeys, Millis};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use super::lock::{IdentityLock, LockError};
use super::store::{Store, StoreError};
use super::{Inner, StartError, time};
use crate::kept::{lock_name, valid_name};

/// What a node running a kept identity holds.
pub(super) struct Kept {
    store: Store,
    /// Shared with a write in flight, so the lock outlasts it.
    lock: RefCell<Option<Rc<IdentityLock>>>,
    writing: Cell<bool>,
    retry_at: Cell<Millis>,
    failures: Cell<u64>,
    persisted: Rc<Cell<Option<bool>>>,
}

/// The kept identity `name`, with its keys and the last time stored.
pub(super) async fn open(name: &str, wait: bool) -> Result<(Kept, IdentityKeys, u64), StartError> {
    if !valid_name(name) {
        return Err(StartError::Name);
    }
    let lock = IdentityLock::take(&lock_name(name), wait)
        .await
        .map_err(|error| match error {
            LockError::Missing => StartError::NoStorage,
            LockError::Held => StartError::Held,
            LockError::Failed => StartError::Storage,
        })?;
    let store = Store::open(name).await.map_err(storage)?;
    // Before any keys are made, so a malformed time makes none.
    let stored = store.time().await.map_err(storage)?;
    let keys = match store.keys().await.map_err(storage)? {
        Some(secret) => IdentityKeys::from_secret_bytes(&secret),
        None => {
            let keys = IdentityKeys::generate().map_err(|_| StartError::Random)?;
            store
                .put_keys(&keys.to_secret_bytes())
                .await
                .map_err(storage)?;
            keys
        }
    };
    let kept = Kept {
        store,
        lock: RefCell::new(Some(Rc::new(lock))),
        writing: Cell::new(false),
        retry_at: Cell::new(Millis(0)),
        failures: Cell::new(0),
        persisted: Rc::new(Cell::new(None)),
    };
    ask_to_persist(&kept.persisted);
    Ok((kept, keys, stored))
}

impl Kept {
    /// Writes that failed.
    pub(super) fn failures(&self) -> u64 {
        self.failures.get()
    }

    /// Whether the browser keeps the origin's storage until the user clears
    /// it, once it has answered.
    pub(super) fn persisted(&self) -> Option<bool> {
        self.persisted.get()
    }

    /// Lets go of the lock once any write in flight is done.
    pub(super) fn release(&self) {
        self.lock.borrow_mut().take();
    }
}

fn storage(error: StoreError) -> StartError {
    match error {
        StoreError::Missing => StartError::NoStorage,
        StoreError::Failed => StartError::Storage,
        StoreError::Malformed => StartError::Malformed,
    }
}

/// Asks the browser to keep the origin's storage, unless it already does,
/// without waiting: a browser may ask the user first.
fn ask_to_persist(answer: &Rc<Cell<Option<bool>>>) {
    let manager = Reflect::get(&js_sys::global(), &"navigator".into())
        .and_then(|n| Reflect::get(&n, &"storage".into()))
        .ok()
        .and_then(|s| s.dyn_into::<web_sys::StorageManager>().ok());
    let Some(manager) = manager else {
        answer.set(Some(false));
        return;
    };
    let answer = Rc::clone(answer);
    wasm_bindgen_futures::spawn_local(async move {
        let yes = |promise: Result<js_sys::Promise, _>| async move {
            let Ok(promise) = promise else {
                return false;
            };
            JsFuture::from(promise).await.ok().and_then(|v| v.as_bool()) == Some(true)
        };
        let kept = yes(manager.persisted()).await || yes(manager.persist()).await;
        answer.set(Some(kept));
    });
}

/// Starts writing the emission time `engine` waits for, unless a write is
/// in flight or one failed within [`EMISSION_RETRY`]. Frames wait in the
/// engine until it is done.
pub(super) fn store_due(inner: &Rc<Inner>, engine: &Engine, now: Millis) {
    let Some(kept) = inner.kept.as_ref() else {
        return;
    };
    let Some(time) = engine.emission_to_store() else {
        return;
    };
    let Some(lock) = kept.lock.borrow().clone() else {
        return;
    };
    if now < kept.retry_at.get() || kept.writing.replace(true) {
        return;
    }
    let inner = Rc::clone(inner);
    wasm_bindgen_futures::spawn_local(async move {
        let Some(kept) = inner.kept.as_ref() else {
            return;
        };
        let written = kept.store.put_time(time).await;
        kept.writing.set(false);
        if written.is_ok() {
            inner.network.backend().engine().emission_stored(time);
        } else {
            let failures = kept.failures.get().saturating_add(1);
            kept.failures.set(failures);
            kept.retry_at
                .set(Millis(time::now().0.saturating_add(EMISSION_RETRY.0)));
        }
        drop(lock);
        inner.signal.raise();
    });
}
