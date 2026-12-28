"""Check list-driven biome sources in extra levels with controlled decoration."""
from io import BytesIO
import json
from pathlib import Path
import sys
import zlib

from dimension_chunks import cells, compare, data, noise, origin, pack_square, payload


def wider(key):
    files = noise("fixed")
    level = json.loads(files.pop("data/test/dimension/fixed.json"))
    if key == "huts":
        level["generator"]["biome_source"]["biome"] = "minecraft:swamp"
    files[f"data/test/dimension/{key}.json"] = json.dumps(level)

    def add(path, **changes):
        name = f"data/minecraft/worldgen/{path}.json"
        files[name] = json.dumps(json.loads((data / name).read_text()) | changes)

    add("feature/ore_coal", size=11, discard_chance_on_air_exposure=0.2)
    add("placed_feature/ore_coal_upper", placement=[
        dict(type="minecraft:count", count=24), dict(type="minecraft:in_square"),
        dict(type="minecraft:height_range", height=dict(type="minecraft:uniform",
             min_inclusive=dict(absolute=4), max_inclusive=dict(absolute=48))),
        dict(type="minecraft:biome")])
    add("structure_set/swamp_huts", structures=[
        dict(structure="minecraft:swamp_hut", weight=3),
        dict(structure="minecraft:jungle_pyramid", weight=2)])
    if key == "huts":
        # One candidate per grid square, always at its origin.
        path = "data/minecraft/worldgen/structure_set/swamp_huts.json"
        grid = json.loads(files[path])
        grid["placement"].update(spacing=16, separation=15)
        files[path] = json.dumps(grid)
    return files


def definitions():
    names = ["minecraft:plains", "minecraft:desert", "minecraft:forest"]
    params = dict(temperature=0., humidity=0., continentalness=0., erosion=0., weirdness=0., offset=0.)
    sources = {
        "tiles": dict(type="minecraft:checkerboard", biomes=names, scale=0),
        "climate": dict(type="minecraft:multi_noise", biomes=[
            dict(biome=name, parameters=params | dict(depth=depth))
            for name, depth in zip(names, [-0.5, 0., 0.5])]),
    }
    files = {}
    for key, source in sources.items():
        level = json.loads(noise("noise")["data/test/dimension/noise.json"])
        level["generator"]["biome_source"] = source
        files[f"data/test/dimension/{key}.json"] = json.dumps(level)
    return files


def initial_animals(world, key):
    """Compare the saved groups before any regular spawning ticks."""
    result = []
    folder = world / "server/world/dimensions/test" / key / "entities"
    for path in folder.glob("*.mca"):
        with path.open("rb") as region:
            header = region.read(4096)
            for index in range(0, 4096, 4):
                sector = int.from_bytes(header[index:index + 3], "big")
                if sector == 0:
                    continue
                region.seek(sector * 4096)
                size = int.from_bytes(region.read(4), "big")
                assert region.read(1) == b"\x02" and 1 < size <= 255 * 4096, path
                stream = BytesIO(zlib.decompress(region.read(size - 1)))
                assert stream.read(3) == b"\x0a\x00\x00"
                for entity in payload(stream, 10)["Entities"]:
                    result.append((entity["id"], entity["Pos"]))
    return sorted(result)


def run(root, binary, keys):
    for key in keys:
        level = "test:" + key
        files = wider(key) if key in ("wide", "huts") else definitions()
        if key == "big":
            level_file = json.loads(files["data/test/dimension/tiles.json"])
            level_file["generator"]["biome_source"]["scale"] = 16
            files["data/test/dimension/big.json"] = json.dumps(level_file)
        world = pack_square(root, binary, level, files, structures=True)
        chunk = origin(world, level)
        if key == "huts":
            starts = chunk["structures"]["starts"]
            assert "minecraft:swamp_hut" in starts
            if binary:
                assert starts == origin(root / "vanilla" / key, level)["structures"]["starts"]
                print(key, "structure starts match")
        if key != "huts":
            animals = initial_animals(world, key)
            print(key, len(animals), "initial animals")
            if binary:
                expected = initial_animals(root / "vanilla" / key, key)
                assert animals == expected, (animals, expected)
        if binary:
            assert compare(root / "vanilla" / key, world, (level,), radius=2)
        print(key, sorted(set(cells(chunk, "biomes"))))


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve(), None if sys.argv[2] == "record" else Path(sys.argv[2]).resolve(),
        sys.argv[3:] or ("tiles", "climate", "wide", "huts"))
