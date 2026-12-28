"""Record dimension registration, travel and restarts in a fresh directory."""
from io import BytesIO
import json
from pathlib import Path
import shutil
import sys
import time

from functions import pack
from locations import FLAT, Server, flatten, record
from tick_end import Client, data, number


def dimensions(block):
    base = data / "data/minecraft"
    kind = json.loads((base / "dimension_type/overworld.json").read_text())
    kind.update(min_y=-32, height=128, logical_height=128, coordinate_scale=2.0)
    flat = json.loads((base / "worldgen/world_preset/flat.json").read_text())["dimensions"]["minecraft:overworld"]
    flat["type"] = "test:short"
    flat["generator"]["settings"].update(layers=[{"block": block, "height": 2}], structure_overrides=[])
    return {"data/test/dimension_type/short.json": json.dumps(kind),
            "data/test/dimension/deep/one.json": json.dumps(flat),
            "data/test/dimension/second.json": json.dumps(flat | {"type": "minecraft:overworld"})}


class Recorder(Client):
    def _read_packet(self, *args, **kwargs):
        name, body = super()._read_packet(*args, **kwargs)
        if name in ("login", "respawn") or (name == "registry_data" and b"test:short" in body):
            self.out.write(f"{name}\t{body.hex()}\n")
        if name == "login":
            stream = BytesIO(body)
            stream.read(5)
            ids = [stream.read(number(stream)).decode() for _ in range(number(stream))]
            self.out.write("levels\t" + "\t".join(ids) + "\n")
        return name, body


def loaded(server, name, x=0, z=0):
    deadline = time.monotonic() + 180
    while time.monotonic() < deadline:
        replies = server.run(f"execute in {name} if loaded {x} 0 {z}")
        if any(b"conditional.pass" in reply for reply in replies):
            return
        server.idle(0.5)
    raise TimeoutError(f"{name} did not load {x}, {z}")


def visit(work, label, files, travel=False, binary=None):
    folder = work / "world/datapacks"
    if files is not None:
        pack(folder, "test", files)
    with (work.parent / f"{label}.tsv").open("w") as out:
        Recorder.out = out
        server = Server(work, out, binary, **FLAT)
        try:
            server.ready()
            server.client = Recorder(server.port)
            server.console("op Alice")
            server.console("say ready")
            server.client.until("disguised_chat", b"ready")

            def run(line):
                record(server, line)

            run("data get entity @s Dimension")
            run("execute in test:deep/one run forceload add 0 0")
            run("execute in test:missing run say missing")
            run("teleport @s test:deep/one 0 10 0")
            if travel:
                run("gamemode creative")
                run("execute in test:deep/one run teleport @s 0 10 0")
                server.idle(2)
                run("summon minecraft:armor_stand 0 10 0 {NoGravity:1b,Tags:[probe]}")
                run("setblock 0 9 0 gold_block")
            server.idle(1)
            if label == "changed":
                run("execute in test:deep/one run forceload add 1024 0")
                loaded(server, "test:deep/one", 1024)
                for block in ("stone", "dirt"):
                    run(f"execute in test:deep/one if block 1024 -32 0 {block}")
            if label in ("added", "changed"):
                order(server)
            run("data get entity @s Dimension")
            run("execute in test:deep/one if entity @e[tag=probe,distance=..100]")
            run("execute in test:deep/one if block 0 9 0 gold_block")
            run("execute in test:deep/one if block 0 -32 0 stone")
            run("execute in test:deep/one if block 0 -32 0 dirt")
        finally:
            server.stop()
    file, = (work / "world").rglob("world_gen_settings.dat")
    shutil.copy(file, work.parent / f"{label}.dat")


def check_order(path):
    lines = path.read_text().splitlines()
    levels, = [line.split("\t")[1:] for line in lines if line.startswith("levels\t")]
    names = [level.removeprefix("minecraft:") for level in levels]
    reply = lines[lines.index("command\tdata get storage test:order levels") + 1]
    order = json.loads(flatten(json.loads(reply.split("\t")[2])["with"][1]))
    assert names[0] == "overworld" and order == names * 3, (path, names, order)


def main(root, binary=None):
    root.mkdir()
    overrides(root)
    world = root / "new"
    visit(world, "first", dimensions("minecraft:stone"), True, binary=binary)
    folder = world / "world/datapacks/test"
    folder.rename(root / "original")
    visit(world, "changed", dimensions("minecraft:dirt"), binary=binary)
    folder.rename(root / "replacement")
    visit(world, "removed", None, binary=binary)
    visit(world, "restored", dimensions("minecraft:stone"), binary=binary)
    visit(root / "existing", "plain", None, binary=binary)
    visit(root / "existing", "added", dimensions("minecraft:stone"), binary=binary)
    for label in ("added", "changed"):
        check_order(root / f"{label}.tsv")
    assert len({(root / f"{label}.dat").read_bytes()
                for label in ("first", "changed", "removed", "restored", "plain", "added")}) == 1
    for path in sorted((world / "world/dimensions/test").rglob("*.mca")):
        print(path.relative_to(world))


def overrides(root):
    """Replace one entry of each kind, keeping all references valid."""
    files = {}

    def replace(key, source=None, **changes):
        value = json.loads((data / f"data/minecraft/worldgen/{source or key}.json").read_text())
        files[f"data/minecraft/worldgen/{key}.json"] = json.dumps(value | changes)

    replace("biome/plains", temperature=0.125)
    replace("noise_settings/overworld", sea_level=72)
    replace("density_function/overworld/final_density", "density_function/overworld/continents")
    replace("feature/ice_cave_ore_iron", "feature/ice_cave_ore_iron_small")
    replace("placed_feature/pine_checked", "placed_feature/acacia_checked")
    replace("carver/cave", "carver/cave_extra_underground")
    replace("structure/shipwreck_beached", is_beached=False)
    replace("structure_set/swamp_huts", "structure_set/jungle_temples")
    replace("template_pool/trail_ruins/roads", "template_pool/empty")
    replace("processor_list/high_wall", "processor_list/empty")
    pack(root, "overrides", files)


def order(server):
    """Each level appends its id to shared storage on the same frozen step."""
    ids = ["overworld", "the_nether", "the_end", "test:second", "test:deep/one"]

    def run(line):
        record(server, line)

    run("gamerule command_blocks_work true")
    for name in ids:
        run(f"execute in {name} run forceload add -16 -16 31 31")
    # A scheduled tick can read one chunk beyond the forced chunk.
    for name in ids:
        for x in (-16, 0, 16):
            for z in (-16, 0, 16):
                loaded(server, name, x, z)
    run("tick freeze")
    for name in ids:
        command = f'data modify storage test:order levels append value "{name}"'
        run(f"execute in {name} run setblock 1 64 1 repeating_command_block"
            f"{{auto:1b,Command:'{command}'}}")
    run("data merge storage test:order {levels:[]}")
    run("tick step 3")
    server.idle(1)
    run("data get storage test:order levels")
    for name in ids:
        run(f"execute in {name} run setblock 1 64 1 air")
    run("tick unfreeze")


if __name__ == "__main__":
    main(Path(sys.argv[1]), str(Path(sys.argv[2]).resolve()) if len(sys.argv) > 2 else None)
