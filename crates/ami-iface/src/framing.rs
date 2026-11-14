//! TCP stream framing (decision register D27): each packet between 0x7E
//! flags, with 0x7E and 0x7D inside it escaped as 0x7D then the byte XOR
//! 0x20 (*observe*).
//!
//! The decoder is strict and bounded: it never holds more than one packet,
//! drops a frame that grows too long or has a bad escape, and counts what it
//! drops so the interface's score can fall (spec §8).

use ami_types::limits::MTU;
use ami_wire::HEADER_1_LEN;

const FLAG: u8 = 0x7E;
const ESC: u8 = 0x7D;
const ESC_MASK: u8 = 0x20;

/// `packet`, an encoded packet of at most the MTU, framed for a TCP stream.
/// A frame the peer can't take, too long or shorter than a header, is
/// dropped there.
#[must_use]
pub fn encode_frame(packet: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(packet.len().saturating_mul(2).saturating_add(2));
    out.push(FLAG);
    for &byte in packet {
        if byte == FLAG || byte == ESC {
            out.push(ESC);
            out.push(byte ^ ESC_MASK);
        } else {
            out.push(byte);
        }
    }
    out.push(FLAG);
    out
}

/// The byte an escape stands for: only a flag or an escape may be escaped.
const fn unescape(byte: u8) -> Option<u8> {
    const ESCAPED_FLAG: u8 = FLAG ^ ESC_MASK;
    const ESCAPED_ESC: u8 = ESC ^ ESC_MASK;
    match byte {
        ESCAPED_FLAG => Some(FLAG),
        ESCAPED_ESC => Some(ESC),
        _ => None,
    }
}

/// Turns a TCP byte stream back into packets.
#[derive(Debug)]
pub struct FrameDecoder {
    max_len: usize,
    buf: Vec<u8>,
    state: State,
    dropped: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Before the first flag: bytes are noise.
    Idle,
    InFrame,
    /// After an escape byte.
    Escaped,
    /// The frame is being dropped, up to the next flag.
    Discarding,
}

impl FrameDecoder {
    /// A decoder for frames of at most `max_len` bytes once unescaped:
    /// never more than the MTU, and never less than a header.
    #[must_use]
    pub fn new(max_len: usize) -> Self {
        Self {
            max_len: max_len.clamp(HEADER_1_LEN, MTU),
            buf: Vec::new(),
            state: State::Idle,
            dropped: 0,
        }
    }

    /// The longest frame kept.
    #[must_use]
    pub const fn max_len(&self) -> usize {
        self.max_len
    }

    /// Bytes held for a frame not yet finished: never more than
    /// [`FrameDecoder::max_len`].
    #[must_use]
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }

    /// Frames dropped as too long, too short or badly escaped.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Takes the next bytes from the stream and returns every packet they
    /// finish, in order: at most one for every 20 bytes read, so the driver
    /// bounds the output by bounding its reads.
    pub fn push(&mut self, input: &[u8]) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        for &byte in input {
            if byte == FLAG {
                frames.extend(self.finish());
                self.state = State::InFrame;
                continue;
            }
            match self.state {
                State::Idle | State::Discarding => {}
                State::InFrame if byte == ESC => self.state = State::Escaped,
                State::InFrame => self.append(byte),
                State::Escaped => match unescape(byte) {
                    Some(original) => {
                        self.state = State::InFrame;
                        self.append(original);
                    }
                    None => self.discard(),
                },
            }
        }
        frames
    }

    fn append(&mut self, byte: u8) {
        if self.buf.len() >= self.max_len {
            self.discard();
        } else {
            self.buf.push(byte);
        }
    }

    fn discard(&mut self) {
        self.buf.clear();
        self.state = State::Discarding;
    }

    /// Ends the frame at a flag: returns it if it is whole and long enough
    /// to hold a header, and counts it if it was dropped.
    fn finish(&mut self) -> Option<Vec<u8>> {
        let kept = match self.state {
            State::Idle => false,
            State::InFrame if self.buf.is_empty() => return None,
            State::InFrame => self.buf.len() >= HEADER_1_LEN,
            State::Escaped | State::Discarding => false,
        };
        // Copy the frame out and keep the buffer's capacity for the next.
        let frame = kept.then(|| self.buf.clone());
        self.buf.clear();
        if frame.is_some() {
            return frame;
        }
        if self.state != State::Idle {
            self.dropped = self.dropped.saturating_add(1);
        }
        None
    }
}
