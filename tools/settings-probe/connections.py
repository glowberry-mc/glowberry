"""Observe stock admission and key rotation without completing online authentication."""
import io
from pathlib import Path
import socket
import struct
import tempfile

from players import NAMES, frame, number, string, var, version
from settings import QUIET, Server


def first(port, host, advertised, intent):
    hello = frame("handshake", "intention", var(version["protocol_version"]) + string(host)
                  + struct.pack(">HB", advertised, intent))
    phase = "status" if intent == 1 else "login"
    request = frame("status", "status_request") if intent == 1 else frame("login", "hello", string("Alice") + bytes(16))
    with socket.create_connection(("127.0.0.1", port), 10) as sock, sock.makefile("rb") as reader:
        try:
            sock.sendall(hello + request)
            packet = io.BytesIO(reader.read(number(reader)))
            return NAMES[phase, number(packet)], packet
        except (EOFError, ConnectionError):
            return "closed", None


def advertised_keys(server):
    keys = set()
    for _ in range(3):
        name, packet = first(server.port, "localhost", server.port, 2)
        assert name == "key", name
        packet.read(8)
        packet.read(number(packet))
        key = packet.read(number(packet))
        assert len(key) == 44
        keys.add(key)
    return len(keys)


def observe(work):
    for index, allowed in enumerate(("", "localhost", "localhost:25492,example.org:25493")):
        with Server(work / f"ids{index}", None, **QUIET, accepts_transfers="true",
                    allowed_connection_ids=allowed) as server:
            for host, port in [("localhost", 25492), ("LOCALHOST", 25492), ("localhost", 25493),
                               ("localhost.", 25492), ("example.org", 25493), ("127.0.0.1", server.port)]:
                print(allowed, host, port, [first(server.port, host, port, intent)[0] for intent in (1, 2, 3)])
    for period in [None, 0, 1]:
        settings = {} if period is None else {"key_rotation_period_seconds": str(period)}
        with Server(work / f"rotation{period}", None, **QUIET, online_mode="true", **settings) as server:
            print(period, "distinct advertised keys in three logins", advertised_keys(server))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        observe(Path(folder))
