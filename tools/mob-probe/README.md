# Mob population probe

This probe runs Mojang's 26.3 population as a black box. It prints the
entities held by each protochunk at the spawn stage, before the chunk or
its animals can tick. The game-test server never opens a network listener.
The normal world uses vanilla's generator with structures disabled.

Run `cargo xtask datagen` first. Use a fresh directory under `/tmp` for each
run. The dump is `mobs.txt` inside that directory.

```sh
tools/mob-probe/run.sh "$(mktemp -d)" normal 42 -7 -7 7 7 -36 4 -28 12
tools/mob-probe/run.sh "$(mktemp -d)" survey 42 440
tools/mob-probe/run.sh "$(mktemp -d)" flat plains 1 -3 tracelegacy 42
MOB_PROBE_STRIPES=1 tools/mob-probe/run.sh "$(mktemp -d)" flat plains 1 -3 tracelegacy 21 42 52 765
```

`normal` takes a seed and inclusive rectangles in chunk coordinates.
`survey` finds the closest sampled chunk for each top biome in a square.
`flat` calls vanilla's population entry point with a fixed biome and a grass
surface at y=63. With `MOB_PROBE_STRIPES=1`, even x columns have stone.
`MOB_PROBE_GROUND` replaces the grass with a block id. `tracelegacy` prints
the random calls and terrain queries. `legacy` emits only the chunk headers
and entities. The `xoro` and `tracexoro` modes were used to distinguish the
legacy stream from the stream used for features.

Set `MOB_PROBE_TERRAIN=1` with `normal` to save the vanilla protochunks
alongside the dump. Replaying that dump uses vanilla terrain, which lets
the comparison isolate population from differences in generated blocks.
Without snapshots the test asks PatinaMC to generate the requested chunks.

Each entity row includes its exact position, rotation, variants, age and
wool colour, followed by its complete SNBT. Set `PATINAMC_MOB_TRACE` to one
or more normal or legacy flat dumps separated by colons to replay them in Rust.
The test compares type, position, rotation and biome appearance. The other
fields are available in the dump for repeat runs and distribution checks.

```sh
PATINAMC_MOB_TRACE=/tmp/example/mobs.txt cargo test --release -p patinamc-server population_matches_vanilla_probe -- --nocapture
```

## Observations

- The spawn stage follows features and lighting. It selects creatures
  using the biome at the bottom x and z of the chunk and the top y of the
  dimension. The group probability and weighted counts come from the
  biome's environment attributes. Each group draws a starting column.
- The real generation dumps match the legacy stream seeded with the chunk
  decoration seed. Spawn positions use integer x and z until clamped in
  from the chunk boundary by an animal's width. Rotation shares the
  placement stream. After each successful placement, the herd steps by
  the difference of two draws on each axis. A step outside the chunk
  retries relative to the original column.
- A failed basic placement, such as a column ending in water, uses
  the walk draws and tries again. When the species rejects an otherwise
  valid column, the retries stay put and consume no placement draws. The
  striped experiment shows this on stone. Seed 765 also shows why a
  skipped donkey still needs to be checked. It takes a successful
  placement draw between two groups of chickens.
- Biome appearance uses the biome at each animal. Repeating the same
  placement changes UUIDs, sound variants, follow-range bonuses, chicken
  egg timers, sheep colours and which later group members are babies.
  Ages observed at the start were 0 and -24000. The first member of each
  farm-animal group was an adult. Samples from plains, snowy taiga and
  savanna most often had white, black and brown wool respectively.
