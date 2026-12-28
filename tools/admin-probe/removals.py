"""List removals with no usable name mapping, on isolated offline servers."""
import hashlib
import io
import json
from pathlib import Path
import sys
import uuid

from usercache import Client, MANAGEMENT, Management, Server
from tick_end import number, string, var


def identity(name):
    return str(uuid.UUID(bytes=hashlib.md5(("OfflinePlayer:" + name).encode()).digest(), version=3))


def entry(name, **fields):
    return dict(uuid=identity(name), name=name, **fields)


def removals(work, binary):
    lists = [("ops", "deop", "operators"), ("whitelist", "whitelist remove", "allowlist"),
             ("banned-players", "pardon", "bans")]
    files = {}
    cache = []
    trace = {}
    cases = []
    for index, (file, command, method) in enumerate(lists):
        rows = []
        if not index:
            rows.append(entry("Alice", level=4, bypassesPlayerLimit=False))
        for state in ("missing", "expired", "different"):
            for spelling in ("Plum", "pear"):
                for arg in ("name", "uuid", "panelName", "panelId", "panelBoth"):
                    name = f"{spelling}{index}x{len(cases)}"
                    person = entry(name)
                    if state == "expired":
                        cache.append(dict(person, expiresOn="2001-01-01 00:00:00 +0000"))
                    if state == "different":
                        person["uuid"] = identity(name + "old")
                    cases.append((file, command, method, state, spelling, arg, person))
                    rows.append(dict(person, level=4, bypassesPlayerLimit=False) if not index else person)
        files[file + ".json"] = json.dumps(rows).encode()
    files["usercache.json"] = json.dumps(cache).encode()
    with Server(work, binary, files, **MANAGEMENT) as server:
        client = Client(server.port, name="Alice")
        panel = Management(server.management)
        for index, (_, command, _) in enumerate(lists):
            client.send("command_suggestion", var(index) + string("/" + command + " "))
            body = io.BytesIO(client.until("command_suggestions"))
            for _ in range(3):
                number(body)
            names = []
            for _ in range(number(body)):
                names.append(body.read(number(body)).decode())
                assert body.read(1) == b"\0"
            trace[command + " suggestions"] = sorted(names)
        for file, command, method, state, spelling, arg, person in cases:
            if arg in ("name", "uuid"):
                server.command(f"{command} {person[arg]}")
            else:
                player = {}
                if arg != "panelName":
                    player["id"] = person["uuid"]
                if arg != "panelId":
                    player["name"] = person["name"]
                panel.call(method + "/remove", [[player]])
        server.command("say finishedRemovals")
        server.wait("finishedRemovals")
        panel.close()
        client.close()
    for file, command, method, state, spelling, arg, person in cases:
        remaining = json.loads((work / (file + ".json")).read_text())
        if not any(row["uuid"] == person["uuid"] for row in remaining):
            trace.setdefault(f"{command} {state} {spelling}", []).append(arg)
    return trace


def lifecycle(work, input_rows):
    raw = json.dumps(input_rows, indent=3).encode()
    path = work / "usercache.json"
    with Server(work, None, {"usercache.json": raw}) as server:
        print("rewritten", path.read_bytes() != raw, json.loads(path.read_text()))
        client = Client(server.port, name="Alice")
        server.wait("joined the game")
        print([line for line in server.text().splitlines() if "joined the game" in line])
        server.command("op plum")
        server.command("say doneOrder")
        server.wait("doneOrder")
        print("before stop", json.loads(path.read_text()))
        client.close()
    print("after stop", json.loads(path.read_text()))


if __name__ == "__main__":
    work = Path(sys.argv[1]).resolve()
    if len(sys.argv) == 2:
        work.mkdir()
        rows = [entry("plum"), dict(entry("Alice"), name="aLICE")]
        for row in rows:
            row["expiresOn"] = "2099-01-01 00:00:00 +0000"
        lifecycle(work / "valid", rows)
        lifecycle(work / "damaged", [*rows, {}])
        result = removals(work / "vanilla", None)
        (work / "trace.json").write_text(json.dumps(result, indent=2))
    else:
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            actual = removals(Path(tmp) / "replay", str(Path(sys.argv[2]).resolve()))
        expected = json.loads((work / "trace.json").read_text())
        for key in expected.keys() | actual.keys():
            if expected.get(key) != actual.get(key):
                print(key, expected.get(key), actual.get(key))
        assert expected == actual
