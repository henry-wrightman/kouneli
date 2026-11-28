//! WebSocket frames (RFC 6455 §5, spec §7, ADR 0014): a strict, bounded
//! reader for a browser's frames, and the gateway's own. No I/O.
//!
//! A browser sends each packet as a binary message, in one frame, masked,
//! with no extension bits. Text, fragments and anything over the MTU are
//! refused from the frame's first bytes, before its data is waited for, so a
//! connection never buffers more than [`FRAME_MAX`] bytes. Pings, pongs and
//! closes are read as RFC 6455 has them.

use kouneli_types::limits::MTU;

/// The most bytes a browser's frame may take: a packet of the MTU, two
/// header bytes, a two-byte length and the four-byte mask.
pub const FRAME_MAX: usize = MTU + 8;

/// The most data a ping, pong or close may carry (RFC 6455 §5.5).
const CONTROL_MAX: usize = 125;

const TEXT: u8 = 0x1;
const BINARY: u8 = 0x2;
const CLOSE: u8 = 0x8;
const PING: u8 = 0x9;
const PONG: u8 = 0xa;

const FIN: u8 = 0x80;
const RESERVED: u8 = 0x70;
const MASKED: u8 = 0x80;

/// A frame, read from a browser or to send to one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    /// A binary message: one Kouneli packet, at most the MTU.
    Packet(Vec<u8>),
    /// A ping, whose data the pong answering it echoes.
    Ping(Vec<u8>),
    /// A pong, answering a ping or unprompted.
    Pong(Vec<u8>),
    /// A close, with its status code if it gave one. A reason is read and
    /// checked, but not kept.
    Close(Option<u16>),
}

/// Why a browser's frames were refused: the connection is closed with this
/// fault's code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Not a frame RFC 6455 allows: unmasked, with extension bits, a reserved
    /// opcode, a long or fragmented control frame, a continuation with no
    /// message before it, a length not in its shortest form, or a close with
    /// a code it may not carry.
    Protocol,
    /// A text message, or the first frame of a fragmented one, which the
    /// gateway doesn't take (spec §7).
    Unsupported,
    /// A close whose reason isn't UTF-8.
    Encoding,
    /// A binary message over the MTU.
    TooBig,
}

impl Fault {
    /// The close code to send (RFC 6455 §7.4.1).
    #[must_use]
    pub const fn code(self) -> u16 {
        match self {
            Self::Protocol => 1002,
            Self::Unsupported => 1003,
            Self::Encoding => 1007,
            Self::TooBig => 1009,
        }
    }
}

impl Frame {
    /// This frame as the gateway sends it: whole and unmasked. `None` if its
    /// data is over its limit, or it's a close whose code isn't one to send.
    #[must_use]
    pub fn encode(&self) -> Option<Vec<u8>> {
        let code;
        let (opcode, data, max): (u8, &[u8], usize) = match self {
            Self::Packet(packet) => (BINARY, packet, MTU),
            Self::Ping(data) => (PING, data, CONTROL_MAX),
            Self::Pong(data) => (PONG, data, CONTROL_MAX),
            Self::Close(None) => (CLOSE, &[], CONTROL_MAX),
            Self::Close(Some(sent)) => {
                code = sendable(*sent).then(|| sent.to_be_bytes())?;
                (CLOSE, &code, CONTROL_MAX)
            }
        };
        if data.len() > max {
            return None;
        }
        let mut out = Vec::with_capacity(data.len().saturating_add(4));
        out.push(FIN | opcode);
        match u8::try_from(data.len()) {
            Ok(short) if short < 126 => out.push(short),
            _ => {
                out.push(126);
                out.extend(u16::try_from(data.len()).ok()?.to_be_bytes());
            }
        }
        out.extend(data);
        Some(out)
    }
}

/// Reads the frame at the start of `buf`, the bytes a connection has
/// received after the handshake. `Ok(None)` while it hasn't all arrived;
/// otherwise the frame and the bytes it took, which the next frame follows.
///
/// # Errors
///
/// The [`Fault`] to close the connection with, as soon as the bytes so far
/// show one.
pub fn read_frame(buf: &[u8]) -> Result<Option<(Frame, usize)>, Fault> {
    let Some(head) = header(buf)? else {
        return Ok(None);
    };
    let start = head.at.checked_add(4).ok_or(Fault::TooBig)?;
    let end = start.checked_add(head.len).ok_or(Fault::TooBig)?;
    let (Some(mask), Some(masked)) = (buf.get(head.at..start), buf.get(start..end)) else {
        return Ok(None);
    };
    let data = masked.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m);
    let data: Vec<u8> = data.collect();
    let frame = match head.opcode {
        BINARY => Frame::Packet(data),
        PING => Frame::Ping(data),
        PONG => Frame::Pong(data),
        _ => Frame::Close(close(&data)?),
    };
    Ok(Some((frame, end)))
}

/// What a frame's first bytes say, once checked.
struct Header {
    opcode: u8,
    /// Where the mask starts.
    at: usize,
    len: usize,
}

fn header(buf: &[u8]) -> Result<Option<Header>, Fault> {
    let Some(&[first, second]) = buf.get(..2) else {
        return Ok(None);
    };
    let (fin, opcode) = (first & FIN != 0, first & 0x0f);
    if first & RESERVED != 0 || second & MASKED == 0 {
        return Err(Fault::Protocol);
    }
    let short = usize::from(second & 0x7f);
    match opcode {
        TEXT => return Err(Fault::Unsupported),
        BINARY if !fin => return Err(Fault::Unsupported),
        BINARY => {}
        CLOSE | PING | PONG if fin && short <= CONTROL_MAX => {}
        // Reserved opcodes, and continuations (0x0), whose message began
        // with a frame already refused.
        _ => return Err(Fault::Protocol),
    }
    let Some((len, at)) = length(buf, short)? else {
        return Ok(None);
    };
    if len > MTU {
        return Err(Fault::TooBig);
    }
    Ok(Some(Header { opcode, at, len }))
}

/// The data's length, in its shortest form, and where the mask starts.
fn length(buf: &[u8], short: usize) -> Result<Option<(usize, usize)>, Fault> {
    match short {
        126 => {
            let Some(&[high, low]) = buf.get(2..4) else {
                return Ok(None);
            };
            let len = usize::from(u16::from_be_bytes([high, low]));
            if len < 126 {
                return Err(Fault::Protocol);
            }
            Ok(Some((len, 4)))
        }
        127 => {
            let Some(bytes) = buf.get(2..10) else {
                return Ok(None);
            };
            let bytes: [u8; 8] = bytes.try_into().map_err(|_| Fault::Protocol)?;
            let len = u64::from_be_bytes(bytes);
            if len >> 63 != 0 || len <= u64::from(u16::MAX) {
                return Err(Fault::Protocol);
            }
            Err(Fault::TooBig)
        }
        len => Ok(Some((len, 2))),
    }
}

/// A close's code, if it gave one, and its reason checked.
fn close(data: &[u8]) -> Result<Option<u16>, Fault> {
    let Some((code, reason)) = data.split_first_chunk::<2>() else {
        return if data.is_empty() {
            Ok(None)
        } else {
            Err(Fault::Protocol)
        };
    };
    let code = u16::from_be_bytes(*code);
    if !sendable(code) {
        return Err(Fault::Protocol);
    }
    core::str::from_utf8(reason).map_err(|_| Fault::Encoding)?;
    Ok(Some(code))
}

/// Whether a close may carry `code` (RFC 6455 §7.4.2 and IANA's registry):
/// the defined codes but 1004 to 1006 and 1015, which are never sent, and
/// any in 3000 to 4999, for libraries and applications.
const fn sendable(code: u16) -> bool {
    matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999)
}

#[cfg(test)]
mod tests;
