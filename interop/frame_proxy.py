"""A TCP proxy that records every frame between two Reticulum-framed peers.

Ami's own code, standard library only. It listens on one address, connects
each accepted client to the target, passes bytes through unchanged, and
writes each complete frame it sees as a JSON line: the direction ("a2b" from
the client to the target, "b2a" back) and the frame's bytes in hex, with the
framing removed (flag 0x7E, escape 0x7D, escaped bytes XOR 0x20; decision
register D27).

Usage: frame_proxy.py LISTEN_PORT TARGET_PORT CAPTURE_FILE
"""

import json
import socket
import sys
import threading

FLAG = 0x7E
ESCAPE = 0x7D
MAX_FRAME = 4096


class Deframer:
    """Splits a byte stream into unescaped frames, dropping oversized ones."""

    def __init__(self):
        self.frame = None
        self.escaped = False

    def feed(self, data):
        frames = []
        for byte in data:
            if byte == FLAG:
                if self.frame:
                    frames.append(bytes(self.frame))
                self.frame = bytearray()
                self.escaped = False
            elif self.frame is None:
                continue
            elif byte == ESCAPE:
                self.escaped = True
            else:
                if self.escaped:
                    byte ^= 0x20
                    self.escaped = False
                self.frame.append(byte)
                if len(self.frame) > MAX_FRAME:
                    self.frame = None
        return frames


def pump(source, sink, direction, capture, lock):
    deframer = Deframer()
    try:
        while True:
            data = source.recv(65536)
            if not data:
                break
            sink.sendall(data)
            for frame in deframer.feed(data):
                line = json.dumps({"dir": direction, "hex": frame.hex()})
                with lock:
                    capture.write(line + "\n")
                    capture.flush()
    except OSError:
        pass
    finally:
        for sock in (source, sink):
            try:
                sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def main():
    listen_port, target_port, capture_path = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
    lock = threading.Lock()
    capture = open(capture_path, "a", encoding="utf-8")
    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    server.bind(("127.0.0.1", listen_port))
    server.listen(4)
    print(json.dumps({"event": "listening", "port": server.getsockname()[1]}), flush=True)
    while True:
        client, _ = server.accept()
        target = socket.create_connection(("127.0.0.1", target_port))
        for args in ((client, target, "a2b"), (target, client, "b2a")):
            threading.Thread(target=pump, args=(*args, capture, lock), daemon=True).start()


if __name__ == "__main__":
    main()
