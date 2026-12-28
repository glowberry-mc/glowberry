"""Generate custom levels and compare their saved origin chunks with a recording."""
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
    namespace, key = name.split(":", 1) if ":" in name else ("test", name)
    path = root / "server/world/dimensions" / namespace / key / "region/r.0.0.mca"
    with path.open("rb") as region:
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
        if len(palette) == 1:
            yield from [palette[0]] * 4096
            continue
        bits = max((len(palette) - 1).bit_length(), 4 if key == "block_states" else 1)
        per = 64 // bits
        for i in range(4096):
            word = container["data"][i // per]
            yield palette[(word >> (bits * (i % per))) & ((1 << bits) - 1)]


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


def compare(reference, actual, names=LEVELS):
    equal = True
    for name in names:
        a, b = origin(reference, name), origin(actual, name)
        assert a["yPos"] == b["yPos"], name
        for key in ("block_states", "biomes"):
            different = sum(x != y for x, y in zip(cells(a, key), cells(b, key), strict=True))
            equal &= different == 0
            print(name, key, different, "different cells")
        equal &= a["Heightmaps"] == b["Heightmaps"]
        print(name, "heightmaps", "match" if a["Heightmaps"] == b["Heightmaps"] else "differ")
    return equal


if __name__ == "__main__":
    if sys.argv[1] == "ordered":
        ordered(Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve(), sys.argv[4:] or PRESETS)
    elif sys.argv[1] == "compare":
        compare(Path(sys.argv[2]), Path(sys.argv[3]))
    else:
        generate(Path(sys.argv[1]), str(Path(sys.argv[2]).resolve()) if len(sys.argv) > 2 else None)
