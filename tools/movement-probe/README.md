# Mob movement probe

The probe ticks vanilla mobs on a flat, offline game-test world at
Normal difficulty. It records an adult and baby zombie chasing a stationary
player from 20 blocks away, a bow skeleton walking into range, a cow following
wheat from eight blocks away, and a cow wandering. The adult chase also runs on
ice. A zombie with a speed attribute of 1.5 checks the full input limit.
The skeleton gets a longer detection range so it starts outside bow range.
The probe assigns the hostile mobs their target and triggers the cow's normal
stroll goal to take random waiting time out of the acceleration measurement.

Run `cargo xtask datagen` first, then use a fresh directory under `/tmp`.

```sh
work="$(mktemp -d)"
tools/movement-probe/run.sh "$work"
cargo test -p glowberry-server --lib mob_movement_trace -- --ignored --nocapture > "$work/glowberry.txt"
```

`vanilla.txt` and `glowberry.txt` record the position and velocity after each
movement tick. Hit rows record the attacker's pre-movement Z position, centre
distance, nearest hitbox distance and distance to the last sent position.
Vanilla also measures the melee boundary by moving the target along an axis,
towards a corner, above and below the zombie.

Vanilla packet rows show the decoded position supplied to the client. Glowberry
packet rows show its full-precision base for relative packets. They measure
position delivery separately from the client's rendering and interpolation.
Compare horizontal movement relative to the first moving tick for wandering,
since the two servers choose different routes. The height of the turf also
differs between the two flat worlds.

## Column offsets

```sh
work="$(mktemp -d)"
tools/movement-probe/run.sh "$work" offset
GLOWBERRY_OFFSET_TRACE="$work/vanilla.txt" cargo test --locked \
    -p glowberry-block-updates -p glowberry-server --lib -- column_offsets
```

The probe scans every block state for an offset and a nonempty collision
shape. In 26.4 bamboo shifts by up to a quarter of a block on each horizontal
axis. Pointed dripstone and sulfur spikes cap the shift at an eighth. Bamboo
saplings have an empty collision shape and icicles stay centred.

Five columns include negative coordinates and chunk boundaries. Each
`block` starts a group. The `box` coordinates are local to the block.
Each `move` records width, height, start, finish and ground contact for
a player, pig or loose item. A `point` records local X, whether a player
allows placement and whether an arrow embeds there. Both checks follow
the shifted boxes. Each `path` gives reachability and relative nodes for
a pig on a one-block-wide lane. In every column the pig steps up one block
over bamboo and stays at lane height for the other four blocks.

The extractor checks both shapes separately. Of the 39 blocks with a model
offset, 19 shift only the outline, three shift both shapes and 17 shift
neither. A dandelion shifts its outline but short grass does not. Refresh
`glowberry/block_data.json` with `cargo xtask datagen` when upgrading from
a report without these fields.

Run `tools/movement-probe/run.sh "$work" support` in a fresh directory
to check how the same shifts affect support, campfire smoke and drips.
The `seat` rows give the outline height in world coordinates and whether
a cushion survives 105 ticks at local X of -0.25, 0.5, 1 and 1.25.
The `boat` rows give the remaining Z velocity after one tick starting at
0.1 over the edge of a bamboo stalk. A supported boat keeps 60 percent
and one in the air keeps 90 percent. Smoke from two cells below bamboo
and water from a stalactite two cells above both pass at (0, 0). The
shifted stalk blocks both at (7, 9), (-8, 3) and (15, -2). The default
`column_offsets` tests cover these cases without a trace file.
