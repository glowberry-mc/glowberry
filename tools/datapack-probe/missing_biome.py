"""Load and edit the same saved chunk with its biome present, absent and restored."""
from pathlib import Path
import json
import sys

from dimension_chunks import data, dimensions, origin, pack, Server, FLAT, loaded, record


def run(root, binary=None):
    work = root / "server"
    path = "data/test/dimension/deep/one.json"
    biome = "data/test/worldgen/biome/meadow.json"
    for i, phase in enumerate(("present", "absent", "restored")):
        files = dimensions("minecraft:stone")
        level = json.loads(files[path])
        if phase != "absent":
            files[biome] = (data / "data/minecraft/worldgen/biome/meadow.json").read_text()
            level["generator"]["settings"]["biome"] = "test:meadow"
        else:
            level["generator"]["settings"]["biome"] = "minecraft:desert"
        files[path] = json.dumps(level)
        if i:
            (work / "world/datapacks/test").rename(root / f"pack-{i}")
        pack(work / "world/datapacks", "test", files)
        with (root / f"{phase}.tsv").open("w") as out:
            server = Server(work, out, binary, **FLAT)
            try:
                server.join()
                record(server, "execute in test:deep/one run forceload add 0 0")
                loaded(server, "test:deep/one")
                for name in ("test:meadow", "minecraft:plains", "minecraft:desert"):
                    record(server, f"execute in test:deep/one if biome 0 0 0 {name}")
                record(server, f"execute in test:deep/one run setblock {i} 0 0 gold_block")
            finally:
                server.stop()
        chunk = origin(root, "deep/one")
        print(phase, [s["biomes"]["palette"] for s in chunk["sections"] if "biomes" in s], flush=True)


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve() if len(sys.argv)>2 else None)
