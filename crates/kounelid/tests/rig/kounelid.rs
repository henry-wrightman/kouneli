//! The Kouneli side of an interop test: an `kounelid` daemon on 127.0.0.1, or, with
//! `KOUNELI_INTEROP_ANDROID` set, a node in the rig app on that device (ADR
//! 0010). Either way it listens for TCP (`port`), dials, or has one UDP
//! interface (`port` 0), with [`ASPECT`] registered, and the tests drive it
//! the same way.

use std::process::{Command, Output, Stdio};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use super::android::{self, Session};
use super::{ASPECT, Dir, KOUNELID, Running, STARTUP, deadline, lines, wait_for, wait_within};

pub struct Amid {
    side: Side,
    /// Kouneli's destination for [`ASPECT`], in hex.
    pub destination: String,
    /// Where the reference connects on 127.0.0.1, or 0.
    pub port: u16,
}

enum Side {
    /// Fields drop in order: the process stops before its directory goes.
    Local {
        _process: Running,
        /// Kept so the daemon never writes into a closed pipe.
        _said: Receiver<String>,
        data: Dir,
    },
    Android(Session),
}

/// What keeps a subscription open: an `kounelid subscribe` process, or a
/// connection to the rig.
pub enum Subscriber {
    Local(Running),
    Android(std::net::TcpStream),
}

impl Amid {
    pub fn start() -> Self {
        Self::start_with(&[])
    }

    /// Kouneli listening for TCP, with `extra` `kounelid` flags after the usual ones.
    /// The rig app takes no flags: its node proves deliveries, as `kounelid`
    /// does by default.
    pub fn start_with(extra: &[&str]) -> Self {
        let kounelid = match android::serial() {
            Some(serial) => Self::on_device(Session::start(&serial, "listen")),
            None => Self::spawn(&["--listen", "127.0.0.1:0"], extra),
        };
        assert_ne!(kounelid.port, 0, "Kouneli isn't listening");
        kounelid
    }

    /// Kouneli connecting to a TCP server on 127.0.0.1:`port`.
    pub fn connecting(port: u16) -> Self {
        match android::serial() {
            Some(serial) => Self::on_device(Session::start(&serial, &android::connect(port))),
            None => Self::spawn(&["--connect", &format!("127.0.0.1:{port}")], &[]),
        }
    }

    /// Kouneli with one UDP interface on 127.0.0.1:`own`, sending to
    /// 127.0.0.1:`peer` (D28), and `extra` `kounelid` flags.
    pub fn start_udp(own: u16, peer: u16, extra: &[&str]) -> Self {
        match android::serial() {
            Some(serial) => Self::on_device(Session::start_udp(&serial, own, peer)),
            None => {
                let udp = format!("127.0.0.1:{own},127.0.0.1:{peer}");
                Self::spawn(&["--udp", &udp], extra)
            }
        }
    }

    /// Stops Kouneli and starts it again with the same keys, listening on the
    /// same port, so a peer that reconnects finds it there.
    pub fn restart(self) -> Self {
        let Self { side, port, .. } = self;
        match side {
            Side::Android(mut session) => {
                let destination = session.restart();
                Self {
                    side: Side::Android(session),
                    destination,
                    port,
                }
            }
            Side::Local {
                _process: process,
                data,
                ..
            } => {
                drop(process);
                let listen = format!("127.0.0.1:{port}");
                Self::spawn_in(data, &["--listen", &listen], &[])
            }
        }
    }

    /// Sends `text` to `to` in `bulk`; the output's status says whether it went.
    pub fn send(&self, to: &str, text: &str) -> Output {
        match &self.side {
            Side::Android(session) => session.send(to, text),
            Side::Local { .. } => self
                .command(&["send", "--to", to, "--class", "bulk", text])
                .output()
                .unwrap(),
        }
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

    /// What `kounelid status` prints; on a device, its `links` line.
    pub fn status(&self) -> String {
        match &self.side {
            Side::Android(session) => session.status(),
            Side::Local { .. } => {
                let out = self.command(&["status"]).output().unwrap();
                String::from_utf8(out.stdout).unwrap()
            }
        }
    }

    /// Each message to [`ASPECT`], as `kounelid subscribe` prints it.
    pub fn subscribe(&self) -> (Subscriber, Receiver<String>) {
        if let Side::Android(session) = &self.side {
            let (stream, said) = session.subscribe();
            return (Subscriber::Android(stream), said);
        }
        let mut process = Running(
            self.command(&["subscribe", "--aspect", ASPECT])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let said = lines(process.0.stdout.take().unwrap());
        assert!(wait_for(&said, |line| line.starts_with("subscribed")).is_some());
        (Subscriber::Local(process), said)
    }

    fn on_device(session: Session) -> Self {
        Self {
            destination: session.destination.clone(),
            port: session.port,
            side: Side::Android(session),
        }
    }

    fn spawn(interface: &[&str], extra: &[&str]) -> Self {
        Self::spawn_in(Dir::new("kounelid"), interface, extra)
    }

    fn spawn_in(data: Dir, interface: &[&str], extra: &[&str]) -> Self {
        let mut process = Running(
            Command::new(KOUNELID)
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
            if let Some(rest) = line.strip_prefix("kounelid: ithrane.zone is Destination(") {
                destination = rest.trim_end_matches(')').to_owned();
            }
            if let Some(address) = line.strip_prefix("kounelid: listening on 127.0.0.1:") {
                port = address.parse().unwrap();
            }
            line.starts_with("kounelid: running as")
        });
        assert!(ready.is_some(), "kounelid didn't start");
        Self {
            side: Side::Local {
                _process: process,
                _said: said,
                data,
            },
            destination,
            port,
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let Side::Local { data, .. } = &self.side else {
            panic!("only a local kounelid takes commands");
        };
        let mut command = Command::new(KOUNELID);
        command
            .arg(args[0])
            .arg("--data")
            .arg(&data.0)
            .args(&args[1..]);
        command
    }
}
