# Block probe

Records which blocks share behaviour using the vanilla block registry, then
runs a temporary headless game test server without opening a port.
It changes the block above each wall connection pattern and records whether
the wall keeps its post. It also breaks both halves of doors and tall plants
in creative and survival, recording the lower half after the pre-break hook
and both halves after the full break. `mining.txt` checks which Silk Touch hive drops stack with a plain hive, shears wear on
every default state and whether ores, sculk and spawners give experience
with a plain pickaxe and with Silk Touch. Run the `blocks` replay to check it.

```sh
tools/block-probe/run.sh /tmp/block-ref
GLOWBERRY_VANILLA_DUMP=/tmp/block-ref cargo test -p glowberry-server --lib block::tests::families_match_vanilla -- --ignored
GLOWBERRY_VANILLA_DUMP=/tmp/block-ref cargo test -p glowberry-server --lib block::tests::wall_posts_match_vanilla -- --ignored
GLOWBERRY_VANILLA_DUMP=/tmp/block-ref cargo test -p glowberry-server --lib block::tests::tall_breaks_match_vanilla -- --ignored
```

It needs Java 25 and the server jar from `cargo xtask datagen`, either in
`data/` or next to `GLOWBERRY_DATA_DIR`. Keep the dumps outside the repository.

## Special encounters

The usual `tools/block-probe/run.sh <fresh-directory>` also writes
`encounters.txt`. It runs the heart's scheduled update and block entity
ticker with each log axis at noon and midnight, then breaks infested stone
in creative and survival. Set `GLOWBERRY_SPECIAL_BLOCKS` to that file for
`cargo test -p glowberry-server --lib special_blocks_match_vanilla`.

## Portal exits

Run `tools/block-probe/run.sh <directory> portals` in a fresh directory.
The shared mob fixture lights a frame at x 7, z 8 and sends a pig into an
unloaded Nether. The `before` and `after` rows in `mobs.txt` show chunk
residency. The `exit` rows give the new frame and its six portal blocks.
With seed 42 the opening starts at (-8, 72, 4). The last row checks that
breaking the original frame removes the far corner of its portal.

Set `GLOWBERRY_PORTAL_BLOCKS` to the absolute path of this `mobs.txt` and
run `cargo test -p glowberry-server --lib recorded_portal_creation_in_a_cold_nether`.
The replay starts without the Nether open and checks each obsidian and portal
block after the pig crosses.
