"""Clients for the settings probe: the server list, old and new, and players that stay online."""
import io
import json
from pathlib import Path
import socket
import struct
import sys
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "admin-probe"))
from modes import number, packets, string, var, version

FINAL = ("disconnect", "login_disconnect", "closed")
NAMES = {(phase, value["protocol_id"]): key.split(":")[1] for phase in packets
         for key, value in packets[phase].get("clientbound", {}).items()}


def frame(phase, name, body=b""):
    content = var(packets[phase]["serverbound"]["minecraft:" + name]["protocol_id"]) + body
    return var(len(content)) + content


def intention(port, intent, protocol=version["protocol_version"]):
    return frame("handshake", "intention",
                 var(protocol) + string("localhost") + struct.pack(">HB", port, intent))


def ask(port, *sent, wait=5):
    """All a server says to these bytes until it closes or goes quiet, and which it did."""
    with socket.create_connection(("127.0.0.1", port), wait) as stream:
        said = b""
        try:
            for data in sent:
                stream.sendall(data)
            while part := stream.recv(65536):
                said += part
            return said, "closed"
        except TimeoutError:
            return said, "quiet"
        except ConnectionError:
            return said, "closed"


def status(port, *requests, wait=5):
    """The replies to the server list's packets, and how it ended."""
    requests = requests or (frame("status", "status_request"), frame("status", "ping_request", b"12345678"))
    said, end = ask(port, intention(port, 1), *requests, wait=wait)
    stream, replies = io.BytesIO(said), []
    while stream.tell() < len(said):
        body = io.BytesIO(stream.read(number(stream)))
        if number(body):
            replies.append(["pong", body.read().decode("latin-1")])
        else:
            replies.append(["status", json.loads(body.read(number(body)))])
    return [*replies, end]


def legacy(port, data, wait=2):
    """The reply to a ping from before the current protocol, as text."""
    said, end = ask(port, data, wait=wait)
    if said[:1] == b"\xff":
        assert struct.unpack(">H", said[1:3])[0] * 2 == len(said) - 3
        said = said[3:].decode("utf-16-be")
    return [said if isinstance(said, str) else said.hex(), end]


class Player:
    """Someone online. A thread answers what a client must and notes what matters."""

    def __init__(self, port, name="Alice", watched=("disconnect", "system_chat"), listed=True, answers=True, view=8):
        self.name, self.watched, self.answers = name, watched, answers
        self.heard, self.phase = [], "login"
        self.lock = threading.Condition()
        self.socket = socket.create_connection(("127.0.0.1", port), 60)
        self.reader = self.socket.makefile("rb")
        self.socket.sendall(intention(port, 2))
        self.send("hello", string(name) + bytes(16))
        self.position = None
        self.began = time.monotonic()
        settings = string("en_us") + bytes([view]) + b"\0\1\0\1\0" + bytes([listed]) + b"\0"
        while self.phase != "play":
            packet, body = self.next()
            if packet == "login_finished":
                self.send("login_acknowledged")
                self.phase = "configuration"
                self.send("client_information", settings)
            elif packet == "select_known_packs":
                self.send(packet, b"\0")
            elif packet == "finish_configuration":
                self.send(packet)
                self.phase = "play"
            elif packet in FINAL:
                raise Refused(body.decode("latin-1"))
        while self.position is None:
            if self.handle(*self.next()) in FINAL:
                raise Refused(self.heard[-1])
        self.send("player_loaded")
        self.thread = threading.Thread(target=self.listen, daemon=True)
        self.thread.start()

    def send(self, name, body=b""):
        try:
            self.socket.sendall(frame(self.phase, name, body))
        except OSError:
            pass  # What was read last says why.

    def next(self):
        try:
            content = io.BytesIO(self.reader.read(number(self.reader)))
            return NAMES[self.phase, number(content)], content.read()
        except (EOFError, OSError, ValueError):
            return "closed", b""

    def handle(self, packet, body):
        if packet == "keep_alive" and self.answers:
            self.send(packet, body)
        elif packet == "player_position":
            stream = io.BytesIO(body)
            teleport = var(number(stream))
            position = stream.read(24)
            stream.read(24)
            self.send("accept_teleportation", teleport + position + stream.read(8))
            self.position = struct.unpack(">3d", position)
        elif packet == "chunk_batch_finished":
            self.send("chunk_batch_received", struct.pack(">f", 20))
        if packet in self.watched or packet in FINAL:
            with self.lock:
                self.heard.append([time.monotonic(), packet, body])
                self.lock.notify_all()
        return packet

    def listen(self):
        while self.handle(*self.next()) not in FINAL:
            pass

    def wait(self, check, timeout=30):
        """The first thing heard that passes, or `None`."""
        with self.lock:
            seen = lambda: next((entry for entry in self.heard if check(entry)), None)
            self.lock.wait_for(seen, timeout)
            return seen()

    def end(self, timeout=30):
        """Why the player was disconnected."""
        return self.wait(lambda entry: entry[1] in FINAL, timeout)

    def run(self, command):
        self.send("chat_command", string(command))

    def close(self):
        try:
            self.socket.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self.socket.close()


class Refused(Exception):
    pass
