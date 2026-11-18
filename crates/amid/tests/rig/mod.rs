//! Shared helpers for the interop tests (decision register D49): `amid` and
//! the pinned reference, each as a separate process on 127.0.0.1, killed and
//! cleaned up when dropped.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::{Duration, Instant};

pub const AMID: &str = env!("CARGO_BIN_EXE_amid");
pub const NEEDS: &str = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)";
/// Ami's aspect, which the reference addresses as app `kizuna`, aspect `zone`.
pub const ASPECT: &str = "kizuna.zone";
/// Long enough for either side to start, connect and announce.
pub const WAIT: Duration = Duration::from_secs(15);

pub static NEXT: AtomicU32 = AtomicU32::new(0);

/// A fresh directory with mode 0700, removed when dropped.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new(name: &str) -> Self {
        // Tests run in parallel in one process, so each directory is numbered.
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("ami-iop-{}-{n}-{name}", std::process::id()));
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

/// How long `amid` may take to start. A first launch can be slow: macOS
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

/// Held while UDP tests pick ports and start both sides, so parallel tests
/// can't take each other's ports between the pick and the bind.
pub static UDP_PORTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Two free UDP ports on 127.0.0.1, for `amid` and the reference. Another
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

/// An `amid` daemon on 127.0.0.1, listening for TCP (`port`) or with one
/// UDP interface (`port` 0), with [`ASPECT`] registered.
pub struct Amid {
    // Fields drop in order: the process stops before its directory goes.
    _process: Running,
    /// Kept so the daemon never writes into a closed pipe.
    _said: Receiver<String>,
    pub data: Dir,
    pub destination: String,
    pub port: u16,
}

impl Amid {
    pub fn start() -> Self {
        Self::start_with(&[])
    }

    /// `amid` with `extra` flags after the usual ones.
    pub fn start_with(extra: &[&str]) -> Self {
        let amid = Self::spawn(&["--listen", "127.0.0.1:0"], extra);
        assert_ne!(amid.port, 0, "amid isn't listening");
        amid
    }

    /// `amid` connecting to a TCP server on 127.0.0.1:`port`.
    pub fn connecting(port: u16) -> Self {
        Self::spawn(&["--connect", &format!("127.0.0.1:{port}")], &[])
    }

    /// `amid` with one UDP interface on 127.0.0.1:`own`, sending to
    /// 127.0.0.1:`peer` (D28), and `extra` flags.
    pub fn start_udp(own: u16, peer: u16, extra: &[&str]) -> Self {
        let udp = format!("127.0.0.1:{own},127.0.0.1:{peer}");
        Self::spawn(&["--udp", &udp], extra)
    }

    fn spawn(interface: &[&str], extra: &[&str]) -> Self {
        Self::spawn_in(Dir::new("amid"), interface, extra)
    }

    /// Stops this `amid` and starts it again with the same keys, listening
    /// on the same port, so a peer that reconnects finds it there.
    pub fn restart(self) -> Self {
        let Self {
            _process: process,
            data,
            port,
            ..
        } = self;
        drop(process);
        let listen = format!("127.0.0.1:{port}");
        Self::spawn_in(data, &["--listen", &listen], &[])
    }

    fn spawn_in(data: Dir, interface: &[&str], extra: &[&str]) -> Self {
        let mut process = Running(
            Command::new(AMID)
                .args(["run", "--aspect", ASPECT, "--data"])
                .arg(&data.0)
                .args(interface)
                .args(extra)
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let said = lines(process.0.stderr.take().unwrap());
        let mut destination = String::new();
        let mut port = 0;
        let ready = wait_within(&said, STARTUP, |line| {
            if let Some(rest) = line.strip_prefix("amid: kizuna.zone is Destination(") {
                destination = rest.trim_end_matches(')').to_owned();
            }
            if let Some(address) = line.strip_prefix("amid: listening on 127.0.0.1:") {
                port = address.parse().unwrap();
            }
            line.starts_with("amid: running as")
        });
        assert!(ready.is_some(), "amid didn't start");
        Self {
            _process: process,
            _said: said,
            data,
            destination,
            port,
        }
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(AMID);
        command
            .arg(args[0])
            .arg("--data")
            .arg(&self.data.0)
            .args(&args[1..]);
        command
    }

    pub fn send(&self, to: &str, text: &str) -> Output {
        self.command(&["send", "--to", to, "--class", "bulk", text])
            .output()
            .unwrap()
    }

    /// Sends until a path is known, as an application would after `NoPath`.
    pub fn send_when_known(&self, to: &str, text: &str) -> bool {
        let until = deadline();
        while Instant::now() < until {
            if self.send(to, text).status.success() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        false
    }

    /// What `amid status` prints.
    pub fn status(&self) -> String {
        let out = self.command(&["status"]).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    }

    pub fn subscribe(&self) -> (Running, Receiver<String>) {
        let mut process = Running(
            self.command(&["subscribe", "--aspect", ASPECT])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let said = lines(process.0.stdout.take().unwrap());
        assert!(wait_for(&said, |line| line.starts_with("subscribed")).is_some());
        (process, said)
    }
}

/// The reference, as a TCP client of `amid`, a TCP server or on a UDP
/// socket, with its own destination `kizuna.ref`, which proves every packet
/// it receives.
pub struct Reference {
    _process: Running,
    pub destination: String,
    pub events: Receiver<String>,
    stdin: ChildStdin,
    _config: Dir,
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
        let python = std::env::var_os("AMI_INTEROP_PYTHON").expect(NEEDS);
        let script = interop("reference_peer.py");
        let config = Dir::new("reference");
        let mut process = Running(
            Command::new(python)
                .arg(script)
                .args(flags)
                .arg(&config.0)
                .args([interface, "kizuna", "ref"])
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
            _config: config,
            _process: process,
        }
    }

    pub fn command(&mut self, json: &str) {
        writeln!(self.stdin, "{json}").unwrap();
        self.stdin.flush().unwrap();
    }

    pub fn wait(&self, event: &str) -> Option<String> {
        let tag = format!("\"event\": \"{event}\"");
        wait_for(&self.events, |line| line.contains(&tag))
    }

    /// Waits until the reference has heard `amid`'s announce.
    pub fn hears(&self, amid: &Amid) {
        let heard = wait_for(&self.events, |line| {
            line.contains("\"event\": \"announce\"")
                && field(line, "destination") == amid.destination
        });
        assert!(heard.is_some(), "the reference never took Ami's announce");
    }

    /// Opens a link to `amid`'s destination.
    pub fn link_to(&mut self, amid: &Amid) {
        let command = format!(
            r#"{{"cmd": "link", "to": "{}", "app": "kizuna", "aspects": ["zone"]}}"#,
            amid.destination
        );
        self.command(&command);
    }

    /// Sends `data` as a channel message of type `msgtype` on the newest
    /// link: Ami's envelope (D24) is the reference's channel envelope.
    pub fn channel_send(&mut self, msgtype: u16, data: &[u8]) {
        let command = format!(
            r#"{{"cmd": "channel_send", "msgtype": {msgtype}, "data": "{}"}}"#,
            hex(data)
        );
        self.command(&command);
    }

    /// Sends `data` to `amid`'s destination as a single packet.
    pub fn send_to(&mut self, amid: &Amid, data: &[u8]) {
        let command = format!(
            r#"{{"cmd": "send", "to": "{}", "app": "kizuna", "aspects": ["zone"], "data": "{}"}}"#,
            amid.destination,
            hex(data),
        );
        self.command(&command);
    }
}
