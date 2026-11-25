//! The daemon's side of the control socket (decision register D36).

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::future::poll_fn;
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Poll;
use std::time::Duration;

use kouneli_core::{Aspect, Inbound, Network};
use kouneli_node::Capabilities;
use kouneli_runner::{NetworkHandle, Node, NodeWatch, keys};
use tokio::io::AsyncReadExt;
use tokio::net::unix::OwnedReadHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::time::{sleep, timeout};

use super::frame::{self, Request, Response};
use super::{CONNECTIONS_MAX, SOCKET};

/// How long a client has to send its request.
const REQUEST_WAIT: Duration = Duration::from_secs(10);
/// How long one answer may wait for the client to read it.
const WRITE_WAIT: Duration = Duration::from_secs(30);
/// The longest socket path every Unix takes: macOS allows 104 bytes with the
/// terminating zero.
const SOCKET_PATH_MAX: usize = 103;
/// The lock file in the control directory.
const LOCK: &str = "lock";
/// The wait after an accept error.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// What every connection's task holds.
#[derive(Clone)]
struct Context {
    network: NetworkHandle,
    watch: NodeWatch,
    active: Arc<AtomicUsize>,
}

/// Listens on `dir`'s control socket for `node`, until the node stops.
///
/// # Errors
///
/// [`io::ErrorKind::AddrInUse`] if another daemon holds the directory's
/// lock; [`io::ErrorKind::InvalidInput`] if the socket's path is too long for
/// a Unix socket; whatever creating the directory or binding returns.
pub(crate) fn serve(dir: &Path, node: &Node) -> io::Result<()> {
    let path = dir.join(SOCKET);
    if path.as_os_str().len() > SOCKET_PATH_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{} is longer than a Unix socket path may be ({SOCKET_PATH_MAX} bytes)",
                path.display()
            ),
        ));
    }
    let user =
        keys::current_user().map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
    let lock = claim(&path)?;
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let watch = node.watch();
    let context = Context {
        network: watch.network(),
        watch,
        active: Arc::new(AtomicUsize::new(0)),
    };
    tokio::spawn(async move {
        accept(&listener, user, &context).await;
        // Still holding the lock, so the socket is this daemon's.
        let _ = fs::remove_file(&path);
        drop(lock);
    });
    Ok(())
}

/// Makes the private `control` directory, takes its lock, and clears a
/// socket left by a daemon that crashed. The lock is held while the daemon
/// runs, and the operating system drops it if the process dies, so no two
/// daemons share a directory (D36).
fn claim(socket: &Path) -> io::Result<File> {
    let parent = socket.parent().ok_or(io::ErrorKind::InvalidInput)?;
    // It may exist already. Whatever stopped its creation stops the check
    // below, which refuses anything but a directory, a symlink included.
    let _ = DirBuilder::new().mode(0o700).create(parent);
    if !fs::symlink_metadata(parent)?.is_dir() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(parent.join(LOCK))?;
    lock.try_lock()
        .map_err(|_| io::Error::from(io::ErrorKind::AddrInUse))?;
    if let Ok(meta) = fs::symlink_metadata(socket) {
        if !meta.file_type().is_socket() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::remove_file(socket)?;
    }
    Ok(lock)
}

async fn accept(listener: &UnixListener, user: u32, context: &Context) {
    loop {
        match context.watch.unless_stopped(listener.accept()).await {
            None => return,
            Some(Ok((stream, _))) => admit(stream, user, context),
            Some(Err(_)) => {
                if context
                    .watch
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
    if !stream.peer_cred().is_ok_and(|peer| peer.uid() == user) {
        return;
    }
    let room = context
        .active
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < CONNECTIONS_MAX).then_some(n.saturating_add(1))
        })
        .is_ok();
    if room {
        let context = context.clone();
        tokio::spawn(async move {
            let _slot = Slot(Arc::clone(&context.active));
            let _ = context
                .watch
                .unless_stopped(serve_one(stream, &context))
                .await;
        });
    }
}

/// A connection's place in the count, given back however its task ends.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Writes one answer, waiting at most [`WRITE_WAIT`] for the client.
async fn answer<W: tokio::io::AsyncWrite + Unpin>(writer: &mut W, response: &Response) -> bool {
    matches!(
        timeout(WRITE_WAIT, frame::write(writer, &response.encode())).await,
        Ok(Ok(()))
    )
}

async fn serve_one(mut stream: UnixStream, context: &Context) {
    let Ok(Ok(Some(body))) = timeout(REQUEST_WAIT, frame::read(&mut stream)).await else {
        return;
    };
    let response = match Request::decode(&body) {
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
    answer(&mut stream, &response).await;
}

/// Streams the messages to `aspect` until the client closes.
async fn stream_messages(stream: UnixStream, context: &Context, aspect: &Aspect) {
    // Subscribing registers the aspect; registering again only names its
    // destination. The aspect stays registered after the client leaves,
    // until announces stop for ended streams (D30).
    let inbound = context.network.subscribe(aspect);
    let destination = context.watch.register(aspect);
    let (mut reader, mut writer) = stream.into_split();
    if !answer(&mut writer, &Response::Subscribed(destination)).await {
        return;
    }
    while let Some(message) = next_message(&inbound, &mut reader).await {
        let response = Response::Message(message.class, message.payload.to_vec());
        if !answer(&mut writer, &response).await {
            return;
        }
    }
}

/// The next message, or `None` once the client closes or sends anything
/// more, or the node closes.
async fn next_message(
    inbound: &Inbound,
    reader: &mut OwnedReadHalf,
) -> Option<kouneli_core::InboundMessage> {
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

/// What the node offers in Kouneli mode, by name, or `off`.
fn offered_names(offered: Capabilities) -> &'static str {
    if offered.contains(Capabilities::GROUPS) {
        "groups"
    } else {
        "off"
    }
}

/// The status, one `name value` pair a line.
fn status(context: &Context) -> String {
    let watch = &context.watch;
    let (links, queued, transport, forwarded, relays, proven) = watch.inspect(|engine| {
        let transport = if engine.is_transport() { "on" } else { "off" };
        (
            engine.links(),
            engine.queued(),
            transport,
            engine.forwarded(),
            engine.relays_waiting(),
            engine.deliveries_proven(),
        )
    });
    let (offered, kouneli_node) =
        watch.inspect(|engine| (engine.kouneli_mode(), engine.kouneli_node()));
    let mut lines = vec![
        format!("identity {:?}", context.network.local_identity()),
        format!("interfaces {}", watch.interfaces()),
    ];
    lines.extend(
        watch
            .listening()
            .iter()
            .map(|addr| format!("listening {addr}")),
    );
    lines.push(format!("links {links}"));
    lines.push(format!("queued {queued}"));
    lines.push(format!("transport {transport}"));
    lines.push(format!("forwarded_remembered {forwarded}"));
    lines.push(format!("relays_waiting {relays}"));
    lines.push(format!("deliveries_proven {proven}"));
    lines.push(format!("kouneli_mode {}", offered_names(offered)));
    lines.extend(kouneli_node.map(|node| format!("kouneli_node {node}")));
    lines.push(format!("interfaces_refused {}", watch.interfaces_refused()));
    lines.push(format!("frames_dropped {}", watch.frames_dropped()));
    lines.push(format!(
        "emission_writes_failed {}",
        watch.emission_writes_failed()
    ));
    lines.join("\n")
}
