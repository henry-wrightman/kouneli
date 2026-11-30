"""Captures the pinned reference's interface access codes (ADR 0017 decision 5).

Kouneli's own code, standard library only. For each variation it runs two
reference peers, `reference_peer.py`, on 127.0.0.1: A as a TCP server and B as
a TCP client, joined through `frame_proxy.py`. Kouneli drops packets carrying
a code, so both ends are the reference. Each side announces, then B sends A
one packet. It writes, per variation, the access settings, both peers'
destinations and identities, the frames the proxy saw, which announces and
packets each side received, and the lines in the reference's logs that
mention an access code. Nothing leaves 127.0.0.1.

Usage: ifac_capture.py PYTHON OUT_DIR [VARIATION ...]

PYTHON is the venv's Python from interop/setup.sh. OUT_DIR gets one JSON
file per variation, `summary.json`, and `ifac.jsonl`: one line per
variation with its settings, both peers, the frames and the log lines,
which `interop/captures/ifac.jsonl` keeps as vectors. Naming variations
runs only those.
"""

import json
import os
import queue
import shutil
import socket
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
APP, ASPECT = "kouneli_ifac", "probe"
# How long each side gets after announcing and after sending.
SETTLE = 3.0

# (name, A's access flags, B's access flags). Sizes are in bits.
VARIATIONS = [
    ("open", [], []),
    ("name", ["--network-name", "kouneli-net"], ["--network-name", "kouneli-net"]),
    ("passphrase", ["--passphrase", "s3cret"], ["--passphrase", "s3cret"]),
    ("both", ["--network-name", "kouneli-net", "--passphrase", "s3cret"],
     ["--network-name", "kouneli-net", "--passphrase", "s3cret"]),
    *[
        (f"both-{bits}", ["--network-name", "kouneli-net", "--passphrase", "s3cret", "--ifac-size", str(bits)],
         ["--network-name", "kouneli-net", "--passphrase", "s3cret", "--ifac-size", str(bits)])
        for bits in (8, 16, 64, 128, 256, 512)
    ],
    ("other-passphrase", ["--passphrase", "s3cret"], ["--passphrase", "other"]),
    ("other-name", ["--network-name", "kouneli-net"], ["--network-name", "other-net"]),
    ("other-size", ["--passphrase", "s3cret", "--ifac-size", "64"],
     ["--passphrase", "s3cret", "--ifac-size", "128"]),
    ("a-only", ["--passphrase", "s3cret"], []),
    ("b-only", [], ["--passphrase", "s3cret"]),
]


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


class Process:
    """A child printing JSON lines, read on a thread of its own."""

    def __init__(self, argv):
        self.child = subprocess.Popen(
            argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, cwd=HERE
        )
        self.events = []
        self.queue = queue.Queue()
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.child.stdout:
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            self.events.append(event)
            self.queue.put(event)

    def wait_for(self, name, timeout=20.0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                event = self.queue.get(timeout=max(0.0, deadline - time.monotonic()))
            except queue.Empty:
                break
            if event.get("event") == name:
                return event
        raise TimeoutError(name)

    def send(self, command):
        self.child.stdin.write(json.dumps(command) + "\n")
        self.child.stdin.flush()

    def stop(self):
        try:
            self.send({"cmd": "quit"})
        except (BrokenPipeError, ValueError):
            pass
        try:
            self.child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.child.kill()


def log_lines(config_dir):
    """The reference's log lines that mention an access code."""
    path = os.path.join(config_dir, "logfile")
    if not os.path.exists(path):
        return []
    with open(path, encoding="utf-8", errors="replace") as log:
        return [line.strip() for line in log if "IFAC" in line or "access code" in line.lower()]


def run(python, out_dir, name, a_flags, b_flags):
    work = os.path.join(out_dir, "work", name)
    shutil.rmtree(work, ignore_errors=True)
    capture = os.path.join(work, "frames.jsonl")
    os.makedirs(work)
    a_port, proxy_port = free_port(), free_port()
    peer = os.path.join(HERE, "reference_peer.py")
    a = Process([python, "-I", peer, *a_flags, os.path.join(work, "a"), f"server:{a_port}", APP, ASPECT])
    a_ready = a.wait_for("ready")
    proxy = Process([sys.executable, "-I", os.path.join(HERE, "frame_proxy.py"), str(proxy_port), str(a_port), capture])
    proxy.wait_for("listening")
    b = Process([python, "-I", peer, *b_flags, os.path.join(work, "b"), str(proxy_port), APP, ASPECT])
    b_ready = b.wait_for("ready")
    time.sleep(2.0)
    a.send({"cmd": "announce"})
    b.send({"cmd": "announce"})
    time.sleep(SETTLE)
    b.send({"cmd": "send", "to": a_ready["destination"], "app": APP, "aspects": [ASPECT], "data": "6b6f756e656c69"})
    time.sleep(SETTLE)
    for process in (a, b, proxy):
        process.stop()
    frames = []
    if os.path.exists(capture):
        with open(capture, encoding="utf-8") as lines:
            frames = [json.loads(line) for line in lines if line.strip()]
    result = {
        "variation": name,
        "a_flags": a_flags,
        "b_flags": b_flags,
        "a": {k: a_ready.get(k) for k in ("destination", "identity", "public_key")},
        "b": {k: b_ready.get(k) for k in ("destination", "identity", "public_key")},
        "a_heard": [e for e in a.events if e.get("event") in ("announce", "packet")],
        "b_heard": [e for e in b.events if e.get("event") in ("announce", "packet", "sent", "delivered", "error")],
        "frames": frames,
        "a_log": log_lines(os.path.join(work, "a")),
        "b_log": log_lines(os.path.join(work, "b")),
    }
    with open(os.path.join(out_dir, f"{name}.json"), "w", encoding="utf-8") as out:
        json.dump(result, out, indent=1)
    vector = {k: result[k] for k in ("variation", "a_flags", "b_flags", "a", "b", "frames")}
    vector["a_heard"] = [e["event"] for e in result["a_heard"]]
    vector["b_heard"] = [e["event"] for e in result["b_heard"]]
    vector["logs"] = sorted({line.split("]", 2)[-1].strip() for line in result["a_log"] + result["b_log"]})
    with open(os.path.join(out_dir, "ifac.jsonl"), "a", encoding="utf-8") as out:
        out.write(json.dumps(vector, separators=(",", ":")) + "\n")
    return result


def main():
    python, out_dir, chosen = sys.argv[1], sys.argv[2], set(sys.argv[3:])
    os.makedirs(out_dir, exist_ok=True)
    vectors = os.path.join(out_dir, "ifac.jsonl")
    if os.path.exists(vectors):
        os.remove(vectors)
    summary = []
    for name, a_flags, b_flags in VARIATIONS:
        if chosen and name not in chosen:
            continue
        result = run(python, out_dir, name, a_flags, b_flags)
        summary.append({
            "variation": name,
            "frames": len(result["frames"]),
            "a_heard": [e["event"] for e in result["a_heard"]],
            "b_heard": [e["event"] for e in result["b_heard"]],
            "log_lines": len(result["a_log"]) + len(result["b_log"]),
        })
        print(json.dumps(summary[-1]), flush=True)
    with open(os.path.join(out_dir, "summary.json"), "w", encoding="utf-8") as out:
        json.dump(summary, out, indent=1)


if __name__ == "__main__":
    main()
