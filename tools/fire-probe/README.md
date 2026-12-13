# Fire probe

Record vanilla 26.4 and replay each plot against Glowberry. Use JDK 25 and a
fresh directory outside the checkout. Run `cargo xtask datagen` first to get
the bundled server and the block data with fire odds. `GLOWBERRY_SERVER_JAR`
can select another copy of the same bundle.

```sh
work=$(mktemp -d)
tools/fire-probe/run.sh "$work"
GLOWBERRY_FIRE_TRACE="$work/fire.txt" cargo test -p glowberry-server --lib matches_vanilla_fire_trace
```

Keep the trace, world and other generated files out of the repository.
Remove the working directory after the comparison.

The plots sit beside the chunk boundary at x = 16. The probe places blocks
in a game test server, then runs its block tick queue. The recording agent
shared with the redstone probe observes writes and new block ticks, including
their delay and priority. The replay compares every event in order within
each tick. This catches transient states and equal deadlines that a final
snapshot would miss. A primed TNT entity contributes its position and fuse
before both sides remove it to keep the blast out of the plot.

The plots cover the three dimensions, support blocks, player distance and
game mode, all four difficulties, wet and dry biomes, exposure to rain,
wool, leaves, TNT and waterlogged slabs. Separate plots exercise lightning
flashes, small fireballs, a dispenser firing a charge and lava beside planks.
The final house burns for 120 ticks before a save. A second JVM opens the
same world and runs another 600 ticks. Glowberry also saves and reopens its
own world at that point.

Both sides start with seed 42 and reset the world random stream to
`42 + tick * 100003` at each block phase. All draws within that phase share
one stream, including fire placement delays and TNT priming. Lightning uses
a separate seeded entity random stream. Both fireballs fly one tick at a
time. The dispenser plot checks the item count, launch position and impact
tick. Its aim varies even with the world seed fixed, so the probe compares
mean vertical velocity and root mean square deviations from the aim across
4,096 shots. The probe drives the lava source directly and holds fluid flow
still. It compares ignition and spread independently of chunk sampling and
the weather simulation. The survival bot exercises live random
ticks with `tools/azbot/run-e2e.sh fire <server> <bot>`.
