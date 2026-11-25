//! The command line's side of the control socket (decision register D36).

use std::path::Path;

use kouneli_core::{Aspect, Destination, Priority};
use tokio::net::UnixStream;

use super::frame::{self, Request, Response};
use super::{ControlError, SOCKET};

/// The node's status, as `name value` lines.
///
/// # Errors
///
/// A [`ControlError`] if the daemon can't be reached or refuses.
pub async fn status(dir: &Path) -> Result<String, ControlError> {
    match ask(dir, &Request::Status).await?.1 {
        Response::Status(text) => Ok(text),
        other => Err(unexpected(other)),
    }
}

/// Sends `payload` to `to` in `class` from the daemon's node.
///
/// # Errors
///
/// A [`ControlError`] if the daemon can't be reached or the node refuses the
/// send, with the section 12 reason.
pub async fn send(
    dir: &Path,
    to: &Destination,
    class: Priority,
    payload: &[u8],
) -> Result<(), ControlError> {
    // The frame holds the kind, the destination and the class too.
    if payload.len() > super::FRAME_MAX.saturating_sub(18) {
        return Err(ControlError::TooLarge);
    }
    let request = Request::Send {
        to: *to,
        class,
        payload: payload.to_vec(),
    };
    match ask(dir, &request).await?.1 {
        Response::Sent => Ok(()),
        other => Err(unexpected(other)),
    }
}

/// Subscribes to the messages for `aspect` on the daemon's node.
///
/// # Errors
///
/// A [`ControlError`] if the daemon can't be reached or refuses.
pub async fn subscribe(dir: &Path, aspect: &Aspect) -> Result<Subscription, ControlError> {
    let (stream, answer) = ask(dir, &Request::Subscribe(aspect.clone())).await?;
    match answer {
        Response::Subscribed(destination) => Ok(Subscription {
            stream,
            destination,
        }),
        other => Err(unexpected(other)),
    }
}

/// Messages arriving for an aspect.
#[derive(Debug)]
pub struct Subscription {
    stream: UnixStream,
    destination: Destination,
}

impl Subscription {
    /// The aspect's destination on the node, which senders address.
    #[must_use]
    pub const fn destination(&self) -> Destination {
        self.destination
    }

    /// The next message, or `None` once the daemon closes the stream.
    pub async fn next(&mut self) -> Option<(Priority, Vec<u8>)> {
        let body = frame::read(&mut self.stream).await.ok()??;
        match Response::decode(&body).ok()? {
            Response::Message(class, payload) => Some((class, payload)),
            _ => None,
        }
    }
}

/// Sends `request` and reads the first answer.
async fn ask(dir: &Path, request: &Request) -> Result<(UnixStream, Response), ControlError> {
    let mut stream = UnixStream::connect(dir.join(SOCKET)).await?;
    frame::write(&mut stream, &request.encode()).await?;
    let body = frame::read(&mut stream)
        .await?
        .ok_or(ControlError::Io(std::io::ErrorKind::UnexpectedEof))?;
    Ok((stream, Response::decode(&body)?))
}

fn unexpected(answer: Response) -> ControlError {
    match answer {
        Response::Error(why) => ControlError::Refused(why),
        _ => ControlError::Malformed,
    }
}
