//! The upgrade handshake (RFC 6455 §4.2, spec §7, ADR 0014): a strict,
//! bounded reader for a browser's request, and the gateway's answer. No I/O.
//!
//! Only what a browser sends is taken: a `GET` over HTTP/1.1 with no body,
//! one header a line, plain ASCII, each header the handshake reads given
//! once. Other headers are skipped. Anything else is refused with a status,
//! and the connection closed.

use std::fmt;

use kouneli_crypto::websocket_accept;

use crate::{Origins, base64};

/// The most bytes a request may take, its blank line included.
pub const REQUEST_MAX: usize = 4_096;

/// The most header lines a request may have.
pub const HEADERS_MAX: usize = 32;

/// `Sec-WebSocket-Key`'s length: 16 bytes in base64.
const KEY_LEN: usize = 24;

/// The blank line that ends a request.
const END: &[u8] = b"\r\n\r\n";

/// The headers the handshake reads, by their lowercase names, at the
/// indices below.
const READ: [&str; 6] = [
    "host",
    "upgrade",
    "connection",
    "sec-websocket-key",
    "sec-websocket-version",
    "origin",
];
const HOST: usize = 0;
const UPGRADE: usize = 1;
const CONNECTION: usize = 2;
const KEY: usize = 3;
const VERSION: usize = 4;
const ORIGIN: usize = 5;

/// A browser's request to open a connection, read and allowed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upgrade {
    key: [u8; KEY_LEN],
    origin: String,
}

/// Why a request was refused. Each has a response to send before closing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// It didn't end within [`REQUEST_MAX`] bytes, or had more than
    /// [`HEADERS_MAX`] headers.
    TooLarge,
    /// It isn't an HTTP/1.1 request of plain ASCII lines.
    Malformed,
    /// A method other than `GET`.
    NotGet,
    /// It doesn't ask to upgrade to a WebSocket.
    NotUpgrade,
    /// No `Host`.
    NoHost,
    /// No `Sec-WebSocket-Key`, or not 16 bytes in base64.
    BadKey,
    /// A WebSocket version other than 13.
    Version,
    /// A header the handshake reads, given more than once.
    Repeated(&'static str),
    /// No `Origin`.
    NoOrigin,
    /// An origin the gateway doesn't allow.
    Origin,
}

/// Reads the upgrade request at the start of `head`, the bytes a connection
/// has received so far. `Ok(None)` while it hasn't ended and can still end
/// within [`REQUEST_MAX`]; otherwise the request and the bytes it took,
/// which any bytes after it follow.
///
/// # Errors
///
/// The [`Refusal`] to answer with before closing.
pub fn read_upgrade(head: &[u8], origins: &Origins) -> Result<Option<(Upgrade, usize)>, Refusal> {
    let scanned = head.get(..REQUEST_MAX).unwrap_or(head);
    let Some(at) = scanned.windows(END.len()).position(|w| w == END) else {
        return if head.len() >= REQUEST_MAX {
            Err(Refusal::TooLarge)
        } else {
            Ok(None)
        };
    };
    let text = scanned.get(..at).ok_or(Refusal::Malformed)?;
    let upgrade = read(text, origins)?;
    let len = at.checked_add(END.len()).ok_or(Refusal::TooLarge)?;
    Ok(Some((upgrade, len)))
}

fn read(text: &[u8], origins: &Origins) -> Result<Upgrade, Refusal> {
    let plain = |b: &u8| matches!(b, b'\t' | b'\r' | b'\n' | b' '..=b'~');
    if !text.iter().all(plain) {
        return Err(Refusal::Malformed);
    }
    let text = core::str::from_utf8(text).map_err(|_| Refusal::Malformed)?;
    let mut lines = text.split("\r\n");
    request_line(lines.next().unwrap_or_default())?;
    Fields::read(lines)?.check(origins)
}

/// `GET`, a path, and `HTTP/1.1`, one space apart.
fn request_line(line: &str) -> Result<(), Refusal> {
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Refusal::Malformed);
    };
    let plain = !line.contains(['\t', '\r', '\n']);
    if !plain || !token(method) || !target.starts_with('/') || version != "HTTP/1.1" {
        return Err(Refusal::Malformed);
    }
    if method == "GET" {
        Ok(())
    } else {
        Err(Refusal::NotGet)
    }
}

/// The values of the headers the handshake reads, at their indices in
/// [`READ`].
#[derive(Default)]
struct Fields<'a>([Option<&'a str>; READ.len()]);

impl<'a> Fields<'a> {
    fn read(lines: impl Iterator<Item = &'a str>) -> Result<Self, Refusal> {
        let mut fields = Self::default();
        for (count, line) in lines.enumerate() {
            if count >= HEADERS_MAX {
                return Err(Refusal::TooLarge);
            }
            let (name, value) = header(line)?;
            if body(name, value) {
                // What follows the request is frames, never content.
                return Err(Refusal::Malformed);
            }
            let Some(index) = READ.iter().position(|r| r.eq_ignore_ascii_case(name)) else {
                continue;
            };
            let (Some(slot), Some(read)) = (fields.0.get_mut(index), READ.get(index)) else {
                continue;
            };
            if slot.replace(value).is_some() {
                return Err(Refusal::Repeated(read));
            }
        }
        Ok(fields)
    }

    fn get(&self, index: usize) -> Option<&'a str> {
        self.0.get(index).copied().flatten()
    }

    fn check(&self, origins: &Origins) -> Result<Upgrade, Refusal> {
        if self.get(HOST).is_none_or(str::is_empty) {
            return Err(Refusal::NoHost);
        }
        if !has_token(self.get(UPGRADE), "websocket") || !has_token(self.get(CONNECTION), "upgrade")
        {
            return Err(Refusal::NotUpgrade);
        }
        if self.get(VERSION) != Some("13") {
            return Err(Refusal::Version);
        }
        let key = self.get(KEY).and_then(key).ok_or(Refusal::BadKey)?;
        let origin = self.get(ORIGIN).ok_or(Refusal::NoOrigin)?;
        if !origins.allows(origin) {
            return Err(Refusal::Origin);
        }
        let origin = origin.to_owned();
        Ok(Upgrade { key, origin })
    }
}

/// A header's name and its value, without the spaces around it.
fn header(line: &str) -> Result<(&str, &str), Refusal> {
    if line.contains(['\r', '\n']) {
        return Err(Refusal::Malformed);
    }
    let (name, value) = line.split_once(':').ok_or(Refusal::Malformed)?;
    if !token(name) {
        return Err(Refusal::Malformed);
    }
    Ok((name, value.trim_matches([' ', '\t'])))
}

/// Whether a header says a body follows: any `Transfer-Encoding`, or a
/// `Content-Length` other than 0.
fn body(name: &str, value: &str) -> bool {
    name.eq_ignore_ascii_case("transfer-encoding")
        || (name.eq_ignore_ascii_case("content-length") && value != "0")
}

/// An HTTP token: a name or method (RFC 9110 §5.6.2).
fn token(text: &str) -> bool {
    let tchar = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    !text.is_empty() && text.bytes().all(tchar)
}

/// Whether a comma-separated `value` has `token`, regardless of case.
fn has_token(value: Option<&str>, token: &str) -> bool {
    value.is_some_and(|value| {
        value
            .split(',')
            .any(|t| t.trim_matches([' ', '\t']).eq_ignore_ascii_case(token))
    })
}

/// The key if it is 16 bytes in base64: 22 symbols, the last with its low
/// four bits zero, then `==`.
fn key(value: &str) -> Option<[u8; KEY_LEN]> {
    let key: [u8; KEY_LEN] = value.as_bytes().try_into().ok()?;
    let (symbols, padding) = key.split_last_chunk::<2>()?;
    let all = symbols.iter().all(|&s| base64::value(s).is_some());
    let last = symbols.last().and_then(|&s| base64::value(s))?;
    (all && padding == b"==" && last & 0x0f == 0).then_some(key)
}

impl Upgrade {
    /// The page's origin, as it sent it.
    #[must_use]
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// The response that opens the connection: `101` with the accept value.
    #[must_use]
    pub fn response(&self) -> Vec<u8> {
        let accept = base64::encode(&websocket_accept(&self.key));
        format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\r\n"
        )
        .into_bytes()
    }
}

impl Refusal {
    /// The response to send before closing the connection.
    #[must_use]
    pub const fn response(self) -> &'static [u8] {
        match self {
            Self::TooLarge => b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            Self::NotGet => b"HTTP/1.1 405 Method Not Allowed\r\nAllow: GET\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            Self::Version => b"HTTP/1.1 426 Upgrade Required\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            Self::NoOrigin | Self::Origin => b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            Self::Malformed | Self::NotUpgrade | Self::NoHost | Self::BadKey | Self::Repeated(_) => {
                b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
            }
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => write!(f, "the request is too large"),
            Self::Malformed => write!(f, "the request isn't plain HTTP/1.1"),
            Self::NotGet => write!(f, "the request isn't a GET"),
            Self::NotUpgrade => write!(f, "the request doesn't ask for a WebSocket"),
            Self::NoHost => write!(f, "the request has no Host"),
            Self::BadKey => write!(
                f,
                "the request's Sec-WebSocket-Key isn't 16 bytes in base64"
            ),
            Self::Version => write!(f, "the request's WebSocket version isn't 13"),
            Self::Repeated(name) => write!(f, "the request gives {name} more than once"),
            Self::NoOrigin => write!(f, "the request has no Origin"),
            Self::Origin => write!(f, "the request's origin isn't allowed"),
        }
    }
}

impl std::error::Error for Refusal {}

#[cfg(test)]
mod tests;
