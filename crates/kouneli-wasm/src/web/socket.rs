//! The browser's WebSocket to the gateway (ADR 0014 decision 3): each binary
//! message is one packet of at most the MTU. A text message, or a larger
//! one, closes the connection, as the gateway's side does.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use js_sys::{ArrayBuffer, Uint8Array};
use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{BinaryType, Event, MessageEvent, WebSocket};

use crate::drive::Connection;
use crate::signal::Signal;

/// The packets kept for the driver: more are dropped and counted until it
/// takes them.
const INBOX_MAX: usize = 256;

/// Bytes the browser may buffer for sending before frames wait in the
/// engine instead.
const BUFFERED_MAX: u32 = 8_000;

/// What the socket's callbacks share with it.
#[derive(Default)]
struct State {
    open: Cell<bool>,
    closed: Cell<bool>,
    inbox: RefCell<VecDeque<Vec<u8>>>,
    overflowed: Cell<u64>,
}

/// The callbacks, kept alive while the socket is.
struct Handlers {
    _open: Closure<dyn FnMut(Event)>,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _close: Closure<dyn FnMut(Event)>,
}

/// One WebSocket to a gateway.
pub(crate) struct Socket {
    id: InterfaceId,
    ws: WebSocket,
    state: Rc<State>,
    _handlers: Handlers,
}

impl Socket {
    /// Opens a WebSocket to `url` as interface `id`, raising `signal`
    /// whenever it opens, hears a packet or closes.
    pub(crate) fn open(url: &str, id: InterfaceId, signal: &Arc<Signal>) -> Result<Self, JsValue> {
        let ws = WebSocket::new(url)?;
        ws.set_binary_type(BinaryType::Arraybuffer);
        let state = Rc::new(State::default());
        let handlers = Handlers::attach(&ws, &state, signal);
        Ok(Self {
            id,
            ws,
            state,
            _handlers: handlers,
        })
    }
}

impl Handlers {
    fn attach(ws: &WebSocket, state: &Rc<State>, signal: &Arc<Signal>) -> Self {
        let (s, raise) = (Rc::clone(state), Arc::clone(signal));
        let open = Closure::new(move |_: Event| {
            s.open.set(!s.closed.get());
            raise.raise();
        });
        let (s, raise) = (Rc::clone(state), Arc::clone(signal));
        let close = Closure::new(move |_: Event| {
            s.closed.set(true);
            raise.raise();
        });
        let (s, raise, socket) = (Rc::clone(state), Arc::clone(signal), ws.clone());
        let message = Closure::new(move |event: MessageEvent| {
            if !take_message(&s, &event.data()) {
                s.closed.set(true);
                let _ = socket.close();
            }
            raise.raise();
        });
        ws.set_onopen(Some(open.as_ref().unchecked_ref()));
        ws.set_onmessage(Some(message.as_ref().unchecked_ref()));
        ws.set_onclose(Some(close.as_ref().unchecked_ref()));
        ws.set_onerror(Some(close.as_ref().unchecked_ref()));
        Self {
            _open: open,
            _message: message,
            _close: close,
        }
    }
}

/// Keeps a binary message of at most the MTU, or counts it if the inbox
/// is full. False for anything else, which closes the connection.
fn take_message(state: &State, data: &JsValue) -> bool {
    if state.closed.get() {
        return true;
    }
    let Some(buffer) = data.dyn_ref::<ArrayBuffer>() else {
        return false;
    };
    if usize::try_from(buffer.byte_length()).map_or(true, |len| len > MTU) {
        return false;
    }
    let bytes = Uint8Array::new(buffer);
    let mut inbox = state.inbox.borrow_mut();
    if inbox.len() >= INBOX_MAX {
        state
            .overflowed
            .set(state.overflowed.get().saturating_add(1));
    } else {
        inbox.push_back(bytes.to_vec());
    }
    true
}

impl Connection for Socket {
    fn id(&self) -> InterfaceId {
        self.id
    }

    fn is_open(&self) -> bool {
        self.state.open.get() && !self.state.closed.get()
    }

    fn is_closed(&self) -> bool {
        self.state.closed.get()
    }

    fn has_room(&self) -> bool {
        self.is_open() && self.ws.buffered_amount() < BUFFERED_MAX
    }

    fn send(&self, frame: &[u8]) -> bool {
        self.is_open() && self.ws.send_with_u8_array(frame).is_ok()
    }

    fn take(&self) -> Vec<Vec<u8>> {
        self.state.inbox.borrow_mut().drain(..).collect()
    }

    fn overflowed(&self) -> u64 {
        self.state.overflowed.get()
    }

    fn close(&self) {
        self.state.closed.set(true);
        self.ws.set_onopen(None);
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        self.ws.set_onerror(None);
        let _ = self.ws.close();
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use js_sys::ArrayBuffer;
    use kouneli_types::limits::MTU;
    use wasm_bindgen::JsValue;
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::{INBOX_MAX, State, take_message};

    fn bytes(len: usize) -> JsValue {
        ArrayBuffer::new(u32::try_from(len).unwrap()).into()
    }

    #[wasm_bindgen_test]
    fn a_binary_message_of_at_most_the_mtu_is_kept() {
        let state = State::default();
        assert!(take_message(&state, &bytes(MTU)));
        assert!(take_message(&state, &bytes(1)));
        let kept: Vec<usize> = state.inbox.borrow().iter().map(Vec::len).collect();
        assert_eq!(kept, [MTU, 1]);
    }

    #[wasm_bindgen_test]
    fn text_and_larger_messages_close_the_connection() {
        let state = State::default();
        assert!(!take_message(&state, &bytes(MTU + 1)));
        assert!(!take_message(&state, &JsValue::from_str("hello")));
        assert!(state.inbox.borrow().is_empty());
    }

    #[wasm_bindgen_test]
    fn a_full_inbox_counts_what_it_drops() {
        let state = State::default();
        for _ in 0..=INBOX_MAX {
            assert!(take_message(&state, &bytes(10)));
        }
        assert_eq!(state.inbox.borrow().len(), INBOX_MAX);
        assert_eq!(state.overflowed.get(), 1);
    }

    #[wasm_bindgen_test]
    fn nothing_is_kept_once_closed() {
        let state = State::default();
        state.closed.set(true);
        assert!(take_message(&state, &JsValue::from_str("late")));
        assert!(state.inbox.borrow().is_empty());
    }
}
