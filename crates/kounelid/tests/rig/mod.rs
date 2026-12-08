//! Shared helpers for the interop tests (decision register D49): `kounelid` and
//! the pinned reference, each as a separate process on 127.0.0.1, killed and
//! cleaned up when dropped. With `KOUNELI_INTEROP_ANDROID` set to an adb serial,
//! the Kouneli side is a node in the rig app on that device instead (ADR 0010).

pub mod android;
mod kounelid;

pub use kounelid::Amid;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::{Duration, Instant};

pub const KOUNELID: &str = env!("CARGO_BIN_EXE_kounelid");
pub const NEEDS: &str = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)";
/// Kouneli's aspect, which the reference addresses as app `ithrane`, aspect `zone`.
pub const ASPECT: &str = "ithrane.zone";
/// Long enough for either side to start, connect and announce.
pub const WAIT: Duration = Duration::from_secs(15);

pub static NEXT: AtomicU32 = AtomicU32::new(0);

/// A fresh directory with mode 0700, removed when dropped.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new(name: &str) -> Self {
        // Tests run in parallel in one process, so each directory is numbered.
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("kouneli-iop-{}-{n}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A process, killed and reaped when dropped, even when a test fails.
pub struct Running(pub Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The lines `from` writes, as they come.
pub fn lines(from: impl Read + Send + 'static) -> Receiver<String> {
    let (send, received) = sync_channel(256);
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                return;
            }
        }
    });
    received
}

/// How long `kounelid` may take to start. A first launch can be slow: macOS
/// checks a freshly linked binary before it runs, which took about 20
/// seconds on a development machine.
pub const STARTUP: Duration = Duration::from_secs(60);

/// The first line from `lines` within [`WAIT`] that `wanted` accepts.
pub fn wait_for(lines: &Receiver<String>, wanted: impl FnMut(&str) -> bool) -> Option<String> {
    wait_within(lines, WAIT, wanted)
}

/// The first line from `lines` within `wait` that `wanted` accepts.
pub fn wait_within(
    lines: &Receiver<String>,
    wait: Duration,
    mut wanted: impl FnMut(&str) -> bool,
) -> Option<String> {
    let until = Instant::now().checked_add(wait).unwrap();
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match lines.recv_timeout(left) {
            Ok(line) if wanted(&line) => return Some(line),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

/// The string value of `name` in a flat JSON event line.
pub fn field(line: &str, name: &str) -> String {
    let key = format!("\"{name}\": \"");
    let (_, rest) = line.split_once(&key).unwrap();
    rest.split_once('"').unwrap().0.to_owned()
}

/// When a wait starting now gives up.
pub fn deadline() -> Instant {
    Instant::now().checked_add(WAIT).unwrap()
}

/// A file in `interop/`.
pub fn interop(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../interop")
        .join(name)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A TCP port on 127.0.0.1 that was free a moment ago. Another program
/// could take it before the reference binds it, which fails the test at
/// startup, never silently.
pub fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// Held while UDP tests pick ports and start both sides, so parallel tests
/// can't take each other's ports between the pick and the bind.
pub static UDP_PORTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Two free UDP ports on 127.0.0.1, for `kounelid` and the reference. Another
/// program could still take one before they bind it, which fails the test
/// at startup, never silently. Pick them while holding [`UDP_PORTS`].
pub fn free_udp_ports() -> (u16, u16) {
    let first = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let second = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    (
        first.local_addr().unwrap().port(),
        second.local_addr().unwrap().port(),
    )
}

/// The reference, as a TCP client of `kounelid`, a TCP server or on a UDP
/// socket, with its own destination `ithrane.ref`, which proves every packet
/// it receives.
pub struct Reference {
    _process: Running,
    pub destination: String,
    pub events: Receiver<String>,
    stdin: ChildStdin,
    config: Dir,
}

impl Reference {
    /// The reference, connecting to `port` on 127.0.0.1.
    pub fn start(port: u16) -> Self {
        Self::start_on(&[], &port.to_string())
    }

    /// The reference with `flags` (see `reference_peer.py`), connecting to
    /// `port` on 127.0.0.1.
    pub fn start_flagged(port: u16, flags: &[&str]) -> Self {
        Self::start_on(flags, &port.to_string())
    }

    /// The reference as a transport node, relaying for others, with a TCP
    /// server on 127.0.0.1:`port`.
    pub fn start_transport_server(port: u16) -> Self {
        Self::start_on(&["--transport"], &format!("server:{port}"))
    }

    /// The reference with a UDP interface on 127.0.0.1:`own`, sending to
    /// 127.0.0.1:`peer`.
    pub fn start_udp(own: u16, peer: u16) -> Self {
        Self::start_on(&[], &format!("udp:{own}:{peer}"))
    }

    /// The driver with `flags`, then its config directory and `interface`.
    fn start_on(flags: &[&str], interface: &str) -> Self {
        let python = std::env::var_os("KOUNELI_INTEROP_PYTHON").expect(NEEDS);
        let script = interop("reference_peer.py");
        let config = Dir::new("reference");
        let mut process = Running(
            Command::new(python)
                .arg(script)
                .args(flags)
                .arg(&config.0)
                .args([interface, "ithrane", "ref"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let events = lines(process.0.stdout.take().unwrap());
        let ready = wait_for(&events, |line| line.contains("\"event\": \"ready\""))
            .expect("the reference didn't start: is its port free?");
        Self {
            destination: field(&ready, "destination"),
            events,
            stdin: process.0.stdin.take().unwrap(),
            config,
            _process: process,
        }
    }

    /// The reference's own log so far: Reticulum logs its exceptions there.
    pub fn log(&self) -> String {
        fs::read_to_string(self.config.0.join("logfile")).unwrap_or_default()
    }

    pub fn command(&mut self, json: &str) {
        writeln!(self.stdin, "{json}").unwrap();
        self.stdin.flush().unwrap();
    }

    pub fn wait(&self, event: &str) -> Option<String> {
        let tag = format!("\"event\": \"{event}\"");
        wait_for(&self.events, |line| line.contains(&tag))
    }

    /// Waits until the reference has heard `kounelid`'s announce.
    pub fn hears(&self, kounelid: &Amid) {
        let heard = wait_for(&self.events, |line| {
            line.contains("\"event\": \"announce\"")
                && field(line, "destination") == kounelid.destination
        });
        assert!(
            heard.is_some(),
            "the reference never took Kouneli's announce"
        );
    }

    /// Opens a link to `kounelid`'s destination.
    pub fn link_to(&mut self, kounelid: &Amid) {
        let command = format!(
            r#"{{"cmd": "link", "to": "{}", "app": "ithrane", "aspects": ["zone"]}}"#,
            kounelid.destination
        );
        self.command(&command);
    }

    /// Sends `data` as a channel message of type `msgtype` on the newest
    /// link: Kouneli's envelope (D24) is the reference's channel envelope.
    pub fn channel_send(&mut self, msgtype: u16, data: &[u8]) {
        let command = format!(
            r#"{{"cmd": "channel_send", "msgtype": {msgtype}, "data": "{}"}}"#,
            hex(data)
        );
        self.command(&command);
    }

    /// Sends `data` to `kounelid`'s destination as a single packet.
    pub fn send_to(&mut self, kounelid: &Amid, data: &[u8]) {
        let command = format!(
            r#"{{"cmd": "send", "to": "{}", "app": "ithrane", "aspects": ["zone"], "data": "{}"}}"#,
            kounelid.destination,
            hex(data),
        );
        self.command(&command);
    }
}
