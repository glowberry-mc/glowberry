# Mob population probe

This probe runs Mojang's 26.4 population as a black box. It prints the
entities held by each protochunk at the spawn stage, before the chunk or
its animals can tick. The game-test server never opens a network listener.
The normal world uses vanilla's generator with structures disabled.

Run `cargo xtask datagen` first. Use a fresh directory under `/tmp` for each
run. The dump is `mobs.txt` inside that directory.

`placement-clicks` tries every shelf against four walls at eight yaw
angles. It also places a light in water, reads a fresh vault and listens
to a powder snow bucket from a second player. Replay with
`GLOWBERRY_PLACEMENT_CLICKS` pointing at `mobs.txt`.

`egg-use` records the remaining count from two eggs of every kind on
Peaceful and Normal, in order on stone, water, a matching adult and in
a dispenser. On Normal it also uses 1,024 eggs each for zombie horses,
husks, drowned, spiders and striders on stone, first plain and then with
`chicken/variant=cold`. It counts how often an egg
brings another mob along before either gets a turn, leaving out chickens
from the separate baby jockey roll. Finally it feeds two
wild wolves and checks the pack after 150 ticks. Replay with
`GLOWBERRY_EGG_USE` pointing at `mobs.txt`.

`frostbite` measures melee and Freezing, ice ball flight and impact,
weapon preference, drops, conversion in water and powder snow, and path
types around the ice blocks. `winter-review` checks ice ball gravity
across a save, the freeze damage rule and player metadata, frostbite
targeting and equipment, and contact with brittle ice and icicles.
`winter-data` prints the biome packs, farm animal variants and changed
trade definitions. Set `GLOWBERRY_SERVER_JAR` to use a specific bundled server jar.

```sh
tools/mob-probe/run.sh "$(mktemp -d)" normal 42 -7 -7 7 7 -36 4 -28 12
tools/mob-probe/run.sh "$(mktemp -d)" survey 42 440
tools/mob-probe/run.sh "$(mktemp -d)" winter-review
tools/mob-probe/run.sh "$(mktemp -d)" flat plains 1 -3 tracelegacy 42
MOB_PROBE_STRIPES=1 tools/mob-probe/run.sh "$(mktemp -d)" flat plains 1 -3 tracelegacy 21 42 52 765
```

`normal` takes a seed and inclusive rectangles in chunk coordinates.
`survey` finds the closest sampled chunk for each top biome in a square.
`flat` calls vanilla's population entry point with a fixed biome and a grass
surface at y=63. With `MOB_PROBE_STRIPES=1`, even x columns have stone.
`MOB_PROBE_GROUND` replaces the grass with a block id. The flat header records
the ground so the replay uses the same block. `tracelegacy` prints
the random calls and terrain queries. `legacy` emits only the chunk headers
and entities. The `xoro` and `tracexoro` modes were used to distinguish the
legacy stream from the stream used for features.

Set `MOB_PROBE_TERRAIN=1` with `normal` to save the vanilla protochunks
alongside the dump. Replaying that dump uses vanilla terrain, which lets
the comparison isolate population from differences in generated blocks.
Without snapshots the test asks Glowberry to generate the requested chunks.

Each entity row includes its exact position, rotation, variants, age and
wool colour, followed by its complete SNBT. Set `GLOWBERRY_MOB_TRACE` to one
or more normal or legacy flat dumps separated by colons to replay them in Rust.
The test compares type, position, rotation and biome appearance. The other
fields are available in the dump for repeat runs and distribution checks.

In the seed 42 snapshot comparison over chunks `-5,-5` through `5,5`,
Glowberry matched all 13 vanilla animals and placed eight extra animals in
three dark forest chunks. The same three differences reproduced on
`16433cc` before natural spawning. All four striped flat fixtures matched.

```sh
GLOWBERRY_MOB_TRACE=/tmp/example/mobs.txt cargo test --release -p glowberry-server population_matches_vanilla_probe -- --nocapture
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

## Zombie sieges

Run `tools/replays.sh record "$ref" siege` and `tools/replays.sh run "$ref" siege`.
The probe calls the vanilla spawner directly for seeded nights. The `rate`
rows count immediate placements. The `nights` row also counts delayed starts.
The `wave` plots reset the level random before each tick to isolate placement
from equipment rolls. The replay checks the steady wave against
`GLOWBERRY_SIEGE_TRACE`. The `whole` rows use level ticks with 80 husks to
fill the normal monster cap and test the game rules.

Record and run `siege-edges` the same way. The replay checks the first
eligible player, a failed search followed by a move, non-solid surfaces,
block light 1 and entry five ticks after midnight. The `level` rows tick
the overworld with a player in the Nether or nobody online. The replay
uses the `return` rows, which seed the custom spawners directly so other
level work cannot shift the roll. An empty server must still be ticking.

Run `tools/mob-probe/run.sh "$ref/village" siege natural` in a fresh
directory to sample the nearest generated village. Villagers have 400
ticks to settle. The probe saves the world and runs 4,096 seeded nights
at the recorded position. Each night advances the clock and siege for
100 ticks, removing new zombies after counting them. Compare each
`night` row against a copy of that save. A missing seed means no zombies.
Villager claims can differ between fresh runs.

For packet and save checks, use a fresh directory outside the checkout.
The reload run starts a new server on a copy of the saved chunks at the
same time of night. Read each directory's `mobs.txt`. View counts are
cumulative zombie additions, removals and boss bar packets. Both servers
spend attempts on unloaded chunks without loading or generating them.
Glowberry retains cross-chunk claims on unload. A local bed can stop
counting towards a neighbouring section until its villager loads again.

```sh
SIEGE_LIFE=save tools/mob-probe/run.sh "$ref/save" siege
cp -a "$ref/save" "$ref/reload"
SIEGE_LIFE=reload tools/mob-probe/run.sh "$ref/reload" siege
SIEGE_LIFE=unload tools/mob-probe/run.sh "$ref/unload" siege
```

## Natural spawning

The `natural` mode runs vanilla's normal server tick in a Classic Flat plains
world with the spawn point moved away, structures disabled and no network
listener. In-process creative players stay in place. The arguments after
`natural` are player count, spacing in blocks, tick count, simulation distance
and scenario. The dump records cap counts, eligible chunks, positions of new
entities and the profiler phases on the first observed tick.

```sh
tools/mob-probe/run.sh "$(mktemp -d)" natural 1 0 830 10 night
tools/mob-probe/run.sh "$(mktemp -d)" natural 1 0 830 10 day
tools/mob-probe/run.sh "$(mktemp -d)" natural 2 80 80 10 night
tools/mob-probe/run.sh "$(mktemp -d)" natural 2 320 80 10 night
tools/mob-probe/run.sh "$(mktemp -d)" natural 1 0 1 10 placement
tools/mob-probe/run.sh "$(mktemp -d)" natural 1 0 1 10 despawn
```

The other scenarios are `peaceful`, `no-monsters`, `disabled` and
`spectator`. `placement` calls vanilla's placement and counting entry
points with fixed positions and records random draws. `despawn` holds
each supported mob at set distances and samples zombie despawning over time.
`powder` checks stray placement using actual skylight after block changes.

Use `sample-night` or `sample-day` to clear the population after each
sample. The day sample advances game time to the next 400-tick boundary
before each pass. `MOB_PROBE_BIOME=minecraft:snowy_plains` sets the
biome for a stray sample without changing the grass surface. The Rust
sample uses the same flat terrain and prints the population before its
first entity tick. Set `MOB_PROBE_DAY=1` for the day sample, or pass the
same `MOB_PROBE_BIOME` for the snow sample. Use `MOB_PROBE_TICKS` to change
the Rust sample length from 120 passes.

```sh
tools/mob-probe/run.sh "$(mktemp -d)" natural 1 0 120 10 sample-night
tools/mob-probe/run.sh "$(mktemp -d)" natural 1 0 120 10 sample-day
MOB_PROBE_BIOME=minecraft:snowy_plains tools/mob-probe/run.sh "$(mktemp -d)" natural 1 0 120 10 sample-night
cargo test -p glowberry-server --lib natural_distribution_sample -- --ignored --nocapture
```

### Observations from 26.3

- The spawn phase follows scheduled block and fluid ticks and precedes
  random block ticks and entity despawning. New mobs can take their first
  entity tick in the same pass. The flat-world creature spawns clustered
  on game tick 400 at noon and at midnight. Changing the day clock did
  not change the 400-tick schedule.
- The cap area was 289 chunks for a single anchor, 374 with two anchors
  80 blocks apart and 578 with two 320 blocks apart. The single anchor
  had 193 eligible chunks at simulation distance 10, with their centres
  strictly inside the 128-block horizontal radius. A lone spectator
  still yielded 289 in vanilla's cap counter but produced no eligible
  chunks. Glowberry also includes chunk-loading spectators in the global
  cap area. They supply neither local cap slots nor spawn attempts.
- The per-category limits at 289 chunks were 70 monsters, 10 creatures,
  15 ambient, 5 axolotls, 5 underground water creatures, 5 water creatures
  and 20 water ambient. Each is scaled by cap area and rounded down.
  The local check also needs a nearby anchor with room for that category.
  A last pack can go over the limit. The captured flat night reached
  73 monsters, including eight zombies, on its first observed tick.
  One creature pass produced 13 animals. Named zombies created by
  setting only `CustomName` counted. Explicitly persistent, leashed and
  mounted zombies were excluded. A spawn that crossed a chunk boundary
  used the destination chunk for its next local cap count.
- Vanilla draws a column and Y up to the world surface, then starts up
  to three groups from that point. Each group walks at fixed Y in steps
  given by the difference of two draws below six per axis. Its first
  eligible position supplies the weighted list. A group can span chunks.
  Seed 385 in chunk (4, 0) selected a zombie at block (78, -60, 13).
  The scripted zombie checks failed at 24 blocks from an anchor, passed
  at 24.5 and 128, and failed at 128.5. The world spawn also excluded
  nearby positions. Ground at Y 319 allowed a mob to spawn at Y 320.
  Stone at the initial position prevented the walk. Glass and powder snow
  allowed it. Creatures could spawn farther than 128 in a group that
  started in an eligible chunk.
- Grass and stone supported ground placement. Glass, bedrock, leaves
  and a bottom stone slab were rejected. Farm animals additionally needed
  the grass tag. Across 285,784 state and species pairs, the only
  difference from zombie ground and space rules was strays in powder snow.
  Strays require open sky at their feet or at the top of the powder snow.
  In the settled skylight probe, a powder snow block overhead reduced
  sky light to 14 and stopped all 1,000 attempts, as did a stone roof.
  Under open sky the same tile passed 268 of 1,000 attempts.
  A clear night had sky light 15 and local brightness 4. Vanilla accepted
  268 of 1,000 attempts on that tile and zero at clear noon. In thunder,
  the same tile passed 207 of 1,000 at noon and at midnight. The
  dimension data sets the block-light limit to zero and the local-light
  draw to uniform 0 through 7. Only soul sand valley and warped forest
  list spawn costs. The vanilla overworld biomes have none.
- At 129 blocks all four non-persistent monsters were removed immediately.
  All four farm animals stayed. A zombie between 33 and 128 blocks could
  disappear after becoming idle. At 31 or 32 blocks it stayed through
  6,000 checks. Explicit persistence prevented distance removal. Setting
  only a custom name at runtime left the persistence flag unset. Bright
  daylight added two idle counts per tick, including for mobs with `NoAI`.
- A trial chamber suppressed monster spawns inside its piece. A swamp hut
  used the witch list inside its piece. Both returned to the biome list
  three blocks out in the test fixture. An outpost used its pillager list
  in the piece and at the same outside point, inside the padded bounds.
  Glowberry reads these boxes from loaded structure starts and uses the
  biome list when a referenced start is unavailable.

### Flat-world samples

Each row compares 120 passes with an empty population. The count considers
only the simulated farm animals at noon, or the four simulated monsters at
midnight. The values after `±` give the margin of error for an approximate
95% confidence interval around each mean.
The distances are medians in blocks.

| Fixture | Vanilla spawns per pass | Glowberry spawns per pass | Vanilla distance | Glowberry distance |
| --- | ---: | ---: | ---: | ---: |
| Plains, noon | 10.64 ± 0.45 | 11.99 ± 0.03 | 88.67 | 92.73 |
| Plains, midnight | 51.82 ± 1.11 | 60.71 ± 1.71 | 88.89 | 88.90 |
| Snowy plains, midnight | 51.13 ± 1.03 | 61.07 ± 1.67 | 89.51 | 89.47 |

Of supported night spawns in plains, creepers, skeletons and zombies made
up 34.5%, 34.6% and 30.9% in vanilla and 35.2%, 33.8% and 31.1% in
Glowberry. Strays made up 26.9% and 26.7% of the respective snowy samples.
All 2,974 Glowberry skeletons and 1,959 strays in the two night samples held
bows. On both servers, sampled monster spawns were within 24.01 to 127.99
blocks. The vanilla trace is taken after the first entity tick, which can
move a jockey's passengers vertically.

Spiders take a full share of the plains night list. In a later 120 pass
midnight sample, vanilla placed 70.6 mobs per pass and Glowberry 69.5 once
spiders spawned too. Spiders, creepers, skeletons and zombies made up 25.8%,
25.6%, 25.1% and 23.5% of those four in vanilla, and 24.9%, 26.6%, 25.6% and
22.9% in Glowberry. Vanilla placed 150 endermen in those passes; a Glowberry
sample with endermen placed 144, among 69.6 mobs a pass.

On flat plains at noon with seed 42, vanilla spawned 2,321 slimes in
2,400 passes and Glowberry spawned 2,264. Both samples cleared the mobs
between passes. Use `natural 1 0 2400 10 sample-day` for vanilla and
`MOB_PROBE_DAY=1 MOB_PROBE_TICKS=2400` for the Rust sample. The
[slime placement replay](../spawn-probe/README.md) checks the exact
counts for fixed random draws.

### Spawn rules

`tools/mob-probe/run.sh "$(mktemp -d)" rules` asks vanilla's placement check
about the fortress mobs, piglins, hoglins, spiders, cave spiders, endermen
and dungeon spawner mobs. Add `nether` after `rules` to ask the same
questions in the Nether. A line
is a spawn reason (natural or spawner), the mob, the difficulty, the block
below, the block light, and how many of 400 draws passed. Sky light is zero
there. Glowberry's spawner and Nether passes follow it:

- Spiders, cave spiders and endermen get exactly the zombie's answers, in
  both dimensions and for both spawn reasons.
- Zombies and skeletons need darkness, as in the natural pass: the light
  drawn against the dimension's `monster_spawn_light_level`, with the block
  light also at or under `monster_spawn_block_light_limit`. A spawner asks
  the same and skips the ground check.
- Blazes and magma cubes ignore light. Wither skeletons use the dimension's
  monster light rule, like regular skeletons.
- Piglins, zombified piglins and hoglins ignore light and reject nether wart
  blocks for both spawn reasons. Zombified piglins also pass the ground check
  on magma blocks. Only the piglin's placement rule accepts peaceful.
- The Nether's limits (block light 15, light 7) and the Overworld's (0, and
  0 to 7) come from `dimension_type`.

The Nether probe also initialises 500 packs of four of each piglin and hoglin
type. Piglin and hoglin packs include both adults and babies. Zombified
piglin packs share one baby roll. It records the equipment they spawn with.

### Unsupported overworld entries

Glowberry keeps the biome weights, draws the group count and consumes the
walk draws for unregistered entries in the categories it attempts. It
skips their placement and initialisation draws. Saved dormant mobs can
occupy cap slots. When missing species leave slots open, supported species
can occupy them on later attempts. World RNG streams are independent, so
exact locations are compared only with a scripted placement stream.
Regional equipment rolls, chicken jockeys and collisions with dormant
mobs remain outside this cycle.

- Unsupported monsters include bogged, drowned, husk, parched,
  witch and zombie villager.
- Bats have no registered natural spawner. The four water categories have
  a [separate recording](../spawn-probe/README.md#aquatic-mobs).

## Peaceful recovery

```sh
probe="$(mktemp -d)"
tools/mob-probe/run.sh "$probe" peaceful
GLOWBERRY_PEACEFUL_TRACE="$probe/mobs.txt" cargo test -p glowberry-server --lib peaceful_matches_vanilla_trace
```

Each case starts with health, food and saturation. Each tick records the
player's age, `natural_health_regeneration`, hunger timer, exhaustion and
saturation, followed by the health, food and saturation in any health packet.

On 26.4 the rule enables one food point every 10 player ticks and one point
each of health and saturation every 20. Turning the rule off skips a refill
without shifting the next one. Hunger healing sees the new values on the
same tick. It can add to the Peaceful heal, but spends no exhaustion if
that heal already filled the health bar.

## Suffocation

Run the vanilla entity and player ticks with the subject held in place. The
fixtures cover ordinary stone, glass, leaves, individual and double slab
states, farmland collision bounds, horizontal and vertical eye-box boundaries,
and survival, creative and spectator modes. The falling sand and gravel fixtures record the landing tick and
any damage on that tick. The probe disables natural healing.

```sh
probe="$(mktemp -d)"
tools/mob-probe/run.sh "$probe" suffocation
GLOWBERRY_SUFFOCATION_TRACE="$probe/mobs.txt" cargo test -p glowberry-server --lib suffocation_matches_vanilla_trace
```

Vanilla takes 1 HP on the first trapped tick and every 10 ticks thereafter.
With just a head-height block and enough room at its feet, a player takes
the first hit and then crawls under the block.

## Skeleton conversion

```sh
ref=$(mktemp -d)
tools/mob-probe/run.sh "$ref" stray-conversion
GLOWBERRY_STRAY_TRACE="$ref/mobs.txt" cargo test -p glowberry-server --lib stray_conversion_matches_vanilla
```

A stationary skeleton in powder snow starts shaking on tick 142 and becomes
a stray on tick 443. The replay checks both saved timers every tick, the
replacement's sword and persistence, and the level event heard nearby.
Separate plots interrupt exposure for one tick, leave during the countdown,
reload in either phase, disable AI or equip leather boots or a leather helmet.
A reload loses the previous tick's snow contact and restarts exposure.

## Nether mobs

Run `tools/mob-probe/run.sh /tmp/nether-mob-probe nether-mobs`. The probe hits a
zombified piglin near four others and records which ones acquire the attacker
as their target and how much anger time remains. It also checks Overworld conversion on ticks 300 and 301,
and exports five entities as `nether-mobs.nbt`. Set `GLOWBERRY_NETHER_MOB_PROBE`
to that directory when running `nether_mob_nbt_matches_vanilla_probe`.


## Piglins in company

`piglins.txt` puts piglins, brutes, zombified piglins, hoglins and zoglins
together and records each one's target, activity and movement every tick.
The cases hit one of them, raid chests and gold, wear gold, drop gold, start a
hunt, end one with a dance, outnumber the piglins, scare them with soul fire,
turn `universal_anger` on and kill the player they are angry with. The mobs in
the still plots have no speed, so every distance stays as placed.

```sh
tools/mob-probe/run.sh "$ref" piglins
GLOWBERRY_PIGLIN_TRACE="$ref/piglins.txt" cargo test -p glowberry-server --lib piglins_match_vanilla
```

A cry carries as far as the caller can follow a foe, through walls. That is 16
blocks for a piglin and 12 for a brute unless `follow_range` says otherwise.
Whoever hears it only joins in if the foe is within its own follow range, and
otherwise keeps no grudge. A piglin drops a foe that gets further away than that
at once, where a hoglin holds on. A hunt, a retreat and the count of the herd do
need sight. In `call_piglin` the five others take up the fight on tick 45,
the tick of the hit. In `mixed_hunt` a piglin with `CannotHunt` sits out.
The `hunt_still` plot puts a piglin exactly 16 blocks from the hoglin.
With a brute present, vanilla piglins beyond 12 blocks can repeatedly lose
and reacquire that same hoglin. Glowberry keeps the target through 16
blocks, so the replays miss this difference. At 15 blocks the interruptions
repeat every 20 ticks with different offsets each run. They still occur with
the brute 31 blocks from the hoglin, but stop if it has no AI or its follow
range is raised to 16. The timing of each interruption is unresolved.
The `hunt_still_brute` plot puts the last hunter at 12 blocks and `hunt_killed`
at 10, leaving room for knockback. Both include a piglin out of range.
The wither in `fear_wither` has its AI disabled because even at zero
movement speed it flies out of range.
The `enemy` plots put the nearest prey behind a wall or beside a player.
Zoglins check sight in distance order, passing over creepers and other
zoglins. The `stand` plots put a pig behind a nearer armour stand. Plain
and small stands hold the zoglin's attention even through repeated hits
that do no damage. Marker, invisible and invulnerable stands leave it free
to pick the pig. After the stand goes, the pig becomes the target by the
next look. The recorded memory can briefly return to a discarded stand.

With `universal_anger` a hit piglin goes for any player it can see, gold or
not, for 600 ticks, and turning the rule off doesn't end it. A player's death
ends every grudge against them at once unless `forgive_dead_players` is off.
A piglin with gold to admire starts no fight until it has finished, but still
notices what it is afraid of. Gold takes its mind off fleeing until the next
tick. After 203 ticks in sight of gold it can't reach, it leaves any beyond its
grasp alone for 201.

The game time of a kill alone decides whether they dance, so the `hunt_dance`
plots each start at a set time. How long a fright or a feast lasts is checked where nobody walks. A
stroll can take one out of reach before it first looks, so the replay plays a
plot up to three times before it calls it wrong. The replay checks each
return to a mood in order. Clearing a target and picking it again one tick
later counts as a single fight. A fight after a fright is timed from its end.

The plots with `sample` in their names give each set of piglins 64 goes at
spotting gold. The replay compares the mean start and duration on the first
attempt at each. The voice samples put the piglin back beside the drop after
warmup so a stroll cannot turn them into a test of navigation.
Gold picked up at their feet holds their attention for 120
ticks. Distant gold can take another look to spot and time to reach.

## Ghasts

`tools/spawn-probe/run.sh placements minecraft:ghast` reports a 4 by 4
body and ground placement. The `rules nether` fixture accepted 17 of 400
seeded draws in Normal at every tested light level on stone, netherrack,
nether wart blocks and magma blocks, and zero on glass, bedrock or in
Peaceful.

`tools/mob-probe/run.sh <directory> ghast` records a player's return of
a ghast's fireball. The shot reversed at 1 block per tick, hit in five ticks
at x=10.35 and reduced the ghast from 10 health to zero.
Set `GLOWBERRY_GHAST_PROBE` to the same directory when
running `ghast_nbt_matches_vanilla_probe` to compare the saved ghast and
large fireball.


## Striders

`tools/mob-probe/run.sh <directory> strider` records natural placement in
about fifty columns (placement type, natural and spawner rules each) and
measures a standing strider's height and speed on stone and lava. The spawn
point must contain lava, including flowing lava. Going up from the block over
it, past any lava however tall, the next block must be air (cave and void
air too); the top of the world counts as air. The standing surface is half
a block above the base of the exposed lava. Dry speed is 0.11550 against
0.17500 on lava. Set `GLOWBERRY_STRIDER_PROBE` to the probe directory for
`strider_nbt_matches_vanilla_probe`, covering a saddled adult and a baby.


## Bounces

```sh
work="$(mktemp -d)"
tools/mob-probe/run.sh "$work" bounce
GLOWBERRY_BOUNCE_TRACE="$work/mobs.txt" cargo test -p glowberry-server --lib bounces_match_vanilla
```

A pig, a pig carrying a player, a chicken and a slime fall from y 101,
104 and 110 onto a slime block or a white bed at y 99. Three more pig
drops cover a slime block under white carpet or two snow layers and a
ten-block fall onto bare slime with Slow Falling. Removing movement
goals keeps voluntary jumps out of the recording. Each tick records height,
vertical speed and ground contact, plus the rider's height and vertical
speed, until five consecutive grounded ticks. The [player packet probe](../velocity-probe/README.md#player-movement-and-gliding)
covers standing and sneaking players landing on both surfaces.

## Riding and leads

Run `tools/replays.sh record "$work" boarding boarding-edges carts` and then
`tools/replays.sh run "$work" boarding boarding-edges carts` with a fresh directory.
The boarding script records Alice getting on and off, Bob watching and
Charlie taking the front seat for the second camel seat plots. Tick zero
is the direct response. Later ticks include tracking. Compare the seat
lists, position corrections and removals in order for each client.
On ticks with a seat change the replay also checks movement packet kinds
and order. Travel probes check the movement values. The boarding-edges
plots check seat lists on quick taps, frozen ticks, pickups, disconnects
and changes of visibility. A newly visible passenger gets a list with
its spawn as well as the tracked change.
Changing the entity IDs can reverse the order of two vehicles' tracking
updates during a transfer. The cart travel probe sees only tracking,
including the order of seat, motion and position packets.

Use a fresh directory outside the repository. From the repository root run

```sh
tools/mob-probe/run.sh <directory> riding
GLOWBERRY_RIDING_TRACE=<directory> cargo test -p glowberry-server --lib riding_matches_vanilla
```

To check steering through a relog, run
`tools/run-java.sh tools/spawn-probe/TrialProbe.java <directory> "$PWD/tools/mob-probe/steering.txt"`.
The pig keeps its elapsed and total boost ticks, and another use of the
stick cannot start a new boost while that one runs. For a four-tick
boost the fifth tick is still active. The sixth leaves the elapsed time
at six and clears the duration. A saved strider uses the same fields.
The Rust test `steering_continues_across_a_restart_and_ends_after_the_extra_tick`
checks both animals through a world restart.

The probe tries a saddle and an empty hand before forcing a seat for the
offset measurement. The bee takes a lead with an elastic distance of six
blocks and a snap distance of twelve. The [bee probe](#bees) also checks
what happens to the lead when the bee enters a hive.

At seven headings the probe blocks each chosen dismount in
turn, recording all eight pig exits and the fallback. A wall three blocks
high forces a horse to try its other side. The probe also tries a step and
a low ceiling. The player normally runs vehicle physics, so the probe
samples the speed the mount supplies each tick. It uses a fixed seed and
tries a second boost while the first is running. The replay uses the
recorded duration and checks 520 ticks each for a pig and a strider.

A connected survival player attaches a lead, lets go, stretches it until it
snaps, ties a herd to a fence, takes a lead back and punches the knot. The
replay compares sound ids, categories, positions, volume, pitch and lead drops.
It checks the tie range from the fence and the pull at increasing distances.
A separate tick records how far the pull moves a cow and how fast it is
travelling afterwards. Full level ticks measure a dropped lead's age and
height after a snap, a kill between ticks and a TNT explosion on either
side of the cow's turn. An experience orb tracks a falling pig's rider
before or after the pig moves. Its velocity shows when the seat moved.
The replay also checks the seat until the dead pig disappears. The last
field of each `corpse` row records a position packet. The player gets one
at the last seat position on the removal tick. Falling pigs have movement
speed zero with gravity still on.

The probe records the health of a pig and its rider after a ten block fall.
The replay sends the displacement in five movement reports. The ride bot
also sends vehicle packets after driving from input. Separate falls from
four heights onto stone, hay, slime and a bed record health on first
contact for the pig and either a player or a zombie. The probe runs at
night to keep the zombie out of sunlight.

The probe saves the player's `RootVehicle` in `riding.nbt` and checks
whether logout removes the pig. The same file holds a cow carrying a
chicken and a baby zombie, once tied to a fence across a chunk boundary
and once held by a player.

For each jockey, the probe counts creatures and monsters, checks the rider
for despawn, checks the mount, counts monsters again and rechecks the rider.
A chicken or spider counts while its passenger is seated. The rider counts
once the mount goes. At 64 blocks the probe repeats up to 16,384 despawn
checks on idle mobs. The replay compares which mobs despawn and whether
the rider survives until the mount goes. The random streams differ, so
the comparison ignores the exact roll. A strider keeps its seat occupied
even with the player far away. See the [spawn probe](../spawn-probe/README.md#jockeys) for
jockey frequencies.

## Path recomputation

`tools/mob-probe/run.sh <directory> path` sends a pig across a stone platform
with its goals cleared and its facing and random seed reset after the warmup.
It then edits blocks on, beside
and far from its route: walls placed early and late, a removed floor, doors
closed and opened, a shortcut opened in a wall, cosmetic edits with the same
collision shape and surface class, distant solid edits, and fire, water, lava
and cactus placed on the route. Vanilla only notifies navigating mobs when a
block's collision shape changes and the block sits within the remaining node
count of the midpoint between the mob and the path's end, subject to a 20-tick
level-time recomputation cooldown. Without a synchronous block-change hook,
Glowberry replays each change ring entry's timestamp on the mob's tick: when
more than one relevant edit lands in the same tick, it replans against the
settled state and queues the delayed replan for once the 20-tick cooldown has
elapsed, matching vanilla's replan sequence. Set `GLOWBERRY_PATH_TRACE` to the
resulting `mobs.txt` when running `path_recompute_matches_vanilla_probe`.

The pig stops at X 8.46 before the missing floor and X 13.30 past the water.
In lava, the `burn` rows record its X position and health after each hit.
It has 6, 2 and 0 health on ticks 54, 64 and 74 and comes to rest at X 10.02.

A pig dropped from Y 85 with vertical velocity -6 and fall distance 6 onto
a level 7 lava layer at Y 80 took two hits on landing and had 2 health left.
Glowberry can report only one hit per movement step, so only the fall counts
when a mob lands and enters lava on the same step.

An open door still blocks the pig, which gives up 101 ticks after it set off for
the node behind it. Pigs at 0.6 to 1.5 times the usual speed gave up after as
long, but one crawling at an eighth of it kept going.

## Village claims, work and trades

Record each mode in a fresh directory outside the checkout. The worlds use
26.4 and seed 42 except for `trade-repeat`. Reusing a world advances the saved random sequences.

```sh
for mode in village village-work villager-restock trade-progress trades trade-normal trade-maps trade-repeat trade-rebalance
do
    tools/mob-probe/run.sh "$out/$mode" "$mode"
done
GLOWBERRY_VILLAGE_WORK="$out/village-work/mobs.txt" \
GLOWBERRY_VILLAGE_TRACE="$out/village" \
GLOWBERRY_RESTOCK_TRACE="$out/villager-restock/mobs.txt" \
GLOWBERRY_TRADE_PROGRESS="$out/trade-progress" \
GLOWBERRY_TRADE_REBALANCE="$out/trade-rebalance" \
GLOWBERRY_TRADE_TRACE="$out/trades" \
GLOWBERRY_TRADE_MAPS="$out/trade-normal" \
GLOWBERRY_TRADE_FLAT="$out/trade-maps" \
GLOWBERRY_TRADE_REPEAT="$out/trade-repeat" \
cargo test -p glowberry-server --lib villager
```

Set `out` to an absolute path first. Keep the reports and worlds out of Git.

* `village` ticks two villagers beside a bed, bell and composter. It moves
  the owner across the chunk boundary, hides its entity section and saves.
  In each `claims` row the three booleans report the job, home and meeting
  memories. The three counts report POIs with room left at those positions.
  Vanilla saves the memories in the entity region and the free tickets in
  the POI region. Neither the bed nor the composter had space after 48,000
  ticks of competition. A bell starts with 32 tickets. Replacing the
  composter freed the job. The replay checks settled claims, then loads the
  owner and follows it through sleep and waking.
* `village-work` holds farmers near a mature wheat crop and a composter with
  10, 11, 30 or 64 seeds and 15 wheat. Watch the crop turn to air and then
  age zero on the following tick. The first work visit makes three loaves,
  the second two. The farmer reserves ten seeds of each type for planting.
  A meeting passes a minor negative rumour of 60 on at 40. The last rows
  give positions every ten ticks with a zombie four, eight or nine blocks
  away. Work starts, individual compost rolls and flight paths vary with
  the mob's random stream. The replay compares the cumulative distribution
  of composter levels over 256 vanilla visits with 1,024 Glowberry visits.
  Each starts with an empty composter and 30 wheat seeds. Allow a gap of
  15 percentage points at each level.
* `trade-progress` opens a seed 42 farmer's menu with eight XP, 60 minor
  negative gossip and Hero of the Village I. The beetroot price goes from
  15 to 14. The trade immediately gives two villager XP and two new offers.
  The replay compares the saved offers, including use counts and discounts.
* `trades` draws eight consecutive villagers at each of 65 profession levels
  with structures disabled. Each draw writes the complete `Offers` compound
  to an NBT file. The replay checks all 520 compounds and the next long
  from every named sequence. Failed map searches leave room for another
  offer. `trade-normal` makes two desert cartographers per level in a normal
  world. `trade-maps` repeats the draws on classic flat. The replay checks
  all eight normal destinations and the two flat plains villages at
  (144, 176) and (-464, -336). Each `marker` row gives a map id, scale,
  decoration type, pixel offsets and rotation. The replay checks the
  destination markers and skips the changing player arrows. The village
  starts in the saved flat world each have `references` set to one.
* `trade-repeat` makes five level two savanna cartographers at the same
  position in a normal world with seed 3667843499152960800. Their desert
  village maps point to chunks (288, -147), (-264, 343) and (293, 545).
  The third is in grid cell 1,042 of the search.
* `trade-rebalance` repeats the 520 draws with the optional pack, then
  covers the other six villager types at each armourer and librarian level
  and eight wandering traders. The replay checks the 1,008 saved offers
  compounds and the next draw from each villager sequence.

To time repeat searches, run
`cargo test --release -p glowberry-server --lib exploration_search_cost -- --ignored --nocapture`.
Set `GLOWBERRY_MAP_SEEDS` to comma-separated seeds (default 42). Each seed
gets a fresh normal world. The test requests 40 different destinations
per map type from chunk (0, 0), restarting at the centre each time. It
prints microseconds per search, including region IO, with the game loop
polling every 100 microseconds instead of waiting for the next tick.

## Villager restocking

Run `tools/mob-probe/run.sh <directory> villager-restock`. Each `restock` row
contains the scenario, game tick, whether a direct check refilled stock,
`RestocksToday`, `LastRestock` and a `uses,demand,specialPrice` triple per offer.
`clock` records a change to the absolute day time. `sellout` marks an offer
used up before that tick's check.

- `limits` drives game time and day time independently. A second restock
  first succeeds 2,401 ticks after the first. There are two per window, and
  the window resets when `LastRestock` is 12,001 game ticks old or the day
  advances from a previously observed positive day. `clock_changes` checks a
  backwards clock change and the following advance.
- `completed_0` through `completed_2` measure a reset after zero, one or two
  completed restocks. For each missed restock, the villager clears uses and
  subtracts the offer's maximum uses from demand. A real restock adjusts demand
  by the number of uses minus the number left, then clears uses. Both paths
  preserve each offer's special price.
- `work`, `night`, `unclaimed` and `distant` tick the villager's normal AI
  while keeping it in place. Only `work` refills stock. Its exact tick varies
  with the villager's random work start, and appears in the saved fields.
- `early_work` sets the day clock to work time at game tick 100. A farmer
  beside its composter can first refill stock at game tick 300.
- `open_refill` and `open_missed` keep the same player's menu open as the
  farmer works. Each `menu` row reports the first trade's uses, demand and
  adjusted price in the opening packet and the update. The refill keeps
  the player's Hero of the Village discount. The missed-session reset
  clears the expired discount and refreshes the menu with zero restocks.
- `missing_recent` and `missing_missed` load farmers without `Offers`.
  Both generate trades at the restock check. Two missed sessions subtract
  twice each generated offer's capacity from its demand.
- `saved_offers` loads an explicit `maxUses:4` and refills the same offer.
  `max_last` and `min_count` load extreme `LastRestock` and
  `RestocksToday` values. Both refill once and raise the four-use offer's
  demand from 10 to 14 at tick 13,000.

## Thrown items

Launch each projectile at a blaze and a pig by hand and from a dispenser.
The trace records the collision tick and position, health, knockback, the
thrower's position and both bottle events. Snowballs and wind charges also
hit a blaze wearing a diamond chestplate, first plain, then with Projectile
Protection IV, then plain again with the thrower switching to a Breach IV
mace before impact. Run from the repository root.

```sh
work="$(mktemp -d)"
tools/mob-probe/run.sh "$work" impacts
GLOWBERRY_THROW_TRACE="$work" cargo test -p glowberry-server --lib impacts_match_vanilla
```

The [spawn probe](../spawn-probe/README.md#pearls-and-special-spawns) uses
the same fixture to count chicks, endermites and experience.

## Effect updates, punches and item data

The `status` replay runs three scripts with two players. It checks effect
packets as doses tick down on one player and a nearby pig, compares attack
sounds without their random seed and checks the contents of a chest and
dropped items created with short names in commands.

## Potions

```sh
work="$(mktemp -d)"
tools/mob-probe/run.sh "$work" potions
GLOWBERRY_POTION_TRACE="$work/mobs.txt" cargo test -p glowberry-server --lib potions_match_vanilla
```

The probe tries every ingredient accepted by the stand menu with every
base potion in all three kinds of bottle. The replay compares the resulting
292 recipes, shift-click destinations and the output components of pack
recipes using lists and tags. It checks each potion's colour, effects and
scaled durations, including the colour sent for tipped arrows and the tick
when a grounded arrow loses its effects.

Water splashes cover burning pigs and blazes either side of the four-block
limit. Adding Speed to the water checks duration rounding at the same
positions. The probe also hits pigs with tipped arrows at three duration
scales and splashes a blend of swiftness, poison and instant damage at eight
distances. Keep `clouds.nbt` beside `mobs.txt` for the replay. It contains
empty, timed and custom-particle clouds saved by vanilla.

For a lingering potion it records the owner, radius, waiting state and every
dose until the cloud disappears. Clearing the pig's effects after each tick
makes the reapplication delay visible. A final run ignites a poisoned
creeper and measures its cloud and the dose received by a fresh pig.

## Mob weapons

Run `tools/replays.sh record "$ref" weapons` and `tools/replays.sh run "$ref" weapons`
with a directory outside the checkout. The replay reads
`GLOWBERRY_WEAPON_TRACE` from the resulting `weapons/mobs.txt`.

Zombies, foxes, vindicators, piglins and drowned hit a survival player, a
pig, an armour stand and the targets of Smite, Bane and Impaling. The
probe turns the attacker sideways to separate Knockback from the initial
push. It checks Breach against a diamond chestplate, with and without a five
block fall, Density and Wind Burst after the same fall, and fire on a dying pig
hit by a mob or a player. An unarmed ravager shows the knockback a mob has of
its own.
The replay checks Slowness duration against the range for its level.

Skeletons, pillagers and drowned fire at the same targets. Each shot hits
at a fixed speed and angle. The replay uses the skeleton's recorded damage
roll and checks the damage after enchantments, motion, fire, shot count
and piercing level.

## Grudges

Run `tools/replays.sh record "$ref" grudges` and `tools/replays.sh run "$ref" grudges`
with a directory outside the checkout. The replay reads `GLOWBERRY_GRUDGE_TRACE`
from the resulting `grudges/mobs.txt`.

Each row gives who a mob goes for and who its anger is at, before its first turn
after a hit and after each of the next six. `A` and `B` are the players, `z` is
another mob, `U` is anger at nobody in particular and `s` marks a sitting wolf.

* `hive` breaks an occupied nest, smoked or not, with `universal_anger` off and
  on. A bee inside and one outside go for the player at once and bind their
  anger on their next turn.
* `golem` hits an iron golem that is after a zombie. Vanilla also saves the
  zombie as `angry_at`, which Glowberry doesn't and the replay skips.
* `sitting` and `creative` hit one of two sitting pets of another player. The
  one hit stands up either way, and its mate joins in without standing up.
* `double` has two players hit two pack mates before either has its turn.
* `universal` hits one of a pair with `universal_anger` on, 384 times for each
  of wolves, bees and zombified piglins. The replay compares how many mates have
  picked a player by turns 3 and 6, within four standard errors.

The other rows repeat exactly from one recording to the next.

## Mining tools

Run `tools/replays.sh record "$ref" tools` and `tools/replays.sh run "$ref" tools`.
The recording pairs the held stack with mining progress per tick and the
drop check for stone, dirt and iron ore. The replay saves and reloads the
stack, digs the block and checks the drops. A stick takes speed and harvest
permission from different rules. An iron pickaxe replaces its rules or
loses the tool component entirely.

## Burning

Run `tools/replays.sh record "$ref" burning` in a fresh directory, then
`tools/replays.sh run "$ref" burning`. Each row gives the block, treatment
and tick, followed by the fire timer, visible flames and health for Alice
and a pig. The first 80 turns are in contact. Turn 81 replaces the source
and turn 85 removes Alice's resistance. The rain plot sets plains and
checks that rain reaches the player. An active pig repeats the stationary
case. Compare the increments during prolonged fire contact across runs,
as each player draws independently. The replay feeds the previous
recorded timer into each random step to compare both health columns
exactly, including the first turn in water.

The `burn-edges` replay covers fresh bodies, water bottles, spectator
timers, lethal contact with fire and lava, a splash after death and
Fire Aspect on a stand broken by a creative sweep. The bottle lands
three blocks away so it reaches Alice without removing the fire.

## Local rain

Record and replay `local-rain` with `tools/replays.sh`. The plot holds
the weather level steady for each sample, including the rise and fall
through 0.2. It records the biome at the feet and a block higher, fire
on a player, pig and arrow, Riptide use, enderman health, dolphin moisture,
farmland, cauldron contents, the lightning target and rain there, wolf
shade after drying starts and ticks to the first bite with a seeded hook.

The game test world's sea level is -63. Find the first snowy block above
the low taiga sample in that world. At this height the farmland stays dry
but the cauldron below gets water. The vertical biome split puts the
player's feet in desert and eyes in plains. Glass stops rain without
the fishing penalty for losing sight of the sky under leaves.

## Sweep targets

The `sweeps` replay puts a pig, skeleton, spider, cod and Bob in one
swing. Each row gives the weapon, whether Alice took retaliation damage,
then health, fire and velocity for each target in that order. The last
column gives the motion sent to Bob. The 11 tick swing still sweeps.
The 9 tick swing and the critical hit do not.

The `hit-motion` plot records stored motion and packets immediately
before and after each hit and for four more ticks. It supplies still,
running and airborne motion for a sword hit, sweep, mace smash, arrow,
blast and Thorns. Check the immediate packets separately from the stored
motion. Only direct melee hits send the launch and retain the old velocity.

Record and replay `hit-tracking` alongside `hit-motion` with
`tools/replays.sh`. It samples before and after each hit at full precision.
The final column separates motion sent to observers (`peer`), to observers
and the victim (`both`) and in a new pairing (`spawn`). Two identical
packets can reach an observer. A late observer gets the last tracked speed.

The extra plots cover sprint and enchanted attacks, netherite boots, full
resistance, blocking an axe, weaker and stronger hits during immunity and
a full hit after 11 ticks. They also cover a zombie, ravager, trident,
snowball, wind charge, spear jab and charge, and hitting a rider. The
`move` rows feed position packets and client tick ends before a sword hit.
The `drift` rows test small horizontal speeds together and separately.
The paired arrow and sprint attacks run in both orders with and without
an observer. Teleports follow the arrow within the same tick, including
a transfer to the Nether. The blast rows separate blocked or refused
damage from Resistance V and a wall that stops the entire impulse.
The `resistant` pose sets knockback resistance to one.
Thorns damage varies between runs. Its impulse is repeatable.

## Player fields

The `player-fields` replay saves the whole player compound at rest,
gliding, asleep, riding and burning with a portal delay. It checks field
presence and tag types, implicit attribute bases and the values relevant
to the transition. UUIDs and motion vary between sessions.

## Action listeners

The `listeners` replay checks the ordered sounds received by Alice and
Bob for ignition, switches, honey, water and a trident throw. A voice
packet identifies a sound attached to an entity. The `combat` replay
also checks each listener's mace impact event, position and data.

## Player combat

Record combat on 26.4 with two survival players and a pig or zombie in a
loaded chunk. The server runs locally without a network listener. Use a fresh
directory and keep the recording outside the repository.

```sh
arena=$(mktemp -d)
tools/mob-probe/run.sh "$arena" combat
GLOWBERRY_COMBAT_TRACE="$arena/mobs.txt" cargo test -p glowberry-server --lib replay_vanilla_combat
```

Each `setup` line records the weapon and blocking stack as wire bytes in
hexadecimal, along with positions, fall, movement,
charge, riders, shield timing, team and PvP rules. An action row handles
one packet or starts item use. A `tick` row advances both players. This
distinction lets two attacks arrive in the same tick. For a charge the
probe fixes the hit boxes and varies movement independently, in blocks
per second. Its contact clock advances with game time.

The replay compares health, attack strength before and after each row,
fall distance, item wear, immunity, sprinting, shield use and cooldown,
mob velocity and each client's ordered combat packets. The
clients see their own damage, hurt animation, motion, item slots, health
and death, plus the sounds and particles sent to the arena. They do not
subscribe to chunks, so tracker updates for other entities are outside
this comparison. The arrow case applies the impact directly and checks
the impulse against the recorded server velocity. TNT and Wind Burst
compare blast centres, particles, sound and impulses. A `landing` row
checks health after a 12 block drop to the given height. The `custom`
cases put blocking rules on an iron sword to test the angle, partial
damage reduction and the item and duration of a cooldown. Named weapons
are checked on a direct kill and an assisted fall. The two networked bots
exercise tracking in `tools/azbot/run-e2e.sh combat <server> <bot>`.

The patched weapon plots add jabs and charges to sticks and remove each
weapon component from an iron spear. A jab uses the main hand. A charge
uses and wears the raised stack in either hand. The first accepted iron
spear jab after a reset is at tick 14. Its damage uses 14.5 ticks of
charge. A sword at tick 7 passes a minimum of 0.95 and fails at 0.96.
The range plots cover both game modes, the extra three blocks allowed
for ordinary attack packets and the minimum distance for a jab. The
`reach` rows check a zombie holding a spear or a patched stick.
`magicArmour`, `magicKill` and `zombieMagic` check magic damage, armour
wear, motion and the death message. Named magic and cactus hits send
the untranslated item key. Bad respawn point keeps its own linked message.
A sword dealing arrow damage still uses Breach. Magic triggers Thorns
on both targets and a cactus hit bypasses a raised shield.

The offhand charges separate the spear's wear from the main hand's
Breach, Looting and death message. Each `loot` row gives the number of
pigs, survivors and the Looting level inferred from the largest raw
porkchop stack over 48 kills. The upper bounds are 3 without Looting,
13 with the main hand sword and 53 with the offhand spear.

`ride` records a mounted attacker. The pig has a pending
velocity but its seat has not moved, so the charge does no damage.
In `rider` the defender starts on the pig. The first hit at tick 13
deals 12 damage and dismounts the defender. Each row records both
passengers' flags and the motion used for the charge.

Two scenarios still await scoreboards (#90). The replay skips `friends` and
`team`, which switch friendly fire off and on for players on the same team.

## Bees

The bee modes keep a 7x7 area of chunks ticking with grass over dirt.
A worker that flies beyond its plot can still find its way home.

The `bees` mode follows a worker from a nest to a poppy and back. It
records position, flower memory, nectar, crop visits and the hive clocks
each tick. The test compares the exit position and the first stationary
ticks, then synchronises at re-entry to check every occupant tick and
the next delivery. The random flight paths differ. It also checks four
bees competing for three places, sting damage and poison on each
difficulty, entry from different sides at the two-block boundary and
how soon a worker forgets and searches again for a hive above a solid
floor. The probe removes the floor as soon as the bee forgets the hive.
Two consecutive workers cover both goal update ticks. The final field
of each `blocked` line is the low bit of the entity id.
It reports an error if the first worker never delivers nectar. The
`choice` lines record which of three flowers a stationary worker picks
on either side of the central flower's search boundary. The `route`
lines give the worker's pollination clock when it spots a flower
behind glass, or `-1` if it never spots it. The second run opens
a one-block gap.

The `linked` rows record a worker entering alone, leashed to a pig or
fence, riding a pig or carrying one. Each row gives the role, hive
occupancy, whether the worker disappeared, whether it still has a lead,
whether the worker and pig are passengers and the number of leads dropped.
The replay checks the links before the entity sweep and the packets a
nearby player receives when a seat or lead comes free.

To compare random rolls independently of navigation, the probe holds
a worker over fresh wheat for 240 ticks on each of 128 seeds and over
a pitcher crop for 600 ticks on 64 seeds. Five fixed positions check
which workers spot a poppy before they move. The probe also holds a
visitor at the flower on 64 seeds. The test compares the sorted growth
counts and times to gather nectar. The `radius` trials hold a worker
0.999 and 1 block from the hover point. Only the first gathers nectar.
Another 128 trials measure how long a bee lives after stinging.
Run with the spawn probe to include
rain, darkness, blocked entrances, smoke and harvesting. The `dispense`
rows count workers inside and outside and give the first occupant's clock.
On tick four the dispenser harvests the honey. A worker carrying nectar
enters again that tick, resetting the clock to one.

The `bee-farms` mode records an open plot, a glass box with flowers inside,
a glass room with a single one-block opening and flowers outside, a
16-block wide, seven-block high glass wall with a one-block opening and
a nest in a `super_birch_bees` tree. Each has three workers at fixed noon.
The replay uses the recorded block states, including the canopy. Each
side runs 12 trials of 12,000 ticks per plot, and 60 behind the wall.
A `trip` line gives the entry tick and the returning worker's age in ticks. Workers overtake
one another, so pairing exits and entries in order can give very
different times. The replay compares the 10th, 50th and 90th percentiles
of the trip times. Each `farm` line records the plot, trial, honey
delivered, returns and greatest distance from the hive. Honey resets
after each delivery so a full hive cannot hide the next one. A worker
leaving the birch nest sometimes climbs above the canopy before it spots
a flower. These flights can take it more than 24 blocks from the nest.

The `first-bees` mode drops a new worker from three blocks up. Before
its first route it falls, landing on tick 11. After flying it keeps
`NoGravity` even between routes. A survival player hits another worker
either before its first tick or just after it. Both hits cost one health
point. Over 64 seeds only the second group targets and stings the player
in the next 250 ticks.

The `bee-routes` mode holds a hit worker until it starts attacking at each
of five heights, two and six blocks east of the player. It records every
cell and the first tick of motion on grass, white carpet, both moss
carpets and a bottom slab. The bee starts in the nearest vertical cell
unless a ceiling blocks it. Its route enters carpet but stops short of
a slab. An attack aims for the player's own
cell even from two blocks away, where sending a bee to the player
directly can end a block short. From rest
six blocks away on grass the first push is 0.1764 blocks up and as far
forwards. A second plot has the player hit a worker after its first tick
on 40 seeds per surface and records whether it stings within 250 ticks.

The `bee-stings` mode has a survival player hit a bee one to six blocks
away, in the air or resting on the grass, while the player stands still
or strafes at 0.1 blocks a tick. Each bee is held until it has had a
wander route for 0 to 19 ticks, which spreads the hit over the bee's
20-tick cycle. Each `btick` line gives the bee's position, velocity,
target, the move control's wanted position and speed until the sting.
A `bsting` line gives the sting tick. A hit bee keeps wandering until
its next attack check, which comes once every 20 ticks of its life, so
the attack starts 2 to 20 ticks after the bee takes its target. A bee
that takes its target on a check tick keeps the rest of its old route
for the attack while the player stays in the same block. The attack
plans again once the player has moved a block, or on a 1 in 20 roll per
tick, after a delay of 4 to 10 ticks. For each start and player the
replay compares the spread of sting ticks, the earliest stings and the
number over 110 ticks. For a strafing player it also compares how many
replans come within 10 ticks of the last. Repeat recordings agree to
about a tick. A `bwander` line gives the tick a fresh bee held in
place starts its first wander route.

```sh
work="$(mktemp -d)"
tools/mob-probe/run.sh "$work/flight" bees
tools/mob-probe/run.sh "$work/farms" bee-farms
tools/mob-probe/run.sh "$work/stings" bee-stings
tools/mob-probe/run.sh "$work/routes" bee-routes
tools/mob-probe/run.sh "$work/first" first-bees
tools/spawn-probe/run.sh bee-spawns > "$work/spawns.txt"
GLOWBERRY_BEE_TRACE="$work/flight/mobs.txt" \
  GLOWBERRY_BEE_FARMS="$work/farms/mobs.txt" \
  GLOWBERRY_FIRST_BEES="$work/first/mobs.txt" \
  GLOWBERRY_BEE_ROUTES="$work/routes/mobs.txt" \
  GLOWBERRY_BEE_STINGS="$work/stings/mobs.txt" \
  GLOWBERRY_BEE_SPAWNS="$work/spawns.txt" \
  cargo test -p glowberry-server --lib mobs::bees -- --nocapture
```

## Boats and rafts

```sh
work="$(mktemp -d)"
tools/mob-probe/run.sh "$work" boats
GLOWBERRY_BOAT_SEATS="$work/mobs.txt" cargo test -p glowberry-server --lib boat_seats_match_vanilla
```

A survival player interacts with each hull. A mob boards by touching it
on the boat's tick. The probe records the passengers in seat order and
measures their positions relative to the hull at three headings. It tries
both orders for a pig and a player, two animals together, a spider, a bee
and a zombie. A player boarding after a pig takes the front seat. A boat
already driven by a player does not pick up the pig. Both chest variants
have one seat.

## Copper golems

```sh
work="$(mktemp -d)"
tools/mob-probe/run.sh "$work/sorting" copper
tools/mob-probe/run.sh "$work/reach" copper-reach
GLOWBERRY_COPPER_GOLEM_TRACE="$work/sorting/mobs.txt" \
  GLOWBERRY_COPPER_REACH_TRACE="$work/reach/mobs.txt" \
  cargo test -p glowberry-server --lib -- matches_vanilla_copper_golem_trace matches_vanilla_copper_reach_trace
```

Place a pumpkin on fresh, waxed weathered and oxidised copper. Record the
chest and golem separately, then apply honeycomb and axes. The clock plots
compare the first deadline over 32 seeds and the next stage just before,
on and after its deadline. An oxidised golem can turn into
a statue without waiting for the earlier stages. The replay checks the
conversion tick and dropped stack, then starts from the recorded random
pose to compare each click, comparator output and the name on reactivation.

The stationary sorting plots record the action, hand and both slot counts
each tick. Tick zero is the first lid opening after the random search
delay, or tick 280 if the lid stays shut. The plots include mismatched
items, a partial stack, a removed destination and a player interrupting
the delivery. Two golems stand one block and 1.01 blocks from a chest face.

The `copper-reach` grid holds a fresh golem still at 1,749 positions for
each of seeds 42 and 7. A `reach` row gives the seed, the golem's offsets
from the bottom centre of the chest (x, y, z) and its first sorting action,
or `IDLE` after 280 ticks. The probe fails if the golem moves. The eleven
heights include slabs and ledges up to three blocks above and below the
chest. Both seeds gave the same result at every position.

Direct reach extends half a block from the golem's bounding box to the
chest's collision shape. On a diagonal the lid opens at 1.1825 blocks
from the centre along each axis. A golem level with the chest or one
block below can also finish its path beside the chest or its support.
Along a row this opens the lid at 1.504 blocks but leaves it shut at
1.505. The path starts in the golem's block. When two sides are equally
close in blocks and open, the path favours east, north, west, then south. For
example, a golem one block north and one west approaches the north side. A walled near side can send the path round differently from vanilla, though the lid still opens within three ticks of vanilla.

The range plots hold the golem still until it chooses a path. They check
32 and 33 blocks horizontally, the diagonal corner and staircases eight
and nine blocks above and below. Once a path leads to the source, the
probe restores normal speed and follows the delivery. The replay runs
the full mob tick, checking each action change, the hand and both chests.
It allows eight ticks of variation per walk for differences in routing.
Lid durations and transfers must match exactly.

Each lightning plot uses a fresh golem and ticks one bolt twice. The
replay compares health, stage and the saved weathering deadline for all
four stages with wax, without wax and with a running clock.

## Swimming routes

Run `tools/mob-probe/run.sh <directory> swimming` and set
`GLOWBERRY_SWIMMING_TRACE` to its `mobs.txt` for the server tests matching
`swimming_routes_match_vanilla`. The `swimming` replay runs both tests.

The open pool records the first route over 256 seeds per species. The replay
asks cod to reach the recorded targets and counts diagonal steps and routes
ending more than one block short. It also compares how soon tadpoles and
axolotls set off. For movement after that first decision see the aquatic
recording below.

The bank trials give each drowned 400 ticks to reach land from 3.5 or 9.5
blocks away. They record crossings and the median arrival tick over 64 seeds
per case, with a spectator or a player on land, at noon, at midnight and in
a thunderstorm. The water is three blocks deep, then one. The probe also
checks a drowned's first tick on land and a horse stepping onto a slab with
a higher block just beyond it.

## Aquatic mobs

The `aquatic` recording uses a 16 by 16 pool with a dry platform above it.
It captures a named, injured animal in a bucket, writes the stack in both
network and save formats and empties it back into the pool. Squid leave
the water bucket unchanged. The replay reads the network stack, compares
the saved components and puts the animal through an entity save and reload.

`swim` starts with the same impulse for every species. Compare the initial
glide before the first steering decision. `dry` starts with one tick of air
left. Compare air, health and the vertical motion of a flop on each tick.

The solo swims use 100 ticks and 64 seeds per species, or 1,000 for axolotls
and tadpoles, whose known differences leave less room for chance. `roam` measures
displacement after 40 and 100 ticks and total distance travelled. `escape`
hits a squid from below and behind, then clears knockback to isolate
swimming. The tadpole trials start at rest with a survival player two
blocks away or above the pool. They measure drift away from the player
after 60 ticks. On land, 32 trials measure how far an axolotl walks towards
water or a bucket of tropical fish and when it reaches the water.

Schools use 256 seeds per species. Each group has five cod, salmon or
tropical fish. `school` starts with a player near the pool corner, `idle`
puts the player out of range and `approach` moves them beside the school
on tick 11. Compare leader displacement and follower spacing in all three
cases and retreat from the approaching player in the last.

Movement is approximate. The replay estimates the standard error of the
difference between the means from both samples. It allows five standard
errors plus a margin for the known differences below. The total tolerance
is capped at 0.28 blocks for school spacing and 0.5 blocks for idle leader
displacement.

* Idle leaders moved about three blocks in 100 ticks, 0.15 to 0.3 blocks less
  than in vanilla. In `roam` the paths of lone cod, salmon and tropical fish
  were within 0.2 blocks of vanilla's and a pufferfish's within 0.4.
* A startled fish darts to one of the eight compass points within about 90
  degrees of straight away, a diagonal twice as often as an axis, and turns
  along the bank. A leader keeps going for 100 ticks. A follower rejoins the
  school after 8, even if that means swimming past the player. Vanilla's
  followers plan a route to the leader every 20 ticks. Ours swim straight for
  it and hold about 2.4 blocks off, so they finish up to 0.4 blocks closer to
  the player. Average spacing differs by up to 0.2 blocks and the leader's
  displacement by up to 0.35 across the three trials.
* Squid travel about 0.35 blocks less along a wandering path, glow squid
  about 0.44. After a hit both aim away from the attacker again on each
  stroke and level off near the surface. The escape path averaged 8.8
  blocks over 64 seeds, within 0.2 blocks of both vanilla recordings.
* Roaming axolotls travel about 0.75 blocks less than in vanilla. After
  120 ticks on land an axolotl lured by a bucket gets about 0.1 blocks
  closer to the player.
* Roaming tadpoles travel about 0.65 blocks further than in vanilla. With a
  player within a couple of blocks, a vanilla tadpole swims about half as
  far again (3.7 to 3.8 blocks over 60 ticks against 2.5 alone) without
  moving away from the player. Glowberry's tadpoles travel about 2.75
  blocks either way.

The damage trials record puff size, contact at several heights, the
victim's game event, poison, both kinds of ink, dark ticks and regeneration.
The probe holds a cod within reach of an axolotl to measure attack spacing
and the cooldown saved in a bucket. Compare playing dead over 512 hits
per health and damage combination. Loot trials use 2,048 kills per case,
including burning cod and salmon and both squid with Looting III.

The `assist` trials move the player after the axolotl attacks. They test
Regeneration and Mining Fatigue at diagonal offsets and just inside and
outside the hunter's box expanded by 20 blocks, including above and below.

The Nether trials pour water, cod and axolotl buckets by hand and through
a dispenser. They record the target block, returned bucket and live animal
along with packets to the player and a witness. The replay compares the
smoke bytes, sound sources, positions, volumes, pitch ranges and event
order. The pouring player predicts the fizz. Both players receive the
smoke and hear the released animal.

The script saves the world mid-recovery and starts a second server in the
same directory. Keep `playing-dead.nbt` beside `mobs.txt`. The replay loads
that axolotl and checks the pose and saved memory until both clear.

```sh
work="$(mktemp -d)"
tools/mob-probe/run.sh "$work/pool" aquatic
GLOWBERRY_AQUATIC_TRACE="$work/pool/mobs.txt" \
  cargo test -p glowberry-server --lib mobs::aquatic
```

See the [spawn recording](../spawn-probe/README.md#aquatic-mobs) for
packs and depth limits and the [fluid recording](../fluid-probe/README.md#aquatic-buckets)
for water placement.

## Projectile impacts

`tools/mob-probe/run.sh "$ref" projectiles` records loading sounds and the
loaded Multishot stack on the wire. It measures Glowing, Impaling on a
cow and a squid, and Riptide in water and rain at two attack strengths.
The spin cases include a player protected by the PvP rule and a pending
teleport with and without a cow in reach. Channeling runs in rain, in a
thunderstorm and under cover. The probe records bolt positions on an
off-centre cow and on the side and top of a rod, plus the rod's power
after the first flash. The burst rows compare damage
at four distances for rockets carrying zero, one, three or seven stars.
Use the [combined recording](../velocity-probe/README.md#crossbows-and-tridents)
to replay the results.

## Fall immunity

Run `tools/replays.sh record "$ref" falls falls-pack`, then
`tools/replays.sh run "$ref" falls falls-pack`. Both plots compare
five-block landings with two points of damage from the fall, stalagmite,
ender pearl and generic damage types. The second replaces the
`fall_damage_immune` tag with pigs, players and dropped items.
A separate hit checks whether a dropped diamond survives. Iron golems, chickens
and cats then take damage. Vexes take damage in both plots.

## Damage and death protection

Use a fresh absolute directory outside the checkout for `ref`.

```sh
tools/mob-probe/run.sh "$ref" damage
GLOWBERRY_DAMAGE_TRACE="$ref/mobs.txt" cargo test -p glowberry-server --lib replay_vanilla_damage
```

`armour-timing` compares damage and four attributes at zero, one and two
world ticks, running and frozen. It summons, equips by command, removes
a chestplate and restores a saved zombie. Replay with
`tools/replays.sh run "$ref" armour-timing` after recording the same case.

Record and replay `worn` to check armour immediately after a dispenser,
pickup, player interaction or break and again one turn later. Extra
rows measure first-turn burning and suffocation, ignition duration and
blast resistance. A five-point armour modifier tracks both hands, a spent
totem and a saddle. Tick the player explicitly before measuring Fire
Protection. `egg-components` also checks the saved villager type
when a zombie villager egg carries malformed `VillagerData`.

Each damage type hits a grounded player and pig for eight points on Normal.
Both wear an iron helmet and a Protection III iron chestplate. The trace
includes the original chestplate bytes, health, wear, exhaustion and velocity.
A second hit checks which sources the fire, fall and drowning rules suppress.

Fresh players then take fatal hits with a totem in either hand, fall after
a player attack or a creeper blast, or die with announcements off or inventory
retention on. The probe removes the creeper before the player lands.
The recording includes the death screen translation key, entity events,
effect levels and durations, dropped items and total XP including merged orbs.
The boots carry Curse of Vanishing. The combat recording covers named weapons
and assisted falls, and the sleep tests check the last death location after
respawning from each dimension.

## Zombie variants

Use a fresh directory outside the checkout. The script also places a
cold ocean ruin with the structure probe and appends its saved entity trees
to the combat recording.

```sh
tools/mob-probe/run.sh "$ref" zombie-variants
GLOWBERRY_ZOMBIE_VARIANTS="$ref/mobs.txt" cargo test -p glowberry-server --lib zombie_variants
```

The water columns keep a named mob with a trident submerged until conversion.
The archers and thrower hold their positions eight blocks from a target for
150 ticks on Normal and Hard. The recording keeps launch ticks, speed and
ammunition NBT. The bogged is sheared once, then separate kills sample common
drops. Sixteen swimmers start below a submerged target. Their routes vary,
so use the positions to compare pursuit and ascent over the whole run.
The last plot checks whether a mob can catch fire at noon. It tries up to
eight fresh mobs for 80 ticks each since ignition is random. The ruin uses seed 3 at
chunk (3, 5) with 33 blocks of water above gravel. Its saved mobs go through
the entity decoder and take a live tick in the replay.

The group recording samples targeting in clear weather, rain and thunder,
bank crossings by 64 drowned per case over 400 ticks (from land at noon,
midnight and stormy noon, and from water at midnight), equipment on Normal and Hard,
player kills with and without a vehicle, and passenger positions at three
headings. The replay compares hand and mount counts across independent
samples of 4096 spawns per type and difficulty.

```sh
tools/mob-probe/run.sh "$ref/groups" variant-groups
GLOWBERRY_VARIANT_GROUPS="$ref/groups/mobs.txt" cargo test -p glowberry-server --lib -- zombie_variants variant_spawns
```

## Status effects

Run from the repository root with a fresh directory outside the checkout.
For targeting checks, use the survival player in the effects probe. A
GameTest player can still be visible to zombies after receiving Invisibility.

```sh
tools/mob-probe/run.sh "$ref/mobs" effects
tools/mob-probe/run.sh "$ref/reactions" effects-reactions
tools/run-java.sh tools/explosion-probe/ExplosionProbe.java "$ref/burst" charged
GLOWBERRY_REACTION_TRACE="$ref/reactions/mobs.txt" \
GLOWBERRY_EFFECT_TRACE="$ref/mobs/mobs.txt" \
GLOWBERRY_CHARGED_TRACE="$ref/burst/charged.txt" \
  cargo test -p glowberry-server --lib -- game::effects charged_matches_vanilla
```

The recording applies and clears every registered effect on a survival
player and a pig. It captures level one modifier templates, level two
health, absorption and speed, air at eye depth, mining speed, luck and
zombie targeting at five distances. The head rows compare seven observer
types against default gear, removals and command patches, including an
entity tag and equipment in the wrong slot. The layer rows combine a
zombie head with patched boots or a held stick. The limit cases compare
command and creative slot acceptance, then measure zombie and shulker
targeting with a base range of 16. The instant rows sample health, food,
saturation and active effect count on consumption or death protection
and again after one tick, including lethal magic damage. Health Boost is refreshed, covered
by two shorter doses, saved and loaded. The replay rejoins with the
saved player, checks the effect packets as each dose expires and drinks
milk. The final plots check immunity, damage and the tick when the
body disappears. Infested uses a distribution across 128 seeds because
Glowberry and vanilla use different random streams. Web positions can
also vary. The reactions fixture checks cramming, expiry during death,
silverfish launch velocity and web placement on a ledge and in a pit.
The [explosion probe](../explosion-probe/README.md#wind-charged)
records the impulses separately.

## Companions

Run `tools/mob-probe/run.sh "$ref" companions` with a fresh directory outside
the checkout. Set `GLOWBERRY_COMPANION_TRACE` to its `mobs.txt` for
`cargo test -p glowberry-server --lib companions`.

The encounter uses one survival player and a stone floor. Each species starts
wild. The probe records its dimensions and attributes, then repeats the
taming food until the saved owner or trust flag changes. It records each
interaction separately, including the collar dye, body slot, sit order and
love timer. A move of 18 blocks checks whether the companion catches up.
An ocelot has no owner, so the same plot checks that it never teleports.
The wolf takes a fractional hit in armour and sees a zombie hit its keeper.
Two wild wolves test retaliation. The player holds cod and waits for the
ocelot to approach. Check for `approached true` and a successful trust row.
The player moves into the parrot's flight path after its landing delay.
Only an AI landing can fill the shoulder field in this plot.

The last plots put a creeper beside a stationary cat, then remove the keeper
and reload the wolf. Joining with the same profile checks the UUID, armour
and ability to follow. The Rust replay also shuts down the world, opens its
saved chunks with the owner offline and takes the owner to the Nether and
back before checking that the wolf follows.

Run each extra plot in its own fresh directory. Set
`GLOWBERRY_COMPANION_BEHAVIOUR` to that directory's `mobs.txt` and run the
same Rust test command for each.

* `companionBehaviour` records mixed litters, a sitting partner, cookie
  damage, short falls, wild avoidance, hunting, player defence and retaliation,
  a parrot three blocks from its owner and a cat fed from five blocks away.
  Offspring checks compare possible combinations across many rolls.
* `companionDetails` records healing after taming, trust in newborn ocelots,
  a wolf helping its owner, morning gift items and distant ocelots at several
  ages. Two 40,000 tick plots count shoulder sounds and sitting imitation
  beside a shaded zombie. A second mob tests the choice of voice.
* `catPlots` runs the stock cat spawner with zero to five claimed homes
  and a swamp hut start. The replay compares local caps and coat frequencies
  in 256 hut spawns each on the full moon and the following night.
  Glowberry uses distinct home memories on loaded villagers. A claim held
  only by an unloaded villager is invisible to this check.
* `tamePack` checks which wolves retaliate when a stranger hits a tame or wild wolf.
  Restore the stranger's health and position before each hit so one pack
  cannot kill the target of the next.
* `skelFamily` checks wild and tame wolves against all five skeleton types,
  then summons 256 of each kind three blocks from a stationary wolf.
  Each `family flee` row gives the kind, trial and first tick its x position
  increases by more than 0.01, or zero after 60 ticks. Compare the shares
  by ticks 4, 10 and 60 over whole turns. As in `companionBehaviour`,
  prey stays still and the owner stands five blocks from the wolf. A distant
  owner can trigger a teleport before the wolf notices the skeleton.

Run `wolf-hunts` separately with `GLOWBERRY_WOLF_HUNTS` pointing at
`mobs.txt` for `wolf_hunts_match_vanilla`. The first 128 tame wolves stand
still until they acquire a skeleton. Check the first tick count, mean wait
and alternating goal ticks. The other plots start the wolf on the floor
to separate target selection from the first failed route in mid air.
They change one condition after acquisition or put the skeleton behind
a wall from the start. Sight matters
when choosing the target. A wolf remembers hidden prey for at least 800
ticks, keeps it at 16 blocks and loses it at 16.1 on the next goal update.
A moving target can draw it well beyond ten blocks from its owner.
A lead or missing owner still allows target selection. The lead guides
movement but allows a bite along the way. A wolf sits on dry ground
when its owner is absent. A dead
or spectating owner still present in the world allows pursuit.

The gift replay checks the table separately from the wake-up chance. Exact
sleep positioning, path choices and random timings are outside these plots.
Phantom deterrence needs a live phantom type. Track these limits in #24.

## Idle walks

Record and replay `walk-edges` with `tools/replays.sh`. The plot asks
for a level destination on each uniform floor across 1,024 seeds. It
also checks the idle count after hits that cost no health and follows
a fox's passenger immediately after eating chorus fruit and a tick later.

Run `tools/mob-probe/run.sh "$D" idle-walks` in a fresh directory. To
repeat just a few species, append their names, for example `pig zombie`.
The plot measures the first horizontal movement of more than 0.01 blocks
over 400 ticks at midnight. Each mob starts alone on a 33 by 33 stone
floor, first one block thick and then eight. The depth distinguishes a
guess that can climb out of solid ground from one that must land exactly
at the surface.

Each `walk` line gives the species, depth, condition, sample size and
counts first moving by tick 100 and after tick 100. In `alone` a spectator
watches from 20 blocks away. In `near` the same player is creative. In
`idle` the spectator watches a mob starting with 100 idle counts. The
probe checks despawning before every turn. Movement includes other goals
such as leaping and flight, so the plot alone cannot identify the goal
that moved a mob. The last rows check player distance, feeding, damage,
saving and persistence separately. Each `clock` row counts four dark ticks
with AI and four without. The `noon` rows repeat the first four in daylight.
Witches, illagers, ravagers and blazes count 12 and 8 even in darkness.
Zombies count 4 and 0 there, then 12 in daylight.

Pigs first moved in 74 of 192 trials alone on the thin floor and 119
on the thick floor. None started at 100 idle counts. The nearby player
raised the thin floor total to 160. A player 32 blocks away left the
count alone, as did a carrot. A hit reset it. Neither pigs nor zombies
saved `NoActionTime`.

Replay with `tools/replays.sh run "$root" idle-walks` after recording with
`tools/replays.sh record "$root" idle-walks`. The replay compares the share
moving by tick 100 and by tick 400 against 192 vanilla trials, allowing
four pooled standard errors. The three conditions run as separate tests
with a fresh random seed for each row. It runs 384 trials for creakings and 96 for
other walkers. For a stationary group it checks eight trials and fails on
any movement. The clock and reset checks are exact.

The companion plot `walk-surfaces` runs 384 trials per row. Record and
replay it the same way. Each trial starts with just a spectator nearby.

* `lava` gives the starting x cell, sample size and first paths towards
  stone and lava. With lava starting at x 9, all 384 striders starting at
  x 6 picked lava. From x 11, 166 found a path, all towards lava.
* `room` counts mobs moving within 400 ticks. The west end has two blocks
  of headroom and the east has a row of pillars with one block gaps.
  224 pigs, 213 horses and 310 iron golems moved.
* `pool` gives the starting idle count, sample size and crossings by tick
  34 and from tick 35 to 120. At noon, all drowned reached water from
  3.5 blocks away, even starting with 100 idle counts. Only 20 fresh
  and 19 idle drowned made it across by tick 34.

## Farm animals

Run the probe in a fresh directory outside the checkout. Set `ref` to its absolute path.

```sh
tools/mob-probe/run.sh "$ref" farm-animals
GLOWBERRY_FARM_ANIMALS="$ref/mobs.txt" cargo test -p glowberry-server --lib farm_animals_match_vanilla
```

Two survival players record the hand, tool wear, age, fleece, drops, conversion
and both listeners' sounds and particles after each click. The brown mooshroom
reloads after a poppy, refuses a second flower and gives suspicious stew once.
The probe checks item use statistics and installs a bucket advancement
listener with a positive control. Two creative clicks give one milk bucket
or two stews. Player and dispenser shearing record drop heights and particle
bytes, with a second listener exactly 32 blocks from the dispenser particle.
The flower rows record each small flower's effect and duration. Two hits from
one bolt and a hit from a fresh bolt check the colour changes. Each chicken
variant saves one tick before laying and reloads for the last tick.

The sheep rows record the set of lamb colours from 24 births per ordered pair.
The mooshroom rows sample 8,192 births per pairing. The replay compares colour
sets and frequencies, since the two servers draw from different random streams.
For grazing it subtracts the ordinary ticks of growth before comparing the age
gain. A lamb gains 1,200 extra ticks and regrows wool either way. With
`mob_griefing` enabled it eats the plant at its feet (short grass, fern,
short dry grass or tall dry grass). With air at its feet it turns the grass
block below to dirt. Disabling the rule leaves both intact.

## Illagers and witches

Use a fresh directory. The probe saves each mob through vanilla's entity
writer and records its dimensions, attributes, tracking range and held item.
It ticks one attacker at a time on a stone floor. It removes projectiles
and summoned vexes as it records them so they cannot kill the target or
change the next attack. The ravager plot ends when the roar ends, before
ordinary melee resumes. The vex has three ticks of life remaining.

A ravager with zero movement speed eases its base towards 0.3 before
choosing a target. With AI off, the viewer sees 0.03 on tick 1, 0.10317
on tick 4 and 0.15651093 on tick 7. Chasing raises the goal to 0.35.
Attacking, being stunned and roaring hold the base at zero. In 128 drops
from five blocks up, 118 vanilla ravagers took a step within 40 ticks.
The first step varied from tick 29 to 32, so the exact position and tick
remain listed in the event comparison.

```sh
tools/mob-probe/run.sh "$ref" illagers
GLOWBERRY_ILLAGER_TRACE="$ref/mobs.txt" cargo test -p glowberry-server --lib game::mobs::illager
```

The replay reads the vanilla saves, checks the rider height, compares the
stun, roar and life counters each tick, and checks spell timing, fang
positions, fang victims and melee damage. The witch throws at a stationary
golem, then at a moving one from two distances. Compare the first launch
angle and the mean velocity over 64 throws per distance to allow for spread.
A player runs across the line of fire with either client movement or server
velocity. Only server velocity changes the lead. With both set to zero, the
probe measures the root mean square sideways speed of 512 throws on each
difficulty. The evoker plots record spell metadata, summons and the saved
cast timer after 16 ticks with a survival player three blocks away.

The other plots cover shield reactions, roar packets, leaf collisions,
speed recovery after a bite, knockback resistance, Johnny's allies, wool
colour, captain equipment and enchantments.
Crossbow release times
vary, so the replay checks the interval range for both runs. Use the
[patrol probe](../spawn-probe/README.md#outposts-and-patrols) for captains.

Run `tools/replays.sh record "$ref" vindicator` and then
`tools/replays.sh run "$ref" vindicator` for the Azbot approach on flat
grass. Each `guard` row gives the seed, first target tick, first step
towards the player, first hit and ticks without line of sight. A zero
event time counts as 240 ticks in the means over 2,048 summons. A
vindicator can walk out of range. The probe log gives the seed, peak
speed before acquiring a target and greatest distance for those that
strolled or missed. A failed path before landing and a check without
prey both delay pursuit.

## Illusioners

```sh
tools/run-java.sh tools/mob-probe/StepProbe.java "$ref" illusions
GLOWBERRY_ILLUSIONS="$ref/illusions" cargo test -p glowberry-server --lib illusions_match_vanilla
```

The probe holds the caster still and fixes its target before each turn. Both
observers track it. Field 17 selects the pose and spell colour (4 for mirrors,
5 for blindness, 0 at rest). Mirrors set flag 32 and field 10 includes the
invisibility swirl (#f6f6f6). Neither viewer gets extra entities or spell
particle packets. The hit on tick 45 sends ordinary damage and health updates.
The client handles the copies and their movement.

A spell takes 20 ticks and fires on its tenth goal update, tick 18 or 19
when starting on the first turn. Mirrors give 1200 ticks of invisibility.
Clearing it early exposes the 340 tick cooldown. Blindness requires regional
difficulty strictly above 2, lasts 400 ticks and can start every 180 ticks
provided the last victim was somebody else. The long plot switches from a
golem to a survival player and back. Reloading after 11 ticks keeps the nine
remaining ticks but loses the pose, pending effect and cooldowns.

## Raids

```sh
tools/mob-probe/run.sh "$ref" raids
GLOWBERRY_RAID_TRACE="$ref" cargo test -p glowberry-server --lib game::raids
```

`RaidProbe` ticks a flat world with one claimed bed. Each scene writes to its
own folder under `$ref` and the replay reads every one it finds there. The
omen scene drinks bottles of each strength and follows Bad Omen and Raid Omen
until a raid starts or something stops it. The timeline watches a whole raid
from seven distances and records its saved form, bar and title each time more
than a clock changes. The endings cover a lost village, Peaceful, the game
rule, raiders that vanish and the last few names on the bar. The `unload` plots
let the village go and bring it back. The bar goes and returns with it, for
whoever had it. `tour` puts one raider back in place each time it picks a bed.
It picks any claimed bed within 48 blocks of itself, even in another
village. The replay spawns its own waves, then swaps in the recorded raiders so
the bars can agree.
Waves are drawn at random, so `waves` counts 120 raids for each difficulty and
omen and the replay compares how often each group, rider, captain and
enchanted weapon turns up over 150 of its own.

`tools/replays.sh record "$ref" raid-life` records the bells, gifts, shelter,
witches and celebrations in a separate world. Replay with
`tools/replays.sh run "$ref" raid-life`. The bell plots include a late arrival
and a second strike. The gift plots hold the donor still and include a player
who gains Hero after 900 ticks, a reloaded donor and sneaking and invisible
Heroes. The witch plots include an outsider, a wall and the throws during
the celebration. Compare mean delays, distances walked without shelter,
jumps and sounds across trials, since the mobs choose when to act.

Pass a scene after `raids` to record it alone. These are for reading rather
than replaying. Run each in a fresh directory:

- `raids spawns 24 town`, or `water:20:112` for a lake with an inner and outer
  radius, shows where waves land. A wave looks for ground at 15 distances, one
  for each second of the countdown, and starts from about 98 blocks. It avoids
  the village until the last seven seconds. `border:60` puts the edge of the
  world 60 blocks east, and no wave lands beyond it.
- `raids vanish 200` unloads the chunk a wave was going to land in with 200
  ticks of the countdown left. The raid picks another spot on its next look,
  which it takes every five ticks.
- `raids march hard 1 900 24,24` and `raids doors 200 vindicator:hard:1`
  follow raiders into the village and through a door.
- `raids habits banner-kinds` drops a banner beside illagers without a captain.
  `witch` hurts a ravager beside a witch, and `camp` leaves a raid alone for
  1,500 ticks.
- `raids leavers 300 over over-reload nether` follows raiders whose raid is over.
  They lose `RaidId` at once, mind or no mind. Vanilla keeps the ones that were
  loaded as it ended until their chunk unloads.
- `raids leave` saves a raid in its first wave. Copy `$ref/leave/worlds` to
  `$ref/resume/worlds` and run `raids resume` to load the raid before its
  raiders.

## Special encounters

Run `tools/mob-probe/run.sh <fresh-directory> special`. The probe records
dimensions and health, the endermite's last tick, the delay from a hit to a
silverfish call, and a live heart's creaking. It puts a wall between the
watcher and the creaking, hits the creaking, counts resin and removes the
heart. It then advances a second encounter to daylight and checks for removal.
Set `GLOWBERRY_SPECIAL_TRACE` to the resulting `mobs.txt` for
`cargo test -p glowberry-server --lib special_mobs_match_vanilla`.

The [spawn probe](../spawn-probe/README.md#phantom-packs) records phantom
packs. The [block probe](../block-probe/README.md#special-encounters) records
mining and heart states. Run `cargo test -p glowberry-server --lib portal_room_spawns_silverfish -- --ignored`
to generate a stronghold with seed 42 and tick its portal room spawner.

Wardens are recorded with the [spawn probe](../spawn-probe/README.md#wardens).

Run `tools/mob-probe/run.sh <fresh-directory> hearts` and set
`GLOWBERRY_HEART_TRACE` to its `mobs.txt` for `heart_encounters_match_vanilla`.
This checks sight angles and walls, the day timeline, root blocks, accepted
hits and resin bursts, comparator strength at two heights, leash removal and phantom target
acquisition at fixed distances. Holding the bird in place stops it circling
into range. Resin positions and counts vary with the shuffle.

## Allays

```sh
tools/mob-probe/run.sh "$ref/allays" allays
GLOWBERRY_ALLAY_TRACE="$ref/allays/allays.txt" cargo test -p glowberry-server --lib matches_vanilla_allay_trace -- --nocapture
```

The trace can also be a folder with a recording in each subfolder. The share of
flight turns that must match exactly then covers them all, since where an allay
drifts between errands moves it by a few points a run.

`allays.txt` holds the plots. They run on the spawn probe's plot runner, which
adds `interact` for a click on a mob and writes what each click left in the
hand. The plots cover giving and taking, which items match, the search box and
its walls, picking up, throwing, following, note blocks, jukeboxes, copying,
healing, hits, deaths, a save partway through each of these, and what two
viewers are sent. Set `GLOWBERRY_ALLAY_CASE` to a name or the start of one to
replay part of it.

The replay lets each allay move, then puts it where vanilla's went, so one
different turn can't spoil the rest of a plot. Memories, listener, pocket,
health, saved form, packets, throws and advancements must match on every tick.
At least seven in ten turns of flight on an errand must come out exact before
the correction. An allay looks for items every 20 ticks from a random start.
In `note_far` the first sighting sets the replay's scan schedule. Starting a
delivery takes precedence over fetching for one tick, even when another item
is in sight.

`tools/mob-probe/run.sh "$ref/idle" allays allay-idle` records allays with
nothing to do. Set `GLOWBERRY_ALLAY_IDLE_TRACE` to its `allay-idle.txt` for
`idle_allays_drift_like_vanilla`, which compares how much they move and how far
they get.

`tools/mob-probe/run.sh "$ref/deliveries" allays allay-deliveries` times 600
deliveries of three diamonds from eight blocks away, with every random draw
left alone. Set `GLOWBERRY_ALLAY_DELIVERIES` to its `allay-deliveries.txt` for
`deliveries_take_as_long_as_vanillas`, which compares the spread. All of
vanilla's arrive, 80 to 136 ticks after the player came, half of them within 110.

## Sniffers

```sh
tools/mob-probe/run.sh "$ref/sniffers" sniffers
GLOWBERRY_SNIFFER_TRACE="$ref/sniffers/sniffers.txt" cargo test -p glowberry-server --lib matches_vanilla_sniffer_trace
tools/mob-probe/run.sh "$ref/habits" sniffers sniffer-habits
GLOWBERRY_SNIFFER_HABITS="$ref/habits/sniffer-habits.txt" cargo test -p glowberry-server --lib sniffers_keep_vanilla_habits -- --nocapture
```

`sniffers.txt` sends one sniffer somewhere to dig and follows it through the
search, the dig, getting up and being pleased. Its plots cover the ground under
its nose, places it already remembers, and a hit, fire, food, water, a lead, a
minecart and a save partway through each stage. Others cover feeding, breeding,
names, deaths and what two viewers are sent. The replay takes the lengths of a
dig and of a good mood from the recording. A sniff can cut that mood short
or give a sniffer a new destination after an interrupted walk. In 100 plots
with just the happy memory set, 40 went straight from happy to sniffing.
After 100 actual digs none did, as the dig starts a cooldown. No scent
started during the happy memory in either set. If the memory expires during
a sniff, the client sees idle while the sniff runs to completion. The replay
takes that destination from memory and checks the walk that follows.
A plot that forces a search can start
in the middle of a scent. Vanilla then shows the sniffer as idle when the scent
ends and no seed comes up, and the replay allows for that. It skips the four
plots that send a sniffer where it would never choose to go or up a step.

`sniffer-habits.txt` watches 36 at once with the world's own random. The replay
compares how often they scent, sniff and stroll, and how often a sniff finds
somewhere to dig on open ground, on scattered grass, between walls and on
stairs. Counts have to agree within 15 percent and a small margin.
Set `GLOWBERRY_SNIFFER_CASE` to the start of a name to replay part of any
of these.

## Goats

```sh
tools/mob-probe/run.sh "$ref/goats" goats
GLOWBERRY_GOAT_TRACE="$ref/goats/goats.txt" cargo test -p glowberry-server --lib matches_vanilla_goat_trace -- --nocapture
```

`goats.txt` stands a goat eight blocks from a player and lets it ram. Its
plots cover the wind-up, screaming goats, kids, speed and slowness, a shield,
knockback resistance, walls and which horn is left, milking, food, leaps and
where they land, hits, deaths and a save partway through. A glass cage holds
each goat until its rest is over, because a stroll first would change the
run-up. The `way` plots put another mob in the way of a charge and the `same`
ones move the goat to its victim as it sets off. The replay takes the next rest and the direction of a leap from the
recording and compares the rest, down to where the goat is on each tick of a
ram. Vanilla nudges the player by up to 0.05 as the goat brushes past, which we
leave to the client. Set `GLOWBERRY_GOAT_CASE` to the start of a name to replay
some of the plots.

## Foxes

```sh
tools/mob-probe/run.sh "$ref/foxes" foxes
GLOWBERRY_FOX_TRACE="$ref/foxes/foxes.txt" cargo test -p glowberry-server --lib matches_vanilla_fox_trace -- --nocapture
tools/mob-probe/run.sh "$ref/fox-habits" foxes fox-habits
GLOWBERRY_FOX_HABITS="$ref/fox-habits/fox-habits.txt" cargo test -p glowberry-server --lib foxes_keep_vanilla_habits -- --nocapture
```

`foxes.txt` has foxes stalk, pounce on and run down their prey, fetch and swap
items, eat, pick berries, sleep, wake, flee and defend a friend. It also sets
wolves, cats and ocelots on theirs, and the `kill` plots check Looting and Fire
Aspect on what a fox, a vindicator and a zombie hold. The `swap` plots compare
what is left on the ground, who dropped it and when it can be picked up. When a fox starts on something is up to
chance, so the replay gives each plot up to ten tries. It compares what
happened in order, and for a pounce or a bite the ticks from the first thing on.
Where vanilla shows nothing, two tries of three have to show nothing too. Naps,
berries, fights and other hunters only compare the order. Set
`GLOWBERRY_FOX_CASE` to the start of a name to replay some of the plots.

`fox-habits.txt` leaves 36 at once to the world's own random. The replay
compares how often they sit down and screech and how long they sit and sleep.
The `shelter` plots add how often they set off by day, in a storm and penned in,
and how long their routes are. Each mean may differ by four standard errors, or
by a fifth for the routes. A glass fence keeps them where
the first viewer can see them, since the counts come from its packets.

## Armadillos

```sh
tools/mob-probe/run.sh "$ref/armadillos" armadillos
GLOWBERRY_ARMADILLO_TRACE="$ref/armadillos/armadillos.txt" cargo test -p glowberry-server --lib matches_vanilla_armadillo_trace -- --nocapture
```

`armadillos.txt` scares an armadillo with everything that does and a few things
that don't, at the edges of its range, and follows its shell until it opens
again. Other plots cover blows and what the shell takes off them, burns, hits
that don't count, the brush, scutes, food, spiders that keep away and a save in
each stage. The replay takes the tick it first notices somebody from the
recording, along with how soon a burn makes it run, and compares the rest tick
by tick. Set `GLOWBERRY_ARMADILLO_CASE` to the start of a name to replay some of
the plots. Vanilla looks round anywhere from no ticks to four before it checks
and ours always two, so `scare_again` can need another recording.

## Pandas and polar bears

```sh
tools/mob-probe/run.sh "$ref/pandas" pandas
GLOWBERRY_PANDA_TRACE="$ref/pandas/pandas.txt" cargo test -p glowberry-server --lib matches_vanilla_panda_trace -- --nocapture
tools/mob-probe/run.sh "$ref/panda-habits" pandas panda-habits
GLOWBERRY_PANDA_HABITS="$ref/panda-habits/panda-habits.txt" cargo test -p glowberry-server --lib pandas_keep_vanilla_habits -- --nocapture
tools/mob-probe/run.sh "$ref/bears" polar-bears
GLOWBERRY_BEAR_TRACE="$ref/bears/polar-bears.txt" cargo test -p glowberry-server --lib matches_vanilla_bear_trace -- --nocapture
tools/mob-probe/run.sh "$ref/bear-habits" polar-bears polar-bear-habits
GLOWBERRY_BEAR_HABITS="$ref/bear-habits/polar-bear-habits.txt" cargo test -p glowberry-server --lib bears_keep_vanilla_habits -- --nocapture
```

`pandas.txt` covers every pair of genes that matters, food on the ground and in
the hand, being fed in the middle of something, rolls, sneezes, families,
fights, storms and whom worried ones run from. `polar-bears.txt` covers how near
a blow and its warning need, who comes when a bear or a cub is hit, cubs and
players at the edges of the range, foxes, swimming, players who leave or die and
what a save keeps of a grudge. Both replay like the foxes, but with up to forty
tries a plot: what happened in order and the ticks from the first thing on.
Where chance decides how long something takes, only the order counts. Now and
then a recording holds something so rare that no try finds it, which recording
again settles.

The habits leave a crowd to the world's own random. The first viewer hangs over
the middle, since nobody sees a mob more than about 33 blocks away. The panda
replay compares how often each gene sneezes, rolls, sits, lies down and eats, for
how long, and how far it walks. The bear replay compares walking and how soon a
bear goes for a fox or for a player near a cub. Every mean has to agree within
four standard errors. Set `GLOWBERRY_PANDA_CASE` or `GLOWBERRY_BEAR_CASE` to the
start of a name to replay some of the plots.

## Happy ghasts

```sh
tools/mob-probe/run.sh "$ref/ghasts" happy-ghasts
GLOWBERRY_HAPPY_GHAST_TRACE="$ref/ghasts/happy-ghasts.txt" cargo test -p glowberry-server --lib matches_vanilla_happy_ghast_trace -- --nocapture
tools/mob-probe/run.sh "$ref/idle" happy-ghasts happy-ghast-idle
GLOWBERRY_HAPPY_GHAST_IDLE="$ref/idle/happy-ghast-idle.txt" cargo test -p glowberry-server --lib idle_happy_ghasts_drift_like_vanilla -- --nocapture
```

`happy-ghasts.txt` feeds, tempts, harnesses, rides, stands on, leads and hurts
ghastlings and grown ghasts, and puts them in water, lava, rain and cloud. The
replay compares what two viewers see and hear, health, saves, seats, landings
and who is on which lead. Where a loose one flies is up to chance, so each
takes the recorded place after its turn. Turns that don't depend on chance also
have to end there by themselves: standing still, in a rider's hands, a
ghastling on its way to somebody and a boat on a lead.

The `pilot` plots move the mount from a player's keys on the server, which only
a client does in play. Vanilla first turns the ghast the way it was going. The
replay does the same, since Glowberry has no use for it.

`happy-ghast-idle.txt` leaves some to the world's own random, near home and far
from it. The replay compares how fast they fly, how far they get and how high.
Single paths vary a lot (a ghastling's average speed by more than a quarter),
so each kind has 12 to 24 of them and the means may differ by 4 standard errors
and 5%.
Set `GLOWBERRY_HAPPY_GHAST_CASE` to the start of a name to replay part of
either.

`stroll-ends.txt` records which places a ghastling and an allay pick. A place
inside the ground becomes the first gap above it, however far up, and one in
water is refused. A ghastling first
tries ten draws for a place one block over ground or water, which finds one 29%
of the time. Its routes also keep off the ground until the end, as a bee's do.
`strolls_in_the_air_end_where_vanillas_do` holds both to the recorded shares.

```sh
tools/mob-probe/run.sh "$ref/stroll-ends" happy-ghasts stroll-ends
```

### Handovers and dropped gear

```sh
tools/mob-probe/run.sh "$ref/handovers" happy-ghasts handovers
tools/mob-probe/run.sh "$ref/shed" happy-ghasts shed-gear
```

`handovers.txt` rides a happy ghast, a horse, a camel, a nautilus, a pig, a
strider and a boat, then hits them, logs the rider out and in from the saved
file and gives them another driver. A mount whose client reports its place has
no speed of its own: all seven save a `Motion` of zero and stay where they were
last put. One the server moves from the keys saves its speed and carries on.
`a_mount_rests_where_its_last_driver_left_it` and
`momentum_from_the_keys_lasts_over_a_restart` hold ours to that.

`shed-gear.txt` kills mobs in various gear. What drops leaves its slot on the
same tick, for viewers and in the save, and its drop chance stays. Anything
else, a vanishing item included, stays on until the body goes.
`a_dying_mob_wears_only_what_it_kept` checks a zombie and a pig over a restart.

```sh
tools/mob-probe/run.sh "$ref/gear" happy-ghasts gear
GLOWBERRY_GEAR_TRACE="$ref/gear/gear.txt" cargo test -p glowberry-server --lib gear_matches_vanilla -- --nocapture
```

`gear.txt` dresses 81 of every kind of mob in all eight slots and kills them in
groups. Every kind drops by the same rules. A drop chance above 1 always drops
and any other needs a player's hit, where Looting helps. The young of a mob
that grows up drop nothing, whatever the chance. Small zombies, piglins and
others that stay small do. `mob_drops` stops all of it except what an allay
holds and what a copper golem is sure to drop. The replay needs the same slots
wherever chance plays no part and compares the totals where it does.

## Animal equipment

Run `tools/replays.sh record "$ref" animal-gear` and then
`tools/replays.sh run "$ref" animal-gear`. Each row gives the animal, item,
flags, source and actual baby state. Flags add 1 for tame, 2 for a requested
baby, 4 for an occupied slot, 8 for a rider, 16 for a second animal and 32
for a player standing in the target. Camel husks and zombie nautiluses stay
adult. The player feeds wolves bones and both nautiluses pufferfish before
setting age.

The replay compares remaining count, loose items, saved equipment on both
animals and drops on death. It also checks equip events and the sounds and packets
for each pulse and successful fitting. The remaining evidence includes
advancement progress and the relevant save fields for inspection. A slot filled by the
fixture has no guaranteed drop chance. A dispenser can fit body gear to a
tame foal or young llama even when the same item is refused by hand.

Use the same commands with `mount-clicks` for two players sharing a mount
and custom saddle components. Flags add 1 for the off hand, 2 for sneaking,
4 for clicking from the saddle, 8 for a saddle already fitted and 16 for an
empty mount. Rows give the clicking player's seat and menu, the remaining
count, then the saddle, body and pack chest states. Direct server clicks
do not test which targets the client can select.

## Horses, llamas and camels

Choose a fresh directory outside the checkout for each recording. Use the
same server version as the generated facts. From the repository root run

```sh
tools/mob-probe/run.sh "$ref" mounts
GLOWBERRY_MOUNT_TRACE="$ref/mobs.txt" cargo test -p glowberry-server --lib mounts_match_vanilla
```

The survival player tries an empty hand before and after raising temper.
The plot then offers a chest, saddle, horse armour and carpet, checks the
body slot and puts seven diamonds in the first available pack slot. The
jump rows measure the initial full-charge impulse with forward input,
before collision or drag. The client normally simulates this step.

```sh
tools/mob-probe/run.sh "$ref/jumps" happy-ghasts mount-jumps
GLOWBERRY_MOUNT_JUMPS="$ref/jumps/mount-jumps.txt" cargo test -p glowberry-server --lib mount_jumps_match_vanilla
```

`mount-jumps.txt` lets go of the jump key as a mount settles, in the air and
between two jumps, with the server moving it from the keys. A horse saves the
jump for its landing. A camel only dashes from the ground and forgets the rest,
which includes the two ticks a `NoAI` camel takes to touch down once ridden.
The dash adds to the camel's fall speed at rest instead of replacing it.
The breeding rows use the same two parent types and reseed immediately
before producing a child. A direct offspring call bypasses eligibility,
so a returned child alone does not establish whether a pair can breed.

The camel plot seats a pig behind the player and records the sitting pose.
The lead plot follows a second llama for 40 ticks. The spit plot gives
the projectile a known initial velocity to separate drag from aim spread.
The final plot follows a trader with a five-tick departure timer.

The interaction plot uses an explicit empty summon compound, or
`{Strength:2}` for the two llamas. This keeps the base attributes while
giving each pack two columns. Shear rows record the body and saddle
counts and tool wear after each cut. Target rows count shots over 110
ticks with the projectiles held still. The avoidance row measures the
squared distance from a strength five llama after 40 ticks.

Record idle poses separately with the game clock running. An empty
dedicated server pauses after a minute by default. The plot summons
30 camels in turn, samples `LastPoseTick` every second for six minutes
each and records changes. The replay compares the number of changes
and the delay in each pose, including the minimum of 400 ticks.

```sh
tools/mob-probe/run.sh "$ref/idle" camel-idle
GLOWBERRY_CAMEL_IDLE="$ref/idle/mobs.txt" cargo test -p glowberry-server --lib idle_mounts_match_vanilla
```

## Village mobs

Use a fresh directory for the flat world. The probe creates each attacker on
Hard, then changes the difficulty before the lethal hit. This lets it test
Peaceful even though a summon on Peaceful would fail.

```sh
tools/mob-probe/run.sh "$ref/village-mobs" village-mobs
GLOWBERRY_VILLAGE_MOBS_TRACE="$ref/village-mobs/mobs.txt" cargo test -p glowberry-server --lib mobs::village
```

Each difficulty gets 32 attacks. The first Hard conversion records the farmer,
its offers and gossip before and after the apple. Give the zombie an iron
helmet and a guaranteed shovel drop, then check the recovered farmer and
loose items. A fresh entity loads the
saved state with three ticks left. The Rust conversion test also saves and
reloads the actual infected farmer and compares both reputation scores.

The gathering plots hold villagers near one another after sleep. A visible
zombie tests the panic threshold at two and three villagers. Without it,
the plots test gossip at four and five. The first successful gossip tick
varies. The remaining rows cover an iron repair, shearing, snowballs, the
trader's drink at night and by day, offers and a four tick despawn. Drink
times start when item use begins.

Keep `stock.nbt` beside `mobs.txt`. The replay compares all nine seed 42
offers in order, including the item components, stack sizes, prices and use
limits. The trader plots also check return after displacement, flight from a
zombie and panic after a hit. Each avoidance goal gets a threat half a block
inside and outside its range. Drink times count the trader's own ticks.
The replay accepts the observed 32 to 36 ticks.

The defender plots try 40 summons on each surface, including a stepped hill
and a field of single-block pits. The last column counts summons below the
roof on the glass and leaf plots, or below the usual floor elsewhere.
The plots also measure which distances provoke a
defender, the mean velocity of 400 snowballs over six blocks, and the lift
from an iron golem hit. Build both patterns in all six directions and check
the spawn position, cleared blocks and Hired Help. The snow plots use glass,
leaves, ice and a Nether visit.

Each of seven biomes gets 256 natural and 256 command spawns. Compare the
set of professions and the saved type, then cure a reloaded sample from each
group. The farmer plot checks the cure advancement as well as the discount.

## Portal travel

Run `tools/mob-probe/run.sh <directory> portals` with a fresh directory.
Set `GLOWBERRY_PORTAL_TRACE` to its absolute `mobs.txt` path when running
`cargo test -p glowberry-server --lib game::portals`. The replay checks
the first destination tick, position, velocity, facing and saved cooldown
for ten entity types. It accepts specific differences in the source step
for a pig with AI disabled, boat drag, cart and thrown item angles and
TNT gravity.
The save test also checks a cow carrying a pig through perpendicular gates
and reopens both dimensions before and after the move.

The probe advances the source alone so arrival motion is visible before
the destination ticks. The `end-` and `gateway-` cases cover non-player
arrivals. The `player-` rows give the tick, dimension, position and cooldown
of a creative player travelling alone. A gateway leaves an arrow with one
tick of cooldown and a dimension change leaves it with two. Each row gives the case, tick, side, type, position,
velocity, yaw, pitch, cooldown and passenger flag. A projectile or falling
block crosses on tick one. The other roots cross on tick two. A player rides
through with the pig and reduces its cooldown from 300 to 10 ticks. A cow carries its saved lead through the portal. The disabled rule leaves the pig in the
source with a cooldown. The last three plots cover the End platform, world
spawn and a return through the Nether near a 16 block wide world border.
Glowberry uses the fixed world border and waits across ticks for cold chunks.

Use fresh directories for the additional plots.

```sh
tools/mob-probe/run.sh "$ref/review" portal-review
tools/mob-probe/run.sh "$ref/leash" leash-long
GLOWBERRY_PORTAL_REVIEW="$ref/review/mobs.txt" GLOWBERRY_PORTAL_LEASH="$ref/leash/mobs.txt" cargo test -p glowberry-server --lib game::portals
```

The short plots check an arrow crossing lava in one step (299 fire ticks
left), both leads, a pig riding a cart and a portal only the rider touches.
Stone at y -45 over spawn puts the returning pig at y -44. The long plot
records changes over 400 ticks of both levels. Both cows arrive on tick
two. The player’s cow has a saved UUID but no attached holder and drops
a lead at its feet on tick 102. The other cow recreates a knot at the
saved coordinates. With no fence there the knot disappears on tick 103
and the cow drops its lead on tick 104. Reloading the cows restarts
the timers in the replay.

### Destination chunks

Run `tools/mob-probe/portal-residency.sh <new directory>` to measure
a dedicated server with only the source forced. This accepts the Minecraft
EULA for the temporary world. A tick function samples a Nether item and
the loaded status of chunk (0, 0) for 1,500 ticks at normal speed.
The first and last sightings in one run were ticks 6 and 394. The last
item age was 324. Timing varies with chunk preparation. The separate
`residency` plot advances levels by hand and cannot measure ticket expiry.
Pass `warm` as the second argument to prepare the Nether and build the
exit before releasing the destination force load. With that setup the
item was visible from tick 3 through tick 309 and reached age 307.

Glowberry holds the exit chunk and its eight neighbours for 300 ticks
from the last arrival. The usual unload pass runs every 20 ticks. The
replay checks age on each tick with and without a second arrival, then
checks that the item unloads and the empty Nether closes.

## Bats

Run these commands with a fresh recording directory.

```sh
tools/mob-probe/run.sh "$ref/bats" bats
tools/mob-probe/run.sh "$ref/flight" bat-flight
GLOWBERRY_BAT_TRACE="$ref/bats/mobs.txt" \
GLOWBERRY_BAT_FLIGHT="$ref/flight/mobs.txt" \
cargo test -p glowberry-server --lib game::mobs::bat
```

The first 14 rows check which ceiling states support roosting. The next
nine compare incoming speeds of 0, 0.002 and 0.004 on each axis. Dying bats
and bats with AI disabled lose drift below 0.003. A passenger loses all
incoming velocity, steers and returns to its seat.

A natural bat starts beneath a stone ceiling. The player moves to four
blocks away, then either approaches to three blocks, removes the roof or
leaves the bat to take one point of damage. The replay checks dimensions,
health, age, tracking range, the empty hand interaction, position and motion
through the roost, the saved `BatFlags` byte and metadata field 16, then drops
and experience. A listener records level events and sounds each tick. Approach
and loss of support send event 1025. A hit plays only the hurt sound.

Four bats fly for 300 ticks each in open air. The replay infers the direction
of steering on each axis from the displacement and previous velocity. It checks
position, velocity and unwrapped yaw every tick without requiring the two
servers to choose the same random targets. The [spawn probe](../spawn-probe/README.md#bats)
checks the ambient packs and the [despawn recording](../spawn-probe/README.md#natural-categories-and-ordinary-spawners)
checks distances and idle rolls.

## Rabbits

```sh
tools/mob-probe/run.sh "$ref/rabbits" rabbits
tools/mob-probe/run.sh "$ref/gardens" rabbit-gardens
tools/mob-probe/run.sh "$ref/farms/spectator" rabbit-gardens spectator
tools/mob-probe/run.sh "$ref/farms/creative" rabbit-gardens creative
GLOWBERRY_RABBIT_FARMS="$ref/farms" \
GLOWBERRY_RABBIT_TRACE="$ref/rabbits/mobs.txt" \
GLOWBERRY_RABBIT_GARDENS="$ref/gardens/mobs.txt" cargo test -p glowberry-server --lib rabbit
```

The short plots isolate the bite with young carrots, ripe carrots and ripe
carrots with `mob_griefing` disabled. A bite takes one stage and the break
event carries the previous state and crop position. The saved delay falls
by zero to two each tick. Individual draws differ on the shared game stream.

The original 250 garden plots tick the level with a spectator watching. The probe
silences random ambient sounds and records the bounds of the rabbit's
private random draws (zero for a float). The replay regenerates them from
the seed and supplies the search, stroll and hunger rolls to the usual
mob tick. Live games use the shared game stream.

The rabbit searches square rings at its level, then above, then below.
A raid checks reach on the search tick and again on the intervening tick
before the next goal update. The target survives even if the rabbit was
airborne and could not start a path. In the creative run, `seedq1050`
searches at tick 478 and bites at 479. A bite within one block of the
crop centre leaves navigation running. A diagonal neighbour can still
need a hop, as in `patchF522` at tick 1333. A path can also stop one block
short. The two-carrot choice ends at (11.12, 11.12) with a bite on the
next search at tick 366.

After a bite the rabbit waits ten goal updates. The next search rolls
another 200 to 399 ticks even while the rabbit is full. In `patchThree`
the first bite at tick 0 leads to a search at 22, a second bite at 324,
a search at 346, a hop at 708 and the last bite at 1032. `patchRegrow`
ripens one carrot every 100 ticks. Other patches vary spacing and the
phase of the goal updates.

On each eligible goal update a 1 in 60 roll samples ten possible stroll
destinations. Finding one interrupts the raid path. In mid-air the rabbit
loses the route and coasts. On the ground it can take shorter hops towards
the new point. With only a spectator nearby the rolls stop after 99 ticks.
The straight and diagonal approaches each run seeds 0 to 99 until the
first bite or 1,200 ticks. On the straight approach 45 rabbits left the
direct route and one bit. On the diagonal 43 left it and 73 bit.

The farm runs repeat 368 plots with a spectator and with a creative player
22 blocks from the centre. Each run covers three starts for seeds 1000 to
1099, 38 patches with different spacings and heights, and 30 seeds on a
5 by 5 field. The creative player keeps strolls active within 32 blocks.
A stroll sample directly above farmland fails even if the soil is bare.
A sample inside the soil can still rise to the surface. In `seedp1004`
at tick 893 the only supported sample is above farmland.

The replay compares crop ages, remaining delay, sounds and events exactly
on every tick. It checks position and velocity to 0.00001 per axis and yaw
to 0.001 degrees. After sampling a stroll, rounding the heading to 16 bits
can accumulate small errors. The limits then rise to 0.0001 per axis and
0.01 degrees in flight. On the ground the yaw limit after a stroll is
0.02 degrees because a small position difference changes the bearing more
as the rabbit slides past a waypoint. On exact reversals the replay accepts
either 90 degree turn and checks that the headings agree on the next tick.
The probe records when the watcher gains or loses sight of a rabbit from
the add and remove packets. The replay uses those changes to check which
jump events the watcher receives.

The flight plots check whether the rabbit flees a player, wolf or husk
within 40 ticks, with a cow as the control. They do not compare escape
directions. The server steers away from the nearest threat while vanilla
samples escape points on the rabbit's private stream. Rabbits don't run from
foxes. Other plots check feeding, possible sets of
drops from unassisted adult and baby deaths, saved coats and delays, and
offspring frequencies for white and gold parents. The server test closes
and reopens a world after the first bite.

## Base attributes

The `attributes` mode creates every summonable living entity with the command
spawn reason and loads an empty compound, equivalent to supplying `{}` to
summon. This includes mannequins, which vanilla does not classify as mobs.
This applies size defaults for slimes and magma cubes without rolling spawn
bonuses. Each line gives the mob id and every present attribute's base value
before modifiers.

```sh
work="$(mktemp -d)"
tools/mob-probe/run.sh "$work" attributes
GLOWBERRY_MOB_BASES="$work/mobs.txt" cargo test -p glowberry-server --lib mob_bases_match_vanilla
```

The replay requires a row for every mob registered by Glowberry. It checks
exact values, distinguishes absent attributes from zeroes and verifies the
knockback multiplier used for hits. The regional spawn probe covers bonuses
applied after these defaults.

## Spawn eggs and name tags

Run `tools/mob-probe/run.sh "$ref" utility` in a fresh reference directory.
Set `GLOWBERRY_UTILITY_TRACE` to its `mobs.txt` and run
`cargo test -p glowberry-server --lib utility_matches_vanilla`.

Each hand starts with two items in survival, creative and adventure. Rows
give the item and target, remaining count, use statistic and resulting mobs.
Top and side clicks measure height over slabs, snow, fences and grass. Air
clicks compare water, lava, flowing water and a miss. Configured eggs test
the entity type, health, AI, name and rotation. Repeat clicks check cooldowns
on blocks, water and mobs.

The mob plots check offspring, trading with matching and mismatched eggs,
and naming a leashed cow, saddled pig, horse, tame wolf and villager. Named
and unnamed zombies and tagged creepers face 650 despawn checks beyond the
despawn radius.

Run `tools/mob-probe/run.sh "$ref" egg-use` in a fresh directory and set
`GLOWBERRY_EGG_USE` to its `mobs.txt` for `egg_use_matches_vanilla`.
Ground clicks produce lone zombie horses. Husks and drowned skip their
mounted groups, while spiders and striders can still take riders.

The [spawner plot](../spawn-probe/README.md#spawn-eggs) records the block
entity separately. Run `tools/azbot/run-e2e.sh utility <server> <bot>` for
the survival inventory and name metadata check.

### Egg components

Run `tools/mob-probe/run.sh "$ref" egg-components` in a fresh directory.
Replay with `GLOWBERRY_EGG_COMPONENTS="$ref/mobs.txt" cargo test -p glowberry-server --lib egg_components_match_vanilla`.
The plot replaces the player's held item through the command parser and
saves each mob before its first tick. The 26.4 component registry has
30 paths containing a slash, all in the Minecraft namespace.

| Component paths | Result on the matching mob |
| --- | --- |
| `axolotl/variant`, `parrot/variant`, `llama/variant` | Numeric `Variant`, including trader llamas |
| `horse/variant` | Low byte of `Variant`, leaving the markings alone |
| `fox/variant`, `mooshroom/variant` | `Type` |
| `rabbit/variant` | `RabbitType`, including 99 for evil |
| `salmon/size` | `type` |
| `tropical_fish/pattern`, `tropical_fish/base_color`, `tropical_fish/pattern_color` | Low two bytes, third byte and high byte of `Variant` respectively |
| `sheep/color`, `shulker/color` | `Color` |
| `cat/collar`, `wolf/collar` | `CollarColor`, even when wild |
| `cat/variant`, `chicken/variant`, `cow/variant`, `frog/variant`, `pig/variant`, `wolf/variant`, `zombie_nautilus/variant` | `variant` |
| `cat/sound_variant`, `chicken/sound_variant`, `cow/sound_variant`, `pig/sound_variant`, `wolf/sound_variant` | `sound_variant` |
| `villager/variant` | `VillagerData.type` on villagers and zombie villagers |
| `painting/variant`, `cushion/color` | No matching egg. Tested on a creeper alongside every other component |

A direct summon with `{components:{"minecraft:sheep/color":"red"}}` leaves a white sheep.
Invalid names fail in the item command. A creeper ignores all of these
components and a mooshroom ignores the two cow components. Hand and
dispenser agree, including when `entity_data` supplies a conflicting
field and wins. Unknown registry names for the cow’s coat and voice leave
the egg choice intact. Malformed sheep colour, fox type and villager data
instead give the default. A spawner keeps only the id from the egg. On a matching
adult that gives young, the baby takes the component and ignores the
conflicting data. The replay checks the chosen part of a packed value
and the whole field when the item fixes it.

## Item edges

Record and replay `item-edges` with `tools/replays.sh`. It pins a fox and
chicken at two distances and records the first bite within 200 ticks.
The remaining rows cover saved component decoding, creative slot bytes
before and after decoding, and reach modifiers on Creative join and
respawn. A tool rule requires a positive finite speed, including positive
subnormal values. The default mining speed accepts NaN.

## Paintings

Use a fresh directory. The last pair stays on the wall so the same run
also supplies a vanilla entity region for the save codec.

```sh
ref=$(mktemp -d)
tools/mob-probe/run.sh "$ref" paintings
GLOWBERRY_PAINTING_TRACE="$ref/mobs.txt" GLOWBERRY_VANILLA_WORLD="$ref/worlds/mobs" \
    cargo test -p glowberry-server --lib -- paintings vanilla_entity_nbt_survives_the_server_codec
```

Each face gets four attempts on each of five walls. The first four walls
are squares of side one to four. The fifth has a block in front of the
canvas. Each row records the face, layout, level seed and remaining stack.
A successful placement adds the painting's choice seed, saved NBT, variant,
spawn bytes after the id and UUID, metadata for id 1 (or `-`), stack after
a second click, ticks to support loss, drop type and position. The entity
has its own random source. The probe recovers its choice seed from the
next two draws so a fresh recording can replay the exact tie break.

The six `fixed` rows try a named variant on a single block and on the full
wall, including Earth, which the placeable tag excludes. They record the
stack count, the placed variant and the dropped stack's wire bytes.

The `use` rows click interactive blocks and stone with a painting or a
frame, standing and sneaking. Each records the remaining count and, on
placement, how many ticks the entity lasted, up to 110. Only the stone
support is removed. The `inline` row tries a two by two Earth supplied
directly on a single block. The `overlap` row tries a painting over a
frame and checks whether the next level random draw is unchanged.

The last two rows record the tick and x coordinate of each drop in level
order. Both supports go before the next tick, in reverse placement order.
The east painting still drops first on tick 101.

## Armour stands

`script` runs the plots in the files it is given and writes one recording
for each. Pass full paths, because the probe runs in the output directory.

```sh
ref=$(mktemp -d)
tools/mob-probe/run.sh "$ref" script "$PWD"/tools/mob-probe/stands/*.txt
GLOWBERRY_STAND_TRACE="$ref" cargo test -p glowberry-server --lib stands_match_vanilla
```

Alice stands beside each plot and Bob watches. Every step records the
stands' saved NBT and position, what each client was told about them, the
drops, sounds, particles and game events, and both players' stacks. `each`
repeats its steps for every word before the bar, in place of `$`. The
replay reads the steps back from the recording. Set `GLOWBERRY_STAND_FAULTS`
to a file for the full list of differences.

The `flight-edge` replay compares a short view with a longer one at the
same simulation distance. `limits` records, along positive X, whether each
chunk ticks entities, is loaded and has reached Alice. `simulation` changes
the simulation distance independently of `view`. Use `force_square` to
wait for a larger ticking square. That wait itself can advance the level.

The `contacts` replay follows non-mob movement one tick at a time. Record
twice with `tools/replays.sh record "$ref" contacts` in fresh directories
and run `tools/replays.sh run "$ref" contacts` for each. In
`contacts/movement.txt`, `travel` records position, velocity, fall distance
and ground contact after each tick, alongside both viewers' packets.
`phase` records the low two bits of the entity ID so the replay can match
the dropped item's four-tick rest cycle. `seedhook` sets the hook's random
seed before it enters the water. `edge` places the side of each body at
the same distance from honey, regardless of its width.
Use `reload e1` to save and recreate the entity in the same scene. Its
new label is `e2`. Put plots that use `improved` last, as it enables
experimental minecart movement for the rest of the run.

The replay checks the order and type of movement and velocity packets on
each tick for both viewers, including the velocity values. Recordings with
the `cart_steps` marker also cover improved minecart steps. Pairing before
`travel` must leave the tracker clock alone. Use `GLOWBERRY_CONTACT_PACKETS`
with a fresh file path to list packet differences by plot, tick and viewer.
For late joins, put `pairing_bytes` at the start of a script to record
the spawn packet bytes, including packed velocity. During `freeze true`
the tracker still advances on each `travel` tick. Use `freeze false`
before starting the next plot. Strict fills must go through the command
path. Clearing the previous plot can still leave scheduled fluid ticks.

The `hazards` replay uses the same two clients. Run
`tools/replays.sh record "$ref" hazards` twice with separate directories,
then `tools/replays.sh run "$ref" hazards` for each. Keep the scripts in
order so the fire spread rule carries over. Each `hazards N` step adds a
`D` row per live entity per tick, including loose stacks, and an `end`
row even when nothing survives. Read health, fire ticks, position, motion,
fall distance and item data after the entity type. Bob's packets distinguish
a saved fire timer from flames a client can see. The `late` row records
the shared flags in the non-default metadata used for a new viewer.
The stuck arrow and returning trident plots check these against the
server’s pairing packets each tick.

The replay follows the first subject through destruction, checks the
initial drop order before scatter moves the stacks, and checks fire flag
changes, entity events and hazard sounds. The short fuse of a TNT cart
varies, so compare the priming event and sound on the first hit. Later
lightning flashes vary too. The strike plots cover the first two ticks.
The cactus overlaps the edge of an item without trapping it inside the
solid part, which would push it away in a random direction.

In the stand and display scripts, `sweep` gathers loose items and experience
orbs at separate fixed positions before killing all non-players. A bouncing
trident and a pushed pig are also moved after their motion has been recorded.
This keeps random positions out of the death events during cleanup. The
recording contains the commands themselves. Players collect the random number
of orbs from a thrown experience bottle before the stand is killed.

| Script | Covers |
| --- | --- |
| `place` | Facing, faces, landing blocks, room and entities in the way |
| `use`, `slots` | Which slot a click reaches, swaps, locks, names and game modes |
| `hit`, `harm` | Hits, weapons, fire, blasts, projectiles and drops |
| `physics` | Falling, fluids, bubble columns, pistons, carts and seats |
| `data` | Summoned NBT, poses, flags, attributes and effects |
| `dispense` | Placing and dressing from a dispenser |
| `more`, `around` | Worn enchantments, potions, lightning, death effects and what blocks building |

The replay makes the script's `/data` and `/item` edits itself. The
[contact plots](#placement-and-contact) cover honey, Wither roses,
summoned projectiles and fishing hooks.

## Sulphur cubes

The scripts in `cubes` run the same way:

```sh
ref=$(mktemp -d)
tools/mob-probe/run.sh "$ref" script "$PWD"/tools/mob-probe/cubes/*.txt
GLOWBERRY_CUBE_TRACE="$ref" cargo test -p glowberry-server --lib cubes_match_vanilla
```

In a separate knockback-only check, give the stationary attacker
`iron_spear[kinetic_weapon={delay_ticks:1,damage_conditions:{min_relative_speed:100.0,max_duration_ticks:225},knockback_conditions:{min_speed:0.0,max_duration_ticks:135},damage_multiplier:0.95}]`.
A laden cube plays its hit sound on ticks 2 and 12 without moving. Each
contact wears the spear. The combat test loads those conditions from the saved stack and starts
use through the main hand.

Set `GLOWBERRY_CUBE_FAULTS` to a file for the full list of differences.
`rules` tries 64 seeds to see whether one may spawn in a block. `move` is a
step the client reports.

| Script | Covers |
| --- | --- |
| `items` | Sizes, feeding, putting blocks in, shears and spawn eggs |
| `roll` | How each kind of block rolls, falls, floats and bounces |
| `spears` | Charging across the speed threshold, striking off centre and hitting moving and invulnerable cubes |
| `hits`, `shove` | Hits from every angle, and being walked into |
| `shots`, `harm` | Projectiles, blasts, other mobs, damage, death and splitting |
| `contact` | Hot and cold blocks, sticking, leads and seats |
| `frost` | Sliding off stone onto water or existing ice at several speeds, including airborne crossings |
| `pickup` | Blocks and slimeballs on the ground |
| `tnt` | Fuses, power, fire and the blast |
| `flowers` | Golden dandelions on a baby cube and calf, their saved age, lock, the player’s remaining stack and the particles during courtship |
| `commands` | Body slot acceptance, stack counts, events and equipment sent to both viewers by `/item` and `/loot` |
| `charge` | A fire charge dispensed inside a cube or cow passes through it |
| `early` | What a block does before the cube's first turn with it |
| `bucket`, `dispense` | Buckets by hand and what a dispenser can do |
| `place` | Where one can spawn |

An empty cube hops at random, so the replay then checks everything but where
it is. Known differences:

* Vanilla's server moves a player who walks into a cube as well. Glowberry
  leaves that to their client.
* A fireball that nobody shot throws a cube the right way but up to 40 per
  cent too far.
* A zoglin only hunts players here, so it leaves cubes alone. Mobs pass
  through boats instead of standing on them.
* A meal leaves nothing in `ForcedAge`, as with every baby animal.

## Sulphur springs

The scripts in `springs` run the same way, in about two minutes:

```sh
ref=$(mktemp -d)
tools/mob-probe/run.sh "$ref" script "$PWD"/tools/mob-probe/springs/*.txt
GLOWBERRY_SPRING_TRACE="$ref" cargo test -p glowberry-server --lib springs_match_vanilla
```

`watch` follows the blocks, block entities and movement in a box and prints
the game time, because springs count in whole seconds of it. `grid` fills a
box with still entities and draws which ones a tick sets moving. `dizzy` draws
which have an effect after ten. Set `GLOWBERRY_SPRING_FAULTS` to a file for
the full list of differences.

| Script | Covers |
| --- | --- |
| `states` | What the blocks above and below make of a spring, and changes to them |
| `rhythm` | How long springs wait and erupt, by depth and position, and what pauses them |
| `helmets` | Turtle helmet refresh packets and effects_changed criteria on individual ticks above water, submerged and back in air in three game modes |
| `lift` | Fall distance and upward speed for eyes of ender, thrown items, orbs, TNT, displays, markers and pigs at zero or full health |
| `falling` | Saved falls during descent, on landing and in water, including snowballs crossing the surface and starting under water |
| `plume` | How far an eruption reaches, what stops it and what it lifts |
| `gas` | Where the gas gets to, through what, and to whom |

Each spring has a rhythm of its own, which only depends on where it is.
Known differences:

* `/setblock`, `/fill` and `/clone` put a block down as written and leave its
  neighbours to shape it, here as for every block. The scripts place a spring
  before what surrounds it.
* Evoker fangs, end crystals, effect clouds and ominous item spawners
  aren't pushed. Vanilla gives them a speed too.

In the health controls the live pig rises and the dying pig stays still.
The fall distance of the dying pig stays at nine blocks. Only the live pig
gets nausea from the gas. A snowball starting under water uses air drag
on its first tick and water drag from the second.

## Displays, interactions and markers

The same `script` mode runs these plots, about two minutes in all:

```sh
ref=$(mktemp -d)
tools/mob-probe/run.sh "$ref" script "$PWD"/tools/mob-probe/displays/*.txt
GLOWBERRY_DISPLAY_TRACE="$ref" cargo test -p glowberry-server --lib displays_match_vanilla
```

The recordings add each command's result, who rides what, every step on
screen and the criteria a click meets. `view` sets how many chunks each
player sees. Set `GLOWBERRY_DISPLAY_FAULTS` to a file for the full list of
differences.

| Script | Covers |
| --- | --- |
| `common`, `transform`, `contents`, `text` | Every summoned field, whole, partial and broken |
| `edits` | `/data`, `/tp` and `/rotate` on one that clients can already see |
| `interact` | Clicks and hits, by game mode, held item and distance |
| `marker`, `boxes` | Selectors, sizes, eyes and item slots |
| `around` | Riding, blasts, pistons, fluids, projectiles and other surroundings |
| `portal`, `range` | Portals and how far off each kind is shown |
| `odd` | Places past the edge of the world, numbers that aren't real, and saved fields of the wrong type or that nobody knows |

`odd` needs numbers and saves that no command can write. `store` puts NBT in
the storage `probe:odd`, with `"NaN"` and `"Infinity"` in a list turned into
those numbers. `load` reads an entity as from a chunk and records what a save
would hold of it. `peek` records the same for one already there. Lines
starting with `M` hold a failed command's message.

Record `around` in a run of its own: scripts after it in the same run can
come out wrong. The replay allows for these differences:

* A field, block, item or text only another server knows stays in the save,
  where vanilla drops it.
* Vanilla tells clients about a place that is no number. In Glowberry they
  keep the last real one, or lose the entity if x or z is the bad axis.
* Lightning counts up `Fire` on an entity that can't burn. Glowberry leaves
  it alone.
* Vanilla sends a negative zero rotation after taking a matrix apart.
* A selector's box can miss an interaction with a negative size.
* Text whose `nbt` path stops halfway, such as `Hea[`, makes vanilla refuse
  the summon. Glowberry shows nothing instead.

`entity_text` covers text that reads the data of entities and players:
paths, `interpret`, `plain`, `separator`, several sources at once and text
that reads itself.

## Mannequins

The same mode again, about four minutes if the scripts run one after another.
Several can run at once, each in a directory of its own:

```sh
ref=$(mktemp -d)
tools/mob-probe/run.sh "$ref" script "$PWD"/tools/mob-probe/mannequins/*.txt
GLOWBERRY_MANNEQUIN_TRACE="$ref" cargo test -p glowberry-server --lib mannequins_match_vanilla
```

`GLOWBERRY_MANNEQUIN_TRACE` can also name one recording. Set
`GLOWBERRY_MANNEQUIN_FAULTS` to a file for the full list of differences.

| Script | Covers |
| --- | --- |
| `data`, `odd` | Every summoned and loaded field, whole, partial, broken and unknown |
| `edits` | `/data`, `/item`, `/attribute` and `/rotate` on one that clients can see |
| `physics` | Falling, surfaces, fluids, pistons, pushing, gliding, beds and `immovable` |
| `hit`, `harm`, `death` | Hits, armour, damage types, fire, blasts, projectiles, statistics and drops |
| `use`, `around` | Clicks, dispensers, leads, riding, effects, sleep and other surroundings |

Mannequins hit by something that has no place are knocked in a random
direction, so those in the scripts have full knockback resistance. The replay
leaves out plots with chunks to load, cramming or a player pushing, and allows
for these differences:

* Carts don't run into mobs in Glowberry yet. The scripts leave out wither
  roses, dragon fireballs, shulker bullets and llama spit from nobody, which
  don't act as vanilla's on any mob.
* Clients hear about the speed of an immovable one a tick later.
* An effect with an unknown id is dropped, as for every mob.

## Selectors

`selectors/selectors.txt` runs every selector argument over plots of
entities, about a minute in all. A step `select <who> <x> <y> <z> <selector>`
records whom it finds, in order, or the error:

```sh
ref=$(mktemp -d)
tools/mob-probe/run.sh "$ref" script "$PWD"/tools/mob-probe/selectors/selectors.txt
GLOWBERRY_SELECTOR_TRACE="$ref/selectors.txt" cargo test -p glowberry-server --lib selectors_match_vanilla
```

The replay skips two `nbt` compounds that never end, where vanilla names a
different mistake, and volumes so wide that vanilla's own search fails.

## Cushions, paintings and frames

The same `script` mode runs these plots:

```sh
ref=$(mktemp -d)
tools/mob-probe/run.sh "$ref" script "$PWD"/tools/mob-probe/decor/*.txt
GLOWBERRY_DECOR_TRACE="$ref" cargo test -p glowberry-server --lib decor_matches_vanilla
```

A run given a few scripts at a time can share the wait with others. Set
`PROBE_DISCARD=1` to drop the world as soon as the scripts end. Set
`GLOWBERRY_DECOR_FAULTS` to a file for the full list of differences.
`reload <entity>` saves one and loads it again as a chunk would. `B`, `N` and
`T` lines are the blocks a script watches, their data and their pending
ticks. `Z` lines hold the statistics a step changed and `C` lines the criteria
it met. The replay compares all of these. The top of `game/tests/decor.rs`
lists the lines it leaves out and why.

| Script | Covers |
| --- | --- |
| `cushion-place`, `cushion-heights`, `cushion-fit`, `cushion-bowls`, `cushion-near` | Every colour, where one can lie and for how long, and what its item hands on |
| `cushion-sit`, `cushion-walk` | Sitting down, getting up and changing seats |
| `cushion-break`, `cushion-around` | Hits, damage types, blasts, fire, pistons, fluids, lightning and dispensers |
| `cushion-data`, `painting-data` | Summoned, edited and loaded fields, whole and broken |
| `cushion-void` | Falling out of the world, with and without somebody on it |
| `frame-use`, `frame-break` | Six faces, rotations, game modes, lost supports and protection |
| `frame-comparator` | What a comparator reads from a frame, past which blocks and beside what else |
| `frame-heard` | Which comparators hear of a change to a frame, and of which changes |
| `landings` | Whose landing sculk hears and which blocks muffle it, for hooks and every other projectile |
| `shots-*` | Every projectile at each of them, by who fired it and under each game rule |

A bottle releases its orbs a quarter block out from the impact face. They
fly away from that face, with speeds up to 0.2 horizontally and 0.4 vertically.
A wall hit can send them downwards. The replay takes the random orb amounts
and velocities from the launch rows and checks the launch point. The game
then runs the flight, ground vibrations and sensor ticks.

Vanilla takes no painting variant written out in place of its name. Where it
finds one, it keeps the variant it had or falls back on `minecraft:alban`.
An unknown name with or without a namespace and a missing name all display
and save as `minecraft:alban` on vanilla. Glowberry displays the same canvas
but saves an unknown name unchanged until the variant is edited, so a pack
can be removed and restored without losing its paintings.

### Fixture interactions

Run `tools/replays.sh record "$ref" fixtures` and then
`tools/replays.sh run "$ref" fixtures` in a fresh directory outside the checkout.
The recording goes under `$ref/fixtures`. Set `GLOWBERRY_FIXTURE_TRACE` to that
directory to run `fixtures_match_vanilla` directly.

* `transfers` records boarding a cart or boat, trying an occupied seat and
  changing to a mount, including an untamed horse and a camel's second seat.
* `attachments` watches a lamp behind a switch removed by setblock or fill,
  an empty lectern with its book flag set, the block a piston pushes and
  where a click on the top or rim of a bell puts a held block.
* `hanging` follows teleports, rotations, data edits, reload sounds, burning arrows,
  pulls and the vibration at the angler. `Alice line x y z` sets the speed of
  Alice's hook so that a small change in the cast cannot make it miss.
* `return` compares the owner's hand after a summoned Loyalty trident returns
  with pickup disabled and enabled.

## Shulkers and dragon's breath

Run `tools/mob-probe/run.sh "$(mktemp -d)" shulkers` twice. Set
`GLOWBERRY_SHULKER_TRACE` to either run's `mobs.txt` for the lid, flight and
bottle reach replays. Compare geometry, velocities, health and radii across
runs. UUIDs and individual random choices can differ.

The shelf records support changes, the moving bounds, a pig on the lid,
passengers, idle and combat peeks, arrows, dyes and a coloured egg. A fresh
summon has zero armour. Closing adds the saved `minecraft:covered` modifier
for 20 armour. Opening removes it. Even before its first tick a shulker
saves zero motion. Red dye passes through even on the uncoloured shell
(colour 16). Both eggs start facing south.

The lid skips its own vehicle and fellow riders, bullets and clouds. A
player on another boat or at zero health still moves. Compare totals over
256 trials for relocation, copies, shell drops and experience. The `limit`
rows place five neighbours above a fully open lid for 64 hits per height.
At Y 109 they prevent copies. At Y 110 they are outside the search.

The firing lane records a fixed course, a falling shot, a stationary shot,
shield use and hits on a mob, a player and a block. A hit costs four health
and gives 200 ticks of Levitation. A raised shield takes five wear instead.
Both the bullet and the arrow disappear when one shoots down the other.
A trident survives and Loyalty starts its return on the next tick. Eggs,
snowballs, ice balls, pearls and llama spit break a bullet. Bottles and
potions shatter against it without breaking it.
The tracker follows a bullet within eight chunks and sends updates every
three ticks. The `portals` plot also takes one through a quarter turn into
the Nether, where its portal cooldown starts at two ticks.

The bottle plots vary the particles, owner, wait, radius, reach and game
mode. The owner must resolve to a dragon. Each use subtracts 0.5 from the
radius down to zero and emits `fluid_pickup` at the player. The last fields
show the neutral sound and whether `player_interacted_with_entity` matched
a glass bottle and an area effect cloud. The platform
plot checks a blue shulker box with three apples in slot two. The apples
stay inside the dropped box.

## Wither

Run `tools/mob-probe/run.sh "$ref" wither` in a fresh directory. Replay with
`GLOWBERRY_WITHER_TRACE="$ref/mobs.txt" cargo test -p glowberry-server --lib wither_matches_vanilla`.
The player places the last skull upright, flat, sideways and upside down.
The plots include mixed base blocks, wall
skulls, a missing skull, an obstructed corner and Peaceful difficulty.
The recording follows the charge, shots, regeneration through half health,
arrow hits, skull effects and star drop. The replay reloads the boss during
the charge and again at half health. Side head shot times vary between runs.
The idle plot counts black and blue skulls over 4,000 ticks on Easy, Normal
and Hard. The replay allows the blue count to vary by a fifth.

Record `wither-fight` in a separate directory and set `GLOWBERRY_WITHER_FIGHT`
to its `mobs.txt` for `wither_fight_matches_vanilla` and
`wither_idle_matches_vanilla`. A kill on open soil
plants a rose. Occupied ground, stone and disabled mob griefing give an item
instead, even with mob drops off. The damage plots pin the boss in an
obsidian cage and record the first hole, every broken block and the drops.
The first hit starts a 20 tick delay. Griefing is checked at the end.

The targeting plots hold a Wither still and remove each new skull before
it moves. Head metadata identifies the first pig as 1, the second as 2
and a player as 3. The middle head follows the closest target out to 40
blocks. Each side chooses separately within 20 blocks and checks its
target again when due to fire. Compare first shots and repeat intervals
over 256 seeds, along with how often the sides agree. The idle plots use
128 seeds each for zero, one and two hits. Each hit brings both idle blue
skulls forward by three checks, about 44 ticks. The chase plots let
the boss move, change its target's position and lower it through half
health. With the skulls removed there was no dash or contact damage.

Record `wither-fight outcomes` with the mob probe, or use the
`wither-outcomes` replay. It checks what the boss drops when breaking
containers, a lectern and diamond ore, and where a player can plant a
rose. The death plots fire a real skull and count roses with mob griefing
off. Tick zero is the hit, negative one means the victim survived. A
player or pig dying to the effect on tick 21 leaves one rose. On tick
101 the boss has lost credit. The Peaceful plots change difficulty
after launch and tick the skull before the boss can despawn.

The last plots make the target invulnerable after the first side shots,
then introduce a target after 224 idle ticks across 256 seeds. A side
head can fire a random blue skull on the same tick it acquires a target
or fires its first aimed shot.

Use `tools/azbot/run-e2e.sh wither <server> <bot>` for survival placement,
bossbar progress, surviving the spawn explosion and hurting the boss.
The second visit checks the same UUID, a depleted bar and a fresh shot
after a full server restart.

## Frogs, turtles, dolphins and nautiluses

`WildlifeProbe.java` holds these recordings. Each mode takes a fresh
directory. The replay reads all of them from one folder, named after their
modes.

```sh
mkdir -p "$ref/traces"
for mode in frogs frog-hunt frog-breed frog-leaps frog-pool \
    turtles turtle-eggs turtle-home turtle-sea turtle-homing \
    dolphins dolphin-company dolphin-boats dolphin-anger dolphin-treasure \
    nautiluses nautilus-hunt nautilus-rides zombie-nautiluses undead-shells \
    sea-life-feeding; do
  # Ruins only stand in an ocean.
  [ "$mode" != dolphin-treasure ] || export MOB_PROBE_BIOME=minecraft:ocean
  tools/mob-probe/run.sh "$ref/$mode" "$mode"
  unset MOB_PROBE_BIOME
  mv "$ref/$mode/mobs.txt" "$ref/traces/$mode.txt"
done
GLOWBERRY_WILDLIFE_TRACE="$ref/traces" cargo test -p glowberry-server --lib -- \
  mobs::frog mobs::turtle mobs::eggs mobs::dolphin mobs::nautilus
```

- `frogs`, `frog-leaps` and `frog-pool` record idle travel, chosen leaps and
  swimming. Compare mean height and horizontal distance per ten ticks in
  water, first dry landing and time in water over 48 seeds. Record twice
  as routes vary. Set `PROBE_FROG_STEPS=1` for every tick at the edge.
  Pool rows end with the target, speed, pitch, yaw and velocity. A frog paddles at 0.75 towards a submerged cell,
  swims at 1 across the surface and can use 1.5 to reach the bank.
  It looks level again when it stops in water.
  `frog-hunt` times the tongue and the drops of a slime and all three
  colours of magma cube. `frog-breed` follows a carrier to the water and a
  clutch through to tadpoles.
- `turtles` and `turtle-sea` record pace on sand and in water, digging and the
  size of a clutch. `turtle-home` follows 200 gravid turtles until they lay, then
  stranded ones, and loads some on their last ticks of childhood.
  `turtle-homing` holds 400 turtles far from their beach and logs every hop.
  `turtle-eggs` counts cracks through the night and breakage under feet, falls
  and mobs with `mob_griefing` on and off.
- `dolphins` records roaming, surfacing, leaping, drying out and stranding.
  `dolphin-company` places a swimmer, a pod and a dropped toy nearby.
  A stranded dolphin springs up as it lands.
  It throws a toy on the next goal update. The vertical speed follows the
  pitch, with no random lift. The last plot in `event-rates.txt` checks
  whether the item has landed within 15 ticks of being summoned.
  The pool plot counts trials with a dolphin step in 300 ticks. In two
  batches of 256, vanilla stepped in 35 and 51 trials. A route can start
  during the fall and finish in the air cell directly above water. In two
  larger batches vanilla stepped in 173 and 159 of 1,024 trials.
  `dolphin-boats` connects an in-memory packet client and ticks the driver.
  It sends input, paddle and vehicle packets across open water, recording
  both positions and the gap every ten ticks. Across two runs of 48 seeds
  per course, dolphins finished 8.3 and 8.4 blocks from a boat rowing at
  0.2 blocks per tick, usually ahead of it. Coasting gave 8.4 and 8.0.
  Starting six blocks away left a gap over 31 blocks in both runs.
  Other courses vary speed, reverse, start late, stop or lose the driver.
  `dolphin-anger` strikes one, alone or with a friend, then moves the attacker
  about, swims a bystander past it and counts who gets grace.
  With the attacker still, a grudge ends once the dolphin has wandered off, so
  those cases use 48 seeds. Ours lasts 50 to 90 ticks longer than vanilla's 220.
  `dolphin-treasure` follows a fed dolphin to an ocean ruin.
- `nautiluses` records roaming, rams, taming, feeding, growth and time on deck.
  `nautilus-hunt` watches for a target, dash and first hit over 600 ticks.
  It checks sight at the start and includes puffed and unpuffed fish
  beside wild adults of both kinds. Two runs of 48 seeds in each of nine
  cases saw no target, dash or hit, including the cod control.
  `nautilus-rides` drives a saddled one through each input, a dash and its rest.
  `zombie-nautiluses` tames and rides the undead kind and lists its coats.
  `undead-shells` puts both kinds through Peaceful, dry land and daylight and
  measures how far they stray, wild, tame and saddled.
- `sea-life-feeding` offers food to adults, babies and those carrying eggs. It
  also uses every spawn egg on an adult of its own kind.

Roaming, digging and choice of target are random, so their replays compare
means with an allowance of five standard errors, up to a cap. The digging one
also compares the middle time, since most turtles lay within a few ticks of
one another. Java's first draws hardly change between nearby seeds, so the probe
scrambles each seed before using it. Damage, food, drops, dash timing and riding speeds have to match
exactly.

`turtle-raid`, `dolphin-play` and `dolphin-grudge` were used for constants and
have no replay. Natural packs are in the
[spawn recording](../spawn-probe/README.md#aquatic-mobs). Run
`tools/azbot/run-e2e.sh sea-life <server> <bot>` for a tadpole growing up, a
hatching clutch, the dolphin's grace and a nautilus ride.

### Shore

Run `tools/replays.sh record "$ref" shore` and `tools/replays.sh run "$ref" shore`.
For a direct run, point `GLOWBERRY_SHORE_TRACE` at the resulting
`shore/mobs.txt` and filter the server library tests by `shore_`.

The probe uses each of the three foal eggs on an adult and measures the
young. It times the first fire on a stationary zombie horse, with and without
equipment. A separate plot moves a horse, camel, cow or chicken across a right angle
and the last cell of a route. The distance is measured from the cell centre,
even for a mob aiming half a block beyond it.

On dry ground beside water the probe watches a zombie nautilus for 400
ticks, idle, given a destination on land or carrying a drowned targeting
a player on shore. It counts ticks with a route and records the furthest
distance travelled over 24 seeds per case.

In open water it records the first 40 ticks of a riderless nautilus on a
straight course and checks persistence after each offer to a fresh mob.
Turtles carrying eggs choose their first destination 12 or 64 blocks from
home. A dolphin faces a swimmer nine blocks away, alone or with two others.
The test player clears the effect each tick so every renewal is visible.
Compare the first ten ticks of travel and the number of ticks granting grace
over 400 ticks, averaged across 64 seeds.

## Guardians

Run `tools/mob-probe/run.sh "$ref/diver" guardians` in a fresh directory.
The diver starts eight blocks away in a covered pool. Both guardians
start with a target so the trace separates charge time from target selection.
It records base attributes, tick-by-tick beam visibility and health, beam
damage across Easy, Normal and Hard with and without diamond armour,
close-range targeting and line-of-sight aborts (held in place, so that a
stroll can't settle them), spikes across difficulties
(stationary, moving, arrow and lethal hits), elder Mining Fatigue timing,
range, silent flag, existing-effect thresholds and game modes, twelve ticks
on land (height, vertical velocity, air supply and moving flag), player kill
drops, experience and Peaceful despawning.

```sh
GLOWBERRY_GUARDIAN_TRACE="$ref/diver/mobs.txt" cargo test -p glowberry-server --lib guardian_attacks
GLOWBERRY_GUARDIAN_REVIEW_TRACE="$ref/review/mobs.txt" cargo test -p glowberry-server --lib guardian_review_matches_vanilla
GLOWBERRY_GUARDIAN_BOXED_TRACE="$ref/boxed/mobs.txt" cargo test -p glowberry-server --lib guardian_boxed_matches_vanilla
```

`guardian-review` adds seeded idle and hit-triggered swimming checks,
overlapping beams from two guardians, strafing, leaving follow range,
squid targets, stronger Mining Fatigue edge cases, Thorns armour against
beams and spikes, flopping in rain, follow-up melee hits, extra
sky-through-water blocks and how long the beam outlasts its hit. Vanilla runs
30,000 seeds of that and Glowberry 3,000. `guardian-boxed` hits a guardian boxed into a
single water cell and refills the pool 6 or 40 ticks later to confirm
that a failed forced stroll is dropped after one search attempt.

Use `tools/azbot/run-e2e.sh guardian <server> <bot>` for a live pool test
covering the beam, thorns, kill and elder Mining Fatigue.

## Motion with AI disabled

`noai-motion` follows four pigs for four ticks. One stays in mid-air.
One keeps its horizontal and vertical knockback without moving. A piston
moves the third on both halves of its stroke. The last picks up 0.014
blocks per tick of speed in a current without changing position. Run
`tools/replays.sh record "$ref" noai-motion noai-push` and replay both
with `tools/replays.sh run "$ref" noai-motion noai-push`.

## Chase and melee timing

`chase` starts a wolf, an iron golem or a zombie eight blocks from its
target, with the attacker yet to settle on the stone floor. Each of 64
seeds records the goal update phase, target, first step, first two hits
and the victim's final x. A villager with AI disabled stays put. In
`shove` it has AI but no walking speed, so a hit can move it. In
`recovery` the attacker takes a 0.6 knockback after its first hit.
`player` leaves the zombie to find a survival player over 512 seeds.

Wolves and zombies usually start on tick 21 or 22. Golems can start
walking more slowly in the meantime. Finding the player takes about
nine ticks on average, moving towards them about 23. Run
`tools/replays.sh record "$ref" chase` and `tools/replays.sh run "$ref" chase`
to compare the means.

The `melee-waits` replay starts grounded attackers at midnight. Each
`wait` row gives the plot, seed, first target, first step towards the
player, leap, switch to a bow, switch back to a sword and return to
melee speed. Zero means unseen. The player looks away as soon as the
enderman targets them. Spiders start three blocks away. For skeletons
switch weapons two ticks after the first step and back after four or
24 ticks with the bow. Compare the share starting on ticks 21 or 22,
leaping before tick 20 or returning to melee speed on the first eligible
goal update over 128 trials per plot.

The `stroll-waits` plot hits a silverfish, hoglin or zoglin from eight
blocks away on tick 7. It cancels the initial knockback and records the
target, navigation destination and position for 22 ticks over 256 seeds.
Disable mob griefing so the stone floor cannot swallow a silverfish.
The replay compares silverfish walks already active before the hit and
first steps towards the player on tick 21 or 22. The other two kinds
are controls with a different pursuit schedule.

## Zombie doors, item pickup and creeper drops

Run each mode in a fresh directory outside the checkout:

```sh
tools/mob-probe/run.sh "$ref/doors" zombie-doors
tools/mob-probe/run.sh "$ref/pickup" mob-pickup
tools/mob-probe/run.sh "$ref/creeper" creeper-drops
GLOWBERRY_ZOMBIE_DOORS_TRACE="$ref/doors/mobs.txt" \
GLOWBERRY_MOB_PICKUP_TRACE="$ref/pickup/mobs.txt" \
GLOWBERRY_CREEPER_DROPS_TRACE="$ref/creeper/mobs.txt" \
  cargo test -p glowberry-server --lib -- zombie_doors mob_pickup creeper_drops
```

* `zombie-doors` tests wooden, copper, iron and open doors across Easy,
  Normal and Hard, `mob_griefing` off before and during a break, missing
  targets (both idle and repeatedly pathing through a door with no target),
  lowering difficulty, opening or removing the door mid-break, moving beyond
  the 2-block threshold from the upper door centre, killing mid-break, and
  all six zombie variants (adults and babies) plus vindicators. A spectator
  observer records every `BlockDestruction` stage (0 through 10 and `-1` on
  abort or three ticks after a completed break) and level event (`1019`, `1021`, `2001`), and the replay checks
  the first crack, break and clearance ticks.
* `mob-pickup` checks reach boundaries, `NoAI`, passengers, pickup delay,
  `mob_griefing`, per-species eligibility (including villager, piglin,
  piglin brute, pillager and wither skeleton), weapon and armour attribute
  and tiebreaker comparisons, armour-to-mainhand fallback, Binding and
  Vanishing, replacement drop probability over 1,000 trials per drop chance,
  equip sounds, `TakeItemEntity` and `SetEquipment` packets, NBT
  (`CanPickUpLoot`, `PersistenceRequired`, `drop_chances`) and despawn
  survival beyond 128 blocks.
* `tools/mob-probe/run.sh "$ref/attributes" script tools/mob-probe/pickup-attributes.txt`
  replaces a helmet modifier by command. When the zombie picks up a better
  helmet, the equip event comes on tick one. Bob sees equipment then attributes
  on tick two, with maximum health back at 20 and the replacement gone.
* `creeper-drops` tests live skeleton, stray, bogged and parched arrows,
  melee kills, pillager and dead-skeleton negative controls, `mob_drops`,
  and charged creeper blasts across 15 victim species, multi-victim groups
  (at most one head per charged creeper), a totem save, uncharged blasts
  and `mob_griefing`.

## Steps and falls

`StepProbe.java` moves mobs and players by fixed amounts and writes down
every sound and game event that one listener close by and one far off
receives. Each script in `steps/` covers one thing: every mob on stone, every
block, covers such as snow and carpet, the young, horses with and without a
saddle, players in each stance, water, falls and landings.

```sh
tools/mob-probe/run.sh "$ref" steps
GLOWBERRY_STEP_TRACE="$ref" cargo test -p glowberry-server --lib tests::footsteps
```

For simultaneous damage, the probe drops cows five and ten blocks in one
turn. It records the damage packet, health, hurt timer, air, sounds and game
events. Shallow lava and fire hit before the fall. A larger fall takes only
the difference and emits a second damage event without a second hurt sound.
Even a smaller fall makes both landing sounds. A burn already due and
drowning hurt at the starting height. Water cancels the landing.

```sh
tools/run-java.sh tools/mob-probe/StepProbe.java "$ref" impacts
GLOWBERRY_IMPACTS="$ref/impacts" cargo test -p glowberry-server --lib simultaneous_impacts_match_vanilla
```

The `departures` plot drops each mob 128 times per surface. An enderman
can teleport on contact and again on the fall. It loses seven health over
fire or shallow lava and six on cactus. Dust and trampling use the original
floor. Dust moves towards the new position as far as the block edge, at the
new height. The landing sounds follow the first teleport and the vibration
follows the last one. The replay compares the set of outcomes for the first
hit since a distant second hit can be outside the listener's range.

A shulker ignores downward velocity. The probe also forces it down directly
in the second half of the trials. It can teleport and cactus hurts it, but
there is no fall. A pig with one health still tramples farmland and makes
both fall sounds and a vibration after fire or lava kills it. A horizontal
stride sounds before contact. Drowning kills it before the stride and the
water cancels the landing.

```sh
tools/run-java.sh tools/mob-probe/StepProbe.java "$ref" departures
GLOWBERRY_DEPARTURES="$ref/departures" cargo test -p glowberry-server --lib departures_match_vanilla
```

Name scripts after `steps` to record only those, and set `GLOWBERRY_STEP_CASE`
to replay only the cases with that text in their name. A stride grows by 0.6
of the distance walked and a step falls each time it passes a whole number.
A step is heard from less than 16 blocks away. Climbing counts the height
too, and so does powder snow. `steps/driven.trial` and
`steps/mounts.trial` are scripts for `TrialProbe.java`. The first has horses,
pigs and striders under a rider. The second takes mounts and their passengers
off ledges and into water, driven by the client and by the server.

`company.txt` records damage in order, with a villager on each mount. At
night even the zombie horse reaches the ground without burning. Horses,
donkeys, mules, llamas and camels take the blow first, including their undead
and trader variants. Pigs, cows, striders, spiders, ravagers, hoglins and
both nautiluses take it last. A passenger at zero health still makes a fall
sound. The goat hurts only its rider. Neither takes damage on a chicken.

In `blast.txt` a one tick fuse expires before a mob reaches its seat.
A second tick lets it sit and acquire one turn of downward velocity. Both
times the dismount event precedes the explosion. The pig and iron golem
move on their own turn with the blast's push. For a player the replay
checks the position at release and the push sent to the client.

The same script records the age and id with `clock` to align the phantom's
25 tick cycle. Moving bees beat every other tick. Chickens and parrots count
distance in three dimensions. All four reach sculk, but only a parrot sends
a sound packet. In `players.txt` a stride due on first finding ground while
already in water sends a swim. Later grounded strides send steps.

In `loud.txt`, the distant observers hear a ghast at volume 5 and a
large slime at volume 2. The replay leaves the nearest listener out to
check that a louder mob can be heard without anybody within 16 blocks.

In `impacts.txt`, a mob with a measured fall distance touches down on its
first turn. Compare the floor state, particle count, recipients and sounds.
Hay, slime, silent mobs and chickens separate the dust from the damage.
In `fence-dust.txt` the pig comes to rest above the fence. The fence
supplies the particles through ordinary air, cave air and void air.

In `eggs.txt`, a player uses pig and cow eggs on stone. The player and the
nearby listener hear the animal immediately. The observer 16.1 blocks away
hears nothing. The redstone probe checks the same sounds before the
dispenser smoke and click.

In `weapons.txt`, `gear` counts armed mobs before their first turn. It tries
128 plain summons per type, then an empty compound, `NoAI`, empty equipment
and a stick. A skeleton egg with `NoAI` still gives a bow. Replay this
script with the same directory and `starting_weapons_match_vanilla`.

## Game events

`events/` records which game events an action sends, in order, with the place,
whoever is behind each and the block it is about.

```sh
mkdir -p "$ref/all"
for n in 1 2 3; do
    PROBE_DISCARD=1 tools/mob-probe/run.sh "$ref/run$n" script "$PWD"/tools/mob-probe/events/*.txt || exit 1
    for script in "$PWD"/tools/mob-probe/events/*.txt; do
        name=$(basename "$script")
        ln -s "../run$n/$name" "$ref/all/$n-$name"
    done
done
GLOWBERRY_EVENT_TRACE="$ref/all" cargo test -p glowberry-server --lib game_events_match_vanilla
```

Run the whole set in order each time. The players carry state from one
script to the next, so a subset can give different results. Each run starts
in a fresh world. Only the replay reads all three together.

Five of the scripts are matrices built by `EventProbe.java`, which leaves out whatever
sends nothing:

| Script | What it tries |
| --- | --- |
| `uses` | every block state with every kind of item in hand |
| `taps` | a click on every entity with every kind of item in hand |
| `shots` | 14 projectiles at the side and the top of every block |
| `grows` | every block's random tick on seven floors |
| `beats` | every block's scheduled tick on seven floors |

The rest are plots. `bodies` moves every entity through air, water and landings,
`gear` changes what mobs and stands wear, `habits` waits for what mobs do of
their own accord, `players` uses items and `blocks` works the machines. `quiet`
tries what is easily sent once too often, too early or out of turn. `rare`
repeats what only happens now and then. A spider with no rider sent no
`swim` in 128 drops lasting 60 ticks, but did swim in longer runs. In
`swim` a push sends it across the pool. In 20 runs the strokes always
came on ticks 2 and 5 at X 7.3000 and 8.8616. Its height varied with
each kick, even at zero movement speed. In `bodies` the spider can see a player
while falling over the pool wall. It waits for its first route before
steering in the water. A spider climbing a wall can still aim directly at
a target after the route ends.

In `contact`, a burning pig and zombie take the first hit before water
touching their side or upper body puts them out. An untamed skeleton
horse makes a sound when saddled. A shield in the other hand stops an
axe scraping or unwaxing a copper golem statue. In `splash`, a villager the same width as the witch in `habits`
at the edge of a poison splash can take damage later. Flight widens the
box used to measure the dose, without widening the search for victims.

A bare-handed pillager takes a banner and a dolphin takes a toy on the
ordinary pickup pass, even on dry land. A fire charge lights the TNT in a sulphur cube.
A cart entering water takes its first step at full speed. On a descending
slope its next rail can be two blocks below the high end of the previous one.

The first six flaps of a hovering dragon came on ticks 9, 19, 29, 39, 49 and
59 at its position before moving. A pig sliding into powder snow from above
takes a step on tick 4 and lands on tick 10.

The `shots` matrix records its starting game time. Each shot takes four
ticks, even if the replay skips the comparison. This keeps daylight detectors
and timed sulphur eruptions on the recorded tick. Recordings without the
clock skip these two blocks. Use the live block host to create each fixture
so an empty brewing stand clears its bottle flags on the first turn.

A wind charge bursts a quarter of a block back from a spike's face. The
face shifts with the column by up to 1/8 block. Bamboo shifts by up to
1/4 block and has a wider outline than its collision box. Icicles stay
centred. A chick hatching on the side of a wall has its centre at the
impact height unless the floor gets in the way. The top egg comparison
still depends on which eggs happen to hatch on responsive blocks.

A burning arrow touching the side of a filled cauldron can empty a level
before `projectile_shoot`. From above it does so between the shot and
`projectile_land`. Both arrows and small fireballs melt powder snow, light
TNT and send the break or fuse event before the landing. The rule
for breaking blocks with projectiles does not prevent the fuse lighting.

With `mob_griefing` off, no shot melts powder snow. Only mob shots lose
the ability to lower a filled cauldron, light a campfire or prime TNT.
Adventure players can still lower the contents and light the campfire,
but cannot prime TNT in either setting. Candles and candle cakes light
in every case. The shots in this check had a player, skeleton or blaze
owner, or no owner for the dispenser case.

A floating End crystal places fire that immediately goes out. This
updates neighbours on every turn and leaves a fire tick pending. An
observer facing the empty cell pulsed twice in eight ticks. After
obsidian went underneath, the fire stayed and the pulses stopped.

At full health a tame adult mule still accepts golden carrots and both
golden apples. A tame adult zombie nautilus takes fish. Each shows hearts
and saves `InLove:600`, then refuses a second helping. Neither breeds.

For a frequency check, record and replay the separate repeated plots:

```sh
tools/mob-probe/run.sh "$ref/rates" script "$PWD/tools/mob-probe/event-rates.txt"
GLOWBERRY_EVENT_RATES="$ref/rates/event-rates.txt" cargo test -p glowberry-server --lib repeated_mob_events_match_vanilla
tools/mob-probe/run.sh "$ref/flight" script "$PWD/tools/mob-probe/free-ghast.txt"
GLOWBERRY_GHAST_FLIGHTS="$ref/flight/free-ghast.txt" cargo test -p glowberry-server --lib free_ghasts
tools/mob-probe/run.sh "$ref/witch" script "$PWD/tools/mob-probe/witch-rate.txt"
GLOWBERRY_EVENT_RATES="$ref/witch/witch-rate.txt" cargo test -p glowberry-server --lib repeated_mob_events_match_vanilla
```

Each `rate` names an event, source and affected block. Count it at most once
within earshot per try. In 128 tries a camel can sit with an unsaddled
rider, a bat sometimes steps in the pool and a ghast pushed downwards
always steps. Compare the two counts within four standard deviations at their pooled rate. Require at least one
occurrence if vanilla saw any, and match an always or never result exactly.
That can't judge a rare event: a free ghast steps on the floor in one flight
of 200, so some recordings hold none. `free-ghast` allows for none in either
count, and compares how many are gone after 300 ticks the same way. Its mean
heights after 30 ticks must be within four standard errors.

The witch in `habits` took damage from her own splash in 18 of 512 vanilla
plots and 20 here. At the vanilla rate, 40 attempts miss that event about
one time in four. A `chance` plot therefore gets up to 256 attempts, which
brings that risk below one in 8,000. After the first four it stops as soon
as all recorded events have occurred. Any event still missing at the limit
fails the comparison. Other plots get one attempt.

A wet wolf shakes once it has dry ground and no path to follow. Going back
into water interrupts the shake. The shake sends `entity_action`.

Each recording seeds its plot world's gameplay draws. Other sources of
randomness can still affect when a mob acts. A plot marked `chance`
only compares which events came at all, against
everything any recording heard. The directory can hold several recordings of a
script under different names, which leaves less to chance. The events in
`DELIBERATE`, such as `teleport` and `equip`, have to come from the same plot.
Matrix rows with several outcomes have to give no outcome vanilla didn't.
The two tick matrices record a set of individual events. For example, the
upper and lower halves of a pitcher crop can break in the same tick. The
replay requires the whole set for scheduled ticks, including silence when
nothing is in range. Random ticks may produce any recorded event or none.
The other matrices record whole sequences in order. The snow golems in
the landing plots have zero movement speed so they cannot wander away and
place more snow after landing.

The replay compares all event kinds. The ears only hear events within eight
blocks between y 80 and 96. `GAPS` lists tries which still differ and why.
`GLOWBERRY_EVENT_FAULTS` names a file for the differences that fail the test.

Each event plot starts with ten food points, five saturation and no exhaustion.
In `damage`, hunger takes the first point of health on tick 139 and the next
on tick 219. A burning arrow hits on tick 2 and the fire hurts on ticks 22
and 42. A burning pig takes damage before it moves. When a burn and a harder
landing coincide, both are heard, then `hit_ground`. A fatal landing sends
`entity_damage`, `entity_die`, then `hit_ground`. Timed movement runs at
night because the sun sets an exposed zombie alight at random. The daylight
plot checks which events that produces. In `bee`, a wither rose gives a bee
40 ticks of Wither instead of feeding it, even as a baby or in love.
The first point of damage comes on the next tick.

An arrow touching an unlinked gateway outside the End sends
`projectile_shoot` at the end of its first step. With an exact exit
the same event comes from that exit on the same tick.

With `spawn_mobs` off, an empty trial spawner in the active state returns
to waiting on the first tick and stays there. An empty reward queue closes
on the next multiple of 30 game ticks. The shot matrix uses the recorded
clock to check the resulting block state.

An empty dispenser or dropper sends `block_activate`. So does a lever
switched on or a button pressed by a wind charge, with no source in either
case. Flint and steel sends `block_place` at the block clicked, a fire charge
at the new fire. A normal click on a light block does nothing.

A bottle taking water from a cauldron sends `block_change` before `fluid_pickup`. Emptying one
into the cauldron sends only `fluid_place`. None of these names a player.
A bottle taking water from a source names the player. A dispenser taking
water, placing powder snow or lighting a fire reports the block in front.
A dispensed egg reports the dispenser itself.

A shulker opens and closes at its feet. When an open shell teleports, it
closes two ticks later at the destination. Chest carts and chest boats name
the player on opening and closing. A hopper cart does neither. A snow golem
can place snow before it hits the ground. A dropped item sends
`entity_damage` even for a hit of zero or an explosion behind obsidian.

What `quiet` showed:

- What a mob or stand wears makes no event and no sound before its first turn.
  Shears still send `shear` then.
- A change of count alone is no change of gear, nor is the same item with its
  components written in another order. A little more wear is one.
- Chorus fruit moves whoever ate it, then `eat` comes from the new place.
  `/tp`, `/spreadplayers` and an ender pearl send no `teleport`.
- An item in use sends `item_interact_finish` when it is let go of, swapped or
  used up to its limit, unless none of it is left: thrown away, cleared or the
  last one eaten.
  Replacing it with air by command sends the finish on the next tick.
  Changing the contents of a bundle or charging a crossbow leaves it in use.
  What counts is the slot at the last bite, whatever was in it at the first.
- A mob that raises a bow, a crossbow or a trident sends `item_interact_start`,
  then `item_interact_finish` as it lets go, before the shot, or when it
  dies or loses the weapon. A drowned keeps its trident up from one throw to the
  next. Spears and potions send neither.
- A minecart put down by hand ignores the water it starts in. One from a command
  or a save splashes, which no other vehicle, shot or mob does.
- A bird counts its strides through any block, but only flaps in air.
- A dispenser's shears take a lead off, but never gear.
- Spit, a shulker's bullet and a rocket are heard from where they start. Other
  shots are heard from the end of their first move.
- A fireball, skull or bullet that hits somebody sends `projectile_land` before
  its blast, a wind charge after. A rocket sends it after its burst and, with no
  star, again each tick it stays against the block.
- Whoever fired a rocket answers for its `explode`.
- Switching a lever on is the player's doing. Switching it off is nobody's, and
  nor are a door blown by the wind, TNT lit by power or fire and a shelf.

## Entity pushing

The `rider-physics` replay follows a pig riding a horse for 40 ticks in
the open and in a narrow pit. Across 128 seeds it records the horse's
flags, the seat relative to the horse, both health values and when the
pig comes off. Separate pools put two pigs in water and two striders in
lava. Each pair starts with zero movement speed. The recording keeps
both velocities after both turns for five ticks over 256 seeds.
Run `tools/replays.sh record <directory> rider-physics` and then
`tools/replays.sh run <directory> rider-physics`.

The `horse-turns` replay runs the whole world tick. It gives 128 moving
horses a pig spawned before them and 128 a pig spawned afterwards.
It records the turn the pig comes off, or its position after 320 turns,
with the horse's id parity and the number of turns the pig took that tick.
An older pig misses the turn it comes off. A newer one still takes it.
The other plots follow the seat and flags through a fatal blow, a second
hit as the horse settles, a fall, a saved hurt timer and two player rides.
Run `tools/replays.sh record <directory> horse-turns` and then
`tools/replays.sh run <directory> horse-turns`.

The `noai-push` replay isolates one push from a player, pig, occupied
chest boat or occupied moving cart. Each line records the source's x,
the pig's x velocity, then its x and velocity after one tick without AI
and one with AI restored. A bat fills the seat without pushing. Run
`tools/replays.sh record <directory> noai-push` and then
`tools/replays.sh run <directory> noai-push`.

Run `tools/mob-probe/run.sh <fresh-directory> push` and set
`GLOWBERRY_PUSH_TRACE` to its `mobs.txt`:

```sh
tools/mob-probe/run.sh "$ref/push" push
GLOWBERRY_PUSH_TRACE="$ref/push/mobs.txt" cargo test -p glowberry-server --lib replay_vanilla_push
```

The probe records single-turn tick order, two-mob pairs across small and
boundary offsets, a five-mob cluster, babies and different entity widths,
a 72-type pushability sweep, special states (bats, sleeping villagers and
players, ladders, dying mobs, riders, mounts and non-living entities),
server-side player modes and packets, boats and minecarts,
`max_entity_cramming` at 0, 2 and 24 with damage type, timing and edge
cases (vexes, passengers, sleeping players, ladders, vehicles, teams),
and the scoreboard team collision rule matrix across mobs, players and
vehicles.

Known differences:

* Horse seat offset (tracked in #259): vanilla's horizontal horse seat
  offset clips a 1x1 pit wall and suffocates a mob rider, whereas
  Glowberry's seat sits clear of the wall. The replay leaves the two horse
  rider health fields (`detail cram_horse_rider`'s `riderEnd` and
  `cram_edge riding`'s `riderHp`) unchecked for this reason.

### Placement and contact

Use the same two clients to record the item before use, the immediate
save, the sign editor and the block entity updates after a tick.

```sh
tools/replays.sh record "$ref" placed-data
tools/replays.sh run "$ref" placed-data
```

In `placed.txt`, Alice is a level two operator and Bob has no permissions.
Both start in creative. Alice repeats the spawner and sign in survival.
The `I` rows are the wire stacks, including patches that would be lost
by turning them into command arguments. Two dispensers place shulker boxes
with items or pending loot. The last sign hangs from the ceiling.

In `placing.txt`, a Wither rose touches an invulnerable cow and armour stand.
The other plots watch the placer's first block update and a comparator
reading the new block. Each occupied shelf slot adds its own bit. The
reader schedules on placement and changes two ticks later. A comparator
placed with a saved signal only drives the reader when powered.

The `gaps.txt` plots exercise dust connections, Wither on contact, a fall
down the side of honey, the first tick of summoned projectiles, End crystals
and a fishing hook cast at an armour stand. The hook's speed and the slide
sounds and particles are random.

## Movement attributes

The `tuning` plot changes a pig's scale, gravity, jump strength, step height,
temptation range, follow range and water movement efficiency. It checks the
limits of food and targeting goals before removing the goals for motion. The water rows
record both coasting and a forward input, with and without ground contact.
Run `tools/replays.sh record <directory> tuning` to record it.

## Reinforcements

Run `tools/mob-probe/run.sh /tmp/calls reinforcements` in a fresh directory.
Use `GLOWBERRY_REINFORCEMENTS=/tmp/calls/mobs.txt` and the server test
`reinforcements_match_vanilla`. The replay compares the first successful
position or a failed search for each of 512 seeds on a flat midnight plot.
The caller and world are seeded separately. A normal hit takes two draws
before the chance roll. The void plot leaves the caller 300 draws further
on, from 50 triples of distance (7 through 40) and sign (including zero).
Light draws belong to the world.

The single pad isolates the seven block exclusion, floor, headroom,
liquid and entity checks. Creative players block a site, spectators do
not. Neither becomes a target. A second stronger blow during the damage
cooldown skips the pitch draws. Each success adds another penalty to the
caller. The ally has its own separate penalty.

The rate columns are attempts, calls, armed allies and babies. Zombies,
husks, zombie villagers, frostbite and zombified piglins each call their
own kind. Drowned exhaust the search, even in water. Husks and frostbite
need sky. Piglins succeed in daylight. A living attacker suffices, including
an arrow's owner. An existing target takes priority and even permits
environmental damage. Both spawning rules must be on. NoAI, age, mob
griefing and lethal or zero damage do not prevent a successful hit calling.

The cover plots compare natural and reinforcement checks at midnight over
512 seeds each. Frostbite pass in open sky and fail under stone, a layer of
powder snow, powder at head height or a solid column of powder. The single
pad fixes the caller and world seeds. Both streams give the same next draw
each time, while the ally faces a different way. Glowberry draws its yaw
from the individual's stream after setup so equipment and jockey rolls keep
their order.
