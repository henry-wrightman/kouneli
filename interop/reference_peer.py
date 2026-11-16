"""Drives the pinned reference Reticulum as a peer for Ami's interop tests.

Ami's own code. It uses only the reference's public API as the manual
describes it, and runs the reference as a separate program (spec §4, ADR
0004). It writes its own config: one TCP client interface to 127.0.0.1, no
shared instance, no transport, and nothing else, so the reference never
discovers or reaches anything on the LAN.

Events go to stdout as JSON lines. Commands come on stdin as JSON lines:

    {"cmd": "announce"}
    {"cmd": "request_path", "to": HEX}
    {"cmd": "has_path", "to": HEX}
    {"cmd": "send", "to": HEX, "app": NAME, "aspects": [..], "data": HEX}
    {"cmd": "link", "to": HEX, "app": NAME, "aspects": [..]}
    {"cmd": "quit"}

Usage: reference_peer.py CONFIG_DIR PORT APP [ASPECT ...]
"""

import json
import os
import sys
import threading

import RNS

LOCK = threading.Lock()
LINKS = []


def emit(event, **fields):
    with LOCK:
        print(json.dumps({"event": event, **fields}), flush=True)


def write_config(config_dir, port):
    os.makedirs(config_dir, exist_ok=True)
    with open(os.path.join(config_dir, "config"), "w", encoding="utf-8") as config:
        config.write(
            "[reticulum]\n"
            "  enable_transport = No\n"
            "  share_instance = No\n"
            "  panic_on_interface_error = No\n"
            "\n"
            "[logging]\n"
            "  loglevel = 7\n"
            "\n"
            "[interfaces]\n"
            "  [[Ami]]\n"
            "    type = TCPClientInterface\n"
            "    enabled = yes\n"
            "    target_host = 127.0.0.1\n"
            f"    target_port = {port}\n"
        )


class AnnounceWatcher:
    aspect_filter = None

    def received_announce(self, destination_hash, announced_identity, app_data):
        emit(
            "announce",
            destination=destination_hash.hex(),
            identity=announced_identity.hash.hex() if announced_identity else None,
            app_data=app_data.hex() if app_data else "",
        )


def out_destination(command):
    destination_hash = bytes.fromhex(command["to"])
    identity = RNS.Identity.recall(destination_hash)
    if identity is None:
        emit("error", reason="unknown identity", to=command["to"])
        return None
    return RNS.Destination(
        identity, RNS.Destination.OUT, RNS.Destination.SINGLE, command["app"], *command["aspects"]
    )


def on_link(link, side):
    LINKS.append(link)
    emit("link_established", side=side, link=link.link_id.hex())
    link.set_packet_callback(
        lambda data, packet: emit("link_packet", link=link.link_id.hex(), data=data.hex())
    )
    link.set_link_closed_callback(lambda closed: emit("link_closed", link=closed.link_id.hex()))


def send(command):
    destination = out_destination(command)
    if destination is None:
        return
    packet = RNS.Packet(destination, bytes.fromhex(command["data"]))
    receipt = packet.send()
    emit("sent", hash=packet.packet_hash.hex() if packet.packet_hash else None)
    if receipt:
        receipt.set_delivery_callback(lambda r: emit("delivered", hash=r.hash.hex()))
        receipt.set_timeout_callback(lambda r: emit("delivery_timeout", hash=r.hash.hex()))


def handle(command, inbound):
    kind = command.get("cmd")
    if kind == "announce":
        inbound.announce()
        emit("announced")
    elif kind == "request_path":
        RNS.Transport.request_path(bytes.fromhex(command["to"]))
        emit("path_requested")
    elif kind == "has_path":
        emit("has_path", value=RNS.Transport.has_path(bytes.fromhex(command["to"])))
    elif kind == "send":
        send(command)
    elif kind == "link":
        destination = out_destination(command)
        if destination is not None:
            link = RNS.Link(
                destination, established_callback=lambda link: on_link(link, "initiator")
            )
            emit("link_requested", link=link.link_id.hex())
    elif kind == "quit":
        emit("bye")
        os._exit(0)
    else:
        emit("error", reason="unknown command", cmd=kind)


def main():
    config_dir, port, app, aspects = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4:]
    write_config(config_dir, port)
    RNS.Reticulum(configdir=config_dir, logdest=RNS.LOG_FILE)
    identity = RNS.Identity()
    inbound = RNS.Destination(identity, RNS.Destination.IN, RNS.Destination.SINGLE, app, *aspects)
    inbound.set_proof_strategy(RNS.Destination.PROVE_ALL)
    inbound.set_packet_callback(lambda data, packet: emit("packet", data=data.hex()))
    inbound.set_link_established_callback(lambda link: on_link(link, "responder"))
    RNS.Transport.register_announce_handler(AnnounceWatcher())
    emit(
        "ready",
        destination=inbound.hash.hex(),
        identity=identity.hash.hex(),
        public_key=identity.get_public_key().hex(),
        version=RNS.__version__ if hasattr(RNS, "__version__") else None,
    )
    for line in sys.stdin:
        line = line.strip()
        if line:
            try:
                handle(json.loads(line), inbound)
            except Exception as error:  # noqa: BLE001: report, keep serving
                emit("error", reason=repr(error))
    os._exit(0)


if __name__ == "__main__":
    main()
