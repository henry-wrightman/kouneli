//! Byte-stream framing, two ways (decision register D27, D55):
//!
//! - **HDLC, for TCP:** each packet between 0x7E flags, with 0x7E and 0x7D
//!   inside it escaped as 0x7D then the byte XOR 0x20.
//! - **KISS, for RNode serial:** each frame between 0xC0 flags, with 0xC0
//!   inside it sent as `DB DC` and 0xDB as `DB DD` (ADR 0005). A frame is a
//!   command byte, then its data.
//!
//! The decoder is strict and bounded: it never holds more than one frame,
//! drops a frame that grows too long or has a bad escape, and counts what it
//! drops so the interface's score can fall (spec §8).

use kouneli_types::limits::MTU;
use kouneli_wire::ACCESS_CODE_MAX;
use kouneli_wire::HEADER_1_LEN;

/// How frames are delimited and escaped on a byte stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Framing {
    /// HDLC-like, for TCP: a frame is a packet.
    Hdlc,
    /// KISS, for RNode serial: a frame is a command byte and its data.
    Kiss,
}

impl Framing {
    const fn flag(self) -> u8 {
        match self {
            Self::Hdlc => 0x7E,
            Self::Kiss => 0xC0,
        }
    }

    const fn esc(self) -> u8 {
        match self {
            Self::Hdlc => 0x7D,
            Self::Kiss => 0xDB,
        }
    }

    /// What follows the escape byte for `byte`, if it must be escaped.
    const fn escaped(self, byte: u8) -> Option<u8> {
        match self {
            Self::Hdlc if byte == 0x7E || byte == 0x7D => Some(byte ^ 0x20),
            Self::Kiss if byte == 0xC0 => Some(0xDC),
            Self::Kiss if byte == 0xDB => Some(0xDD),
            Self::Hdlc | Self::Kiss => None,
        }
    }

    /// The byte an escape stands for: only a flag or an escape may be
    /// escaped.
    const fn unescape(self, byte: u8) -> Option<u8> {
        match (self, byte) {
            (Self::Hdlc, 0x5E) => Some(0x7E),
            (Self::Hdlc, 0x5D) => Some(0x7D),
            (Self::Kiss, 0xDC) => Some(0xC0),
            (Self::Kiss, 0xDD) => Some(0xDB),
            _ => None,
        }
    }

    /// The shortest frame kept: a packet header on TCP, a command byte on
    /// serial.
    const fn min_len(self) -> usize {
        match self {
            Self::Hdlc => HEADER_1_LEN,
            Self::Kiss => 1,
        }
    }

    /// The longest frame kept: a packet and the longest access code, plus
    /// the command byte on serial (D132).
    const fn max_len(self) -> usize {
        let coded = MTU.saturating_add(ACCESS_CODE_MAX);
        match self {
            Self::Hdlc => coded,
            Self::Kiss => coded.saturating_add(1),
        }
    }

    /// `content` between flags, escaped. The receiver drops a frame it
    /// can't take.
    #[must_use]
    pub fn encode(self, content: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(content.len().saturating_mul(2).saturating_add(2));
        out.push(self.flag());
        for &byte in content {
            match self.escaped(byte) {
                Some(code) => out.extend([self.esc(), code]),
                None => out.push(byte),
            }
        }
        out.push(self.flag());
        out
    }
}

/// `packet`, an encoded packet of at most the MTU, framed for a TCP stream.
/// A frame the peer can't take, too long or shorter than a header, is
/// dropped there.
#[must_use]
pub fn encode_frame(packet: &[u8]) -> Vec<u8> {
    Framing::Hdlc.encode(packet)
}

/// Turns a byte stream back into frames.
#[derive(Debug)]
pub struct FrameDecoder {
    framing: Framing,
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
    /// A TCP decoder for frames of at most `max_len` bytes once unescaped:
    /// never more than the MTU and the longest access code, and never less
    /// than a header.
    #[must_use]
    pub fn new(max_len: usize) -> Self {
        Self::with_framing(Framing::Hdlc, max_len)
    }

    /// A decoder for `framing`, keeping frames of at most `max_len` bytes
    /// once unescaped, within what that framing allows.
    #[must_use]
    pub fn with_framing(framing: Framing, max_len: usize) -> Self {
        Self {
            framing,
            max_len: max_len.clamp(framing.min_len(), framing.max_len()),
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

    /// Takes the next bytes from the stream and returns every frame they
    /// finish, in order: at most one for every two bytes read (one for
    /// every 20 on TCP), so the driver bounds the output by bounding its
    /// reads.
    pub fn push(&mut self, input: &[u8]) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        for &byte in input {
            if byte == self.framing.flag() {
                frames.extend(self.finish());
                self.state = State::InFrame;
                continue;
            }
            match self.state {
                State::Idle | State::Discarding => {}
                State::InFrame if byte == self.framing.esc() => self.state = State::Escaped,
                State::InFrame => self.append(byte),
                State::Escaped => match self.framing.unescape(byte) {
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

    /// Ends the frame at a flag: returns it if it is whole and long enough,
    /// and counts it if it was dropped.
    fn finish(&mut self) -> Option<Vec<u8>> {
        let kept = match self.state {
            State::Idle => false,
            State::InFrame if self.buf.is_empty() => return None,
            State::InFrame => self.buf.len() >= self.framing.min_len(),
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
