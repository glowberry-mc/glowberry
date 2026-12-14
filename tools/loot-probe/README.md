# Loot probe

After running `cargo xtask datagen`, record and replay from the repository root.

```sh
ref="$(mktemp -d)"
tools/run-java.sh tools/loot-probe/LootProbe.java "$ref"
GLOWBERRY_LOOT_TRACE="$ref" cargo test -p glowberry-server --lib replay_vanilla_loot
```

The probe runs vanilla in a temporary world. It decodes the bundled base tables
so experimental packs enabled by the game test server cannot replace the root
tables. Keep the world and recordings outside the repository.

Each of the 1,473 tables gets four rolls in `vanilla.tsv`. These include mob,
charged creeper, shearing, equipment, archaeology, gift and fishing tables.
The subject is a white sheep, or a zombie for charged creeper tables. Block
tables use their default state, with a named chest and a honey level of four
on the Silk Touch beehive roll.

| Seed | Context |
| --- | --- |
| 42 | Empty hand |
| 43 | Shears, player killer, luck 2, explosion radius 3 |
| 44 | Fortune III pickaxe, player killer with Looting III, luck 2 |
| 42 and table id | Named sequence, Silk Touch pickaxe |

The replay compares stacks in order, including counts and decoded network
components. Component and enchantment maps have no defined iteration order.
The second test replays the commands in `commands.tsv` and compares chest
slots after mining ore and a cracked pot, rolling a table and fishing.
