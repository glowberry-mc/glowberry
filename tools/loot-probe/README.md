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

To check the five chest tables supplied by the trade experiment, run
`tools/run-java.sh tools/loot-probe/LootProbe.java "$ref" trade-rebalance`
in a fresh folder. Replay all 320 seeded rolls with
`GLOWBERRY_REBALANCE_LOOT="$ref" cargo test -p glowberry-server --lib trade_rebalance_chests`.
This mode uses the game test server's active tables.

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

* `extra.tsv` covers 32 entity and fishing contexts with 64 seeds each. These
  vary size, fire, killer, vehicle, age, colour, shearing, variant and open water.
* `fill.tsv` compares all 27 slots of dungeon and mineshaft chests for 16 seeds
  each, including stack splitting and shuffling.
* `commands.tsv` follows four commands against the same chest.
* `destinations.tsv` records 51 independent destination and feedback cases.
  The replay compares chest contents, translation keys, counts, table names
  and error arguments. It skips item hover styling and vanilla's internal
  errors for an overflowing range and a player without a network connection.
  Those cases still check the written slots.

CI records all five files before running the Rust tests. A local test run
without `GLOWBERRY_LOOT_TRACE` skips the comparisons.
