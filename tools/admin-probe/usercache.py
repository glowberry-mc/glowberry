"""Observe the working-directory cache on a loopback dedicated server."""
from datetime import datetime
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "remote-probe"))
from remote import MANAGEMENT, Management, Server
from tick_end import Client


def record(work, binary, expected):
    if os.getenv("PROBE_EXPIRY"):
        clock = work.parent / "expiry.so"
        subprocess.run(["cc", "-shared", "-fPIC", Path(__file__).with_name("expiry.c"), "-o", clock], check=True)
        os.environ["LD_PRELOAD"] = str(clock)
    cache = work / "usercache.json"
    trace = {}

    def snapshot(label):
        end = time.monotonic() + 10
        while True:
            rows = json.loads(cache.read_text()) if cache.exists() else []
            if not binary or len(rows) == len(expected[label] or []):
                break
            if time.monotonic() >= end:
                raise AssertionError(f"cache size at {label}")
            time.sleep(.01)
        trace[label] = rows

    with Server(work, binary, **MANAGEMENT) as server:
        snapshot("start")
        client = Client(server.port, name="Berry")
        server.wait("Berry joined")
        snapshot("join")
        if os.getenv("PROBE_EXPIRY"):
            (work / "advance-clock").touch()
            server.command("op bERRY")
            server.command("list")
            server.command("op Plum")
            server.command("say saved")
            server.wait("saved")
            assert "berry" in [row["name"] for row in json.loads((work / "ops.json").read_text())]
        else:
            ordinary(server, snapshot)
        client.close()
    snapshot("stop")
    (work / "trace.json").write_text(json.dumps(trace, indent=2))


def ordinary(server, snapshot):
    for i, line in enumerate(["op Plum", "whitelist add Peach", "ban Pear",
                              "fetchprofile name Fig", "op bERRY", "save-all flush"]):
        server.command(line)
        server.command(f"say marker{i}")
        server.wait(f"marker{i}")
        snapshot(line)
    panel = Management(server.management)
    panel.call("allowlist/add", [[{"name": "Cherry"}]])
    snapshot("management name")
    panel.call("operators/add", [[{"player": {"name": "Apple",
                                            "id": "00000000-0000-4000-8000-000000000001"}}]])
    snapshot("management pair")
    panel.close()


def identities(trace):
    expiries = {}
    trace["start"] = trace["start"] or []
    for rows in trace.values():
        for row in rows:
            date = datetime.strptime(row.pop("expiresOn"), "%Y-%m-%d %H:%M:%S %z")
            assert expiries.setdefault(row["uuid"], date) == date
    return trace


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_USERCACHE_TRACE")
    if replay:
        expected = json.loads((Path(replay) / "trace.json").read_text())
        with tempfile.TemporaryDirectory() as temp:
            work = Path(temp) / "server"
            record(work, str(Path(sys.argv[1]).resolve()), expected)
            actual = json.loads((work / "trace.json").read_text())
        assert identities(actual) == identities(expected)
        print("User cache matched vanilla")
    else:
        record(Path(sys.argv[1]).resolve(), None, None)
