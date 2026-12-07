"""Seed the offline bot's player file and operator list in a fresh test directory."""

import gzip
import hashlib
import json
import struct
import sys
import uuid
from pathlib import Path


def nbt_int(key: str, value: int) -> bytes:
    encoded = key.encode("utf-8")
    return struct.pack(">BH", 3, len(encoded)) + encoded + struct.pack(">i", value)


root = Path(sys.argv[1])
name = sys.argv[2] if len(sys.argv) > 2 else "enchanter"
player = uuid.UUID(bytes=hashlib.md5(f"OfflinePlayer:{name}".encode()).digest(), version=3)
version = Path(__file__).resolve().parents[2] / "data/generated/version.json"
version = json.loads(version.read_text())["world_version"]
folder = root / "world/players/data"
folder.mkdir(parents=True, exist_ok=True)
with (root / "ops.json").open("x") as ops:
    json.dump([{"uuid": str(player), "name": name, "level": 4, "bypassesPlayerLimit": False}], ops)
fields = b"".join(nbt_int(key, value) for key, value in (
    ("DataVersion", version), ("XpSeed", 42), ("XpLevel", 34), ("XpTotal", 1897),
))
with gzip.open(folder / f"{player}.dat", "xb") as out:
    out.write(b"\x0a\x00\x00" + fields + b"\x00")
