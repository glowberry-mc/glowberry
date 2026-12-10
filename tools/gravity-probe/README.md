# Gravity and leaf decay probe

Run `tools/gravity-probe/run.sh /tmp/gravity-probe` after `cargo xtask datagen`.
The Java tool uses a local game-test world and writes `vanilla.txt` in that
directory. Each flight row records the blocks in a column, the falling entities'
state IDs and heights, any dropped items, and the target pig's health where
applicable. The game-test forced chunk runs block and fluid ticks. If it does not
tick an entity, the probe steps that entity after the world tick.

```sh
GLOWBERRY_GRAVITY_TRACE=/tmp/gravity-probe/vanilla.txt \
    cargo test -p glowberry-server vanilla_gravity_and_decay -- --nocapture
```

The comparison checks flights and outcomes tick by tick and lets an anvil
land chipped or intact. The leaf trials use 96 picks per section each tick
and track 32 runs of the same six-leaf branch. The comparison checks that
the distant leaves decay, the persistent leaf survives, and the decay times
have a similar distribution. Set `GLOWBERRY_GRAVITY_ACTUAL` to save the
Glowberry trace as well.
