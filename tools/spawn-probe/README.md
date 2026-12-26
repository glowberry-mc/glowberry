# Spawn probe

The clean-room record for the server's spawn search (`world/spawn.rs`). It
asks vanilla's spawn search questions through its inputs and outputs only;
nobody working on the spawn reads the search's source.

```sh
tools/spawn-probe/run.sh seeds 0 42      # where the search lands for each seed
tools/spawn-probe/run.sh trace 0         # every point it samples, in order
tools/spawn-probe/run.sh surface-scan /tmp/spawn-surface
tools/spawn-probe/run.sh surface-scan /tmp/spawn-flooded flooded
tools/spawn-probe/run.sh placements minecraft:piglin minecraft:zombified_piglin minecraft:hoglin
tools/spawn-probe/run.sh placements minecraft:ghast minecraft:strider
tools/spawn-probe/run.sh slimes > /tmp/slimes.txt
GLOWBERRY_SLIME_TRACE=/tmp/slimes.txt cargo test -p glowberry-server --lib slime_placement_matches_vanilla_probe
tools/spawn-probe/run.sh score 0,0 100,0 -0.12 0.5
                                         # the score of points under a climate
                                         # of continentalness -0.12, weirdness 0.5
```

What it showed:

- `trace`: rings 512 blocks apart out to 2,048 around the origin, then rings
  32 apart out to 512 around the best point, each ring stepped by its own
  spacing in arc length from +z. Points are truncated offsets from the centre,
  sampled at the corner of their 4 by 4 cell.
- `score`: the squared distance from the origin, plus 2,048 squared for each
  squared quantised step the climate misses the nearest spawn target by.
- `seeds`: over 300 seeds the server's search lands on the same block as
  vanilla's.
- `surface-scan`: a water-covered flat world makes vanilla try every chunk
  before it gives up. Java Flight Recorder shows that spawn selection
  finishes 121 chunks in a square spiral, starting east and reaching five
  chunks out on each axis. The probe records the order in `spawn-chunks.txt`
  and reads the saved coordinates from `level.dat` into `spawn.txt`. Pass a
  seed after the output directory to scan a normal noise world with structures
  disabled. The flat scan saves `[8, -55, 8]`.
- `surface-scan flooded`: seed 42's normal climate search with a temporary
  data pack that floods every column and sets sea level to 90. Vanilla tries
  all 121 chunks and saves `[-24, 64, 8]`. The spawn chunk's motion-blocking
  heightmap reads 90 at both its corner and centre.

The column within the chosen chunk, and the chunks tried after it, come from
vanilla's own `level.dat` spawn for new worlds of chosen seeds, compared with
the terrain around them. `spawns_match_vanilla` in `world/spawn.rs` keeps
those seeds.

Glowberry bakes the climate targets from the overworld noise settings
and reads them when it first searches for a world spawn. Run the spawn tests with
`GLOWBERRY_SPAWN_SCAN=/tmp/spawn-surface/spawn-chunks.txt` to also compare the
full chunk search order against either recorded scan. Set
`GLOWBERRY_SPAWN_NOISE_SCAN=/tmp/spawn-flooded/spawn.txt` to replay the
flooded noise world's saved coordinates.

`placements` reports the mobs' heightmap, dimensions and placement type using
the [mob probe](../mob-probe/README.md#spawn-rules). Its `rules nether` mode
checks the ground, light and difficulty against vanilla in the Nether. The
same probe's `strider` mode checks the lava columns that accept a strider.

`slimes` runs vanilla's placement rule with seed 42. It samples the flat
plains surface at y -60, distant chunks where coordinate products wrap,
and swamp, mangrove swamp and plains columns at all eight moon phases.
The replay checks how many of 256 attempts passed each case and the next
random draw. For population counts on a real flat world use the
[mob probe's day sample](../mob-probe/README.md#natural-spawning).

## Sleep and personal spawn

Use a fresh directory outside the repository. The probe starts a game test
server without a network listener and uses server players in survival mode.

```sh
work="$(mktemp -d)"
tools/spawn-probe/run.sh respawn "$work"
GLOWBERRY_RESPAWN_TRACE="$work" cargo test -p glowberry-server --lib game::sleep
```

`bind.txt` records the saved rotation and forced flag on use. `respawn.txt`
records positions, rotation, missing block flags and remaining charges on
death and End return, including obstructed and missing blocks. `radius.txt`
puts the only dry column at the edge of the spawn square and then floods it.
`sleep.txt` covers the daylight boundaries, rest counters and waking from
ordinary and straw beds. `group.txt` records a thunderstorm with one sleeper,
one other player, a spectator and a player in the Nether. The level ticks
without advancing the server clock so the jump to dawn is visible on its own.

`conditions.txt` checks both halves of the bed under different blocks and
the bounds of the nearby monster check. `hits.txt` distinguishes zero damage,
immunity and the cooldown on a previous hit. `villager.txt` records the
effect of breaking and replacing the bed before or after the villager ticks.
`progress.txt` follows the overlay through waking, joining, leaving, game
mode changes and dawn.

`packets.txt` records the view, clock, rain and nearby player after a death
32 chunks from a bed or anchor in the same dimension. The probe then saves
a sleeping player with the bed head, foot and exit in three different chunks
and exits without logging out. The script starts a second server on the
saved world to record the bed and player before and after login in `reload.txt`.

It needs Java 25 and `cargo xtask datagen`'s download in `data/` (or next to
`GLOWBERRY_DATA_DIR`). `tools/run-java.sh` compiles it into `target/tools`.

## Pearls and special spawns

The pearl fixture uses the respawn packet, saves and reloads the owner, then
moves them to the Nether and leaves the pearl ticking for 100 ticks in the
overworld. It also records both settings of `ender_pearls_vanish_on_death`,
the fall damage rule, the saved dimension and the cooldown packet.
A pearl with an initial speed of 80 blocks per tick crosses five chunk
boundaries in one step. The landing cases
start with a moving owner and record the motion after teleporting. The
cross-dimension case records the teleport flags and repeats with distinct
launch, departure and impact positions until an endermite appears. Finally,
one player throws 17 pearls four chunks apart. The probe releases the
forced starting chunks, moves the owner to the Nether and counts how many
pearls cross into the next chunk within 100 ticks.

```sh
work="$(mktemp -d)"
tools/spawn-probe/run.sh pearls "$work"
tools/spawn-probe/run.sh throw-spawns > "$work/spawns.txt"
export GLOWBERRY_THROW_TRACE="$work"
cargo test -p glowberry-server --lib pearl_lifecycle_matches_vanilla
cargo test -p glowberry-server --lib fast_pearl_crosses_unloaded_chunks
cargo test -p glowberry-server --lib distant_pearls_keep_flying_until_the_owner_logs_out
cargo test -p glowberry-server --lib cross_dimension_endermite_matches_vanilla
cargo test -p glowberry-server --lib in_flight_save_and_cleanup
cargo test -p glowberry-server --lib special_spawns_match_vanilla
```

The special spawn pass samples 16,384 landings per item. It counts single
and four-chick hatches, records the variant and age, totals experience per
bottle and checks endermites at the thrower's starting position. Frequencies
must agree within four standard deviations of the difference between two
independent binomial samples, using vanilla's observed rate to estimate
the variance. At the usual rates this rejects 1 in 32 or 8% for endermites,
1 in 12 or 1 in 6 for single chicks and 1 in 16 or 1 in 8 for four chicks
given a hatch. The [combined replay](../velocity-probe/README.md#thrown-items)
also runs the flight, impact and wind tests.

## Jockeys

Record the counts in a file outside the repository and replay them with

```sh
tools/spawn-probe/run.sh jockeys > <file>
GLOWBERRY_JOCKEY_TRACE=<file> cargo test -p glowberry-server --lib jockey_rates_match_vanilla
```

The mob probe finalises 20,000 natural spawns of each species separately
without nearby chickens. Each row gives the type, sample size, baby count,
chicken mounts, skeleton riders, baby strider riders and zombified piglin
riders. The replay compares independent samples using the observed baby
count for the chicken rolls. The random streams differ, so individual
spawns cannot be matched tick for tick.

## Bees

`bee-spawns` checks the creature packs in every biome, samples occupied
nests in generated birches and records a worker leaving a south-facing
nest. It repeats the exit with glass in front, at night and in rain.
It also records the effects of harvesting over lit campfires at six depths
with three kinds of cover, using dispensers and breaking both kinds of
hive with and without Silk Touch. For bottle dispensers it checks slot
order and stacking with one, fifteen or sixteen honey bottles already in
the dispenser.

```sh
work="$(mktemp -d)"
tools/spawn-probe/run.sh bee-spawns > "$work/spawns.txt"
GLOWBERRY_BEE_SPAWNS="$work/spawns.txt" \
  cargo test -p glowberry-server --lib mobs::bees
```

See the [mob probe](../mob-probe/README.md#bees) for flight and pollination.

## Spawner minecarts

The cart uses a fixed pig position and a single nearby pig fills its cap.
Each row records the tick, remaining delay and pig count with a player near
or far, the spawner rule disabled or the destination blocked.

```sh
work="$(mktemp -d)"
tools/spawn-probe/run.sh cart "$work"
GLOWBERRY_SPAWNER_CART_TRACE="$work/spawner-cart.txt" cargo test -p glowberry-server --lib spawner_cart_matches_vanilla
```

## Aquatic mobs

`water-spawns` records each biome's weighted packs, category limits,
despawn ranges and maximum cluster sizes. The probe checks placement
against water, seagrass, clay, air and stone in an ocean and in lush caves.
Each row counts successful rolls over 128 seeds. The column runs from two
blocks below the feet to one above. Light and elevation vary independently.
Groups of four over 256 seeds give salmon sizes, baby counts and the
frequency of tropical fish sharing the first fish's colours. Frogs, turtles,
dolphins and nautiluses share the recording. Its `land` rows place frogs and
turtles over several grounds, heights and light levels.

```sh
work="$(mktemp -d)"
tools/spawn-probe/run.sh water-spawns > "$work/water.txt"
GLOWBERRY_WATER_SPAWNS="$work/water.txt" \
  cargo test -p glowberry-server --lib aquatic_packs_and_placements_match_vanilla
```

## Zombie variants

```sh
tools/spawn-probe/run.sh variant-spawns > "$ref/variant-spawns.txt"
GLOWBERRY_VARIANT_SPAWNS="$ref/variant-spawns.txt" cargo test -p glowberry-server --lib variant_spawns
```

The probe tests dry ground, water over stone and deep water at four heights
in river and ocean biomes. It varies sky exposure independently of light,
using 1,024 draws from seed 1 for each legal placement. It also finalises
1,024 natural spawns per type and records equipment counts and the first
passenger tree for each mount. The replay checks placement counts and the
weapons and seat order of the mounted groups. The frequency samples vary
with the mobs' individual random streams.

## Companion spawns

Run `tools/spawn-probe/run.sh companion-spawns > "$ref/packs.txt"`.
Set `GLOWBERRY_COMPANION_SPAWNS` to the resulting file for
`cargo test -p glowberry-server --lib companion_spawns_match_vanilla`.
The replay compares the complete set of biome names, spawn categories,
weights and group sizes for wolves, parrots, ocelots and cats, plus the
swamp hut's creature override. Ocelots occur in the monster list.

## Farm animals

Set `ref` to an absolute directory outside the checkout.

```sh
tools/spawn-probe/run.sh farm-spawns > "$ref/farm-spawns.txt"
GLOWBERRY_FARM_SPAWNS="$ref/farm-spawns.txt" cargo test -p glowberry-server --lib farm_animals_spawn_like_vanilla
tools/spawn-probe/run.sh animal-light "$ref/animal-light"
GLOWBERRY_ANIMAL_LIGHT_TRACE="$ref/animal-light/animal-light.txt" cargo test -p glowberry-server --lib -- \
    animal_spawner_light_matches_vanilla animal_population_light_matches_vanilla
```

`animal-light` records farm-animal spawners (cow, sheep, pig, chicken and
mooshroom) and plains chunk population at raw sky and block light levels 0, 8,
9 and 15, on matching and non-matching floors, at noon and midnight, plus a
striped-light population chunk and 64 seeds on a half-lit chunk (sky 0, block
light 15 at y=66 over x=11..15) to pin stopping on a dark first sample.
Glowberry checks the species' floor tag and raw `max(sky, block) > 8` without
sky darkening on both paths, and stops a population group on a dark first
sample. On vanilla spawners, raw `max(sky, block) > 8` holds on grass blocks
(and mycelium for mooshrooms) only. On any other floor in a species' spawnable
tag a spawner needs light 12 or more after sky darkening.

To check real-worldgen chunk population with settled 3x3 border light against
vanilla, record one or more normal samples without terrain snapshots using
`tools/mob-probe/run.sh "$ref/pop42" normal 42 -8 -8 8 8` and pass their
colon-separated paths in `GLOWBERRY_MOB_TRACE` to
`cargo test -p glowberry-server --lib animal_population_real_worldgen_matches_vanilla`.

The probe finds mooshrooms in the biome creature lists and records their pack
weight, group sizes and initial colour after natural spawning. At midnight it
checks nine species on grass blocks, mycelium, stone and oak leaves at raw
light levels 0, 8, 9 and 15. The light query must apply no sky darkening.

Mooshrooms need mycelium. Cows, sheep, pigs, chickens, cats and wolves pass
only on grass blocks in this plot. Parrots also pass on oak leaves. All eight
need light 9 or above. Ocelots pass on grass blocks and oak leaves at every
light level with seed 42. The probe checks both placement and obstruction,
then repeats the ocelot check on grass with 32 seeds. At sea level 21 pass.
One block below sea level none pass.

See the [mob probe](../mob-probe/README.md#farm-animals) for lightning and breeding.

## Outposts and patrols

```sh
tools/spawn-probe/run.sh patrols > "$ref/patrols.txt"
GLOWBERRY_PATROL_TRACE="$ref/patrols.txt" cargo test -p glowberry-server --lib illager_patrols_match_vanilla
```

The probe reads the outpost's monster override, varies block light under
full skylight, and counts captains among 2,000 natural pillagers. On a
flat world at noon on day five it tries fresh patrol spawners with
`spawn_patrols` off and on, recording the first group and its saved equipment.
The replay checks the light limit, captain frequency, group size, banner,
drop chance and saved patrol destination. It spawns the group far from the
origin to distinguish absolute targets from relative ones. A second plot
records patrol speeds, follower waypoints and a captain reaching its goal,
then checks survival over 4,000 ticks beyond the usual despawn range of 32
blocks. A captain six blocks from the target column changes destination
when the target is at its feet, but keeps the same destination for 600
ticks when the target is at y 0 and the captain is at y -60.
The [mob probe](../mob-probe/README.md#illagers-and-witches)
covers combat and saves.

The [raid recordings](../mob-probe/README.md#raids) cover a wave's raiders and
where they land.

## Phantom packs

Run `tools/spawn-probe/run.sh phantoms > phantoms.txt` outside the tracked
tree. The fixture tries a fresh spawner for each of 64 seeds at three rest
times, at midnight on Hard with an open sky. Each line gives the rest counter,
seed, pack size and one block position per member. Set `GLOWBERRY_PHANTOM_TRACE`
to the recording for `cargo test -p glowberry-server --lib phantom_spawns_match_vanilla`.

## Mount groups

Run from the checkout with `ref` pointing to an existing scratch directory
outside the repository.

```sh
tools/spawn-probe/run.sh mount-spawns > "$ref/mount-spawns.txt"
GLOWBERRY_MOUNT_SPAWNS="$ref/mount-spawns.txt" cargo test -p glowberry-server --lib mount_groups_match_vanilla
```

The probe initialises eight members of each group, keeping the previous
group data and reseeding the world and individual streams for each member.
It records age, maximum health, movement speed, jump strength and the
ordered passenger types. This exercises encounter initialisation directly.
Biome selection and spawn weights come from the generated biome packs.
The husk and parched encounter is covered separately by `variant-spawns`.

## Wandering traders

```sh
tools/spawn-probe/run.sh trader-spawns > "$ref/traders.txt"
GLOWBERRY_TRADER_TRACE="$ref/traders.txt" cargo test -p glowberry-server --lib replay_trader
```

A player stands in a loaded flat area covered with short grass. The probe ticks the special spawner
with `spawn_wandering_traders` disabled for 2,400 ticks, then enables it and
records every change in delay or chance. The last column counts the trader
and llamas. Each successful group records its saved entities and the block at
the trader’s feet. The site replay checks that short grass allows a spawn. The clock replay
checks the clock across save boundaries, using recorded successes to reset
the chance. Vanilla saves the delay and chance in
`data/minecraft/wandering_trader.dat` and omits fields at their defaults.

## Portal spawns

Run `tools/spawn-probe/run.sh portal-spawns <directory>` in a fresh directory.
The shared mob fixture records the random bound, first spawn position, saved
cooldown and counts in `mobs.txt`. Each case gives the middle portal block
40,000 random ticks with seed 42. The overworld gives 0, 15, 32 and 46
zombified piglins in difficulty order. Disabling either `spawn_mobs` or
`spawn_monsters` prevents the roll, as does placing the frame in the Nether.
Run `cargo test -p glowberry-server --lib portal_piglins_match_spawn_probe`
to replay the draws and check the spawn at the base of the opening.

The floor plot changes the support without updating the frame. On normal
difficulty, obsidian and magma each give 32 spawns. Glass, a bottom oak
slab and air give none.

## Natural categories and ordinary spawners

Use fresh directories for each recording. The placement probe rejects
ambient candidates and records the next draw after each walk. The despawn
probe fixes the idle timer and the roll. The flat plots record new chunk
populations before their first entity tick.

```sh
tools/spawn-probe/run.sh categories "$ref/live"
tools/mob-probe/run.sh "$ref/draw" natural 1 0 1 10 placement
tools/mob-probe/run.sh "$ref/passes" natural 1 0 1 10 passes
for spacing in 160 224; do
    tools/mob-probe/run.sh "$ref/caps$spacing" natural 2 "$spacing" 1 10 caps
done
cat "$ref/caps160/mobs.txt" "$ref/caps224/mobs.txt" > "$ref/caps.txt"
tools/mob-probe/run.sh "$ref/idle" natural 1 0 1 10 despawn
tools/mob-probe/run.sh "$ref/new" flat plains 1 -3 legacy $(seq 1 256)
GLOWBERRY_CATEGORY_TRACE="$ref/live/categories.txt" \
GLOWBERRY_PASS_TRACE="$ref/passes/mobs.txt" \
GLOWBERRY_CAP_TRACE="$ref/caps.txt" \
GLOWBERRY_AMBIENT_TRACE="$ref/draw/mobs.txt" \
GLOWBERRY_DESPAWN_TRACE="$ref/idle/mobs.txt" \
GLOWBERRY_MOB_TRACE="$ref/new/mobs.txt" \
cargo test -p glowberry-server --lib -- categories_match_vanilla \
    live_setup_matches_vanilla live_passes_match_vanilla cap_layouts_match_vanilla \
    aborted_ambient_packs_match_vanilla ordinary_spawners_match_vanilla \
    spawner_trials_match_vanilla idle_rolls_match_vanilla population_matches_vanilla_probe
```

The live recording covers every weighted interval, including entries with
no simulated species. The density plots add zero, one or two charges and
walk a candidate out of range. The pass recording follows the level random
through two members of each group on Easy, Normal and Hard. It also records
every density decision, placement and next draw across six biomes and all
seven categories. The river and lush cave plots use shallow water over clay.

To replay equipment at regional difficulties, run the setup plots separately.

```sh
GLOWBERRY_REGIONAL_SETUP=1 tools/mob-probe/run.sh "$ref/regional" natural 1 0 1 10 passes
GLOWBERRY_PASS_TRACE="$ref/regional/mobs.txt" cargo test -p glowberry-server --lib live_setup_matches_vanilla
```

The probe seeds the level and the individual separately. It starts with a
fresh chunk and a fully inhabited one, then varies inhabited time across
eight moon phases in a mature world and repeats the full moon with maximum
inhabited time. Each plot covers Easy, Normal and Hard. The replay checks
every registered species, including those absent from biome lists. It
compares all equipped items and enchantments, age, handedness, pickup,
door breaking, effects and the next level draw. The attribute rows cover
maximum health, follow range, knockback resistance, reinforcement chance
and movement speed. Zombie family members also start with their rolled
health. The second plot includes 150 two-member groups per difficulty and
species. The replay skips the second fish when the first tropical fish
rolled a solitary pattern.

The cap plots fill the first player's neighbourhood, then try chunks beside
each player and between them. The two spacings change which chunks both
players can reach. The recording includes the server's spawnable area,
both cap decisions, the number placed and the next draw.

The spawner plots cover light at noon, midnight and in a storm, Peaceful,
nearby mobs, random positions, bare zombie ids and explicit entity data.
Set `GLOWBERRY_SPAWNER_OBSTACLE=1` when recording categories to put a cow
at one of five positions beside the spawner before each seeded trial.
Each equipment table starts with a named sequence seeded with 42 and its
own id. Reseeding the level before each attempt leaves that sequence alone.
The replay compares complete equipment and drop chance compounds, including
trims and enchantments, as well as positions, ages, delays and the next draw.
Seed 10577660 puts the candidate inside the player in all three search modes.
A blocked attempt retries on the next tick. A full nearby cap resets the delay.

### Odd spawners

`spawners.txt` places ordinary spawners with settings a map maker or a broken
save might hold: first waits, reversed and negative delays, nearby caps,
ranges, weights, bad entries, riders, `custom_spawn_rules` and equipment
tables. Every mob also gets a turn by day and by night on several floors.

```sh
tools/spawn-probe/run.sh spawners "$ref"
GLOWBERRY_SPAWNER_TRACE="$ref/spawners.txt" cargo test -p glowberry-server --lib odd_spawners_match_vanilla
```

`GLOWBERRY_SPAWNER_CASE` picks cases by name. Unless the spawner sets
`custom_spawn_rules`, a monster needs light 11 or less where it appears. An
animal needs its home ground beneath it or light 12 or more.
Rules that can't be read count as none. Vanilla reads `Delay` as a short and
the other numbers as ints, and saves them all as shorts. Leave `SpawnRange`
small in new cases, because vanilla generates every chunk a mob is tried in.

The `things` plot checks a pig riding primed TNT. Both start at the spawner's
chosen position. The first turn puts the pig on top. A skeleton specified
by id alone gets a bow. Adding `NoAI` leaves its hands empty. The [equipment
plots](../mob-probe/README.md#steps-and-falls) compare commands and eggs.

### Aborted attempts

The `aborts` mode of the mob probe also puts each category on ground, in
light or in water that its mobs refuse, and in biomes that list mobs
Glowberry doesn't have yet. The replay checks where each walk stops and which draw comes next.

## Bats

```sh
tools/spawn-probe/run.sh bat-spawns > "$ref/bat-spawns.txt"
for mode in bat-dark bat-floor bat-night3; do
    tools/mob-probe/run.sh "$ref/$mode" "$mode"
done
cat "$ref"/{bat-dark,bat-floor,bat-night3}/mobs.txt > "$ref/bat-plots.txt"
GLOWBERRY_BAT_SPAWNS="$ref/bat-spawns.txt" GLOWBERRY_BAT_PLOTS="$ref/bat-plots.txt" \
cargo test -p glowberry-server --lib -- bat_spawns_match_vanilla bat_plots_match_vanilla
```

The recording includes every biome, including empty ambient lists. Each
placement row records 64 decisions as a bit mask and the next random draw.
The stone floor sits below the candidate and the world surface is fixed at
64. Both natural spawning and ordinary spawners reject y 64 and above
before drawing. Below that, half the attempts fail before the light roll.

The last row is a grass floor under a roof at midnight. Grass rules out
every attempt, even in darkness. The `bat-floor` plots check ten floors in
sealed rooms. Natural spawns and ordinary spawners both check
`#minecraft:bats_spawnable_on` (overworld base stone) after the random draws.

The `bat-dark` plots vary the overhang above stone at noon, dusk and midnight.
At sky light 7, darkening of 11 gives the same rolls as light 0. The
`bat-night3` plots repeat the stone and grass comparison at different heights.
The category probe also checks bats at 32 and 129 blocks and at seven
distances with 600 and 601 idle ticks, forcing both outcomes of the 1 in 800 roll.

To compare dates, run the probe with a process-local clock override and
check the date and Halloween flag in its first line. In 26.4 the rolls
matched on 20 October, 31 October, 3 November and 15 December, even when
the flag was true. See the [roost plots](../mob-probe/README.md#bats).

## Rabbits

```sh
tools/spawn-probe/run.sh rabbit-spawns > "$ref/rabbit-spawns.txt"
GLOWBERRY_RABBIT_SPAWNS="$ref/rabbit-spawns.txt" cargo test -p glowberry-server --lib rabbit_spawns
```

The probe lists every biome, including ones without rabbits. For each pack
it records the weight and group limits, then fills the largest group for
32 seeds. The replay checks each member's age, coat, handedness, follow range
and the next draw from the level stream. The first rabbit is an adult and
the others are babies with its coat. They still draw their own coat rolls.

Sand, grass, snow blocks and stone are tested at light 0, 8, 9 and 15.
The replay checks sky and block light separately.

## Goats, foxes, armadillos, pandas and polar bears

```sh
tools/spawn-probe/run.sh wildlife-spawns > "$ref/wildlife-spawns.txt"
GLOWBERRY_WILDLIFE_SPAWNS="$ref/wildlife-spawns.txt" cargo test -p glowberry-server --lib wildlife_spawns
```

This records every biome's packs, groups and floors the way `rabbit-spawns`
does. Each member adds what sets it apart: whether a goat screams, a fox's coat
and what it has in its mouth, a panda's two genes. The third and later foxes of a
group are young, and so is every polar bear but the first. Polar bears take the
grass of cold plains and only the ice of frozen oceans.

## Spawn eggs

Run `tools/spawn-probe/run.sh egg-spawners "$ref"` in a fresh reference
directory. Set `GLOWBERRY_EGG_SPAWNERS` to its `mobs.txt` and run
`cargo test -p glowberry-server --lib egg_spawners_match_vanilla`.

A cow egg targets a pig spawner with a running countdown, extra entity data
and two weighted choices. The probe checks both hands in survival, creative
and adventure, with and without a cooldown. Each row records the stack
count, use statistic, next mob, NoAI flag, delay, number of choices and
first choice. See the
[mob plots](../mob-probe/README.md#spawn-eggs-and-name-tags) for placement,
offspring and naming.

## Guardians

`guardian-spawns` tries the same 512 seeds for each difficulty, sky
exposure and three-block column. Letters give the floor, spawn and head
blocks in order, with w for water, p for seagrass, a for air and s for stone.
The header records the monster cap and the maximum cluster size. It also
checks `canSeeSkyFromBelowWater` on real water columns below and above sea
level with stone, glass, ice, kelp and waterlogged slabs.

```sh
tools/spawn-probe/run.sh guardian-spawns > "$ref/guardian-spawns.txt"
GLOWBERRY_GUARDIAN_SPAWNS="$ref/guardian-spawns.txt" cargo test -p glowberry-server --lib guardian_placement
```

`monument` asks vanilla for the monster, axolotl and underground water
creature lists on each face of a monument and one block beyond. The
[structure replay](../structure-probe/README.md#guardian-bounds-and-elders)
combines these rows with the start and the three elder saves.

## Trial chambers

```sh
for plots in trials vaults ominous; do
    tools/spawn-probe/run.sh "$plots" "$ref/$plots"
done
GLOWBERRY_TRIAL_TRACE="$ref/trials/trials.txt" \
GLOWBERRY_VAULT_TRACE="$ref/vaults/vaults.txt" \
GLOWBERRY_OMINOUS_TRACE="$ref/ominous/ominous.txt" \
cargo test -p glowberry-server --lib -- trials_match_vanilla vaults_match_vanilla releases_match_vanilla
```

Each mode runs the plots in the script of the same name. `trials.txt`
explains the format. The probe reseeds the world's random before each tick,
so the trial and vault replays compare every change to the block, its saved
data, the packets two players see, their effects, the mobs and the items in
order.

- `trials.txt` fights every shipped configuration to its reward, plain and
  ominous. It also adds a second player late, turns trials with Bad Omen and
  Trial Omen, reloads them midway and changes the game rules, difficulty,
  walls and range.
- `vaults.txt` offers right and wrong keys, opens plain and ominous vaults
  with several players, and reloads them while they pay out. It also marks
  each tick on which an idle vault makes vanilla save its chunk.
- `ominous.txt` releases 64 of each item. The spread of a shot is an entity's
  own random, so the replay compares each axis as a distribution.

## Breezes

```sh
tools/spawn-probe/run.sh breezes "$ref/breezes"
GLOWBERRY_BREEZE_TRACE="$ref/breezes/breezes.txt" cargo test -p glowberry-server --lib breezes_match_vanilla
```

A breeze draws from its own random. The replay fights a standing player on
open ground on three difficulties, under a roof and with nobody there. It
compares the time between moves, jump angles and speeds, landing places,
slides, shot counts and aim. Each pair of distributions has to agree to
within what chance allows one time in a thousand.

The other plots are certain and compared tick by tick:

- 13 projectiles that bounce off a breeze, and a fishing hook that comes back
  to its angler.
- Wind charges that hit one, whether summoned, thrown, dispensed or shot by
  another breeze.
- Charges a player punches back, with their direction, speed and owner, the
  damage and the Blowback advancement.
- The throw from both kinds of wind charge, a button with `mob_griefing` off
  and on, and the landing sound after three falls.

A thrown, dispensed or cast shot starts off at random, so the replay puts
Glowberry's on the recorded course after its first tick.

## Wardens

```sh
tools/spawn-probe/run.sh wardens "$ref/wardens"
GLOWBERRY_SHRIEKER_TRACE="$ref/wardens/shriekers.txt" \
GLOWBERRY_WARDEN_TRACE="$ref/wardens/wardens.txt" \
cargo test -p glowberry-server --lib -- shriekers_match_vanilla wardens_match_vanilla
```

The recording takes about five minutes. Set `GLOWBERRY_WARDEN_CASE` to the
start of a plot's name to replay only those plots.

- `shriekers.txt` covers what sets a shrieker off, who shares the warning,
  its cooldown and decay, death, respawning and dimension changes, the sound
  for each level, Darkness, the places a warden can come up and the rules
  that stop it.
- `wardens.txt` covers which vibrations a warden answers, projectiles and
  their throwers, sniffing, anger, roaring, melee, the sonic boom, digging
  away, a save in the middle of each, and who gets credit for sneaking past.
  It also covers letting go of someone out of reach, a save that names a
  suspect twice, dying or being removed, and monster spawners by day and
  night, with and without `custom_spawn_rules`.

`fresh` reseeds the world's random before each whole tick and writes out
every memory, suspect, vibration in flight and saved warning as it changes.
The replay compares all of them every tick, with the block, both players'
sounds, particles, entity events and effects, and the warden's pose.

A warden draws its route, its ambient calls and the moment it catches a scent
from its own random. The replay moves Glowberry's warden along the recorded
route and starts each sniff when the recording does. Between sniffs it only
checks that the rest is 100 to 200 ticks long.

## Sculk catalysts

```sh
tools/spawn-probe/run.sh catalysts "$ref/catalysts" &
tools/spawn-probe/run.sh sculk-spread "$ref/spread" &
wait
GLOWBERRY_CATALYST_TRACE="$ref/catalysts/catalysts.txt" \
GLOWBERRY_SCULK_TRACE="$ref/spread/sculk-spread.txt" \
cargo test -p glowberry-server --lib -- deaths_match_vanilla spreading_matches_vanilla
```

The scripts share the format `trials.txt` explains. `chart` compares every
block of the plot from then on, `cursor` adds a charge to the catalyst and
`crowds` adds many. Set `GLOWBERRY_CATALYST_CASE` to the start of a plot's
name to replay only those plots.

- `catalysts.txt` covers which deaths count, what each is worth, the reach
  through walls, two catalysts in range, the bloom, its sound and particles,
  and who earns the advancement. Its `break_` plots mine each sculk block with
  seven tools. An ungated test holds those results.
- `sculk-spread.txt` covers which floors convert, veins, water, merging and
  spent charge, growth and its limits, saves partway, odd saved values and
  charge crossing the edge of the chunks that tick.

The probe reseeds the world's random before the catalyst's turn and writes the
next number after it. The replay checks each number, every saved charge, block,
sound, particle and level event, tick by tick. Mobs draw what they are worth
from their own random. For the ones that vary, the replay checks the bloom and
that the charge is within five points.

What it showed:

- A death counts up to eight blocks away, whoever or whatever caused it. The
  nearest catalyst takes all the experience, even what only a player's kill
  would have dropped as orbs.
- Charge acts every other tick. A block converted costs 1 and a growth costs
  10. Nothing grows within four blocks of the catalyst or beside more than two
  other sensors and shriekers. Shriekers grown this way can't call a warden.
- Idle charge on a vein halves 1 turn in 10. On sculk, 1 turn in 10 tries to
  grow something, and 1 in 5 of those with nowhere to grow fades instead.
  World generation has those odds the other way round.
- Charge on sculk with nowhere to go waits for good. A patch in world
  generation drops it.

Glowberry differs in two ways. Charge that comes within four blocks of an
unloaded chunk waits for it, where vanilla loads the chunk. When several
catalysts hold charge, they take turns in the order they were charged, where
vanilla uses the order they were placed. The `two_chunks` plot isn't replayed
for that reason.

## Entity tracking and command loads

Run `tools/run-java.sh tools/spawn-probe/EntityProbe.java "$ref"` with a fresh
directory for each recording. In `entities.txt`, each server/client pair lists
the distances at which a spectator saw each kind appear. Both view limits
include their last block. A snowball stops at 64 even with both views larger.

The following plots record chest edits, camel seats, two villagers loaded
asleep, gliding and stationary mobs, primed TNT and projectiles. One villager
finds a free bed and the other an occupied one. Both are moved on tick four.
The last plot moves fangs and an ominous item repeatedly to show which ticks
send position updates. Compare the repeated values with the ordinary Rust
tests and the [teleport recordings](../admin-probe/README.md).
