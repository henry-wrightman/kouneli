//! The `kounelid` program itself (decision register D34): its exit codes, what
//! it prints, and a daemon that starts and says so.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::sync_channel;
use std::time::Duration;

const KOUNELID: &str = env!("CARGO_BIN_EXE_kounelid");

/// How long a daemon may take to say it started. A first launch can be
/// slow: macOS checks a freshly linked binary before it runs, which took
/// about 20 seconds on a development machine. The test is about what the
/// daemon says, not how fast it starts.
const STARTUP: Duration = Duration::from_secs(60);

/// A fresh data directory with `mode`, removed when dropped.
struct Data(PathBuf);

impl Data {
    fn new(name: &str, mode: u32) -> Self {
        let path = std::env::temp_dir().join(format!("kounelid-bin-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        Self(path)
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An `kounelid` process, killed and reaped when dropped. A failing assertion
/// unwinds past a test's own `kill`, and a dropped [`Child`] keeps running,
/// so without this every failed run, as under mutation testing, left a
/// daemon behind.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn help_prints_the_usage_and_succeeds() {
    let out = Command::new(KOUNELID).arg("help").output().unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .starts_with("usage: kounelid run --data DIR")
    );
}

#[test]
fn a_bad_command_line_says_why_and_exits_2() {
    let out = Command::new(KOUNELID).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.starts_with(
            "kounelid: expected `run`, `status`, `send`, `subscribe` or `help`\nusage:"
        ),
        "{stderr}"
    );
}

#[test]
fn a_daemon_that_cant_start_says_why_and_exits_1() {
    let data = Data::new("exposed", 0o777);
    let out = Command::new(KOUNELID)
        .args(["run", "--data"])
        .arg(&data.0)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "kounelid: someone else can write to the data directory\n"
    );
}

#[test]
fn a_daemon_reports_what_it_set_up_and_runs_until_stopped() {
    let data = Data::new("running", 0o700);
    let mut child = Running(
        Command::new(KOUNELID)
            .args([
                "run",
                "--listen",
                "127.0.0.1:0",
                "--aspect",
                "ithrane.zone",
                "--data",
            ])
            .arg(&data.0)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stderr = child.0.stderr.take().unwrap();
    let (lines, received) = sync_channel(16);
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                return;
            }
        }
    });
    let mut seen = Vec::new();
    while let Ok(line) = received.recv_timeout(STARTUP) {
        let done = line.starts_with("kounelid: running as");
        seen.push(line);
        if done {
            break;
        }
    }
    assert!(child.0.try_wait().unwrap().is_none(), "still running");
    drop(child);
    assert_eq!(seen.len(), 3, "the daemon said too little: {seen:?}");
    assert!(
        seen[0].starts_with("kounelid: ithrane.zone is Destination("),
        "{seen:?}"
    );
    assert!(
        seen[1].starts_with("kounelid: listening on 127.0.0.1:"),
        "{seen:?}"
    );
    assert!(
        seen[2].starts_with("kounelid: running as IdentityHash("),
        "{seen:?}"
    );
}

/// Starts `kounelid run` on `data` and waits until it says it is running.
fn daemon(data: &Data) -> Running {
    let mut child = Running(
        Command::new(KOUNELID)
            .args(["run", "--aspect", "ithrane.zone", "--data"])
            .arg(&data.0)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut lines = BufReader::new(child.0.stderr.take().unwrap()).lines();
    while let Some(Ok(line)) = lines.next() {
        if line.starts_with("kounelid: running as") {
            break;
        }
    }
    // Keep reading, so a later log line never meets a closed pipe.
    std::thread::spawn(move || lines.map_while(Result::ok).for_each(drop));
    child
}

#[test]
fn the_control_commands_talk_to_a_running_daemon() {
    let data = Data::new("control", 0o700);
    let mut child = daemon(&data);
    let status = Command::new(KOUNELID)
        .args(["status", "--data"])
        .arg(&data.0)
        .output()
        .unwrap();
    assert!(status.status.success());
    assert!(
        String::from_utf8(status.stdout)
            .unwrap()
            .starts_with("identity IdentityHash(")
    );
    let mut subscriber = Running(
        Command::new(KOUNELID)
            .args(["subscribe", "--aspect", "ithrane.zone", "--data"])
            .arg(&data.0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut first = String::new();
    BufReader::new(subscriber.0.stdout.take().unwrap())
        .read_line(&mut first)
        .unwrap();
    assert!(first.starts_with("subscribed Destination("), "{first}");
    let nowhere = "000102030405060708090a0b0c0d0e0f";
    let sent = Command::new(KOUNELID)
        .args(["send", "--to", nowhere, "hello", "--data"])
        .arg(&data.0)
        .output()
        .unwrap();
    assert_eq!(sent.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(sent.stderr).unwrap(),
        "kounelid: refused: NoPath\n"
    );
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    // The daemon's end closes, so the subscriber finishes on its own.
    assert!(subscriber.0.wait().unwrap().success());
    let gone = Command::new(KOUNELID)
        .args(["status", "--data"])
        .arg(&data.0)
        .output()
        .unwrap();
    assert_eq!(gone.status.code(), Some(1));
}

#[test]
fn a_daemon_a_test_drops_is_stopped() {
    // What a failing assertion does: unwind past the test's own `kill`.
    let data = Data::new("dropped", 0o700);
    let running = daemon(&data);
    let pid = running.0.id().to_string();
    drop(running);
    let alive = Command::new("kill")
        .args(["-0", &pid])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!alive.success(), "kounelid {pid} still running");
}

#[test]
fn sigterm_or_sigint_stops_a_daemon_cleanly() {
    // D111: the first signal stops the node and waits for its radios, so a
    // radio that owes its station's identification can send it.
    for signal in ["-TERM", "-INT"] {
        let data = Data::new(&format!("signal{signal}"), 0o700);
        let mut child = Running(
            Command::new(KOUNELID)
                .args(["run", "--data"])
                .arg(&data.0)
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stderr = child.0.stderr.take().unwrap();
        let (lines, received) = sync_channel(16);
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if lines.send(line).is_err() {
                    return;
                }
            }
        });
        while let Ok(line) = received.recv_timeout(STARTUP) {
            if line.starts_with("kounelid: running as") {
                break;
            }
        }
        let pid = child.0.id().to_string();
        let sent = Command::new("kill").args([signal, &pid]).status().unwrap();
        assert!(sent.success());
        // Until the daemon closes its stderr by exiting.
        let mut said = Vec::new();
        while let Ok(line) = received.recv_timeout(Duration::from_secs(30)) {
            said.push(line);
        }
        let status = exited(&mut child.0, signal);
        assert!(status.success(), "{signal}: {status}, said {said:?}");
        assert_eq!(
            said,
            ["kounelid: stopping", "kounelid: stopped"],
            "{signal}"
        );
    }
}

/// How `child` exited, failing if it hasn't within 30 s.
fn exited(child: &mut Child, signal: &str) -> std::process::ExitStatus {
    let deadline = std::time::Instant::now()
        .checked_add(Duration::from_secs(30))
        .unwrap();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{signal}: still running"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
