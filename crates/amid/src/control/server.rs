//! The daemon's side of the control socket (decision register D36).

use std::fs::{self, DirBuilder};
use std::future::poll_fn;
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::path::Path;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Poll;
use std::time::Duration;

use ami_core::{Aspect, Backend as _, Inbound, Network};
use tokio::io::AsyncReadExt;
use tokio::net::unix::OwnedReadHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::time::{sleep, timeout};

use super::frame::{self, Request, Response};
use super::{CONNECTIONS_MAX, SOCKET};
use crate::node::Shared;
use crate::{NetworkHandle, Node, keys};

/// How long a client has to send its request.
const REQUEST_WAIT: Duration = Duration::from_secs(10);
/// The wait after an accept error.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// What every connection's task holds.
#[derive(Clone)]
struct Context {
    network: NetworkHandle,
    shared: Arc<Shared>,
    active: Arc<AtomicUsize>,
}

/// Listens on `dir`'s control socket for `node`, until the node stops.
///
/// # Errors
///
/// [`io::ErrorKind::AddrInUse`] if a running daemon answers on the socket;
/// whatever creating the directory or binding returns.
pub(crate) async fn serve(dir: &Path, node: &Node) -> io::Result<()> {
    let path = dir.join(SOCKET);
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    match DirBuilder::new().mode(0o700).create(parent) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
        other => other?,
    }
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if UnixStream::connect(&path).await.is_ok() {
            return Err(io::ErrorKind::AddrInUse.into());
        }
        if !meta.file_type().is_socket() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let user =
        keys::current_user().map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
    let (network, shared) = node.control_parts();
    let context = Context {
        network,
        shared,
        active: Arc::new(AtomicUsize::new(0)),
    };
    tokio::spawn(async move {
        accept(&listener, user, &context).await;
        let _ = fs::remove_file(&path);
    });
    Ok(())
}

async fn accept(listener: &UnixListener, user: u32, context: &Context) {
    loop {
        match context.shared.unless_stopped(listener.accept()).await {
            None => return,
            Some(Ok((stream, _))) => admit(stream, user, context),
            Some(Err(_)) => {
                if context
                    .shared
                    .unless_stopped(sleep(ACCEPT_RETRY))
                    .await
                    .is_none()
                {
                    return;
                }
            }
        }
    }
}

/// Serves `stream` if it is the daemon's own user and there is room.
fn admit(stream: UnixStream, user: u32, context: &Context) {
    let own = stream.peer_cred().is_ok_and(|peer| peer.uid() == user);
    let room = context
        .active
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < CONNECTIONS_MAX).then_some(n.saturating_add(1))
        })
        .is_ok();
    if !own {
        if room {
            context.active.fetch_sub(1, Ordering::AcqRel);
        }
        return;
    }
    if room {
        let context = context.clone();
        tokio::spawn(async move {
            let _ = context
                .shared
                .unless_stopped(serve_one(stream, &context))
                .await;
            context.active.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

async fn serve_one(mut stream: UnixStream, context: &Context) {
    let Ok(Ok(Some(body))) = timeout(REQUEST_WAIT, frame::read(&mut stream)).await else {
        return;
    };
    let answer = match Request::decode(&body) {
        Err(_) => return,
        Ok(Request::Subscribe(aspect)) => return stream_messages(stream, context, &aspect).await,
        Ok(Request::Status) => Response::Status(status(context)),
        Ok(Request::Send { to, class, payload }) => {
            match context.network.send(&to, class, payload.into()).await {
                Ok(_) => Response::Sent,
                Err(error) => Response::Error(format!("{error:?}")),
            }
        }
    };
    let _ = frame::write(&mut stream, &answer.encode()).await;
}

/// Streams the messages to `aspect` until the client closes.
async fn stream_messages(stream: UnixStream, context: &Context, aspect: &Aspect) {
    let destination = context.network.backend().register(aspect);
    let inbound = context.network.subscribe(aspect);
    let (mut reader, mut writer) = stream.into_split();
    if frame::write(&mut writer, &Response::Subscribed(destination).encode())
        .await
        .is_err()
    {
        return;
    }
    while let Some(message) = next_message(&inbound, &mut reader).await {
        let answer = Response::Message(message.class, message.payload.to_vec());
        if frame::write(&mut writer, &answer.encode()).await.is_err() {
            return;
        }
    }
}

/// The next message, or `None` once the client closes or sends anything
/// more, or the node closes.
async fn next_message(
    inbound: &Inbound,
    reader: &mut OwnedReadHalf,
) -> Option<ami_core::InboundMessage> {
    let mut received = pin!(inbound.recv());
    let mut spare = [0_u8; 1];
    let mut closed = pin!(reader.read(&mut spare));
    poll_fn(|cx| {
        if let Poll::Ready(message) = received.as_mut().poll(cx) {
            return Poll::Ready(message);
        }
        if closed.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}

/// The status, one `name value` pair a line.
fn status(context: &Context) -> String {
    let (links, queued) = {
        let engine = context.network.backend().engine();
        (engine.links(), engine.queued())
    };
    let mut lines = vec![
        format!("identity {:?}", context.network.local_identity()),
        format!(
            "interfaces {}",
            context.shared.interfaces.load(Ordering::Acquire)
        ),
    ];
    lines.extend(
        context
            .shared
            .listening()
            .iter()
            .map(|addr| format!("listening {addr}")),
    );
    lines.push(format!("links {links}"));
    lines.push(format!("queued {queued}"));
    lines.push(format!(
        "interfaces_refused {}",
        context.shared.interfaces_refused.load(Ordering::Relaxed)
    ));
    lines.push(format!(
        "frames_dropped {}",
        context.shared.frames_dropped.load(Ordering::Relaxed)
    ));
    lines.join("\n")
}
