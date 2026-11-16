//! Interop with the pinned reference Reticulum (spec §4, §15, invariant
//! COMPAT-1, ADR 0004, decision register D49). Each test runs `amid` and the
//! reference as separate programs on 127.0.0.1: the reference through Ami's
//! own driver, `interop/reference_peer.py`, as a TCP client of `amid`.
//!
//! The tests need the reference installed by `interop/setup.sh`, so they are
//! ignored by default. Run them with the venv's Python in
//! `AMI_INTEROP_PYTHON`:
//!
//! ```text
//! AMI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p amid --test interop -- --ignored
//! ```

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::{Duration, Instant};

const AMID: &str = env!("CARGO_BIN_EXE_amid");
const NEEDS: &str = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)";
/// Ami's aspect, which the reference addresses as app `kizuna`, aspect `zone`.
const ASPECT: &str = "kizuna.zone";
/// Long enough for either side to start, connect and announce.
const WAIT: Duration = Duration::from_secs(15);

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A fresh directory with mode 0700, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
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
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The lines `from` writes, as they come.
fn lines(from: impl Read + Send + 'static) -> Receiver<String> {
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

/// The first line from `lines` within [`WAIT`] that `wanted` accepts.
fn wait_for(lines: &Receiver<String>, mut wanted: impl FnMut(&str) -> bool) -> Option<String> {
    let until = deadline();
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
fn field(line: &str, name: &str) -> String {
    let key = format!("\"{name}\": \"");
    let (_, rest) = line.split_once(&key).unwrap();
    rest.split_once('"').unwrap().0.to_owned()
}

/// When a wait starting now gives up.
fn deadline() -> Instant {
    Instant::now().checked_add(WAIT).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// An `amid` daemon listening on 127.0.0.1, with [`ASPECT`] registered.
struct Amid {
    data: Dir,
    destination: String,
    port: u16,
    _process: Running,
}

impl Amid {
    fn start() -> Self {
        let data = Dir::new("amid");
        let mut process = Running(
            Command::new(AMID)
                .args([
                    "run",
                    "--listen",
                    "127.0.0.1:0",
                    "--aspect",
                    ASPECT,
                    "--data",
                ])
                .arg(&data.0)
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let said = lines(process.0.stderr.take().unwrap());
        let mut destination = String::new();
        let mut port = 0;
        let ready = wait_for(&said, |line| {
            if let Some(rest) = line.strip_prefix("amid: kizuna.zone is Destination(") {
                destination = rest.trim_end_matches(')').to_owned();
            }
            if let Some(address) = line.strip_prefix("amid: listening on 127.0.0.1:") {
                port = address.parse().unwrap();
            }
            line.starts_with("amid: running as")
        });
        assert!(ready.is_some() && port != 0, "amid didn't start");
        Self {
            data,
            destination,
            port,
            _process: process,
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(AMID);
        command
            .arg(args[0])
            .arg("--data")
            .arg(&self.data.0)
            .args(&args[1..]);
        command
    }

    fn send(&self, to: &str, text: &str) -> Output {
        self.command(&["send", "--to", to, "--class", "bulk", text])
            .output()
            .unwrap()
    }

    /// Sends until a path is known, as an application would after `NoPath`.
    fn send_when_known(&self, to: &str, text: &str) -> bool {
        let until = deadline();
        while Instant::now() < until {
            if self.send(to, text).status.success() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        false
    }

    fn subscribe(&self) -> (Running, Receiver<String>) {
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

/// The reference, as a TCP client of `amid`, with its own destination
/// `kizuna.ref`, which proves every packet it receives.
struct Reference {
    destination: String,
    events: Receiver<String>,
    stdin: ChildStdin,
    _config: Dir,
    _process: Running,
}

impl Reference {
    fn start(amid: &Amid) -> Self {
        let python = std::env::var_os("AMI_INTEROP_PYTHON").expect(NEEDS);
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../interop/reference_peer.py");
        let config = Dir::new("reference");
        let mut process = Running(
            Command::new(python)
                .arg(script)
                .arg(&config.0)
                .args([&amid.port.to_string(), "kizuna", "ref"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let events = lines(process.0.stdout.take().unwrap());
        let ready = wait_for(&events, |line| line.contains("\"event\": \"ready\"")).unwrap();
        Self {
            destination: field(&ready, "destination"),
            events,
            stdin: process.0.stdin.take().unwrap(),
            _config: config,
            _process: process,
        }
    }

    fn command(&mut self, json: &str) {
        writeln!(self.stdin, "{json}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn wait(&self, event: &str) -> Option<String> {
        let tag = format!("\"event\": \"{event}\"");
        wait_for(&self.events, |line| line.contains(&tag))
    }

    /// Waits until the reference has heard `amid`'s announce.
    fn hears(&self, amid: &Amid) {
        let heard = wait_for(&self.events, |line| {
            line.contains("\"event\": \"announce\"")
                && field(line, "destination") == amid.destination
        });
        assert!(heard.is_some(), "the reference never took Ami's announce");
    }

    /// Sends `data` to `amid`'s destination as a single packet.
    fn send_to(&mut self, amid: &Amid, data: &[u8]) {
        let command = format!(
            r#"{{"cmd": "send", "to": "{}", "app": "kizuna", "aspects": ["zone"], "data": "{}"}}"#,
            amid.destination,
            hex(data),
        );
        self.command(&command);
    }
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_takes_amis_announce() {
    let amid = Amid::start();
    let reference = Reference::start(&amid);
    reference.hears(&amid);
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_ami_takes_the_references_announce_and_its_single_packet_opens_there() {
    let amid = Amid::start();
    let mut reference = Reference::start(&amid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(amid.send_when_known(&reference.destination, "hello reference"));
    let got = reference
        .wait("packet")
        .expect("no packet at the reference");
    // Ami's class byte (D29), then the text.
    let mut expected = vec![4];
    expected.extend_from_slice(b"hello reference");
    assert_eq!(field(&got, "data"), hex(&expected));
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_single_packet_from_the_reference_reaches_an_ami_stream() {
    let amid = Amid::start();
    let (_subscriber, messages) = amid.subscribe();
    let mut reference = Reference::start(&amid);
    reference.hears(&amid);
    let mut payload = vec![2];
    payload.extend_from_slice(b"hello ami");
    reference.send_to(&amid, &payload);
    let got = wait_for(&messages, |_| true).expect("nothing reached the stream");
    assert_eq!(got, r#"Payment text "hello ami""#);
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_answers_amis_path_request() {
    // The reference hasn't announced, so Ami's first send finds no path and
    // asks for one (D44); the reference answers for its own destination.
    let amid = Amid::start();
    let reference = Reference::start(&amid);
    reference.hears(&amid);
    let refused = amid.send(&reference.destination, "early");
    assert!(!refused.status.success());
    assert!(amid.send_when_known(&reference.destination, "after the answer"));
    assert!(reference.wait("packet").is_some());
}
