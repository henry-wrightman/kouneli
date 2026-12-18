//! The page's clock and the driver's timer, wherever the page runs: a
//! window, a worker or Node. The engine's clock is `performance.now()`,
//! which only goes forward; `Date.now()` gives only the Unix time emission
//! times need (ADR 0014 decision 5, D58).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use js_sys::{Function, Reflect};
use kouneli_node::Millis;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::Performance;

use crate::signal::Signal;

/// The longest timer browsers keep: a longer one fires at once.
const TIMER_MAX_MS: u32 = 2_147_483_647;

thread_local! {
    static PERFORMANCE: Option<Performance> = global("performance").and_then(|v| v.dyn_into().ok());
    static SET_TIMEOUT: Option<Function> = global("setTimeout").and_then(|v| v.dyn_into().ok());
    static CLEAR_TIMEOUT: Option<Function> = global("clearTimeout").and_then(|v| v.dyn_into().ok());
    static LAST: Cell<u64> = const { Cell::new(0) };
}

fn global(name: &str) -> Option<JsValue> {
    Reflect::get(&js_sys::global(), &JsValue::from_str(name))
        .ok()
        .filter(|value| !value.is_undefined() && !value.is_null())
}

/// Whether the page has the clock and timers a node needs.
pub(crate) fn available() -> bool {
    PERFORMANCE.with(Option::is_some)
        && SET_TIMEOUT.with(Option::is_some)
        && CLEAR_TIMEOUT.with(Option::is_some)
}

/// The time now, in whole milliseconds since the page started. It never
/// goes back, whatever the page's clock reads.
pub(crate) fn now() -> Millis {
    let read = PERFORMANCE.with(|p| p.as_ref().map_or(0, |p| whole_ms(p.now())));
    LAST.with(|last| {
        let time = last.get().max(read);
        last.set(time);
        Millis(time)
    })
}

/// Unix time in seconds, or `None` if the page's clock is before 1970.
pub(crate) fn unix_now() -> Option<u64> {
    let ms = js_sys::Date::now();
    (ms.is_finite() && ms >= 0.0).then(|| whole_ms(ms).checked_div(1_000).unwrap_or(0))
}

/// The driver's one timer: it raises the driver's signal when it fires.
/// Asking for a later time than it is set for changes nothing, and an
/// earlier one replaces it, so at most one browser timer is ever armed.
pub(crate) struct Timer {
    /// When it fires, and the browser's handle for it.
    armed: Rc<Cell<Option<Millis>>>,
    handle: Cell<Option<JsValue>>,
    fire: Closure<dyn FnMut()>,
    /// Browser timers set, for the tests.
    set: Cell<u64>,
}

impl Timer {
    pub(crate) fn new(signal: &Arc<Signal>) -> Self {
        let armed: Rc<Cell<Option<Millis>>> = Rc::default();
        let (fired, raise) = (Rc::clone(&armed), Arc::clone(signal));
        let fire = Closure::new(move || {
            fired.set(None);
            raise.raise();
        });
        Self {
            armed,
            handle: Cell::new(None),
            fire,
            set: Cell::new(0),
        }
    }

    /// Makes sure the timer fires `wait` from now or sooner.
    pub(crate) fn arm(&self, wait: Millis) {
        let ms = u32::try_from(wait.0).unwrap_or(u32::MAX).min(TIMER_MAX_MS);
        let at = Millis(now().0.saturating_add(u64::from(ms)));
        if self.armed.get().is_some_and(|armed| armed <= at) {
            return;
        }
        self.clear();
        let callback: &Function = self.fire.as_ref().unchecked_ref();
        let handle = SET_TIMEOUT.with(|set| {
            set.as_ref().and_then(|set| {
                set.call2(&js_sys::global(), callback, &JsValue::from(ms))
                    .ok()
            })
        });
        if handle.is_some() {
            self.armed.set(Some(at));
            self.set.set(self.set.get().saturating_add(1));
        }
        self.handle.set(handle);
    }

    /// Browser timers set so far.
    #[cfg(test)]
    pub(crate) fn set_count(&self) -> u64 {
        self.set.get()
    }

    /// Stops the timer, if it is set.
    pub(crate) fn clear(&self) {
        self.armed.set(None);
        if let Some(handle) = self.handle.take() {
            CLEAR_TIMEOUT.with(|clear| {
                if let Some(clear) = clear {
                    let _ = clear.call1(&js_sys::global(), &handle);
                }
            });
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.clear();
    }
}

/// `ms` in whole milliseconds: 0 if negative or not a number.
#[expect(
    clippy::as_conversions,
    reason = "no lossless conversion from f64 exists; `as` saturates, and `ms` is checked finite and positive first"
)]
fn whole_ms(ms: f64) -> u64 {
    if ms.is_finite() && ms > 0.0 {
        ms as u64
    } else {
        0
    }
}
