"""Record or replay generation overrides in a pack level and each preset."""
import json
import os
from pathlib import Path
import subprocess
import sys

from dimension_chunks import data, checkout, noise, pack, compare, origin, cells


def overlay(custom):
    files = noise("fixed")

    def load(path):
        return json.loads((data / f"data/minecraft/worldgen/{path}.json").read_text())

    def add(key, body, namespace="test"):
        files[f"data/{namespace}/worldgen/{key}.json"] = json.dumps(body)

    add("feature/marker", {"type": "minecraft:simple_block", "to_place": {"id": "minecraft:gold_block"}})
    add("placed_feature/marker", {"feature": "test:marker", "placement": [
        {"type": "minecraft:heightmap", "heightmap": "WORLD_SURFACE_WG"}]})
    for name in ("plains", "the_end", "soul_sand_valley", "nether_wastes", "basalt_deltas",
                 "warped_forest", "crimson_forest"):
        biome = load(f"biome/{name}")
        while len(biome["features"]) < 11:
            biome["features"].append([])
        biome["features"][10].append("test:marker")
        add(f"biome/{name}", biome, "minecraft")
    add("feature/grass", {"type": "minecraft:no_op"}, "minecraft")
    add("placed_feature/pine_checked", load("placed_feature/acacia_checked"), "minecraft")
    add("carver/cave", load("carver/cave_extra_underground"), "minecraft")
    add("structure/shipwreck_beached", load("structure/shipwreck_beached") | {"is_beached": False}, "minecraft")
    add("structure_set/swamp_huts", load("structure_set/jungle_temples"), "minecraft")
    add("template_pool/trail_ruins/roads", load("template_pool/empty"), "minecraft")
    add("processor_list/high_wall", load("processor_list/empty"), "minecraft")
    for path in ("carver/cave", "structure/jungle_pyramid", "template_pool/empty", "processor_list/empty"):
        add(path, load(path))
    grid = load("structure_set/jungle_temples")
    grid["structures"][0]["structure"] = "test:jungle_pyramid"
    add("structure_set/temples", grid)
    if custom:
        level = json.loads(files.pop("data/test/dimension/fixed.json"))
        level["generator"]["biome_source"]["biome"] = "test:custom"
        files["data/test/dimension/custom.json"] = json.dumps(level)
        biome = load("biome/meadow")
        biome["carvers"] = ["test:cave"]
        biome["features"][10].append("test:marker")
        add("biome/custom", biome)
        add("template_pool/flowers", {"elements": [{"weight": 2, "element": {
            "element_type": "minecraft:feature_pool_element", "feature": "test:marker",
            "projection": "rigid"}}], "fallback": "minecraft:empty"})
        add("processor_list/high_wall", {"processors": [
            {"processor_type": "minecraft:block_rot", "integrity": 0.5}]}, "minecraft")
    return files


def run(root, binary, levels):
    for level in levels:
        name = level.split(":")[1]
        work = root / ("glowberry" if binary else "vanilla") / name / "server"
        pack(work / ("mods" if binary else "world/datapacks"), "test", overlay(name == "custom"))
        bounds = ["-2", "-2", "2", "2"]
        preset = "minecraft:single_biome_surface"
        if not binary:
            (work / "server.properties").write_text(
                f"level-seed=42\nlevel-type={preset}\ngenerate-structures=true\n")
            (work / "eula.txt").write_text("eula=true\n")
            subprocess.run([checkout / "tools/run-java.sh", checkout / "tools/worlddiff-probe/WorldDiffProbe.java",
                            work, *bounds, level], check=True)
            continue
        vanilla = root / "vanilla" / name / "server"
        env = dict(os.environ, GLOWBERRY_EULA="true", GLOWBERRY_WORLD="world", GLOWBERRY_SEED="42",
                   GLOWBERRY_LEVEL_TYPE=preset, GLOWBERRY_GENERATE_STRUCTURES="true",
                   GLOWBERRY_ONLINE_MODE="false", GLOWBERRY_EXPERIMENTAL_END="true")
        env.setdefault("GLOWBERRY_CACHE", str(root / "cache"))
        subprocess.run([binary, "pregen", *bounds, "--dimension", level,
                        "--decoration-order", vanilla / "decoration-order.txt"], cwd=work, env=env, check=True)
        assert compare(vanilla.parent, work.parent, (level,))
        markers = list(cells(origin(work.parent, level), "block_states")).count("minecraft:gold_block")
        assert markers == 1, (level, markers)
        print(level, "one marker")


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve(), None if sys.argv[2] == "record" else Path(sys.argv[2]).resolve(),
        sys.argv[3:] or ("test:fixed", "test:custom", "minecraft:overworld", "minecraft:the_nether", "minecraft:the_end"))
