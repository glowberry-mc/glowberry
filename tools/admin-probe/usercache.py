"""Observe the working-directory cache on a loopback dedicated server."""
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "remote-probe"))
from remote import MANAGEMENT, Management, Server
from tick_end import Client


def record(work, binary):
    cache = work / "usercache.json"
    trace = {}

    def snapshot(label):
        trace[label] = json.loads(cache.read_text()) if cache.exists() else None

    with Server(work, binary, **MANAGEMENT) as server:
        snapshot("start")
        client = Client(server.port, name="Berry")
        server.wait("Berry joined")
        snapshot("join")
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
        client.close()
    snapshot("stop")
    (work / "trace.json").write_text(json.dumps(trace, indent=2))


if __name__ == "__main__":
    record(Path(sys.argv[1]).resolve(), sys.argv[2] if len(sys.argv) > 2 else None)
