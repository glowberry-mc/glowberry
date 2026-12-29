# Data pack probe

Loads the vanilla data pack as a new world would, with no experiments and
without starting a server, and records the tags a joining client is sent:

- `update_tags.bin`: the body of the configuration phase's `update_tags`
  packet, byte for byte.
- `tags.txt`: the same as text, one tag per line as `<registry> <tag> <ids>`,
  sorted by registry and tag. The ids are in the order vanilla sends them.

```sh
tools/datapack-probe/run.sh /tmp/datapack-ref
GLOWBERRY_DATAPACK_PROBE=/tmp/datapack-ref cargo test -p glowberry-protocol update_tags_match_vanilla
```

Vanilla keeps the registries and each registry's tags in hash maps, so their
order in the packet means nothing and changes between runs. The test reads
both packets into sorted maps and compares those; a tag's member order is
kept, since the client shows and picks members in it.

It needs Java 25 and the server jar from `cargo xtask datagen`, either in
`data/` or next to `GLOWBERRY_DATA_DIR`. Keep the dumps outside the repository.

## Functions

`functions.py` starts a vanilla server with packs of functions and records what
a client is told, one mode per fresh directory:

```sh
for mode in run macros limits depth forks ticks loading levels high_levels bad_levels contexts queues \
  pending long overflow_calls overflow_lines overflow_tags overflow_ifs; do
  python3 tools/datapack-probe/functions.py "$ref/$mode" "$mode"
done
GLOWBERRY_FUNCTION_TRACE="$ref" cargo test --release -p glowberry-server --lib functions::tests
```

| Mode | What it records |
| --- | --- |
| `run` | Feedback, stores, returns, conditions, tags, errors and completions |
| `macros` | Every type of argument, `with` sources and lines that don't parse once filled in |
| `limits`, `depth`, `forks` | What each command costs, where recursion stops and the fork limit |
| `ticks` | The load and tick tags, `/schedule` and its place in the tick, and the saved file over a restart |
| `loading` | Comments, continuations, bad lines and tag files, with the server's log |
| `levels`, `high_levels`, `bad_levels` | `function-permission-level` from -1 to 5 |
| `contexts` | The console, RCON, signs and advancement rewards |
| `queues` | Which functions share a command budget, and when a reward runs |
| `pending` | When the branches of a command read their arguments and store a failure |
| `long` | Macro and continued lines longer than a command may be |
| `overflow_calls`, `overflow_lines`, `overflow_tags`, `overflow_ifs` | How much can wait in a run before it stops |

Each takes one to two minutes. The `overflow` modes keep a core and 3 GB busy for
up to three, and are split so that they can run side by side. Replay them with
`--release`. A server binary as the third argument is driven
instead of vanilla, to compare logs or the `queues` mode, whose advancements
the replay can't load. `rewards_run_before_what_earned_them` checks their order. The command trees come from the scoreboard probe:

```sh
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref/trees" functions
```

Vanilla fails to suggest anything for `/schedule clear` while a tag is
scheduled. Glowberry suggests the functions. Its log has no stack traces but
gives the same reasons.

## Data and item commands

The individual replays `literal`, `motion-edits`, `cast` and `fittings` cover
literal summons and edits, stationary entities and splits, a player's thrown
pearl and fishing bobber, and which slots take loot. `temporary-modifiers`
removes armour and effect modifiers and checks the next hit. `environment`
checks number providers and conditions in all three dimensions, with the clock
set explicitly for each point on the day track. It compares bed rules, dripstone
particles, ambient particles, ambient sounds and background music in each dimension, including float probabilities, implicit namespaces and explicit defaults. Run each with
`tools/replays.sh record "$ref" NAME` and `tools/replays.sh run "$ref" NAME`.

`data_commands.py` records `/data`, `/clear` and `/item` on a vanilla server: every
reply, the result `execute store` sees, the data left behind and, in some modes, the
packets a second player is sent. Use one fresh directory per mode, named after it:

```sh
for mode in paths edits sources literals deep_values deep_joins deep_paths targets clients \
  blocks entities0 entities1 entities2 entities3 compute compute_edges completions \
  clear slots0 slots1 slots2 block_slots items dressed saddled carried air restart \
  comparators0 comparators1 comparators2 comparators3; do
  python3 tools/datapack-probe/data_commands.py "$ref/$mode" "$mode"
done
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref/trees" data
GLOWBERRY_DATA_TRACE="$ref" cargo test -p glowberry-server --lib data::recorded
```

| Mode | What it records |
| --- | --- |
| `paths`, `literals` | Every step of a path and every way to write a value, with the errors |
| `edits`, `sources` | Each `modify` operation from each source, on lists, arrays, objects and numbers |
| `compute`, `compute_edges` | What `compute` works out, its rounding and overflow, and what it refuses |
| `deep_values`, `deep_joins`, `deep_paths` | How deep a value may nest |
| `targets` | Players, riders, missing targets and unloaded blocks |
| `entities0` to `entities3` | Good and bad values for the fields of every kind of entity |
| `blocks` | The same for every block that saves data |
| `clients` | What a second player is sent after an edit |
| `clear` | Predicates, counts, the slots it reaches and their order |
| `slots0` to `slots2`, `block_slots` | Every slot name on every kind of entity and container |
| `items`, `air` | `with`, `from`, `replace`, `fill`, `override`, counts and errors |
| `comparators0` to `comparators3` | When comparators hear of a write to each block they read, tick by tick |
| `restart` | The storage files, before and after a storage is emptied |
| `dressed`, `saddled`, `carried` | What each slot refuses, the sounds and the equipment packets |

`GLOWBERRY_DATA_REPORT` names a folder for a list of every difference. The replay
leaves out what it knows to differ in `known`: keys an entity or block doesn't use
stay in Glowberry's copy, and a player's saddle and body slots hold nothing. Comparators don't
read shelves or item frames yet, or a lectern that only claims to hold a book. Loot
goes in slots that should refuse it, but not in a decorated pot, and emptying an
empty slot of a chiselled bookshelf changes what its comparator reads.

## Extracted block facts

Run `python3 tools/datapack-probe/facts.py "$ref/facts"` with stock generated
data. It flattens the known inputs to the extractor, then empties and fills
all other block and fluid tags in two fresh packs. Any changed fact names
its table, row and fields. When one changes, isolate the tag before updating
the inputs and check whether the server must protect it on reload.

## Reloads

`reload.py` records tags from packs, `/reload` and `/datapack`: every packet a
reload could touch, the replies, the completions and the lists in `level.dat`.

```sh
for mode in support blocks tags reload broken packs menus joins found scan; do
  python3 tools/datapack-probe/reload.py "$ref/$mode" "$mode"
done
GLOWBERRY_RELOAD_TRACE="$ref" cargo test -p glowberry-server --lib datapacks::tests
```

| Mode | What it records |
| --- | --- |
| `support` | Plant support at five water levels, two existing bubble columns through 30 single ticks and a pig landing on a block added to the bed tag |
| `blocks` | Mining stone with an iron pickaxe, two bubble columns, block and fluid predicates and the tag packets at login, after an edit and reload, on disable and on re-enable |
| `tags` | Nested, optional, missing, circular, replaced, filtered and broken tags, in the packet and in commands |
| `reload` | Edits, `#minecraft:load`, functions that reload, schedules, `/tick` and packs that disappear |
| `broken` | One mistake of each kind, and what is left afterwards |
| `packs` | `/datapack` in full, with orders, errors, completions and `create` |
| `menus` | Crafting, stonecutting, smithing and smelting that began before a reload |
| `joins` | A login and a change of dimension around a reload |
| `found`, `scan` | When a new pack is noticed and turned on |

In `broken`, malformed `dimension` and `dimension_type` files produce no
vanilla warning. The new function, recipe and advancement still load.
Replay checks Glowberry's extra warning before comparing the packets.

In `support`, lily pads and frogspawn survive only over water level 0.
Levels 1, 4, 7 and falling water (8) fail. Emptying their fluid tags removes
support at every level. Emptying the column fluid tag leaves an existing
column intact after a side update. Replacing soul sand with stone clears
all five bubbles on tick five. A pig dropped eight blocks onto a shulker
box has five health left with or without the box in `beds`. A shulker box
already precedes beds in the motion tag, so adding it preserves that order.
After disabling the pack, the same drop onto either half of a white bed
leaves nine health and bounces the pig on tick 16. Both halves of a straw
bed leave five health on tick 17 with no bounce. The replay checks health
and vertical motion on every tick from 15 to 22.

In `blocks`, the iron pickaxe first fails the tier check, then loses stone
from its mining tag. Only disabling the pack lets it collect cobblestone.
An empty fluid tag prevents columns even above soul sand. After the edit,
water bubbles above both soul sand and dirt. Empty fluid support tags break
lily pads, frogspawn and sugar cane on a neighbour update. The new placements, mining
attempts, predicates and client packets all see the new members immediately.

Each takes one to two minutes and they can run side by side. The replay names
the steps it leaves out and why.

## Loot tables, predicates and item modifiers

`loot.py` records what packs can do with loot tables, predicates, item modifiers and
number providers, by id and written out in a command:

```sh
for mode in broken modifiers predicates players entities numbers selectors modify \
  tables contexts chests; do
  python3 tools/datapack-probe/loot.py "$ref/$mode" "$mode"
done
GLOWBERRY_PACK_LOOT_TRACE="$ref" cargo test -p glowberry-server --lib data::recorded
```

| Mode | What it records |
| --- | --- |
| `broken` | One mistake of each kind in a file, missing references, loops, and whether `/reload` minds |
| `modifiers` | Every item modifier on a range of items |
| `predicates`, `players`, `entities` | Every kind of test, and what one can ask of a player and of each entity |
| `numbers` | Number providers through `/compute` |
| `selectors` | `execute if predicate` and the `predicate` option |
| `modify` | `/item modify` and the last argument of `/item replace ... from` |
| `tables` | Entry types, pools, nested tables, sequences and `/loot` |
| `contexts` | What a table is told by blocks, mobs, chests, fishing, gifts, bartering and explosions |
| `chests` | Chests that name a pack's table, opened before and after it changes or goes |

The `predicates` fluid cases cover empty fluid, source and falling water,
flowing water and lava, and a waterlogged slab. State values are strings.
The `players` recording also asks summoned mobs about colours, collars,
salmon size and tropical fish patterns. The `modifiers` cases read tags,
the held item, XP and a missing path from `@s` in an item name. They also
compare source precedence and interpreted lists with invalid matches.

The replay's `known` gives the reason for each line it leaves out. Vanilla crashes
the command for a `time_check` with a period of 0, where Glowberry's test fails.

## Entity commands

`entity_commands.py` records `/attribute`, `/damage`, `/ride`, `/rotate`, `/enchant`,
`/swing`, `/compute` and `/setblock` over the same block: the replies, the outcome, the
state left behind and the packets two players are sent. The world stands still
between commands, so only what a command did shows. Use one fresh directory per mode:

```sh
for mode in gear_edit spawn_traits ride_hits fireball_entry attributes attribute_ranges attribute_bases0 attribute_bases1 attribute_bases2 \
  attribute_sent attribute_clients attribute_lives absorption damage damage_kinds0 damage_kinds1 \
  damage_kinds2 damage_types0 damage_types1 damage_types2 damage_players damage_rules \
  deaths deadly ride ride_kinds0 ride_kinds1 ride_turns ride_facing rotate enchant swing \
  swing_turns compute_command compute_invalid same_block completions saves stacks0 stacks1 \
  stacks2 lowered0 lowered1 lowered2; do
  python3 tools/datapack-probe/entity_commands.py "$ref/$mode" "$mode"
done
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref/trees" entities
GLOWBERRY_ENTITY_COMMAND_TRACE="$ref" \
  cargo test -p glowberry-server --lib -- data::recorded entity_replay
```

| Mode | What it records |
| --- | --- |
| `gear_edit` | Armour after a single edit to equipment and attributes, immediately and after a tick |
| `spawn_traits` | Follow bonuses and handedness after a summon with no tag. Cave spiders and mannequins lack the bonus. |
| `attributes`, `attribute_ranges`, `attribute_bases*` | Every subcommand, the range of each attribute and the bases of every mob |
| `literal` (data probe) | Failed writes on new and existing storage, explicit summon data and changed entity metadata |
| `absorption` | Attribute packets when players, armour stands and mobs gain, strengthen or lose absorption |
| `attribute_sent`, `attribute_clients`, `attribute_lives` | What clients are told, and what lasts through a relog, a death and the End |
| `damage`, `damage_kinds*`, `damage_types*`, `damage_rules` | Every damage type on everything that can or can't be hurt, by difficulty and game rule |
| `damage_players`, `deaths`, `deadly` | Shields, totems, death messages and deaths in the middle of a function or a selector's list |
| `fireball_entry` | A fireball hits on entering a box. Starting inside its margin leaves the target unharmed. |
| `ride_hits` | Projectiles rising into their riders, crystal knockback and the packets each client sees on removal |
| `ride`, `ride_kinds*` | Vehicle seats, including projectiles, loose items, orbs, TNT, crystals and frames, stacks, loops and distant riders |
| `environment` | Scalar values, colours, moon phases and adult and baby villager schedules at fixed times |
| `stacks*` | How many can sit on one another, joined, summoned and with a player on top, over a restart |
| `lowered*` | Health and absorption over a maximum lowered in the same tick, through hits, healing and effects |
| `ride_turns`, `ride_facing`, `rotate`, `swing_turns` | Which way things face, before and after a tick |
| `compute_command`, `compute_invalid` | Each context, and what it refuses |
| `same_block` | A comparator beside a block that is set again with other data |

Run `python3 tools/datapack-probe/entity_commands.py "$ref/attribute_wear" attribute_wear`
to see each player's own attribute packets alongside the other player's view.
In 26.4 both see sword attack speed, boots' armour and toughness, Soul Speed's
two modifiers on soul sand, the speed effect and creative reach. A player who
comes back into view sends even the bases of attributes affected by old gear.
At integer Y above soul sand a teleport from stone still uses the old
supporting column. A second hop between sand columns activates Soul Speed.
The `attribute_respawns` mode also checks a sword replacement after removing
its attack speed modifier and a clear and give in one tick. It kills Bob in
the overworld and the Nether with both values of `keep_inventory`. On respawn
the client sees the bases first, then any modifiers from retained equipment.
Later viewers still see the bases even if Bob lost his equipment.

In `ride`, Bob switches to spectator while mounted. Alice sees his seat empty
while frozen and stops tracking him when Bob confirms the exit teleport.
Read Alice again after Bob replies or the removal appears a step late. In `attribute_lives`,
wait for Bob to finish changing dimension before asking for attributes. In
`deaths`, compare the weapon change separately from the killing blow. Each
`same_block` case clears old drops and removes the random drops from `destroy` before a hopper can pick them up.

Vanilla lets any number ride one another, keeps a stack of 254 block displays through a
restart and loses all of one with 255, as saves nest at most 512 levels deep. Glowberry
refuses to join more than 200, which leaves room for the riders' own data. Only `stacks0`
is played back.

`known` in `commands/entity_replay.rs` and `commands/data/recorded.rs` lists where the two
differ. Vanilla takes a dead player's body away after a second, puts a mob's gear on in
its first tick and lets mobs without AI keep their speed.

## Synced registries

Run `python3 tools/datapack-probe/registries.py <fresh folder> <mode>` once per mode. The optional third argument is a Glowberry binary. Set `PROBE_SERVERS=1` to run one server at a time or `PROBE_ONLY` to select wire or broken cases by regular expression.

`wire` checks both known pack replies, replacements, pack order and filters. Compare entries by name because Glowberry keeps stock ids. `broken` records startup decisions. `damage_new` and `damage_changed` watch damage, tags, scaling and death messages. `enchant_new`, `decor` and `variants` cover commands, components and entities. `restarts` follows a pack through reload, disable, enable and restart. Glowberry deliberately preserves missing names on disk. The save fixture checks their return.

The `enchant_new` recording checks nested `all_of` arithmetic on protection
and a constant chance provider. The pig's boots have no attribute modifiers
so the result measures protection alone. One hit on Alice checks the wear
on an ordinary helmet and enchanted boots. The `broken` cases
`empty_drops_missing` and `empty_drops_invalid` check the enchanted target
even when the group contains no effects. To replay only this mode, record to
`$ref/enchant_new` and run `GLOWBERRY_REGISTRY_TRACE="$ref" cargo test -p glowberry-server --lib registry_enchantments`.

Use `tools/replays.sh record <folder> pack-registries pack-broken pack-references` then `tools/replays.sh run <folder> pack-registries pack-broken pack-references`. Keep recordings outside the checkout.

## Exploration maps

`python3 tools/datapack-probe/map_search.py "$ref"` records a seed 42 flat
world with structures enabled. Replay with
`GLOWBERRY_MAP_SEARCH="$ref" cargo test -p glowberry-server --lib map_searches_match_vanilla`.

The functions copy the barrel and command result immediately after the loot
line. A village gives a map at (144, 176). A monument gives no stacks, with
success 1 and result 0. A farmer and a wandering trader use the same named
sequence. The recording checks its next number after each command and menu,
and the complete merchant packets including prices, map ids and markers.
The wandering trader also draws a stock cartographer monument map from its
uncommon set. A discarded trade skips its price roll. The commands exercise fishing,
mining, killing and every destination. An empty stack still counts for spawn
and replace, while give and insert return zero. The last two replacements
draw from one reset sequence. Check the map ids, the two stick counts
(25 then 19) and the next random value (857822).
Glowberry lets other work run while the worker searches. Vanilla blocks its tick.

## Merchant trades

`python3 tools/datapack-probe/trades.py "$ref"` records the merchant offers
packets from the same flat world across reloads and restarts. Replay with
`GLOWBERRY_PACK_TRADES="$ref" cargo test -p glowberry-server --lib pack_trades_match_vanilla`.

The first farmer has a new trade and a replaced one through nested tags.
Changing the trade and set files takes a restart. Changing the tag reaches
the next farmer on reload. Removing the tag leaves the last list in force.
The original offers survive even a restart without their files. Later starts
exercise direct lists, an extended stock tag, an empty level, all three
wandering sets, inline predicates, modifiers and counts. The `costs` stage covers both
enchanting modifiers, a zero base price, a second payment and doubling
for a named stored enchantment. The `overflow` menu retains only its
ordinary offer after the other two prices wrap. The `clear_cost` pack
tries to remove a temporary component and fails to load. A missing trade,
broken JSON and a named item modifier prevent startup. The item modifier
registry isn't available when vanilla reads trades.

### Pack dimensions

Run `python3 tools/datapack-probe/dimensions.py /tmp/dims` in a fresh
location. The probe records configuration, login, respawn and command
replies in TSV files and copies the saved generation settings after each
stop. It needs the generated data and the server jar. It accepts the EULA
for its temporary offline servers.

The pack adds two dimensions to both new and existing saves. The preset
file stays unchanged. The short level saves under
`dimensions/test/deep/one`. On replacement, check the old floor at x 0
and the new floor at x 1024. On removal, the player keeps their position
in the overworld. Restoring the pack brings back the armour stand and gold
block. A repeating command block in each level appends to one list for
three steps. The probe forces the surrounding eight chunks too, so
scheduled ticks can run. It checks the list against that run's login
order and checks that the six saved presets are identical. The overworld
comes first and the remaining order can change between processes.

Use `original` with the preset probe and `overrides` with the worldgen
harness. Keep the output outside the checkout.

Append a server binary to the dimensions command for the same sequence
on Glowberry.
Glowberry preserves the missing player's original file in a separate
backup and keeps the stock order followed by sorted extra levels.

For saved chunks, run the following from the repository root. Use fresh
directories. The first two commands force the origin of a short flat
world, an empty flat world and two noise worlds. The comparison reads
the actual blocks and biomes independently of palette order. Neighbour
decoration can arrive in different orders on the dedicated servers.
The last command uses the worlddiff probe to reproduce vanilla's order
and checks all blocks, biomes and heightmaps in each origin chunk.
Append one or more names to select cases from `fixed`, `noise`,
`amplified`, `large_biomes`, `nether` and `end`. These probes accept
the EULA for temporary worlds.

```sh
python3 tools/datapack-probe/dimension_chunks.py /tmp/vanilla-levels
python3 tools/datapack-probe/dimension_chunks.py /tmp/gb-levels "$server"
python3 tools/datapack-probe/dimension_chunks.py compare /tmp/vanilla-levels /tmp/gb-levels
python3 tools/datapack-probe/dimension_chunks.py ordered /tmp/ordered-levels "$server"
```

### Short flat dimensions

Run with fresh directories to record vanilla and then check Glowberry's
origin chunks with the recorded decoration order.

```sh
python3 tools/datapack-probe/short_levels.py /tmp/short-levels
python3 tools/datapack-probe/short_levels.py /tmp/short-levels /tmp/short-replay "$server"
```

The levels have features and structures enabled. At seed 42 the mineshaft
starting in chunk (4, 0) has the same first room at y 7 to 13 with floors
at -32, 0 and 64. Height providers instead see the higher of zero and the
floor. Each sample logs the following random long to check the draw count.
Vanilla accepts logical heights from zero to the dimension height inclusive.
At zero the chorus fruit effect throws an invalid range exception. Glowberry
treats that as no landing.

The ceiling flag changes the centre pixel on a map. The arrow stays steady
in a custom level even with the built-in Nether type. Reopening after a
skylight change succeeds in both directions. At the sample above the floor,
switching skylight off gives zero and switching it on in the saved dark
chunk still gives zero. Glowberry recalculates incompatible imported light.

### Missing biomes

Run in fresh directories. The first two commands edit the same chunk over
three starts. The last checks two decorated noise chunks with fixed pack
biomes in vanilla's recorded decoration order.

```sh
python3 tools/datapack-probe/missing_biome.py /tmp/vanilla-missing
python3 tools/datapack-probe/missing_biome.py /tmp/gb-missing "$server"
python3 tools/datapack-probe/dimension_chunks.py ordered /tmp/biomes "$server" meadow frozen
```

With the pack removed, both servers report plains even though the new
generator names desert. Vanilla 26.4 writes plains into all eight sections
and keeps plains after the pack returns. Glowberry preserves the saved
names so that restoring the pack restores the biome. The two fixed sources
use a copy of meadow and one with temperature -0.75.

### Decoration and structures

Use one fresh directory for both commands. The first runs vanilla and
saves the decoration order. The second replays it with structures on.

```sh
python3 tools/datapack-probe/decoration.py /tmp/decor record
python3 tools/datapack-probe/decoration.py /tmp/decor "$server"
```

Append the same level id to both commands to run just one case. The two
extra levels (`test:fixed` and `test:custom`) and all three built-in levels
each have one gold marker in the origin chunk. Compare every block, biome
and heightmap in that chunk. The pack also changes carvers, structures,
sets, pools and processors. A match here only covers placements that
actually reach the origin.

### Structure order

Run in a fresh directory. The second command uses the decoration orders
and worlds recorded by the first.

```sh
python3 tools/datapack-probe/structure_order.py /tmp/order
python3 tools/datapack-probe/structure_order.py /tmp/order "$server"
```

At seed 480 in a flat jungle the origin has one temple and four loot
seeds. Vanilla sorts structures, sets, placements and carvers by path
across namespaces. Adding `a:temple` or `test:zzz` leaves the pieces, loot
and blocks identical. Adding `test:aaa` moves the temple from index 25 to
26. The piece stays put, all four loot seeds change and 542 blocks differ.
The replay compares each case to its own vanilla recording.

### Pack terrain

Use fresh recording folders and an absolute path to a debug or release server in `server`. Set `GLOWBERRY_SERVER_JAR` and `GLOWBERRY_DATA_DIR` to the matching jar and generated data.

```sh
python3 tools/datapack-probe/terrain.py /tmp/terrain
python3 tools/datapack-probe/biome_sources.py /tmp/sources record
GLOWBERRY_PACK_TERRAIN_REF=/tmp/terrain cargo test -p glowberry-server --lib pack_surface_matches_harness
python3 tools/datapack-probe/terrain.py /tmp/terrain "$server"
python3 tools/datapack-probe/biome_sources.py /tmp/sources "$server"
```

The terrain probe runs the worldgen harness before decoration and the preset probe for the extra level. At seed 42 the raw overworld chunk at (0, 0) has 98,304 block states and 1,536 quart biomes. The two decorated worlds use the same density graph and sea level 68. The extra level replaces surface material with granite over bedrock.

The second script checks a checkerboard crossing zero, a three-way depth selection and a pack changing coal size, exposure, placement range and swamp hut set weights. It leaves structures enabled. A fourth case uses a swamp with a candidate at the origin and checks the hut start, including its pieces. Both scripts replay each level’s recorded decoration order over a seven by seven square and compare blocks, biomes and heightmaps in the inner five by five. The Java probe leaves the outer ring unprocessed for cross-border shape updates. For a second replay use a fresh Glowberry output folder so the server cannot load the first run's chunks.

The `huts` case also checks eight submerged grass blocks. At (2, 59, -19)
the noise terrain is stone up to y 62. The surface rule puts water at
y 62 and dirt below. Carving leaves grass at y 59 under three water
sources. Decoration in chunk (0, -1) replaces the lowest source with
seagrass. The grass survives the shape pass. At (4, 58, 26) the cut
reaches the pool surface and exposes grass. One block east it stops
below the surface and leaves dirt.

The replay compares the saved species and positions of initial animal groups in the fixed plains, checkerboard and climate worlds. UUIDs and individual traits vary. For the quart coordinates and climate tie sequence used by the biome source tests, use a fresh folder.

```sh
PROBE_PACK_BIOMES=1 python3 tools/datapack-probe/biome_sources.py /tmp/source-points record tiles big climate
```

Read `vanilla/<case>/server/pack-biomes.txt`. For checkerboards the first column is quart X at Y and Z zero. For climate lists it is quantised depth with the other coordinates zero. The sequence visits both sides of a tie to check that the previous entry wins.
