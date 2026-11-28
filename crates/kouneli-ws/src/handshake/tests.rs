use super::{HEADERS_MAX, REQUEST_MAX, Refusal, read_upgrade};
use crate::Origins;

/// A browser's upgrade request, as RFC 6455 §1.3 has it, from a page on
/// this machine.
const BROWSER: [&str; 7] = [
    "GET /kouneli HTTP/1.1",
    "Host: zone.example:8080",
    "Upgrade: websocket",
    "Connection: Upgrade",
    "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==",
    "Sec-WebSocket-Version: 13",
    "Origin: http://localhost:8080",
];

fn request(lines: &[&str]) -> Vec<u8> {
    let mut text = lines.join("\r\n");
    text.push_str("\r\n\r\n");
    text.into_bytes()
}

/// The browser's request with the line that starts with `name` replaced by
/// `line`, or dropped.
fn with(name: &str, line: Option<&str>) -> Vec<u8> {
    let lines: Vec<&str> = BROWSER
        .iter()
        .filter_map(|l| if l.starts_with(name) { line } else { Some(*l) })
        .collect();
    request(&lines)
}

/// The browser's request with `line` added at the end.
fn adding(line: &str) -> Vec<u8> {
    let mut lines = BROWSER.to_vec();
    lines.push(line);
    request(&lines)
}

fn refusal(head: &[u8]) -> Refusal {
    match read_upgrade(head, &Origins::loopback()) {
        Err(refusal) => refusal,
        Ok(read) => panic!("{read:?} from {}", String::from_utf8_lossy(head)),
    }
}

fn accepted(head: &[u8]) -> bool {
    matches!(read_upgrade(head, &Origins::loopback()), Ok(Some(_)))
}

#[test]
fn a_browsers_upgrade_is_accepted_with_rfc_6455s_accept_value() {
    let head = request(&BROWSER);
    let (upgrade, len) = read_upgrade(&head, &Origins::loopback()).unwrap().unwrap();
    assert_eq!(len, head.len());
    assert_eq!(upgrade.origin(), "http://localhost:8080");
    let response = String::from_utf8(upgrade.response()).unwrap();
    assert_eq!(
        response,
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n"
    );
}

#[test]
fn an_unfinished_request_waits_for_more() {
    let head = request(&BROWSER);
    let last = head.len().checked_sub(1).unwrap();
    for end in [0, 1, last.checked_sub(1).unwrap(), last] {
        let read = read_upgrade(&head[..end], &Origins::loopback());
        assert!(matches!(read, Ok(None)), "{end}: {read:?}");
    }
}

/// The browser's request with a header that pads it to `len` bytes.
fn padded(len: usize) -> Vec<u8> {
    let filler = "a".repeat(len.checked_sub(adding("X-Padding: ").len()).unwrap());
    adding(&format!("X-Padding: {filler}"))
}

#[test]
fn a_request_must_end_within_the_limit() {
    let full = padded(REQUEST_MAX);
    assert_eq!(full.len(), REQUEST_MAX);
    assert!(accepted(&full));
    assert_eq!(refusal(&padded(REQUEST_MAX + 1)), Refusal::TooLarge);
    // Unfinished: it waits until the limit, and is refused there.
    let long = padded(REQUEST_MAX + 10);
    let read = read_upgrade(&long[..REQUEST_MAX - 1], &Origins::loopback());
    assert!(matches!(read, Ok(None)), "{read:?}");
    assert_eq!(refusal(&long[..REQUEST_MAX]), Refusal::TooLarge);
}

#[test]
fn bytes_after_the_request_are_left_to_the_connection() {
    let head = request(&BROWSER);
    let mut more = head.clone();
    more.extend_from_slice(b"\x82\x00");
    let (_, len) = read_upgrade(&more, &Origins::loopback()).unwrap().unwrap();
    assert_eq!(len, head.len());
}

#[test]
fn only_a_get_over_http_1_1_that_asks_to_upgrade_is_taken() {
    let cases = [
        (with("GET", Some("POST /kouneli HTTP/1.1")), Refusal::NotGet),
        (
            with("GET", Some("GET /kouneli HTTP/1.0")),
            Refusal::Malformed,
        ),
        (
            with("GET", Some("GET kouneli HTTP/1.1")),
            Refusal::Malformed,
        ),
        (
            with("GET", Some("GET  /kouneli HTTP/1.1")),
            Refusal::Malformed,
        ),
        (with("Upgrade", None), Refusal::NotUpgrade),
        (with("Upgrade", Some("Upgrade: h2c")), Refusal::NotUpgrade),
        (with("Connection", None), Refusal::NotUpgrade),
        (
            with("Connection", Some("Connection: keep-alive")),
            Refusal::NotUpgrade,
        ),
        (with("Host", None), Refusal::NoHost),
        (with("Host", Some("Host:")), Refusal::NoHost),
    ];
    for (head, expected) in cases {
        assert_eq!(
            refusal(&head),
            expected,
            "{}",
            String::from_utf8_lossy(&head)
        );
    }
}

#[test]
fn a_request_line_with_a_tab_or_line_break_is_refused() {
    for line in [
        "GET /a\tb HTTP/1.1",
        "GET /a\nb HTTP/1.1",
        "GET /a\rb HTTP/1.1",
    ] {
        assert_eq!(
            refusal(&with("GET", Some(line))),
            Refusal::Malformed,
            "{line:?}"
        );
    }
}

#[test]
fn a_request_with_a_body_is_refused() {
    for line in [
        "Content-Length: 5",
        "content-length: 00",
        "Transfer-Encoding: chunked",
        "Transfer-Encoding: identity",
    ] {
        assert_eq!(refusal(&adding(line)), Refusal::Malformed, "{line}");
    }
    assert!(accepted(&adding("Content-Length: 0")));
}

#[test]
fn names_and_tokens_are_read_regardless_of_case() {
    assert!(accepted(&with(
        "Connection",
        Some("connection: keep-alive, UPGRADE")
    )));
    assert!(accepted(&with("Upgrade", Some("UPGRADE:  WebSocket "))));
    assert!(accepted(&with(
        "Sec-WebSocket-Key",
        Some("sec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==")
    )));
    assert!(accepted(&adding("Sec-WebSocket-Protocol: chat")));
}

#[test]
fn the_version_must_be_13() {
    for line in ["Sec-WebSocket-Version: 8", "Sec-WebSocket-Version: 13, 8"] {
        assert_eq!(
            refusal(&with("Sec-WebSocket-Version", Some(line))),
            Refusal::Version
        );
    }
    assert_eq!(
        refusal(&with("Sec-WebSocket-Version", None)),
        Refusal::Version
    );
    let response = String::from_utf8(Refusal::Version.response().to_vec()).unwrap();
    assert!(response.starts_with("HTTP/1.1 426 Upgrade Required\r\n"));
    assert!(response.contains("\r\nSec-WebSocket-Version: 13\r\n"));
    assert!(response.contains("\r\nUpgrade: websocket\r\n"));
}

#[test]
fn the_key_must_be_16_bytes_in_base64() {
    let keys = [
        "dGhlIHNhbXBsZSBub25jZQ=",
        "dGhlIHNhbXBsZSBub25jZQ===",
        "dGhlIHNhbXBsZSBub25jZQAA",
        "dGhlIHNhbXBsZSBub25jZ*==",
        // The 22nd symbol's low four bits are padding, and must be zero.
        "dGhlIHNhbXBsZSBub25jZR==",
        "dGhlIHNhbXBsZSBub25jZU==",
        "dGhlIHNhbXBsZSBub25jZR=A",
        "",
    ];
    for key in keys {
        let line = format!("Sec-WebSocket-Key: {key}");
        assert_eq!(
            refusal(&with("Sec-WebSocket-Key", Some(&line))),
            Refusal::BadKey,
            "{key}"
        );
    }
    assert_eq!(refusal(&with("Sec-WebSocket-Key", None)), Refusal::BadKey);
}

#[test]
fn each_header_it_reads_comes_once() {
    for (line, name) in [
        (
            "Sec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA==",
            "sec-websocket-key",
        ),
        ("Origin: http://localhost:8080", "origin"),
        ("host: other.example", "host"),
        ("Upgrade: websocket", "upgrade"),
        ("Sec-WebSocket-Version: 13", "sec-websocket-version"),
        ("Connection: Upgrade", "connection"),
    ] {
        assert_eq!(refusal(&adding(line)), Refusal::Repeated(name), "{line}");
    }
}

#[test]
fn a_line_that_breaks_the_form_is_refused() {
    let lines = [
        "X-Bare: \n line feed",
        "X-Bare: carriage\r return",
        " Folded: line",
        "Spaced : name",
        ": no name",
        "No-Colon",
        "X-Bytes: caf\u{e9}",
        "X-Control: \u{1}",
        "X-Delete: \u{7f}",
    ];
    for line in lines {
        assert_eq!(refusal(&adding(line)), Refusal::Malformed, "{line:?}");
    }
}

#[test]
fn too_many_headers_are_refused() {
    let extra: Vec<String> = (0..=(HEADERS_MAX + 1).checked_sub(BROWSER.len()).unwrap())
        .map(|n| format!("X-Extra-{n}: x"))
        .collect();
    let mut lines = BROWSER.to_vec();
    lines.extend(extra.iter().map(String::as_str));
    assert!(
        lines.len() > HEADERS_MAX + 1,
        "a request line and too many headers"
    );
    assert_eq!(refusal(&request(&lines)), Refusal::TooLarge);
    lines.truncate(HEADERS_MAX + 1);
    assert!(accepted(&request(&lines)));
}

#[test]
fn the_origin_must_be_allowed() {
    assert_eq!(refusal(&with("Origin", None)), Refusal::NoOrigin);
    for origin in [
        "null",
        "https://zone.example",
        "http://localhost.zone.example",
    ] {
        let line = format!("Origin: {origin}");
        assert_eq!(
            refusal(&with("Origin", Some(&line))),
            Refusal::Origin,
            "{origin}"
        );
    }
    let listed = Origins::listed(["https://zone.example"]).unwrap();
    let head = with("Origin", Some("Origin: https://Zone.Example"));
    assert!(matches!(read_upgrade(&head, &listed), Ok(Some(_))));
    assert!(matches!(
        read_upgrade(&request(&BROWSER), &listed),
        Err(Refusal::Origin)
    ));
}

#[test]
fn a_refusal_closes_with_its_status() {
    let statuses = [
        (Refusal::TooLarge, "431 Request Header Fields Too Large"),
        (Refusal::Malformed, "400 Bad Request"),
        (Refusal::NotGet, "405 Method Not Allowed"),
        (Refusal::NotUpgrade, "400 Bad Request"),
        (Refusal::NoHost, "400 Bad Request"),
        (Refusal::BadKey, "400 Bad Request"),
        (Refusal::Repeated("origin"), "400 Bad Request"),
        (Refusal::NoOrigin, "403 Forbidden"),
        (Refusal::Origin, "403 Forbidden"),
    ];
    for (refusal, status) in statuses {
        let response = String::from_utf8(refusal.response().to_vec()).unwrap();
        assert!(
            response.starts_with(&format!("HTTP/1.1 {status}\r\n")),
            "{response}"
        );
        assert!(response.contains("\r\nConnection: close\r\n"));
        assert!(response.ends_with("\r\nContent-Length: 0\r\n\r\n"));
    }
}

#[test]
fn each_refusal_says_why() {
    let refusals = [
        (Refusal::TooLarge, "the request is too large"),
        (Refusal::Malformed, "the request isn't plain HTTP/1.1"),
        (Refusal::NotGet, "the request isn't a GET"),
        (
            Refusal::NotUpgrade,
            "the request doesn't ask for a WebSocket",
        ),
        (Refusal::NoHost, "the request has no Host"),
        (
            Refusal::BadKey,
            "the request's Sec-WebSocket-Key isn't 16 bytes in base64",
        ),
        (Refusal::Version, "the request's WebSocket version isn't 13"),
        (
            Refusal::Repeated("origin"),
            "the request gives origin more than once",
        ),
        (Refusal::NoOrigin, "the request has no Origin"),
        (Refusal::Origin, "the request's origin isn't allowed"),
    ];
    for (refusal, text) in refusals {
        assert_eq!(refusal.to_string(), text);
    }
}
