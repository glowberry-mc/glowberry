"""Record a custom density graph, noise and material rules, then replay decoration."""
import json
import os
from pathlib import Path
import subprocess
import sys

from dimension_chunks import checkout, compare, data, noise, pack


def definitions():
    files = noise("noise")
    level = json.loads(files.pop("data/test/dimension/noise.json"))
    level["generator"]["settings"] = "test:ridge"
    files["data/test/dimension/ridge.json"] = json.dumps(level)

    def put(key, value, namespace="test"):
        files[f"data/{namespace}/worldgen/{key}.json"] = json.dumps(value)

    def read(key):
        return json.loads((data / f"data/minecraft/worldgen/{key}.json").read_text())

    put("noise/rock", dict(base_amplitude=0.35, base_octave=-5, octave_count=2))
    put("noise/surface", read("noise/surface") | dict(base_amplitude=0.75), "minecraft")
    put("density_function/rock", dict(type="minecraft:noise", noise="test:rock", xz_scale=1.0, y_scale=0.5))
    lattice = read("density_function/overworld/final_density")["left"]["left"]["input"]
    lattice["input"] = dict(type="minecraft:add", left="test:rock", right=dict(
        type="minecraft:gradient", axis="y", from_coordinate=0, to_coordinate=144, from_value=1.0, to_value=-1.0))
    put("density_function/overworld/final_density", lattice, "minecraft")
    settings = read("noise_settings/overworld")
    settings["sea_level"] = 68
    put("noise_settings/overworld", settings, "minecraft")
    settings["material_rule"] = dict(type="minecraft:sequence", sequence=[
        "minecraft:bedrock_floor", dict(type="minecraft:block", result_state="minecraft:granite")])
    put("noise_settings/ridge", settings)
    return files


def run(root, binary):
    if not binary:
        pack(root, "input", definitions())
        env = dict(os.environ, PROBE_PACK=str(root / "input"))
        subprocess.run([checkout / "tools/worldgen-harness/run.sh", root / "raw", "chunk", "42", "0", "0"],
                       env=env, check=True)
        subprocess.run([checkout / "tools/preset-probe/run.sh", root / "preset", "spawns", "flat"],
                       env=env, check=True)
    for level in ("minecraft:overworld", "test:ridge"):
        work = root / ("glowberry" if binary else "vanilla") / level.split(":")[1] / "server"
        pack(work / ("mods" if binary else "world/datapacks"), "test", definitions())
        bounds = ["-2", "-2", "2", "2"]
        if not binary:
            (work / "server.properties").write_text("level-seed=42\ngenerate-structures=false\n")
            (work / "eula.txt").write_text("eula=true\n")
            subprocess.run([checkout / "tools/run-java.sh", checkout / "tools/worlddiff-probe/WorldDiffProbe.java",
                            work, *bounds, level], check=True)
        else:
            ref = root / "vanilla" / level.split(":")[1]
            env = dict(os.environ, GLOWBERRY_EULA="true", GLOWBERRY_WORLD="world", GLOWBERRY_SEED="42",
                       GLOWBERRY_GENERATE_STRUCTURES="false", GLOWBERRY_CACHE=str(root / "cache"))
            subprocess.run([binary, "pregen", *bounds, "--dimension", level,
                            "--decoration-order", ref / "server/decoration-order.txt"], cwd=work, env=env, check=True)
            assert compare(ref, work.parent, (level,))


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else None)
