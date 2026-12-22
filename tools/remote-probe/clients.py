"""Clients for RCON, Query and the management server, standard library only."""
import json
import socket
import struct
import time

PASSWORD = "swordfish"
SECRET = "0123456789abcdefghijABCDEFGHIJ0123456789"


def packet(ident, kind, body, end=b"\0\0"):
    content = struct.pack("<ii", ident, kind) + body + end
    return struct.pack("<i", len(content)) + content


LOGIN = packet(7, 3, PASSWORD.encode())


def connect(port):
    # The remote ports can open a moment after the game's.
    for _ in range(100):
        try:
            return socket.create_connection(("127.0.0.1", port), 10)
        except ConnectionRefusedError:
            time.sleep(.05)
    raise TimeoutError(f"nothing listens on {port}")


class Rcon:
    def __init__(self, port, login=True):
        self.socket = connect(port)
        self.reader = self.socket.makefile("rb")
        if login:
            assert self.exchange(LOGIN) == [7, 2, ""]

    def read(self):
        """One packet, or how the connection ended."""
        try:
            head = self.reader.read(4)
            if len(head) < 4:
                return "closed"
            content = self.reader.read(struct.unpack("<i", head)[0])
        except ConnectionError:
            return "closed"
        assert content[-2:] == b"\0\0"
        return [*struct.unpack("<ii", content[:8]), content[8:-2].decode()]

    def exchange(self, data):
        self.socket.sendall(data)
        return self.read()

    def run(self, command):
        """A whole reply. The unknown type behind it marks its end."""
        reply = [self.exchange(packet(9, 2, command.encode()))]
        self.socket.sendall(packet(10, 99, b""))
        while (part := self.read()) != [10, 0, "Unknown request 63"]:
            reply.append(part)
        return reply

    def close(self):
        self.reader.close()
        self.socket.close()


class Query:
    """A UDP client. Replies stay as text, one character per byte."""
    magic = b"\xfe\xfd"

    def __init__(self, port):
        self.socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.socket.connect(("127.0.0.1", port))

    def exchange(self, data, timeout=5):
        self.socket.settimeout(timeout)
        self.socket.send(data)
        try:
            return self.socket.recv(65536)
        except TimeoutError:
            return None

    def token(self, session=b"\1\2\3\4"):
        reply = self.exchange(self.magic + b"\x09" + session)
        return struct.pack(">i", int(reply[5:-1]))

    def status(self, tail=b""):
        return self.exchange(self.magic + b"\0\1\2\3\4" + self.token() + tail)


class Management:
    """A WebSocket client for the JSON-RPC API."""

    def __init__(self, port, secret=SECRET, request=None, headers=()):
        self.socket = connect(port)
        self.reader = self.socket.makefile("rb")
        self.next = 1
        self.heard = []
        fields = {"Host": "localhost", "Upgrade": "websocket", "Connection": "Upgrade",
                  "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==", "Sec-WebSocket-Version": "13"}
        if secret is not None:
            fields["Authorization"] = f"Bearer {secret}"
        fields |= dict(headers)
        request = request or "GET / HTTP/1.1"
        self.socket.sendall("\r\n".join(
            [request, *(f"{k}: {v}" for k, v in fields.items() if v is not None), "", ""]).encode())
        self.status = self.reader.readline().decode().strip()
        self.headers = {}
        while line := self.reader.readline().strip():
            name, value = line.decode().split(": ", 1)
            self.headers[name.lower()] = value
        # A refusal without a length runs until the connection closes.
        size = 0 if " 101 " in self.status else self.headers.get("content-length", -1)
        self.body = self.reader.read(int(size)).decode()

    def frame(self, content, kind=0x81, masked=True):
        size = len(content)
        mask = 0x80 if masked else 0
        head = bytes([kind, mask | size]) if size < 126 else \
            bytes([kind, mask | 126]) + struct.pack(">H", size) if size < 65536 else \
            bytes([kind, mask | 127]) + struct.pack(">Q", size)
        # A mask of zeros is still a mask.
        self.socket.sendall(head + (bytes(4) if masked else b"") + content)

    def read(self, timeout=10):
        """A message as JSON, a close code, or None when nothing comes."""
        self.socket.settimeout(timeout)
        try:
            head = self.reader.read(2)
            if len(head) < 2:
                return "closed"
            size = head[1]
            if size > 125:
                size = int.from_bytes(self.reader.read(2 if size == 126 else 8))
            content = self.reader.read(size)
        except TimeoutError:
            # A timeout poisons the file object, so start another.
            self.reader = self.socket.makefile("rb")
            return None
        except ConnectionError:
            return "closed"
        kind = head[0] & 15
        if kind == 8:
            return ["close", int.from_bytes(content[:2])]
        return ["pong", content.decode()] if kind == 10 else json.loads(content)

    def call(self, method, *params):
        """The result or error. Notices that come first are kept for later."""
        ident, self.next = self.next, self.next + 1
        message = {"jsonrpc": "2.0", "id": ident, "method": method}
        if params:
            message["params"] = params[0]
        self.frame(json.dumps(message).encode())
        while isinstance(reply := self.read(), dict) and reply.get("id") != ident:
            self.heard.append(notice(reply))
        if isinstance(reply, dict):
            assert reply["jsonrpc"] == "2.0"
            reply = tidy(reply["result"]) if "result" in reply else reply["error"]
        return reply

    def notices(self, quiet=.7):
        """Every notice since the last time, once no more come."""
        while isinstance(message := self.read(quiet), dict):
            self.heard.append(notice(message))
        found, self.heard = self.heard, []
        # A stock server still has these to say when its port opens.
        return [notice for notice in found if notice[0] not in ("server/started", "server/activity")]

    def close(self):
        self.reader.close()
        self.socket.close()


def notice(message):
    assert "id" not in message
    name = message["method"].removeprefix("minecraft:notification/")
    return [name, *tidy(message.get("params", []))]


def tidy(value):
    """Lists of rules and players come in hash order on a stock server."""
    if isinstance(value, list):
        return sorted(map(tidy, value), key=lambda item: json.dumps(item, sort_keys=True))
    return value
