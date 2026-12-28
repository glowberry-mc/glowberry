# Preset probe

Records what vanilla's dedicated server makes of each `level-type` and
`generator-settings` in `cases.json`, and of every superflat preset it ships.
All the cases run in one JVM.

```sh
tools/preset-probe/run.sh /tmp/presets settings
tools/preset-probe/run.sh /tmp/preset-spawns spawns
GLOWBERRY_PRESET_PROBE=/tmp/presets cargo test -p glowberry-server --lib preset::tests::settings
GLOWBERRY_PRESET_PROBE=/tmp/preset-spawns cargo test -p glowberry-server --lib preset::tests::spawns
GLOWBERRY_PRESET_PROBE=/tmp/presets cargo test -p glowberry-features --lib flat_features
GLOWBERRY_PRESET_PROBE=/tmp/presets cargo test --release -p glowberry-structures --lib rings
```

Name cases after the mode to record only those. Each case gets a folder:

- `server.properties`: the settings it ran with (`spawn.properties` for `spawns`).
- `world_gen_settings.dat`: the generators as vanilla saves them. A case that
  vanilla refuses to start with has none.
- `generators.txt`: for each dimension, the sea level, heights, one column,
  structure sets, ring positions and features its generator reports.
- `spawn.txt` and `levels.txt`: the world spawn and each dimension's sea level,
  from a server started far enough to pick them. The cases with a bonus chest
  keep their `world` folder. On `flat_exact_height` the spawn is at y 320
  and the saved chunk has neither a chest nor its block entity.

`spawns` generates chunks, so it takes a few minutes for all cases. Split them
over several directories to run side by side.

On noise terrain vanilla can put the spawn on top of a tree. Glowberry looks
before trees grow and stands on the ground below, so the replay allows that.

It needs Java 25 and the server jar from `cargo xtask datagen`. Use a fresh
directory each time and keep it outside the repository.

For the dimensions made by the data pack probe, run
`PROBE_PACK=/tmp/dims/original tools/preset-probe/run.sh /tmp/dim-presets spawns flat`.
The spawns pass copies the pack into its temporary world and records
`generators.txt` from the running server alongside `levels.txt`. The short
level starts at y -32 with two stone layers and a spawn height of -30.
