"""Drives the pinned reference Reticulum as a peer for Kouneli's interop tests.

Kouneli's own code. It uses only the reference's public API as the manual
describes it, and runs the reference as a separate program (spec §4, ADR
0004). It writes its own config: one interface on 127.0.0.1 (a TCP client or
server, or a UDP socket), no shared instance, transport only when asked, and
nothing else, so the reference never discovers or reaches anything on the
LAN.

Events go to stdout as JSON lines. Commands come on stdin as JSON lines:

    {"cmd": "announce"}
    {"cmd": "set_link_cost", "cost": N}   (the link request stamp cost announced)
    {"cmd": "request_path", "to": HEX}
    {"cmd": "has_path", "to": HEX}
    {"cmd": "send", "to": HEX, "app": NAME, "aspects": [..], "data": HEX}
    {"cmd": "link", "to": HEX, "app": NAME, "aspects": [..]}
    {"cmd": "channel_send", "msgtype": N, "data": HEX}   (on the newest link)
    {"cmd": "quit"}

Usage: reference_peer.py [FLAG ...] CONFIG_DIR PORT APP [ASPECT ...]

PORT is a TCP port to connect to, `server:PORT` for a TCP server listening
on 127.0.0.1:PORT, or `udp:LISTEN:FORWARD` for a UDP interface listening on
127.0.0.1:LISTEN and sending to 127.0.0.1:FORWARD. The flags, all off by
default as in the reference:

    --transport       a transport node, which relays for others
    --stamping        the instance's `enable_stamping` setting
    --enforce-stamps  the instance's `enforce_stamps` setting

and, each taking a value, the interface's access code settings as the
manual names them (ADR 0017 decision 5), none by default:

    --network-name NAME   the interface's `network_name`
    --passphrase TEXT     the interface's `passphrase`
    --ifac-size BITS      the interface's `ifac_size`, 8 to 512

With stamping on, the announces it emits carry stamps of value
STAMP_VALUE, not the reference's default of 25: a stamp is proof of work,
on one core, so 25 takes about a minute on average and often several,
which no test should wait for. Kouneli takes a stamp of any value.
"""

import json
import os
import sys
import threading

import RNS

LOCK = threading.Lock()
LINKS = []


class Raw(RNS.MessageBase):
    """A channel message carried as raw bytes, so the tests see exactly what
    Kouneli sent and choose exactly what Kouneli gets. One subclass per type."""

    MSGTYPE = None

    def __init__(self, data=b""):
        self.data = data

    def pack(self):
        return self.data

    def unpack(self, raw):
        self.data = raw


class RawType1(Raw):
    MSGTYPE = 0x0001


class RawType2(Raw):
    MSGTYPE = 0x0002


def on_channel_message(link, message):
    emit(
        "channel_message",
        link=link.link_id.hex(),
        msgtype=message.MSGTYPE,
        data=message.data.hex(),
    )
    return True


def emit(event, **fields):
    with LOCK:
        print(json.dumps({"event": event, **fields}), flush=True)


def interface_config(port):
    """The one interface's config lines, all on 127.0.0.1."""
    if port.startswith("server:"):
        return (
            "    type = TCPServerInterface\n"
            "    enabled = yes\n"
            "    listen_ip = 127.0.0.1\n"
            f"    listen_port = {int(port.split(':')[1])}\n"
        )
    if port.startswith("udp:"):
        _, listen, forward = port.split(":")
        return (
            "    type = UDPInterface\n"
            "    enabled = yes\n"
            "    listen_ip = 127.0.0.1\n"
            f"    listen_port = {int(listen)}\n"
            "    forward_ip = 127.0.0.1\n"
            f"    forward_port = {int(forward)}\n"
        )
    return (
        "    type = TCPClientInterface\n"
        "    enabled = yes\n"
        "    target_host = 127.0.0.1\n"
        f"    target_port = {int(port)}\n"
    )


# The stamp value for emitted announces, in the config's `[stamps]` section.
# About 2**8 rounds, so a stamped announce leaves at once.
STAMP_VALUE = 8


def access_config(values):
    """The interface's access code lines, for the settings given."""
    names = {"--network-name": "network_name", "--passphrase": "passphrase", "--ifac-size": "ifac_size"}
    return "".join(f"    {names[flag]} = {value}\n" for flag, value in values.items())


def write_config(config_dir, port, transport, access=""):
    os.makedirs(config_dir, exist_ok=True)
    with open(os.path.join(config_dir, "config"), "w", encoding="utf-8") as config:
        config.write(
            "[reticulum]\n"
            f"  enable_transport = {'Yes' if transport else 'No'}\n"
            "  share_instance = No\n"
            "  panic_on_interface_error = No\n"
            "\n"
            "[logging]\n"
            "  loglevel = 7\n"
            "\n"
            "[stamps]\n"
            f"  destination_value = {STAMP_VALUE}\n"
            "\n"
            "[interfaces]\n"
            "  [[Kouneli]]\n" + interface_config(port) + access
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
    link.set_packet_callback(
        lambda data, packet: emit("link_packet", link=link.link_id.hex(), data=data.hex())
    )
    link.set_link_closed_callback(lambda closed: emit("link_closed", link=closed.link_id.hex()))
    channel = link.get_channel()
    channel.register_message_type(RawType1)
    channel.register_message_type(RawType2)
    channel.add_message_handler(lambda message: on_channel_message(link, message))
    # Last, so a test that acts on it finds the channel ready.
    emit("link_established", side=side, link=link.link_id.hex())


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
    elif kind == "set_link_cost":
        inbound.set_link_cost(command["cost"])
        emit("link_cost", cost=inbound.get_link_cost())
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
    elif kind == "channel_send":
        if not LINKS:
            emit("error", reason="no link")
            return
        kinds = {1: RawType1, 2: RawType2}
        message = kinds[command["msgtype"]](bytes.fromhex(command["data"]))
        envelope = LINKS[-1].get_channel().send(message)
        emit("channel_sent", sequence=getattr(envelope, "sequence", None))
        # The receipt of the packet that carried it, if the envelope exposes
        # one, says when Kouneli's acknowledgement was taken.
        receipt = getattr(getattr(envelope, "packet", None), "receipt", None)
        if receipt is not None:
            receipt.set_delivery_callback(lambda r: emit("channel_delivered"))
    elif kind == "quit":
        emit("bye")
        os._exit(0)
    else:
        emit("error", reason="unknown command", cmd=kind)


FLAGS = ("--transport", "--stamping", "--enforce-stamps")
VALUED = ("--network-name", "--passphrase", "--ifac-size")


def main():
    args = sys.argv[1:]
    flags = set()
    values = {}
    while args and (args[0] in FLAGS or args[0] in VALUED):
        flag = args.pop(0)
        if flag in VALUED:
            values[flag] = args.pop(0)
        else:
            flags.add(flag)
    config_dir, port, app, aspects = args[0], args[1], args[2], args[3:]
    write_config(config_dir, port, "--transport" in flags, access_config(values))
    RNS.Reticulum(
        configdir=config_dir,
        logdest=RNS.LOG_FILE,
        enable_stamping="--stamping" in flags,
        enforce_stamps="--enforce-stamps" in flags,
    )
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
