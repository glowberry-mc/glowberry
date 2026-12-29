"""Compare multi-target commands and commands accepting a single entity."""
from command_targets import compare, run_groups


def record(work, binary):
    groups = {}

    def matrix(name, commands, *setup, single=False):
        targets = (("@a[tag=none,limit=1]", "Bob", "Bob") if single else
                   ("@a[tag=none]", "Bob", "@a[name=!Alice]", "@a[name=!Alice]"))
        groups[name] = [*setup, *(line.format(target) for line in commands for target in targets)]

    matrix("scores", [
        "scoreboard players set {} x 1", "scoreboard players enable {} trig",
        'scoreboard players display name {} x "title"', "scoreboard players display numberformat {} x blank",
        "scoreboard players display numberformat {} x", "scoreboard players display name {} x",
        "scoreboard players reset {}",
    ], "scoreboard objectives add x dummy", "scoreboard objectives add trig trigger")
    matrix("progress", [
        f"advancement {verb} {{}} {scope}"
        for scope in ("from story/root", "through story/root", "until story/root", "everything")
        for verb in ("grant", "revoke")
    ])
    matrix("items", [
        f"item {verb} entity {{}} weapon.mainhand {way}"
        for verb in ("replace", "fill", "override")
        for way in ("with stone", "from entity Alice weapon.mainhand")
    ] + ["loot replace entity {} weapon.mainhand loot minecraft:blocks/stone",
         "loot give {} mine 0 -61 0 diamond_shovel", "recipe give {} *", "recipe take {} *"],
           "item replace entity Alice weapon.mainhand with stick")
    matrix("player", [
        "posteffect add {} test:example", "posteffect clear {}", "swing {} offhand",
        "gamemode spectator {}", "gamemode adventure {}", "gamemode survival {}",
        "tag {} add sample", "tag {} remove sample", "execute if entity {}", "execute unless entity {}",
        "execute as {} run list", "execute at {} run list", "execute positioned as {} run list",
    ])
    matrix("one", [
        "experience query {} levels", "xp query {} points", "rotate {} 30 15", "posteffect list {}",
        "attribute {} max_health get", "attribute {} max_health base set 24", "attribute {} max_health base get",
        "attribute {} max_health base reset", "attribute {} max_health modifier add p:m 2 add_value",
        "attribute {} max_health modifier value get p:m", "attribute {} max_health modifier remove p:m",
        "data get entity {} Pos", "data merge entity {} {{Air:200s}}", "data remove entity {} Air",
        "data modify entity {} Air set value 5s", "scoreboard players list {}", "waypoint modify {} color hex aabbcc",
        "waypoint modify {} color red", "waypoint modify {} color reset", "waypoint modify {} style set p:test",
        "waypoint modify {} style reset",
    ], single=True)
    groups["mobs"] = ['summon cow 1 -60 0 {NoAI:1b,Tags:["one"]}', 'summon cow 2 -60 0 {NoAI:1b}'] + [
        line.format(target)
        for line in ("tag {} add herd", "tag {} list", "tag {} remove herd", "effect give {} speed 30",
                     "effect clear {} speed", "effect clear {}", "tp {} 2 -60 3", "kill {}")
        for target in ("@e[tag=none]", "@e[tag=one]", "@e[type=cow]", "@e[type=cow]")
    ]
    return run_groups(work, binary, groups)


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_MORE", "more.json", 2)
