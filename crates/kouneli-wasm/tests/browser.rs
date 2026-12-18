//! Kept identities in a real browser (D141): IndexedDB and Web Locks,
//! which Node lacks. `just browser-test` runs these in headless Chrome.

#![cfg(target_arch = "wasm32")]

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

// In a test module, so Clippy lets the tests unwrap.
#[cfg(test)]
mod kept {
    use std::cell::Cell;
    use std::rc::Rc;

    use js_sys::{Function, Promise, Uint8Array};
    use kouneli_core::{Aspect, InboundConfig, Network as _};
    use kouneli_wasm::{BrowserNode, StartError};
    use wasm_bindgen::JsValue;
    use wasm_bindgen_futures::JsFuture;
    use wasm_bindgen_test::wasm_bindgen_test;

    async fn kept(name: &str, wait: bool) -> Result<BrowserNode, StartError> {
        BrowserNode::start_kept(name, wait, InboundConfig::default()).await
    }

    /// Runs `body` as an async JavaScript function of `args`.
    fn call(args: &str, body: &str, values: &[JsValue]) -> Promise {
        let body = format!("return (async () => {{ {body} }})();");
        let f = Function::new_with_args(args, &body);
        let array: js_sys::Array = values.iter().collect();
        f.apply(&JsValue::NULL, &array).unwrap().into()
    }

    async fn js(args: &str, body: &str, values: &[JsValue]) -> JsValue {
        JsFuture::from(call(args, body, values)).await.unwrap()
    }

    const OPEN: &str = "const open = () => new Promise((ok, no) => { \
        const r = indexedDB.open('kouneli.identities'); \
        r.onsuccess = () => ok(r.result); r.onerror = no; });";

    /// Keeps a write transaction on the emission times busy for `ms`, so
    /// the node's writes wait behind it.
    fn hold_emission_times(ms: u32) -> Promise {
        let body = format!(
            "{OPEN} const db = await open(); await new Promise((ok, no) => {{ \
             const t = db.transaction('emission', 'readwrite'); \
             const s = t.objectStore('emission'); const end = Date.now() + ms; \
             const spin = () => {{ if (Date.now() < end) s.get('-').onsuccess = spin; }}; \
             spin(); t.oncomplete = () => {{ db.close(); ok(); }}; t.onerror = no; }});"
        );
        call("ms", &body, &[ms.into()])
    }

    /// Deletes the database, as a page's "forget me" might.
    async fn delete_database() {
        let body = "await new Promise((ok, no) => { \
            const r = indexedDB.deleteDatabase('kouneli.identities'); \
            r.onsuccess = () => ok(); r.onerror = no; r.onblocked = no; });";
        js("", body, &[]).await;
    }

    /// The record `name` in `store`, read straight from IndexedDB.
    async fn record(store: &str, name: &str) -> JsValue {
        let body = format!(
            "{OPEN} const db = await open(); return await new Promise((ok, no) => {{ \
             const r = db.transaction(s).objectStore(s).get(n); \
             r.onsuccess = () => {{ db.close(); ok(r.result); }}; r.onerror = no; }});"
        );
        js("s, n", &body, &[store.into(), name.into()]).await
    }

    /// Puts `value` as the record `name` in `store`.
    async fn put(store: &str, name: &str, value: &JsValue) {
        let body = format!(
            "{OPEN} const db = await open(); await new Promise((ok, no) => {{ \
             const t = db.transaction(s, 'readwrite'); t.objectStore(s).put(v, n); \
             t.oncomplete = () => {{ db.close(); ok(); }}; t.onerror = no; }});"
        );
        let values = [store.into(), name.into(), value.clone()];
        js("s, n, v", &body, &values).await;
    }

    async fn sleep(ms: u32) {
        js(
            "ms",
            "await new Promise(ok => setTimeout(ok, ms));",
            &[ms.into()],
        )
        .await;
    }

    #[wasm_bindgen_test]
    async fn a_kept_identity_comes_back_after_a_restart() {
        let first = kept("restart", false).await.unwrap();
        let identity = first.network().local_identity();
        first.shutdown();
        let again = kept("restart", true).await.unwrap();
        assert_eq!(again.network().local_identity(), identity);
        let other = kept("restart-other", false).await.unwrap();
        assert_ne!(other.network().local_identity(), identity);
    }

    #[wasm_bindgen_test]
    async fn one_holder_at_a_time() {
        let first = kept("held", false).await.unwrap();
        assert_eq!(kept("held", false).await.err(), Some(StartError::Held));
        let started = Rc::new(Cell::new(false));
        let flag = Rc::clone(&started);
        let waiting = wasm_bindgen_futures::future_to_promise(async move {
            let second = kept("held", true)
                .await
                .map_err(|e| JsValue::from_str(&e.to_string()))?;
            flag.set(true);
            Ok(JsValue::from_str(&format!(
                "{:?}",
                second.network().local_identity()
            )))
        });
        sleep(100).await;
        assert!(!started.get(), "the waiter ran beside the holder");
        let identity = format!("{:?}", first.network().local_identity());
        first.shutdown();
        let second = JsFuture::from(waiting).await.unwrap();
        assert_eq!(second.as_string(), Some(identity));
    }

    #[wasm_bindgen_test]
    async fn bad_names_are_refused() {
        assert_eq!(kept("", false).await.err(), Some(StartError::Name));
        assert_eq!(kept("a\nb", false).await.err(), Some(StartError::Name));
        assert_eq!(
            kept(&"a".repeat(65), false).await.err(),
            Some(StartError::Name)
        );
    }

    #[wasm_bindgen_test]
    async fn malformed_keys_are_reported_and_kept() {
        kept("malformed", false).await.unwrap().shutdown();
        let short: JsValue = Uint8Array::from([1_u8, 2, 3].as_slice()).into();
        put("keys", "malformed", &short).await;
        assert_eq!(
            kept("malformed", true).await.err(),
            Some(StartError::Malformed)
        );
        let left: Uint8Array = record("keys", "malformed").await.into();
        assert_eq!(left.to_vec(), [1, 2, 3]);
        put("emission", "malformed-time", &JsValue::from_f64(5.0)).await;
        assert_eq!(
            kept("malformed-time", true).await.err(),
            Some(StartError::Malformed)
        );
        let time = record("emission", "malformed-time").await;
        assert_eq!(time.as_f64(), Some(5.0));
        assert!(record("keys", "malformed-time").await.is_undefined());
    }

    #[wasm_bindgen_test]
    async fn emission_times_are_stored_before_announces_and_resume() {
        let aspect = Aspect::new("ithrane.zone").unwrap();
        let listener = BrowserNode::start(InboundConfig::default()).unwrap();
        let heard = listener.network().announces(&aspect).unwrap();
        let first = kept("emission", false).await.unwrap();
        let held = hold_emission_times(500);
        sleep(50).await;
        first.register(&aspect);
        first.join(&listener).unwrap();
        sleep(250).await;
        assert!(heard.try_recv().is_none(), "announced before it was stored");
        JsFuture::from(held).await.unwrap();
        let before = heard.recv().await.unwrap().emission_time;
        let stored = record("emission", "emission").await.as_string().unwrap();
        let stored: u64 = stored.parse().unwrap();
        // Stored ahead of the time used (EMISSION_RESERVE).
        assert!(stored > before, "stored {stored}, announced {before}");
        assert_eq!(first.emission_writes_failed(), 0);
        while heard.try_recv().is_some() {}
        first.shutdown();
        let again = kept("emission", true).await.unwrap();
        again.register(&aspect);
        again.join(&listener).unwrap();
        let after = heard.recv().await.unwrap().emission_time;
        assert!(after > stored, "resumed at {after}, stored {stored}");
    }

    #[wasm_bindgen_test]
    async fn failed_writes_hold_announces_are_counted_and_retried() {
        let aspect = Aspect::new("ithrane.zone").unwrap();
        let listener = BrowserNode::start(InboundConfig::default()).unwrap();
        let heard = listener.network().announces(&aspect).unwrap();
        let node = kept("failing", false).await.unwrap();
        // The node lets go of the database, so its writes fail from now on.
        delete_database().await;
        node.register(&aspect);
        node.join(&listener).unwrap();
        sleep(2_500).await;
        assert!(heard.try_recv().is_none(), "announced with no time stored");
        let failed = node.emission_writes_failed();
        assert!(failed >= 2, "{failed} failed writes, so no retry");
    }
}
