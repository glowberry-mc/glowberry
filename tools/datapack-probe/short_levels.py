"""Record short flat levels, their map updates and a chorus fruit landing."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

from dimension_chunks import checkout, compare, data, pack
from dimensions import dimensions


def files(bottom, height, logical, base, ceiling, sky):
    source = dimensions("minecraft:stone")
    kind = json.loads((data / f"data/minecraft/dimension_type/{base}.json").read_text())
    kind.update(min_y=bottom, height=height, logical_height=logical, has_ceiling=ceiling, has_skylight=sky)
    level = json.loads(source["data/test/dimension/deep/one.json"])
    settings = level["generator"]["settings"]
    settings.update(features=True, biome="minecraft:plains")
    del settings["structure_overrides"]
    if base == "the_nether" and height == 256:
        level["type"] = "minecraft:the_nether"
        return {"data/test/dimension/short.json": json.dumps(level)}
    return {"data/test/dimension_type/short.json": json.dumps(kind),
            "data/test/dimension/short.json": json.dumps(level)}


def reference(root, name, args):
    work = root / name / "server"
    pack(work / "world/datapacks", "test", files(*args))
    (work / "server.properties").write_text("level-seed=42\ngenerate-structures=true\n")
    record(work, False)


def record(work, reopen):
    env = dict(os.environ, PROBE_SHORT="1")
    if reopen:
        env["PROBE_REOPEN"] = "1"
    with (work / "probe.log").open("w") as out:
        subprocess.run([checkout / "tools/run-java.sh", checkout / "tools/worlddiff-probe/WorldDiffProbe.java",
                        work, "-1", "-1", "1", "1", "test:short"],
                       env=env, stdout=out, stderr=subprocess.STDOUT, check=True)
    print(work / "probe.log", flush=True)


def flip_sky(source, dest):
    dest.mkdir(parents=True)
    shutil.copytree(source / "world", dest / "world")
    shutil.copy(source / "server.properties", dest)
    path = dest / "world/datapacks/test/data/test/dimension_type/short.json"
    kind = json.loads(path.read_text())
    kind["has_skylight"] = not kind["has_skylight"]
    path.write_text(json.dumps(kind))
    record(dest, True)


def replay(root, dest, binary):
    for case in sorted(root.iterdir()):
        source = case / "server"
        if not (source / "decoration-order.txt").exists():
            continue
        work = dest / case.name / "server"
        shutil.copytree(source / "world/datapacks/test", work / "mods/test")
        env = dict(os.environ, GLOWBERRY_EULA="true", GLOWBERRY_WORLD="world", GLOWBERRY_SEED="42",
                   GLOWBERRY_GENERATE_STRUCTURES="true", GLOWBERRY_ONLINE_MODE="false")
        env.setdefault("GLOWBERRY_CACHE", str(dest / "cache"))
        print(case.name, flush=True)
        subprocess.run([binary, "pregen", "-1", "-1", "1", "1", "--dimension", "test:short",
                        "--decoration-order", source / "decoration-order.txt"], cwd=work, env=env, check=True)
        if not compare(case, work.parent, ("short",)):
            raise AssertionError(case.name)


if __name__ == "__main__":
    root = Path(sys.argv[1]).resolve()
    if len(sys.argv) > 2:
        replay(root, Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve())
        sys.exit()
    for name, bottom, height, logical, base, ceiling, sky in [
        ("zero", 0, 16, 0, "overworld", False, True),
        ("negative", -32, 32, 32, "overworld", False, True),
        ("high", 64, 16, 16, "overworld", False, True),
        ("normal", 0, 32, 32, "overworld", False, True),
        ("ceiling", 0, 32, 32, "overworld", True, True),
        ("nether", 0, 32, 32, "the_nether", True, False),
        ("stock_type", 0, 256, 128, "the_nether", True, False),
        ("open", 0, 32, 32, "the_nether", False, False),
    ]:
        reference(root, name, (bottom, height, logical, base, ceiling, sky))
    for name in ("normal", "nether"):
        flip_sky(root / name / "server", root / f"{name}-flipped" / "server")
