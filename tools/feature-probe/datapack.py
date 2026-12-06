#!/usr/bin/env python3
"""Builds a data pack that switches off parts of vanilla's decoration, so a
vanilla world made with it isolates what the parity tests compare.

    datapack.py <generated data dir> <out dir> nofeatures
    datapack.py <generated data dir> <out dir> only <placed feature id>...

`nofeatures` empties every biome's feature lists: terrain and carvers only.
`only` keeps the named placed features and gives every other one a count of
zero, which leaves the order features are numbered in, and so their seeds,
as vanilla has it.
"""
import json
import pathlib
import sys

data = pathlib.Path(sys.argv[1]) / "data/minecraft/worldgen"
out = pathlib.Path(sys.argv[2])
mode = sys.argv[3]

pack = out / "data/minecraft/worldgen"
out.mkdir(parents=True, exist_ok=True)
(out / "pack.mcmeta").write_text(
    json.dumps({"pack": {"description": "PatinaMC probe", "min_format": [121, 0], "max_format": [121, 0]}})
)

if mode == "nofeatures":
    (pack / "biome").mkdir(parents=True, exist_ok=True)
    for path in (data / "biome").glob("*.json"):
        biome = json.loads(path.read_text())
        biome["features"] = [[] for _ in biome["features"]]
        (pack / "biome" / path.name).write_text(json.dumps(biome))
elif mode == "only":
    keep = {name.removeprefix("minecraft:") for name in sys.argv[4:]}
    (pack / "placed_feature").mkdir(parents=True, exist_ok=True)
    for path in (data / "placed_feature").glob("*.json"):
        if path.stem in keep:
            continue
        placed = json.loads(path.read_text())
        placed["placement"] = [{"type": "minecraft:count", "count": 0}]
        (pack / "placed_feature" / path.name).write_text(json.dumps(placed))
else:
    sys.exit(f"unknown mode {mode}")
