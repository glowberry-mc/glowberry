"""Compare a vanilla temple before and after adding unrelated pack entries."""
import json
import os
from pathlib import Path
import subprocess
import sys

from dimension_chunks import checkout, compare, data, origin, pack

SETTINGS = json.dumps(dict(biome="minecraft:jungle", layers=[dict(block="minecraft:stone", height=128)],
                           structure_overrides=["minecraft:jungle_temples"]))
LEVEL = "minecraft:overworld"


def result(c):
    pieces = c["structures"]["starts"]["minecraft:jungle_pyramid"]["Children"]
    loot = sorted((b["x"], b["y"], b["z"], b["LootTableSeed"]) for b in c["block_entities"])
    assert pieces and len(loot) == 4
    return pieces, loot


def run(root, binary):
    for name in ("stock", "a:temple", "test:aaa", "test:zzz"):
        case = name.replace(":", "_")
        work = root / ("glowberry" if binary else "vanilla") / case / "server"
        work.mkdir(parents=True)
        if name != "stock":
            ns, path = name.split(":")
            files = {}
            for kind, copy in (("structure", "swamp_hut"), ("structure_set", "swamp_huts"),
                               ("placed_feature", "pine_checked"), ("carver", "cave")):
                source = data / f"data/minecraft/worldgen/{kind}/{copy}.json"
                files[f"data/{ns}/worldgen/{kind}/{path}.json"] = source.read_text()
            pack(work / ("mods" if binary else "world/datapacks"), "test", files)
        bounds = ["-1", "-1", "1", "1"]
        if not binary:
            (work / "server.properties").write_text(
                f"level-seed=480\nlevel-type=minecraft:flat\ngenerator-settings={SETTINGS}\ngenerate-structures=true\n")
            (work / "eula.txt").write_text("eula=true\n")
            subprocess.run([checkout / "tools/run-java.sh", checkout / "tools/worlddiff-probe/WorldDiffProbe.java",
                            work, *bounds, LEVEL], check=True, env=dict(os.environ, PROBE_ORDER="1"))
        else:
            ref = root / "vanilla" / case
            env = dict(os.environ, GLOWBERRY_EULA="true", GLOWBERRY_WORLD="world", GLOWBERRY_SEED="480",
                       GLOWBERRY_LEVEL_TYPE="minecraft:flat", GLOWBERRY_GENERATOR_SETTINGS=SETTINGS,
                       GLOWBERRY_GENERATE_STRUCTURES="true", GLOWBERRY_CACHE=str(root / "cache"))
            subprocess.run([binary, "pregen", *bounds, "--decoration-order", ref / "server/decoration-order.txt"],
                           cwd=work, env=env, check=True)
        chunk = origin(work.parent, LEVEL)
        pieces, loot = result(chunk)
        print(name, pieces, loot, flush=True)
        if binary:
            assert compare(ref, work.parent, (LEVEL,))
            assert (pieces, loot) == result(origin(ref, LEVEL))
        elif name != "stock":
            stock = root / "vanilla/stock"
            for registry in work.glob("worldgen_*.txt"):
                ids = (stock / "server" / registry.name).read_text().splitlines() + [name]
                assert registry.read_text().splitlines() == sorted(ids, key=lambda k: k.split(":")[::-1])
            old_pieces, old_loot = result(origin(stock, LEVEL))
            assert pieces == old_pieces
            assert (loot == old_loot) == (name != "test:aaa")
            assert compare(stock, work.parent, (LEVEL,)) == (name != "test:aaa")


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else None)
