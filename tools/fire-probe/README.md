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

## Storms

The `weather` replay samples three million draws per timer and state from
seed 42. Each step resets one timer to zero and keeps the other running.
The minimum and maximum in `fire.txt` include both endpoints. Run
`tools/replays.sh record <directory> weather` and then
`tools/replays.sh run <directory> weather`.

Use a separate fresh directory for storm plots.

```sh
work=$(mktemp -d)
tools/fire-probe/run.sh "$work" storm
GLOWBERRY_STORM_TRACE="$work/fire.txt" cargo test -p glowberry-server --lib matches_vanilla_storm_trace
```

The probe samples the same nine columns with no targets, with two cows,
with competing rods, with a roof over one rod and with a torch over the
other. It resets the selection seed for each column. Separate columns
check a cow three blocks east and a spectator three blocks south.
A bolt summoned beside a rod keeps the command coordinates in vanilla.
Summoned bolts ignore `{visual:1b}`. The probe sets the cosmetic flag
directly for the harmless flashes that accompany skeleton traps.

The replay checks the ordered block changes and scheduled ticks for a
rod and two lamps, the first two ticks of damage and conversions, both
lightning criteria and a player approaching a skeleton trap. It records
which horses and riders get temporary protection and which items are
enchanted. For both the bow and the iron helmet, the replay compares
each enchantment and level from the equipment provider across 32 seeds
and three regional difficulties.

The weather plot compares the event type, tick and exact float bits of
each weather packet across rain starting, two trips out of the overworld
and rain ending.

Surface plots vary the biome, weather and snow limit. They include
plants, a glass roof, a light source, flowing water and an inland source
surrounded by water. A final pair of random ticks melts lit ice and snow.

The chunk sampler and trap rolls use different random streams in the two
servers. Compare counts within five standard deviations of the difference
between independent samples. Each speed gets 2,048 chunk ticks with fresh
ground. The thunder plot runs 120 million chunk trials on Hard and counts
both strikes and trap horses. The other comparisons use exact results.

The storm recording also includes four copper strikes. The plots put bare
blocks, waxed blocks, cut copper and chests beside the contact point and
compare the sequence of changes on the first flash. Three strikes hit an
oxidised rod, including one cosmetic bolt.
