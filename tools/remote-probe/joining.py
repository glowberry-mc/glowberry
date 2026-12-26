"""What a server tells and asks a client on its way in, and where it can send it."""
from concurrent.futures import ThreadPoolExecutor
import io
import socket
import struct
import time

import modes
from clients import Rcon
from modes import number, packets, string, var

PACK = "http://127.0.0.1:9/pack.zip"
ID = "3b0f4a1e-9c52-4d07-8a66-0d5b1c7f2e90"
SHA1 = "0123456789abcdef0123456789abcdef01234567"
FINAL = ("disconnect", "login_disconnect", "closed")
NOISE = ("login_finished", "custom_payload", "registry_data", "update_tags", "finish_configuration", "keep_alive")
LOADED, DECLINED, FAILED, ACCEPTED, DOWNLOADED = range(5)


def answer(kind, ident=bytes(16)):
    """Vanilla takes an answer about any pack, so most cases name another."""
    return "resource_pack", ident + var(kind & 0xffffffff)


def cookie(size=None):
    body = b"\0" if size is None else b"\1" + var(size) + bytes(size)
    return "cookie_response", string("a:b") + body


def click(payload, length=None):
    return "custom_click_action", string("a:b") + var(
        len(payload) if length is None else length) + payload


def settings(language):
    return "client_information", string(language) + b"\2\0\1\0\1\0\0\0"


def text(size):
    return b"\x08" + struct.pack(">H", size) + b"a" * size


def nested(depth):
    return b"\x0a" + b"\x0a\0\0" * (depth - 1) + bytes(depth)


ACCEPT = ("accept_code_of_conduct", b"")
READY = ("select_known_packs", b"\0")
FINISH = ("finish_configuration", b"")
ANSWERS = {
    "select_known_packs": [READY],
    "code_of_conduct": [ACCEPT],
    "resource_pack_push": [answer(ACCEPTED), answer(DOWNLOADED), answer(LOADED)],
}


class Joining:
    """A client that answers each packet as its script says."""

    def __init__(self, port, name="Bob", intent=2, protocol=modes.version["protocol_version"]):
        self.socket = socket.create_connection(("127.0.0.1", port), timeout=30)
        self.reader = self.socket.makefile("rb")
        self.phase = "handshake"
        self.send("intention", var(protocol) + string("localhost") + struct.pack(">HB", port, intent))
        self.phase = "login"
        self.send("hello", string(name) + bytes(16))

    def close(self):
        self.reader.close()
        self.socket.close()

    def send(self, name, body=b""):
        self.send_batch([(name, body)])

    def send_batch(self, replies):
        frames = bytearray()
        for name, body in replies:
            frame = var(packets[self.phase]["serverbound"]["minecraft:" + name]["protocol_id"]) + body
            frames.extend(var(len(frame)) + frame)
        try:
            self.socket.sendall(frames)
        except ConnectionError:
            pass  # The reply says why.

    def next(self):
        try:
            frame = io.BytesIO(self.reader.read(number(self.reader)))
            ident = number(frame)
        except (EOFError, ConnectionError):
            return "closed", b""
        names = packets[self.phase]["clientbound"]
        name = next(key.split(":")[1] for key, value in names.items() if value["protocol_id"] == ident)
        body = frame.read()
        if name == "login_finished":
            self.send("login_acknowledged")
            self.phase = "configuration"
        return name, body

    def configure(self, answers, refused=False, first=()):
        """Everything worth comparing up to the end of configuration, or until
        the server hangs up if it is due to."""
        answers = ANSWERS | answers
        seen = []
        while True:
            name, body = self.next()
            if name == "login_finished":
                for packet in first:
                    self.send(*packet)
            if name not in NOISE:
                seen.append([name, body.decode("latin-1")])
            if name in FINAL or name == "finish_configuration" and not refused:
                return seen
            # Keep duplicate answers together so vanilla sees both before
            # switching to the next phase of configuration.
            if replies := answers.get(name):
                self.send_batch(replies)

    def play(self, name="player_position"):
        """Reads on in play to the next packet of this name."""
        seen = []
        while True:
            packet, body = self.next()
            if packet == "keep_alive":
                self.send(packet, body)
            if packet in ("transfer", "show_dialog", "clear_dialog", *FINAL):
                seen.append([packet, body.decode("latin-1")])
            if packet == name or packet in FINAL:
                return seen

    def join(self):
        self.configure({})
        self.send("finish_configuration")
        self.phase = "play"
        self.play()
        return self


def outcome(server, answers=None, refused=False, first=(), **options):
    client = Joining(server.port, **options)
    seen = client.configure(answers or {}, refused, first)
    client.close()
    return seen


def refused(server, cases):
    """Cases that end in a disconnect."""
    def last(answers, first):
        # Vanilla sometimes hangs up before its reason has gone out.
        for _ in range(5 if server.vanilla else 1):
            seen = outcome(server, answers, True, first)[-1]
            if seen[0] != "closed":
                break
        return seen

    return {name: last(*case) for name, case in cases.items()}


def malformed(server, cases):
    """Each server words its own decoding errors."""
    return {name: reason[0] for name, reason in refused(server, cases).items()}


def asked(server):
    pack = lambda *answers: {"resource_pack_push": answers}
    trace = {
        "everything": outcome(server),
        "transferred here": outcome(server, intent=3),
        "transferred here, too old": outcome(server, intent=3, protocol=1),
    }
    for language in ("en_us", "cy_GB", "fr_fr"):
        trace[f"language {language}"] = outcome(server, first=[settings(language)])
    for kind in (LOADED, FAILED, 5, 6, 7):
        trace[f"answer {kind}"] = outcome(server, pack(answer(kind)))[-1][0]
    trace["progress before the question"] = outcome(
        server, first=[answer(ACCEPTED), answer(DOWNLOADED)])[-1][0]
    trace["clicks"] = outcome(server, first=[
        click(bytes(65536)), click(b"\1\0"), click(text(16366)), click(nested(16))])[-1][0]
    trace["refused"] = refused(server, {
        "declined": (pack(answer(DECLINED)), ()),
        "declined by its id": (pack(answer(DECLINED, bytes.fromhex(ID.replace("-", "")))), ()),
        "declined before the offer": ({}, [answer(DECLINED)]),
        "loaded before the offer": ({}, [answer(LOADED)]),
        "answered twice": (pack(answer(LOADED), answer(LOADED)), ()),
        "accepted the conduct twice": ({"code_of_conduct": [ACCEPT, ACCEPT]}, ()),
        "finished early": ({}, [FINISH]),
        "known packs twice": ({"select_known_packs": [READY, READY]}, ()),
        "finished instead": (pack(FINISH), ()),
        "cookie": ({}, [cookie()]),
        "largest cookie": ({}, [cookie(5120)]),
        "keep alive nobody sent": ({}, [("keep_alive", bytes(8))]),
    })
    trace["malformed"] = malformed(server, {
        "cookie too large": ({}, [cookie(5121)]),
        "click too large": ({}, [click(bytes(65537))]),
        "click text too long": ({}, [click(text(16367))]),
        "click too deep": ({}, [click(nested(17))]),
        "empty click": ({}, [click(b"")]),
        "click cut short": ({}, [click(b"\x08\0\5a")]),
        "answer 8": (pack(answer(8)), ()),
        "answer -1": (pack(answer(-1)), ()),
    })
    for name, packet in {"declined": answer(DECLINED), "cookie": cookie()}.items():
        client = Joining(server.port).join()
        client.send(*answer(LOADED))
        client.send(*click(b"\0"))
        client.send(*packet)
        trace[f"{name} in play"] = client.play("closed")
        client.close()
    return trace


def silent(server):
    """A client that never answers, and one that only stays in touch."""
    def wait(replies):
        client = Joining(server.port, "Carol" if replies else "Dave")
        start = None
        checks = 0
        while True:
            name, body = client.next()
            if name == "select_known_packs":
                client.send(*READY)
            if name == "code_of_conduct":
                start = time.monotonic()
            if name == "keep_alive":
                checks += 1
                if replies:
                    client.send(name, body)
                if checks == 3:
                    client.close()
                    return "still waiting"
            if name in FINAL:
                client.close()
                # Whether a reason arrives first is down to vanilla's timing.
                return [checks, round((time.monotonic() - start) / 10)]

    with ThreadPoolExecutor(2) as pool:
        return dict(zip(("no reply", "in touch"), pool.map(wait, (False, True))))


def sent(server):
    """`/transfer` and `/dialog`, by what they answer and what clients get."""
    rcon = Rcon(server.rcon)
    clients = {name: Joining(server.port, name).join() for name in ("Alice", "Bob")}
    rcon.run("scoreboard objectives add t dummy")
    trace = {}
    for command in [
            "transfer example.com", "transfer example.com 25566 @a", "transfer h 1 Bob",
            "transfer h 65535 Bob", "transfer h 0 Bob", "transfer h 65536 Bob",
            'transfer "" 1 Bob', 'transfer "a b" 1 Bob', "transfer h 1 @a[name=nobody]",
            "transfer h 1 nobody", "transfer h Bob", "transfer a:b 1 Bob",
            "execute as Bob run transfer h", "execute as Bob run transfer h 5",
            "dialog show Bob minecraft:server_links", "dialog show @a quick_actions",
            "dialog show Bob custom_options", "dialog show Bob nope",
            "dialog show nobody server_links", "dialog show Bob", "dialog clear Bob",
            "dialog clear @a", "dialog clear nobody"]:
        rcon.run("scoreboard players set r t -7")
        rcon.run("execute store result score r t run " + command)
        trace[command] = [rcon.run(command), rcon.run("scoreboard players get r t")]
    rcon.run("say end")
    for name, client in clients.items():
        trace[f"sent to {name}"] = client.play("disguised_chat")
        client.close()
    rcon.close()
    return trace


def record(Server, together, work, binary):
    conduct = {
        "codeofconduct/en_us.txt": "Be \u00a7lkind\u00a7r\r\nto \u00a7others\n\n".encode(),
        "codeofconduct/CY_gb.txt": "Byddwch yn garedig".encode(),
        "codeofconduct/notes.md": b"\xff",
    }

    def everything():
        with Server(work / "joining", binary, conduct, enable_code_of_conduct="true",
                    accepts_transfers="true", bug_report_link="https://example.com/bugs?a=%20",
                    resource_pack=PACK.replace(":", "\\:"), resource_pack_id=ID,
                    resource_pack_sha1=SHA1, require_resource_pack="true",
                    resource_pack_prompt='{"text"\\:"Please","color"\\:"red"}') as server:
            with ThreadPoolExecutor(1) as pool:
                waiting = pool.submit(silent, server)
                trace = {"asked": asked(server), "commands": sent(server)}
                return trace | {"silent": waiting.result()}

    def nothing():
        with Server(work / "joining-nothing", binary) as server:
            return {"nothing set": {
                "join": outcome(server),
                "transferred here": outcome(server, intent=3),
                "refused": refused(server, {
                    "declined": ({}, [answer(DECLINED)]), "conduct": ({}, [ACCEPT])}),
            }}

    def optional():
        with Server(work / "joining-optional", binary, {"codeofconduct/notes.md": b"\xff"},
                    enable_code_of_conduct="true", resource_pack="not a url",
                    resource_pack_sha1="nope", resource_pack_prompt="{oops",
                    bug_report_link="ftp\\://example.com") as server:
            declined = {"resource_pack_push": [answer(DECLINED)]}
            return {"odd settings": outcome(server, declined)}

    def starts():
        trace = {}
        for name, (files, settings) in {
                "bad pack id": ({}, {"resource_pack": PACK, "resource_pack_id": "nope"}),
                "no conduct folder": ({}, {"enable_code_of_conduct": "true"}),
                "unreadable conduct": ({"codeofconduct/en_us.txt": b"\xff"},
                                       {"enable_code_of_conduct": "true"})}.items():
            try:
                with Server(work / f"joining {name}", binary, files, **settings) as server:
                    trace[name] = outcome(server)
            except RuntimeError:
                trace[name] = "stopped"
        return {"starts": trace}

    return together(everything, nothing, optional, starts)
