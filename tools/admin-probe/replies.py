"""Record command replies, including the part of the command underlined on error."""
import io
import json
import os
from pathlib import Path
import sys
import tempfile

from locations import FLAT, Server, text

CASES = {
    "bed": [
        "setblock 4 -60 4 red_bed[part=foot,facing=south]",
        "setblock 4 -60 5 red_bed[part=head,facing=south,occupied=true]",
        "execute if block 4 -60 4 red_bed[occupied=true]",
        "execute if block 4 -60 5 red_bed[occupied=true]",
        "setblock 4 -60 4 red_bed[part=foot,facing=south]",
        "execute if block 4 -60 5 red_bed[occupied=false]",
    ],
}


def record(work, mode, binary):
    server = Server(work / "server", io.StringIO(), binary, **FLAT)
    try:
        server.join()
        server.do("gamemode creative")
        server.do("tp @s 0 -60 0")
        server.idle(2)
        return [[cmd, [text(body) for body in server.run(cmd)]] for cmd in CASES[mode]]
    finally:
        server.stop()


if __name__ == "__main__":
    if trace := os.getenv("GLOWBERRY_REPLY_TRACE"):
        path = Path(trace)
        with tempfile.TemporaryDirectory() as temp:
            actual = record(Path(temp), path.stem, str(Path(sys.argv[1]).resolve()))
        expected = json.loads(path.read_text())
        for want, got in zip(expected, actual, strict=True):
            if want != got:
                print("vanilla", want, "\nglowberry", got)
        sys.exit(actual != expected)
    folder, mode = Path(sys.argv[1]).resolve(), sys.argv[2]
    folder.mkdir(parents=True, exist_ok=True)
    (folder / f"{mode}.json").write_text(json.dumps(record(folder, mode, None), indent=2) + "\n")
