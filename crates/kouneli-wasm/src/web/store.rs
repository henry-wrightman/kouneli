//! A kept identity's storage (ADR 0014 decision 5, D141): its keys and the
//! last emission time stored, each a record under the identity's name in
//! the origin's IndexedDB. Writes ask for strict durability, so a write
//! counts as done only once the browser has flushed it, where the browser
//! honours that.

use js_sys::{Function, Object, Promise, Reflect, Uint8Array};
use kouneli_node::{SECRET_KEY_LEN, Zeroizing};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{IdbDatabase, IdbFactory, IdbObjectStore, IdbRequest, IdbTransaction};

use crate::kept::{parse_time, time_text};

/// The database every kept identity shares, and its version. A name of its
/// own, so another library's `kouneli` database isn't taken for it.
const DATABASE: &str = "kouneli.identities";
const VERSION: u32 = 1;

/// The object stores: secret keys, and emission times.
const KEYS: &str = "keys";
const EMISSION: &str = "emission";

/// Why storage failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StoreError {
    /// The page has no IndexedDB.
    Missing,
    /// Opening, reading or writing failed.
    Failed,
    /// A record isn't keys or a time. It is reported, never replaced.
    Malformed,
}

/// One kept identity's records.
pub(crate) struct Store {
    db: IdbDatabase,
    name: JsValue,
    /// Closes the connection when another tab deletes or upgrades the
    /// database, so it isn't held up for as long as the node runs.
    _on_change: Closure<dyn FnMut()>,
}

impl Store {
    /// Opens the database, creating its stores the first time.
    pub(crate) async fn open(name: &str) -> Result<Self, StoreError> {
        let factory = Reflect::get(&js_sys::global(), &"indexedDB".into())
            .ok()
            .and_then(|f| f.dyn_into::<IdbFactory>().ok())
            .ok_or(StoreError::Missing)?;
        let request = factory
            .open_with_u32(DATABASE, VERSION)
            .map_err(|_| StoreError::Failed)?;
        let opening = request.clone();
        // Kept until the request settles, after which it can't be called.
        let upgrade = Closure::<dyn FnMut(JsValue)>::once(move |_: JsValue| {
            if let Some(db) = opening
                .result()
                .ok()
                .and_then(|r| r.dyn_into::<IdbDatabase>().ok())
            {
                let _ = db.create_object_store(KEYS);
                let _ = db.create_object_store(EMISSION);
            }
        });
        request.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
        let opened = settle(&request).await;
        request.set_onupgradeneeded(None);
        drop(upgrade);
        let db = opened?
            .dyn_into::<IdbDatabase>()
            .map_err(|_| StoreError::Failed)?;
        // Closed, the node's writes fail and its announces wait (D58).
        let closing = db.clone();
        let on_change = Closure::<dyn FnMut()>::new(move || closing.close());
        db.set_onversionchange(Some(on_change.as_ref().unchecked_ref()));
        Ok(Self {
            db,
            name: JsValue::from_str(name),
            _on_change: on_change,
        })
    }

    /// The keys stored, if any.
    pub(crate) async fn keys(&self) -> Result<Option<Zeroizing<[u8; SECRET_KEY_LEN]>>, StoreError> {
        let value = self.read(KEYS).await?;
        if value.is_undefined() {
            return Ok(None);
        }
        let array = value
            .dyn_into::<Uint8Array>()
            .map_err(|_| StoreError::Malformed)?;
        if usize::try_from(array.length()).ok() != Some(SECRET_KEY_LEN) {
            return Err(StoreError::Malformed);
        }
        let mut bytes = Zeroizing::new([0_u8; SECRET_KEY_LEN]);
        array.copy_to(bytes.as_mut_slice());
        Ok(Some(bytes))
    }

    /// The last emission time stored, or 0 if none is.
    pub(crate) async fn time(&self) -> Result<u64, StoreError> {
        let value = self.read(EMISSION).await?;
        if value.is_undefined() {
            return Ok(0);
        }
        value
            .as_string()
            .as_deref()
            .and_then(parse_time)
            .ok_or(StoreError::Malformed)
    }

    /// Stores new keys.
    pub(crate) async fn put_keys(&self, secret: &[u8; SECRET_KEY_LEN]) -> Result<(), StoreError> {
        self.write(KEYS, &Uint8Array::from(secret.as_slice()).into())
            .await
    }

    /// Stores emission time `time`.
    pub(crate) async fn put_time(&self, time: u64) -> Result<(), StoreError> {
        self.write(EMISSION, &JsValue::from_str(&time_text(time)))
            .await
    }

    async fn read(&self, store: &str) -> Result<JsValue, StoreError> {
        let (_, records) = self.transaction(store, "readonly")?;
        let request = records.get(&self.name).map_err(|_| StoreError::Failed)?;
        settle(&request).await
    }

    /// Puts `value` under the name, and waits until the transaction is
    /// done: flushed, where the browser honours strict durability.
    async fn write(&self, store: &str, value: &JsValue) -> Result<(), StoreError> {
        let (transaction, records) = self.transaction(store, "readwrite")?;
        records
            .put_with_key(value, &self.name)
            .map_err(|_| StoreError::Failed)?;
        let (done, resolve, reject) = promise_parts().ok_or(StoreError::Failed)?;
        transaction.set_oncomplete(Some(&resolve));
        transaction.set_onerror(Some(&reject));
        transaction.set_onabort(Some(&reject));
        JsFuture::from(done)
            .await
            .map(drop)
            .map_err(|_| StoreError::Failed)
    }

    /// A transaction on `store`, asking for strict durability. `web-sys`
    /// offers that option only behind an unstable flag, so it is called by
    /// name; a browser that doesn't know the option ignores it.
    fn transaction(
        &self,
        store: &str,
        mode: &str,
    ) -> Result<(IdbTransaction, IdbObjectStore), StoreError> {
        let options = Object::new();
        Reflect::set(&options, &"durability".into(), &"strict".into())
            .map_err(|_| StoreError::Failed)?;
        let open = Reflect::get(&self.db, &"transaction".into())
            .ok()
            .and_then(|f| f.dyn_into::<Function>().ok())
            .ok_or(StoreError::Failed)?;
        let transaction = open
            .call3(&self.db, &store.into(), &mode.into(), &options)
            .ok()
            .and_then(|t| t.dyn_into::<IdbTransaction>().ok())
            .ok_or(StoreError::Failed)?;
        let records = transaction
            .object_store(store)
            .map_err(|_| StoreError::Failed)?;
        Ok((transaction, records))
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.db.close();
    }
}

/// What `request` gives once it succeeds.
async fn settle(request: &IdbRequest) -> Result<JsValue, StoreError> {
    let (done, resolve, reject) = promise_parts().ok_or(StoreError::Failed)?;
    request.set_onsuccess(Some(&resolve));
    request.set_onerror(Some(&reject));
    JsFuture::from(done).await.map_err(|_| StoreError::Failed)?;
    request.result().map_err(|_| StoreError::Failed)
}

/// A pending promise, with the functions that resolve and reject it.
pub(super) fn promise_parts() -> Option<(Promise, Function, Function)> {
    let mut parts = None;
    // The executor runs before `new` returns.
    let promise = Promise::new(&mut |resolve, reject| parts = Some((resolve, reject)));
    parts.map(|(resolve, reject)| (promise, resolve, reject))
}
