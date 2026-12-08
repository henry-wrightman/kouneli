//! Control frames (decision register D36): a 2-byte big-endian length, then
//! a body of at most [`FRAME_MAX`] bytes whose first byte is its kind.

use kouneli_core::{Aspect, Destination, Priority};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::ControlError;

/// The largest frame body.
pub const FRAME_MAX: usize = 8_192;

const STATUS: u8 = 0x01;
const SEND: u8 = 0x02;
const SUBSCRIBE: u8 = 0x03;
const STATUS_TEXT: u8 = 0x81;
const SENT: u8 = 0x82;
const SUBSCRIBED: u8 = 0x83;
const MESSAGE: u8 = 0x84;
const ERROR: u8 = 0x85;

/// What a client asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// The node's status, as text.
    Status,
    /// Send `payload` to `to` in `class`.
    Send {
        /// The destination.
        to: Destination,
        /// The class.
        class: Priority,
        /// The payload.
        payload: Vec<u8>,
    },
    /// Stream the messages to this aspect.
    Subscribe(Aspect),
}

/// What the daemon answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    /// The node's status.
    Status(String),
    /// The send was accepted.
    Sent,
    /// Messages to this destination follow.
    Subscribed(Destination),
    /// One message.
    Message(Priority, Vec<u8>),
    /// The request was refused, and why.
    Error(String),
}

impl Request {
    /// The frame body.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Status => vec![STATUS],
            Self::Send { to, class, payload } => {
                let mut body = vec![SEND];
                body.extend_from_slice(to.as_bytes());
                body.push(class.rank());
                body.extend_from_slice(payload);
                body
            }
            Self::Subscribe(aspect) => tagged(SUBSCRIBE, aspect.to_string().as_bytes()),
        }
    }

    /// Parses a frame body.
    ///
    /// # Errors
    ///
    /// [`ControlError::Malformed`] for anything but a request.
    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        let (&kind, rest) = body.split_first().ok_or(ControlError::Malformed)?;
        match kind {
            STATUS if rest.is_empty() => Ok(Self::Status),
            SEND => {
                let (to, rest) = rest
                    .split_first_chunk::<16>()
                    .ok_or(ControlError::Malformed)?;
                let (&rank, payload) = rest.split_first().ok_or(ControlError::Malformed)?;
                Ok(Self::Send {
                    to: Destination::from_bytes(*to),
                    class: class(rank)?,
                    payload: payload.to_vec(),
                })
            }
            SUBSCRIBE => {
                let name = core::str::from_utf8(rest).map_err(|_| ControlError::Malformed)?;
                let aspect = Aspect::new(name).map_err(|_| ControlError::Malformed)?;
                // Only the canonical spelling, so a body re-encodes to itself.
                if aspect.to_string() != name {
                    return Err(ControlError::Malformed);
                }
                Ok(Self::Subscribe(aspect))
            }
            _ => Err(ControlError::Malformed),
        }
    }
}

impl Response {
    /// The frame body.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Status(text) => tagged(STATUS_TEXT, text.as_bytes()),
            Self::Sent => vec![SENT],
            Self::Subscribed(destination) => tagged(SUBSCRIBED, destination.as_bytes()),
            Self::Message(class, payload) => {
                let mut body = vec![MESSAGE, class.rank()];
                body.extend_from_slice(payload);
                body
            }
            Self::Error(text) => tagged(ERROR, text.as_bytes()),
        }
    }

    /// Parses a frame body.
    ///
    /// # Errors
    ///
    /// [`ControlError::Malformed`] for anything but an answer.
    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        let (&kind, rest) = body.split_first().ok_or(ControlError::Malformed)?;
        let text = || {
            core::str::from_utf8(rest)
                .map(str::to_owned)
                .map_err(|_| ControlError::Malformed)
        };
        match kind {
            STATUS_TEXT => text().map(Self::Status),
            SENT if rest.is_empty() => Ok(Self::Sent),
            SUBSCRIBED => {
                let bytes: [u8; 16] = rest.try_into().map_err(|_| ControlError::Malformed)?;
                Ok(Self::Subscribed(Destination::from_bytes(bytes)))
            }
            MESSAGE => {
                let (&rank, payload) = rest.split_first().ok_or(ControlError::Malformed)?;
                Ok(Self::Message(class(rank)?, payload.to_vec()))
            }
            ERROR => text().map(Self::Error),
            _ => Err(ControlError::Malformed),
        }
    }
}

fn tagged(kind: u8, rest: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(rest.len().saturating_add(1));
    body.push(kind);
    body.extend_from_slice(rest);
    body
}

fn class(rank: u8) -> Result<Priority, ControlError> {
    Priority::ALL
        .get(usize::from(rank))
        .copied()
        .ok_or(ControlError::Malformed)
}

/// Reads one frame body. `None` if the stream ended before a frame began.
///
/// # Errors
///
/// [`ControlError::Malformed`] for an empty or oversized frame, or the
/// stream's error.
pub(crate) async fn read<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Vec<u8>>, ControlError> {
    let mut len = [0_u8; 2];
    match reader.read_exact(&mut len).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let len = usize::from(u16::from_be_bytes(len));
    if len == 0 || len > FRAME_MAX {
        return Err(ControlError::Malformed);
    }
    let mut body = vec![0_u8; len];
    reader.read_exact(&mut body).await?;
    Ok(Some(body))
}

/// Writes one frame.
///
/// # Errors
///
/// [`ControlError::Malformed`] for a body over [`FRAME_MAX`], or the
/// stream's error.
pub(crate) async fn write<W: AsyncWrite + Unpin>(
    writer: &mut W,
    body: &[u8],
) -> Result<(), ControlError> {
    let len = u16::try_from(body.len())
        .ok()
        .filter(|len| usize::from(*len) <= FRAME_MAX)
        .ok_or(ControlError::Malformed)?;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(body).await?;
    writer.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use kouneli_core::{Aspect, Destination, Priority};

    use super::{ControlError, FRAME_MAX, Request, Response, read, write};

    #[test]
    fn every_request_and_answer_round_trips() {
        let to = Destination::from_bytes([9; 16]);
        let requests = [
            Request::Status,
            Request::Send {
                to,
                class: Priority::Sync,
                payload: b"m".to_vec(),
            },
            Request::Send {
                to,
                class: Priority::Bulk,
                payload: Vec::new(),
            },
            Request::Subscribe(Aspect::new("ithrane.zone").unwrap()),
        ];
        for request in requests {
            assert_eq!(Request::decode(&request.encode()), Ok(request));
        }
        let answers = [
            Response::Status("identity x".into()),
            Response::Sent,
            Response::Subscribed(to),
            Response::Message(Priority::Control, b"vote".to_vec()),
            Response::Error("NoPath".into()),
        ];
        for answer in answers {
            assert_eq!(Response::decode(&answer.encode()), Ok(answer));
        }
    }

    #[test]
    fn anything_else_is_malformed() {
        let bad: [&[u8]; 10] = [
            &[],
            &[0x01, 0],
            &[0x02, 1, 2],
            &[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            &[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5],
            &[0x03, 0xff],
            &[0x03, b'.'],
            &[0x81, 0xff],
            &[0x82, 0],
            &[0x7f],
        ];
        for body in bad {
            let either = Request::decode(body).is_err() && Response::decode(body).is_err();
            assert!(either, "{body:?}");
        }
        assert_eq!(Response::decode(&[0x83, 1]), Err(ControlError::Malformed));
        assert_eq!(Response::decode(&[0x84]), Err(ControlError::Malformed));
        assert_eq!(Response::decode(&[0x84, 9]), Err(ControlError::Malformed));
    }

    #[test]
    fn res_1_frames_are_bounded_both_ways() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut out = Vec::new();
            assert_eq!(
                write(&mut out, &[0; FRAME_MAX + 1]).await,
                Err(ControlError::Malformed)
            );
            write(&mut out, &[7; FRAME_MAX]).await.unwrap();
            assert_eq!(out.len(), FRAME_MAX + 2);
            assert_eq!(
                read(&mut out.as_slice()).await,
                Ok(Some(vec![7; FRAME_MAX]))
            );
            let oversized = [0x20, 0x01];
            assert_eq!(
                read(&mut oversized.as_slice()).await,
                Err(ControlError::Malformed)
            );
            assert_eq!(
                read(&mut [0_u8, 0].as_slice()).await,
                Err(ControlError::Malformed)
            );
            assert_eq!(read(&mut [].as_slice()).await, Ok(None));
            let short = [0_u8, 4, 1];
            assert!(matches!(
                read(&mut short.as_slice()).await,
                Err(ControlError::Io(_))
            ));
        });
    }

    /// A stream that fails at once with a reset.
    struct Reset;

    impl tokio::io::AsyncRead for Reset {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Err(std::io::ErrorKind::ConnectionReset.into()))
        }
    }

    #[test]
    fn a_failing_stream_is_an_error_not_an_end() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let read = runtime.block_on(read(&mut Reset));
        assert_eq!(
            read,
            Err(ControlError::Io(std::io::ErrorKind::ConnectionReset))
        );
    }
}
