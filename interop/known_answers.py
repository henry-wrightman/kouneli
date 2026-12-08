"""Writes known-answer values from the pinned reference Reticulum (ADR 0004,
Phase 1 items 5 and 7) for Kouneli's tests.

Kouneli's own code. It calls the reference's library, run as a separate program
(spec §4), and copies none of its source. Inputs are fixed bytes, so every
deterministic value can be produced again. A token, a sealed packet and an
announce include randomness or the time; they are recorded once, and Kouneli's
tests check them by opening or verifying them, not by producing them. So
running it again changes those lines, and the tests that read their exact
values, such as an announce's emission time, follow the new fixture.

Run it again whenever the reference pin moves (ADR 0004).

Each file holds `name = hex` lines and `#` comments, nothing else, so the
tests need no parser beyond a split.

Usage: known_answers.py CRYPTO_FIXTURE WIRE_FIXTURE
"""

import os
import sys
import tempfile

import RNS
from RNS import Cryptography as C

MESSAGE = b"ami known answer"
SECRET = bytes(range(1, 33))
SALT = bytes(range(100, 116))
CONTEXT = b"ami"
X25519_A = bytes(range(32, 64))
X25519_B = bytes(range(64, 96))
ED25519_SEED = bytes(range(96, 128))
TOKEN_KEY = bytes(range(128, 192))
IDENTITY_SECRET = bytes(range(192, 256))
PLAINTEXT = b"hello from the reference"
APP_DATA = b"zone data"


def line(name, value):
    return f"{name} = {value.hex()}\n"


def crypto_values():
    out = "# Known answers from the reference (rns %s): kouneli-crypto.\n" % RNS.__version__
    out += line("message", MESSAGE)
    out += line("sha256", RNS.Identity.full_hash(MESSAGE))
    out += line("truncated_hash", RNS.Identity.truncated_hash(MESSAGE))
    out += line("hkdf_secret", SECRET)
    out += line("hkdf_salt", SALT)
    out += line("hkdf_context", CONTEXT)
    out += line("hkdf_64", C.hkdf(length=64, derive_from=SECRET, salt=SALT, context=CONTEXT))
    out += line("hkdf_no_salt_64", C.hkdf(length=64, derive_from=SECRET, salt=None, context=None))
    a = C.X25519PrivateKey.from_private_bytes(X25519_A)
    b = C.X25519PrivateKey.from_private_bytes(X25519_B)
    out += line("x25519_a_secret", X25519_A)
    out += line("x25519_a_public", a.public_key().public_bytes())
    out += line("x25519_b_secret", X25519_B)
    out += line("x25519_b_public", b.public_key().public_bytes())
    out += line("x25519_shared", a.exchange(b.public_key()))
    signer = C.Ed25519PrivateKey.from_private_bytes(ED25519_SEED)
    out += line("ed25519_seed", ED25519_SEED)
    out += line("ed25519_public", signer.public_key().public_bytes())
    out += line("ed25519_signature", signer.sign(MESSAGE))
    out += line("token_key", TOKEN_KEY)
    out += line("token_plaintext", PLAINTEXT)
    out += line("token", C.Token(TOKEN_KEY).encrypt(PLAINTEXT))
    return out


def wire_values():
    identity = RNS.Identity.from_bytes(IDENTITY_SECRET)
    out = "# Known answers from the reference (rns %s): kouneli-wire.\n" % RNS.__version__
    out += line("identity_secret", IDENTITY_SECRET)
    out += line("identity_public", identity.get_public_key())
    out += line("identity_hash", identity.hash)
    # `kizuna.zone` predates Ithrane's rename; the committed fixture and
    # kouneli-wire's reference_kat.rs both use it. Change all three together.
    out += line("name_hash", RNS.Destination.name_hash("kizuna.zone"))
    out += line("destination", RNS.Destination.hash(identity, "kizuna", "zone"))
    out += line("sealed_plaintext", PLAINTEXT)
    out += line("sealed", identity.encrypt(PLAINTEXT))
    announce, with_app_data = signed_announces(identity)
    out += line("announce", announce)
    out += line("app_data", APP_DATA)
    out += line("announce_with_app_data", with_app_data)
    return out


def signed_announces(identity):
    """The wire bytes of two announces of `kizuna.zone`, without and with
    app data, from a reference instance with no interfaces, so nothing is
    sent anywhere."""
    config = tempfile.mkdtemp(prefix="kouneli-kat-")
    os.chmod(config, 0o700)
    with open(os.path.join(config, "config"), "w") as f:
        f.write(
            "[reticulum]\n"
            "  share_instance = No\n"
            "  enable_transport = No\n"
            "[interfaces]\n"
        )
    RNS.Reticulum(configdir=config, loglevel=RNS.LOG_CRITICAL)
    destination = RNS.Destination(
        identity, RNS.Destination.IN, RNS.Destination.SINGLE, "kizuna", "zone"
    )
    packets = [destination.announce(send=False), destination.announce(APP_DATA, send=False)]
    for packet in packets:
        packet.pack()
    return packets[0].raw, packets[1].raw


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    with open(sys.argv[1], "w") as f:
        f.write(crypto_values())
    with open(sys.argv[2], "w") as f:
        f.write(wire_values())
    os._exit(0)


main()
