//! Any bytes as a control frame body (decision register D36): parsing never
//! panics, and whatever parses re-encodes to the same bytes.

#![no_main]

use kounelid::control::{Request, Response};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|body: &[u8]| {
    if let Ok(request) = Request::decode(body) {
        assert_eq!(request.encode(), body);
    }
    if let Ok(answer) = Response::decode(body) {
        assert_eq!(answer.encode(), body);
    }
});
