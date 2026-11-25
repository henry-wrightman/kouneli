//! The Kouneli side on an Android device (ADR 0010): a session with the rig app
//! (`android/rig`), through its control channel on the device's 127.0.0.1,
//! which `adb forward` brings to the host. The reference stays on the
//! host's 127.0.0.1: an emulator reaches it as 10.0.2.2, and the host
//! reaches the device's listener through another `adb forward`, or its UDP
//! socket through `adb emu redir`.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus, Output};
use std::sync::Mutex;
use std::sync::mpsc::Receiver;

use super::{lines, wait_for};

/// Where the rig's control channel listens on the device.
const CONTROL_PORT: u16 = 7171;
/// How an emulator reaches the host's 127.0.0.1.
const HOST: &str = "10.0.2.2";

/// The adb serial of the device to run Kouneli on, if any.
pub fn serial() -> Option<String> {
    std::env::var("KOUNELI_INTEROP_ANDROID")
        .ok()
        .filter(|s| !s.is_empty())
}

/// The rig's mode for dialling the host's 127.0.0.1:`port`.
pub fn connect(port: u16) -> String {
    format!("connect {HOST}:{port}")
}

/// Runs `adb -s serial args`, returning what it printed.
fn adb(serial: &str, args: &[&str]) -> String {
    let out = Command::new("adb")
        .args(["-s", serial])
        .args(args)
        .output()
        .expect("adb: is the Android SDK's platform-tools on PATH?");
    assert!(
        out.status.success(),
        "adb {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A host port forwarded to the device's `port`, chosen by adb.
fn forward(serial: &str, port: u16) -> u16 {
    adb(serial, &["forward", "tcp:0", &format!("tcp:{port}")])
        .trim()
        .parse()
        .unwrap()
}

/// The host port forwarded to the rig's control channel on `serial`,
/// starting the rig there once per test run.
fn control(serial: &str) -> u16 {
    static PORTS: Mutex<Vec<(String, u16)>> = Mutex::new(Vec::new());
    let mut ports = PORTS.lock().unwrap();
    if let Some((_, port)) = ports.iter().find(|(known, _)| known == serial) {
        return *port;
    }
    adb(serial, &["shell", "am", "force-stop", "kouneli.rig"]);
    adb(
        serial,
        &[
            "shell",
            "am",
            "start",
            "-W",
            "-n",
            "kouneli.rig/.RigActivity",
        ],
    );
    let port = forward(serial, CONTROL_PORT);
    ports.push((serial.to_owned(), port));
    port
}

/// One node in the rig, alive while the session's connection is open.
pub struct Session {
    serial: String,
    stream: TcpStream,
    reader: Mutex<BufReader<TcpStream>>,
    id: String,
    pub destination: String,
    /// The host port the reference connects to, or 0.
    pub port: u16,
    /// What to undo when the session ends.
    forwarded: Option<u16>,
    redirected: Option<u16>,
}

impl Session {
    /// A node running `mode`: `listen`, `connect HOST:PORT`, or `bluetooth`
    /// between phones.
    pub fn start(serial: &str, mode: &str) -> Self {
        let mut session = Self::open(serial);
        let ready = session.ask(&format!("run {mode}"));
        session.ready(&ready);
        if mode == "listen" {
            let device_port: u16 = ready.split(' ').nth(2).unwrap().parse().unwrap();
            let host_port = forward(serial, device_port);
            session.forwarded = Some(host_port);
            session.port = host_port;
        }
        session
    }

    /// A node with a UDP socket the host's 127.0.0.1:`own` reaches, sending
    /// to the host's 127.0.0.1:`peer`. Needs an emulator: `adb emu redir`.
    pub fn start_udp(serial: &str, own: u16, peer: u16) -> Self {
        let mut session = Self::open(serial);
        adb(
            serial,
            &["emu", "redir", "add", &format!("udp:{own}:{own}")],
        );
        session.redirected = Some(own);
        let ready = session.ask(&format!("run udp {own} {HOST}:{peer}"));
        session.ready(&ready);
        session
    }

    /// Stops the node and starts it again with the same keys and interface.
    pub fn restart(&mut self) -> String {
        let ready = self.ask("restart");
        self.ready(&ready);
        self.destination.clone()
    }

    pub fn send(&self, to: &str, text: &str) -> Output {
        let answer = self.ask(&format!("send {to} bulk {}", super::hex(text.as_bytes())));
        let code = if answer == "ok" { 0 } else { 1 << 8 };
        Output {
            status: ExitStatus::from_raw(code),
            stdout: Vec::new(),
            stderr: answer.into_bytes(),
        }
    }

    /// The rig's `name value` pairs, a line each, as `kounelid status` prints them.
    pub fn status(&self) -> String {
        let answer = self.ask("status");
        let words: Vec<&str> = answer.split(' ').collect();
        words
            .chunks(2)
            .map(|pair| format!("{}\n", pair.join(" ")))
            .collect()
    }

    /// Each message to Kouneli's aspect, formatted as `kounelid subscribe` does.
    pub fn subscribe(&self) -> (TcpStream, Receiver<String>) {
        let mut stream = TcpStream::connect(("127.0.0.1", control(&self.serial))).unwrap();
        writeln!(stream, "subscribe {}", self.id).unwrap();
        let raw = lines(stream.try_clone().unwrap());
        assert!(wait_for(&raw, |line| line == "subscribed").is_some());
        let (send, said) = std::sync::mpsc::sync_channel(256);
        std::thread::spawn(move || {
            for line in raw {
                let Some(shown) = shown(&line) else { continue };
                if send.send(shown).is_err() {
                    return;
                }
            }
        });
        (stream, said)
    }

    fn open(serial: &str) -> Self {
        let stream = TcpStream::connect(("127.0.0.1", control(serial))).unwrap();
        Self {
            serial: serial.to_owned(),
            reader: Mutex::new(BufReader::new(stream.try_clone().unwrap())),
            stream,
            id: String::new(),
            destination: String::new(),
            port: 0,
            forwarded: None,
            redirected: None,
        }
    }

    /// Takes `ready DESTINATION PORT SESSION`.
    fn ready(&mut self, answer: &str) {
        let words: Vec<&str> = answer.split(' ').collect();
        assert_eq!(words.first(), Some(&"ready"), "the rig said {answer}");
        self.destination = words[1].to_owned();
        self.id = words[3].to_owned();
    }

    fn ask(&self, request: &str) -> String {
        let mut stream = &self.stream;
        writeln!(stream, "{request}").unwrap();
        let mut answer = String::new();
        self.reader.lock().unwrap().read_line(&mut answer).unwrap();
        answer.trim_end().to_owned()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        if let Some(port) = self.forwarded {
            let _ = Command::new("adb")
                .args([
                    "-s",
                    &self.serial,
                    "forward",
                    "--remove",
                    &format!("tcp:{port}"),
                ])
                .output();
        }
        if let Some(own) = self.redirected {
            let _ = Command::new("adb")
                .args([
                    "-s",
                    &self.serial,
                    "emu",
                    "redir",
                    "del",
                    &format!("udp:{own}"),
                ])
                .output();
        }
    }
}

/// A rig `message CLASS DATA` line as `kounelid subscribe` prints it, with the
/// same rules for text and hex.
fn shown(line: &str) -> Option<String> {
    let mut words = line.strip_prefix("message ")?.split(' ');
    let class = words.next()?;
    let data = words.next().unwrap_or("");
    let bytes: Vec<u8> = data
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    // KouneliPriority's Kotlin name, PAYMENT, as Rust's Debug prints it: Payment.
    let mut letters = class.chars();
    let first = letters.next()?.to_ascii_uppercase();
    let name: String = std::iter::once(first)
        .chain(letters.map(|c| c.to_ascii_lowercase()))
        .collect();
    let payload = match std::str::from_utf8(&bytes) {
        Ok(text) => format!("text {text:?}"),
        Err(_) => format!("hex {data}"),
    };
    Some(format!("{name} {payload}"))
}
