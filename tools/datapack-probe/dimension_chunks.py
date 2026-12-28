"""Generate custom levels and compare their saved chunks with a recording."""
from io import BytesIO
import json
import os
from pathlib import Path
import subprocess
import sys
import zlib

from dimensions import dimensions, loaded
from functions import pack
from locations import FLAT, Server, data, payload, record
from tick_end import root as checkout

LEVELS = ("deep/one", "void", "fixed", "noise")
PRESETS = {
    "fixed": ("single_biome_surface", "overworld"),
    "noise": ("normal", "overworld"),
    "amplified": ("amplified", "overworld"),
    "large_biomes": ("large_biomes", "overworld"),
    "nether": ("normal", "the_nether"),
    "end": ("normal", "the_end"),
}


def noise(name):
    if name in ("meadow", "frozen"):
        biome = json.loads((data / "data/minecraft/worldgen/biome/meadow.json").read_text())
        if name == "frozen":
            biome.update(temperature=-0.75)
        level = json.loads(noise("fixed")["data/test/dimension/fixed.json"])
        level["generator"]["biome_source"]["biome"] = "test:meadow"
        return {f"data/test/dimension/{name}.json": json.dumps(level),
                "data/test/worldgen/biome/meadow.json": json.dumps(biome)}

    preset, level_id = PRESETS[name]
    path = data / f"data/minecraft/worldgen/world_preset/{preset}.json"
    level = json.loads(path.read_text())["dimensions"][f"minecraft:{level_id}"]
    return {f"data/test/dimension/{name}.json": json.dumps(level)}


def generate(root, binary):
    root.mkdir()
    files = dimensions("minecraft:stone") | noise("noise") | noise("fixed")
    flat = json.loads(files["data/test/dimension/second.json"])
    flat["generator"]["settings"].update(layers=[], biome="minecraft:the_void")
    files["data/test/dimension/void.json"] = json.dumps(flat)
    work = root / "server"
    pack(work / "world/datapacks", "test", files)
    with (root / "results.tsv").open("w") as out:
        server = Server(work, out, binary, **FLAT)
        try:
            server.join()
            for name in LEVELS:
                record(server, f"execute in test:{name} run forceload add 0 0")
            for name in LEVELS:
                loaded(server, f"test:{name}")
                record(server, f"execute in test:{name} if loaded 0 0 0")
        finally:
            server.stop()


def origin(root, name):
    return chunk_at(root, name, 0, 0)


def chunk_at(root, name, x, z):
    namespace, key = name.split(":", 1) if ":" in name else ("test", name)
    path = root / "server/world/dimensions" / namespace / key / f"region/r.{x // 32}.{z // 32}.mca"
    with path.open("rb") as region:
        region.seek(4 * ((x % 32) + 32 * (z % 32)))
        sector = int.from_bytes(region.read(3), "big")
        assert sector >= 2, path
        region.seek(sector * 4096)
        size = int.from_bytes(region.read(4), "big")
        assert region.read(1) == b"\x02" and 1 < size <= 255 * 4096, path
        stream = BytesIO(zlib.decompress(region.read(size - 1)))
    assert stream.read(3) == b"\x0a\x00\x00"
    chunk = payload(stream, 10)
    assert chunk["status"] == "minecraft:full", path
    return chunk


def cells(chunk, key):
    """Compare palette entries in block order, independent of palette order."""
    for section in sorted(chunk["sections"], key=lambda part: part["Y"]):
        if key not in section:
            continue
        container = section[key]
        palette = container["palette"]
        # A property-free block may be a string or a wrapped string in a mixed palette.
        palette = [p[""] if isinstance(p, dict) and p.keys() == {""} else p for p in palette]
        if len(palette) == 1:
            yield from [palette[0]] * 4096
            continue
        bits = max((len(palette) - 1).bit_length(), 4 if key == "block_states" else 1)
        per = 64 // bits
        for i in range(4096):
            word = container["data"][i // per]
            yield palette[(word >> (bits * (i % per))) & ((1 << bits) - 1)]


def pack_square(root, binary, level, files, structures):
    """Leave the outer ring for vanilla's post-processing pass."""
    key = level.split(":")[1]
    work = root / ("glowberry" if binary else "vanilla") / key / "server"
    if (work / "world").exists():
        raise FileExistsError(f"Use a fresh recording or replay directory: {work}")
    pack(work / ("mods" if binary else "world/datapacks"), "test", files)
    bounds = ["-3", "-3", "3", "3"]
    enabled = str(structures).lower()
    if not binary:
        (work / "server.properties").write_text(f"level-seed=42\ngenerate-structures={enabled}\n")
        (work / "eula.txt").write_text("eula=true\n")
        subprocess.run([checkout / "tools/run-java.sh", checkout / "tools/worlddiff-probe/WorldDiffProbe.java",
                        work, *bounds, level], check=True)
    else:
        ref = root / "vanilla" / key
        env = dict(os.environ, GLOWBERRY_EULA="true", GLOWBERRY_WORLD="world", GLOWBERRY_SEED="42",
                   GLOWBERRY_GENERATE_STRUCTURES=enabled, GLOWBERRY_CACHE=str(root / "cache"))
        subprocess.run([binary, "pregen", *bounds, "--dimension", level,
                        "--decoration-order", ref / "server/decoration-order.txt"], cwd=work, env=env, check=True)
        assert compare(ref, work.parent, (level,), radius=2)
    return work.parent


def ordered(root, binary, names):
    """Force both generators to decorate the same neighbours in the same order."""
    root.mkdir()
    for name in names:
        vanilla = root / "vanilla" / name / "server"
        server = root / "glowberry" / name / "server"
        pack(vanilla / "world/datapacks", "test", noise(name))
        pack(server / "mods", "test", noise(name))
        (vanilla / "server.properties").write_text(
            "level-seed=42\nlevel-type=minecraft:flat\ngenerate-structures=false\n"
            "view-distance=2\nsimulation-distance=2\nsync-chunk-writes=false\n")
        (vanilla / "eula.txt").write_text("eula=true\n")
        bounds = ["-2", "-2", "2", "2"]
        subprocess.run([checkout / "tools/run-java.sh",
                        checkout / "tools/worlddiff-probe/WorldDiffProbe.java",
                        vanilla, *bounds, f"test:{name}"], check=True)
        env = dict(os.environ, GLOWBERRY_EULA="true", GLOWBERRY_WORLD="world",
                   GLOWBERRY_LEVEL_TYPE="minecraft:flat", GLOWBERRY_SEED="42",
                   GLOWBERRY_GENERATE_STRUCTURES="false", GLOWBERRY_ONLINE_MODE="false")
        env.setdefault("GLOWBERRY_CACHE", str(root / "cache"))
        subprocess.run([binary, "pregen", *bounds, "--dimension", f"test:{name}",
                        "--decoration-order", vanilla / "decoration-order.txt"],
                       cwd=server, env=env, check=True)
        assert compare(vanilla.parent, server.parent, (name,))


def compare(reference, actual, names=LEVELS, radius=0):
    equal = True
    for name in names:
        counts = {"block_states": 0, "biomes": 0, "heightmaps": 0}
        for x in range(-radius, radius + 1):
            for z in range(-radius, radius + 1):
                a = chunk_at(reference, name, x, z)
                b = chunk_at(actual, name, x, z)
                assert a["yPos"] == b["yPos"], name
                for key in ("block_states", "biomes"):
                    counts[key] += sum(i != j for i, j in zip(cells(a, key), cells(b, key), strict=True))
                counts["heightmaps"] += a["Heightmaps"] != b["Heightmaps"]
        print(name, (radius * 2 + 1) ** 2, "chunks, differences", counts)
        equal &= not any(counts.values())
    return equal


if __name__ == "__main__":
    if sys.argv[1] == "ordered":
        ordered(Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve(), sys.argv[4:] or PRESETS)
    elif sys.argv[1] == "compare":
        compare(Path(sys.argv[2]), Path(sys.argv[3]))
    else:
        generate(Path(sys.argv[1]), str(Path(sys.argv[2]).resolve()) if len(sys.argv) > 2 else None)
