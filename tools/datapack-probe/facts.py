"""Check whether another tag can change an extracted fact. Pass a fresh directory."""
import json
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
DATA = Path(os.getenv("GLOWBERRY_DATA_DIR", ROOT / "data/generated"))
# Hold just the known inputs to Extract's predicates fixed. Flatten them
# first so changing their dependencies cannot change them indirectly.
FIXED = {"blocks_motion", "leaves", "blocks_motion_in_heightmap", "blocks_motion_in_heightmap_no_leaves",
         "causes_suffocation", "prevent_mob_spawning_inside", "fire", "campfires", "default_immune_to"}


def members(name):
    for value in json.loads((DATA / f"data/minecraft/tags/block/{name}.json").read_text())["values"]:
        if value.startswith("#"):
            yield from members(value[1:].removeprefix("minecraft:"))
        else:
            yield value


def check(work, full):
    work.mkdir(parents=True)
    for registry, entries in [("block", list(json.loads((DATA / "reports/blocks.json").read_text()))),
                              ("fluid", ["minecraft:empty", "minecraft:water", "minecraft:lava"])]:
        folder = Path("data/minecraft/tags") / registry
        for path in (DATA / folder).rglob("*.json"):
            target = work / path.relative_to(DATA)
            target.parent.mkdir(parents=True, exist_ok=True)
            name = path.relative_to(DATA / folder).with_suffix("").as_posix()
            values = entries if full else []
            if registry == "block" and name in FIXED:
                values = list(dict.fromkeys(members(name)))
            target.write_text(json.dumps({"values": values}))

    with (work / "extract.log").open("w") as log:
        subprocess.run([ROOT / "tools/run-java.sh", ROOT / "crates/glowberry-datagen/Extract.java", work, work],
                       check=True, stdout=log, stderr=subprocess.STDOUT)
    facts = Path("glowberry/block_data.json")
    for table, rows in json.loads((work / facts).read_text()).items():
        for index, (actual, expected) in enumerate(zip(rows, stock[table], strict=True)):
            if actual != expected:
                changed = [key for key in actual if actual[key] != expected.get(key)]
                raise ValueError(f"{work.name} changed {table}[{index}] {changed}")
    print(work, "matches stock")


if __name__ == "__main__":
    stock = json.loads((DATA / "glowberry/block_data.json").read_text())
    folder = Path(sys.argv[1]).resolve()
    check(folder / "empty", False)
    check(folder / "full", True)
