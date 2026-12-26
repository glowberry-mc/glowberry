"""Record command replies, including the part of the command underlined on error."""
import io
import json
import os
from pathlib import Path
import sys
import tempfile

from locations import FLAT, Server, text

CASES = {
    "bed": [
        "setblock 4 -60 4 red_bed[part=foot,facing=south]",
        "setblock 4 -60 5 red_bed[part=head,facing=south,occupied=true]",
        "execute if block 4 -60 4 red_bed[occupied=true]",
        "execute if block 4 -60 5 red_bed[occupied=true]",
        "setblock 4 -60 4 red_bed[part=foot,facing=south]",
        "execute if block 4 -60 5 red_bed[occupied=false]",
    ],
    "text": [
        'tellraw @s {"text":"hi","color":"gold"}',
        "tellraw @s {text:hi}",
        "tellraw @s hi",
        "tellraw @s [hello,{text:' world',bold:1b}]",
        "tellraw @s {text:hi,extra:[there]}",
        "tellraw @s {bad",
        "tellraw @s {text:}",
        'tellraw @s {text:"unclosed',
        "tellraw @s {text:hi",
        "tellraw @s {text:hi,color:bogus}",
        "tellraw @s []",
        "tellraw @s {}",
        "tellraw @s 42",
        "tellraw @s [hi,1]",
        "tellraw @s hi there",
        "tellraw @s {text:hi,click_event:{action:bad}}",
        "tellraw @s {text:hi,hover_event:{action:show_text}}",
        "tellraw @s {text:hi,click_event:{action:change_page,page:0}}",
        "tellraw @s {text:hi,font:INVALID}",
        "tellraw @s {text:hi,font:myfont}",
        "tellraw @s {text:hi,extra:[{text:b,color:bad}]}",
        "tellraw @s {text:hi,extra:[42]}",
        "tellraw @s {text:hi,shadow_color:no}",
        "tellraw @s {translate:hi,with:hello}",
        "tellraw @s {player:42}",
    ],
    "effects": [
        "effect give @s speed 60",
        "effect give @s speed 10",
        "effect give @s #probe:two",
        "effect clear @s #probe:two",
        "effect clear @s speed",
        "effect give @s #probe:two",
        "effect clear @s",
        "effect clear @s",
        "effect give @e[tag=pair] #probe:two 60",
        "effect give @e[tag=pair] #probe:two 10",
        "effect clear @e[tag=pair] #probe:two",
        "effect clear @e[tag=pair] #probe:two",
        "effect give @e[tag=pair] speed",
        "effect clear @e[tag=pair] speed",
        "effect give @e[tag=pair] #probe:two",
        "effect clear @e[tag=pair]",
    ],
}


def record(work, mode, binary):
    if mode == "effects":
        pack = work / "server/world/datapacks/probe"
        tags = pack / "data/probe/tags/mob_effect"
        tags.mkdir(parents=True)
        (pack / "pack.mcmeta").write_text('{"pack":{"description":"","min_format":[120,0],"max_format":1000}}')
        (tags / "two.json").write_text('{"values":["minecraft:luck","minecraft:speed"]}')
    server = Server(work / "server", io.StringIO(), binary, **FLAT)
    try:
        server.join()
        server.do("gamemode creative")
        server.do("tp @s 0 -60 0")
        server.idle(2)
        if mode == "effects":
            for x in (2, 3):
                server.do(f"summon pig {x} -60 2 {{NoAI:1b,Tags:[pair]}}")
        return [[cmd, [text(body) for body in server.run(cmd)]] for cmd in CASES[mode]]
    finally:
        server.stop()


def components(value):
    # Mixed NBT lists wrap bare text in an unnamed field.
    if isinstance(value, list):
        return [components(item) for item in value]
    if isinstance(value, dict):
        if len(value) == 1 and ("" in value or "text" in value):
            return next(iter(value.values()))
        return {key: components(item) for key, item in value.items()}
    return value


if __name__ == "__main__":
    if trace := os.getenv("GLOWBERRY_REPLY_TRACE"):
        path = Path(trace)
        with tempfile.TemporaryDirectory() as temp:
            actual = record(Path(temp), path.stem, str(Path(sys.argv[1]).resolve()))
        actual = components(actual)
        expected = components(json.loads(path.read_text()))
        for want, got in zip(expected, actual, strict=True):
            if want != got:
                print("vanilla", want, "\nglowberry", got)
        sys.exit(actual != expected)
    folder, mode = Path(sys.argv[1]).resolve(), sys.argv[2]
    folder.mkdir(parents=True, exist_ok=True)
    (folder / f"{mode}.json").write_text(json.dumps(record(folder, mode, None), indent=2) + "\n")
