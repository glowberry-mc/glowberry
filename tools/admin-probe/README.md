# Dedicated server administration

Run `tools/admin-probe/run.sh "$ref" "$bot"` with a fresh absolute directory outside the checkout and an Azalea bot built from this revision. This accepts the Minecraft EULA for the temporary server. Set `GLOWBERRY_SERVER_JAR` to use another bundled jar. The Java process has a hosts file with only localhost. On Linux you can also isolate the run with `unshare -Urn bash -c 'ip link set lo up && exec "$@"' bash tools/admin-probe/run.sh "$ref" "$bot"`.

The bot uses loopback port 25659, overridable with `GLOWBERRY_TEST_PORT`. It records January and June login ban expiries, kick, player ban, IP ban and an unlisted operator being disconnected by whitelist enforcement. The watcher normally expects a promotion and demotion, so the probe checks the disconnect packet in its log instead of its exit status. The server records command feedback in `disconnects.log`. The packet trace in `kick.log` includes the console announcement, emote and whisper before the kick.

Run `GLOWBERRY_ADMIN_PROBE="$ref" cargo test -p glowberry-server -- game::tests::admin expiring_ban dedicated_console` in the same time zone. Record and compare once with `TZ=Europe/London` for GMT and British Summer Time, then with `TZ=UTC` for UTC. The tests compare the three disguised chat packets byte for byte, the expiry text, the ordered English responses to [commands.txt](commands.txt) in `console.log` and all four JSON lists. They ignore creation times on new bans. Without a bot, run just the `dedicated_console` comparison.

Vanilla asks Mojang for names even in offline mode and uses the premium UUID when available. Glowberry derives the offline login UUID locally. The transcript compares the unknown UUID reply separately because vanilla can log it after shutdown starts. Online tests use a loopback fixture.

## User cache

Run these from the repository root with a fresh absolute directory in `$ref`. The server run accepts the Minecraft EULA. It uses loopback, a localhost-only hosts file and a blocked HTTPS proxy. The resolver probe uses a fake repository.

```sh
mkdir "$ref"
tools/run-java.sh tools/admin-probe/CacheProbe.java "$ref/resolver" > "$ref/resolver.log"
tools/replays.sh record "$ref" usercache
tools/replays.sh run "$ref" usercache
```

The recording samples `usercache.json` on startup, after an offline join, console and management calls, a flush and shutdown. Replay waits for asynchronous writes and compares order, spelling and UUIDs. It checks the date format and that hits leave expiry unchanged. The resolver log covers both modes, renamed players, name reuse, expiry by name versus UUID, damaged input and the 1,000 most recent rows out of 1,002 additions.

On Linux, add `usercache-expiry` to both replay commands. A small C library
advances only the server's wall clock by 40 days after Berry joins. Even
with Berry still connected, `op bERRY` expires the entry and grants the
lowercase offline UUID for `berry`. The next save contains that UUID.

Vanilla can retain an old alias in memory until restart and writes two UUIDs when a name changes hands. Glowberry removes both kinds of stale mapping and also caps the in-memory list at 1,000. Offline mode only accepts cached UUIDs derived from the exact stored name.

### Removing players without a cached name

Run `python3 tools/admin-probe/removals.py "$ref/removals"` and then `python3 tools/admin-probe/removals.py "$ref/removals" "$server"`. This uses the same isolated offline setup and accepts the EULA. The first two starts report startup rewrites, case-only renames and the order before and after shutdown. The third records completions and successful removals from each list in `trace.json`. Each operation has its own player so one lookup cannot prime the next.

All three lists suggest their entries. With no cache row, only lowercase names resolve to the original offline UUID. Commands treat a UUID as a name and cannot remove the entry. Management accepts a UUID with or without a name if the cache still has that UUID, even on an expired row. Name lookups discard expired rows. A different UUID in the list prevents removal by the newly resolved name.

## Damaged lists

Run `python3 tools/admin-probe/lists.py "$ref"` with a fresh absolute directory outside the checkout, then `GLOWBERRY_LIST_TRACE="$ref" cargo test -p glowberry-server --lib damaged_lists_match_vanilla`. The script writes `ops.json`, `whitelist.json`, `banned-players.json` and `banned-ips.json` with one damaged entry or a damaged document per case. The probe loads each with Mojang's list classes, records who is listed and any error in `vanilla.json`, adds one entry and leaves the saved file under `after/`. No server starts.

Vanilla silently drops an entry with no name or a bad UUID. Any other bad entry stops the read there and loses the rest of the list. A stock server then refuses to start if it was reading a ban list, but carries on with what it has for the other two and writes over the file on the next change. If a file can't be opened, it starts with an empty list even for bans. Glowberry's own rules are in [Console and operators](../../docs/running.md#console-and-operators). It also takes a comma after the last entry.

## Other players

Run `tools/replays.sh record "$ref" peers` and `tools/replays.sh run "$ref" peers`.
Alice sprints, takes damage and gains Speed while Bob watches. Carol joins partway
through. The clients record health, speed modifiers, punches, equipment,
head turns and entity events in order through two hand swaps, raising an
offhand shield, healing and death.

## Player movement

Run `tools/replays.sh record "$ref" player-motion` and `tools/replays.sh run "$ref" player-motion`.
Alice walks, turns, doubles back and jumps twice. The second launch has the same
velocity as the first, so vanilla leaves its velocity packet out. Bob records the packet types and
payloads in order each tick, excluding Alice's entity id. The grounded correction
after teleport sets the sampling phase. The recording runs at five ticks per
second to leave the clients time to send one position per tick.

## Join announcements and difficulty

Run `tools/replays.sh record "$ref" joins` and `tools/replays.sh run "$ref" joins`.
Two clients compare the join announcement with position, tab list and spawn packets.
The probe also compares repeated difficulty commands from a player and the console,
public announcements and the absence of private or suppressed messages in the log.

The same clients record the MOTD packet after the first position, three play
ping replies, spawn delimiters and the motion and power bundle after changing
a stationary fireball's velocity and acceleration. A dispensed charge pairs
with its item, a blaze shot without it. Clearing a blue wither skull's
`dangerous` flag sends field 8 as false to existing viewers only. A successful gravel landing
sends the block update and its temporary rendering before entity removal.
Closing a crafting grid returns the stack by inventory index before the usual
menu updates. Pick block, hand swaps, ordinary pickups and `/item` used the
usual menu packets. Bob takes a hit from Alice and dies. Only Bob sees combat
start before damage and end after death.

To check low space on Linux, run the temporary server in a private mount
namespace with a small tmpfs mounted at its world directory before startup.
Use a fresh flat world, give just one of the two clients operator status and
run `save-all`. Below 64 MiB free only the operator receives the empty
`low_disk_space_warning` packet. Swapping operators swaps the recipient.
Glowberry checks on the overworld IO thread, so allow for a later tick
before checking the operator's packets. Keep the jar, libraries and cache outside the mount. No disk needs filling.

## Game modes

Run `python3 tools/admin-probe/modes.py "$ref"` in the repository root with a fresh directory outside the checkout. This accepts the Minecraft EULA for two temporary offline servers on loopback. Set `GLOWBERRY_SERVER_JAR` to select another bundled jar. Replay both recordings with `GLOWBERRY_MODE_TRACE="$ref" python3 tools/admin-probe/modes.py target/debug/glowberry`.

The client records the hardcore and death screen flags, current and previous modes on login and respawn, difficulty and lock updates, death and mode changes. It tries a difficulty change while locked, changes the default with and without forcing, then reconnects, and checks that `/difficulty` leaves `server.properties` unchanged. On the forced server it mines waxed signs and tries to place stone on them with empty hands, ordinary items and matching and mismatched block, tag, rotation and block entity tests. It also checks component filters on chests and signs, off-hand and main-hand stone placement on an unsneaked waxed sign, mining a sign with a stick and Haste 255 with no movement packets after teleporting onto the floor or into the air, sending status-only movement packets claiming the opposite ground state, sampling across small gaps above the floor (0.05 to 2.0 blocks), rejoining on the floor or in the air, and respawning, then tests frames, paintings, minecarts, spawn eggs and water buckets with missing, mismatched and matching permissions. It checks a lever on both sides of a mode change. The hardcore server records death, a respawn request and the next login.

CI records both worlds and replays them against the integration test binary.

## Spectators and held items

Run `tools/replays.sh record "$ref" spectator held-items` in a fresh directory outside the checkout, then `tools/replays.sh run "$ref" spectator held-items`. Both use temporary offline servers on loopback. The clients acknowledge teleports and send the play packets directly.

The spectator plot records menu access, camera switches between a pig and a player, death, sneaking, mode changes, a dimension change, logout and chunk generation with the rule off. An ordinary attack and the dedicated spectator action are separate packets. When the target crosses dimensions the observer arrives there on their own camera. The plot also checks marker refusal, picking a block, the crafting grid after a mode change and the refusal message on a cart with unopened loot.

The held item plot checks knowledge books in both hands, debug stick selection and reverse cycling, horn listeners inside and at the range limit, spyglass use, configured spawn eggs and trial spawners. A survival book is spent even if a recipe is missing. No part of that list is granted. Standing players can open a chest and toggle a lever while holding a debug stick. Sneaking bypasses those actions. Only creative operators can edit the block. The egg plot checks whether the resulting pig has the supplied UUID and whether a chicken passenger appears.

## Survival tools

Run `tools/replays.sh record "$ref" survival-tools` in a fresh directory, then `tools/replays.sh run "$ref" survival-tools`. This accepts the EULA for a temporary offline server on loopback. Alice clicks with either hand while Bob watches. Each row in `tools.json` gives the tool, target, hand, other stack and sneak input, then both clients’ events, sounds and particles. The final flags check the block predicate, whether the original item remains, one use, one break and, for pumpkins, four dropped seeds. Wheat and carrots test whether the crop stayed at age zero because the growth amount varies.

## Harvests, placement and shared inventories

Use `tools/replays.sh record "$ref" harvest-drops placement-obstacles shared-chest using-items` with a fresh directory. Replace `record` with `run` to compare Glowberry. Each recording accepts the EULA for an offline server on loopback.

* `harvest-drops` watches all four horizontal faces from near and far. Both players must see the same spawns and pickups. Random draws vary, so each trace checks the fixed coordinates, packed velocity bounds and immediate pickup of four seeds. Hives, vines and bushes use ordinary drops.
* `placement-obstacles` checks the item count, sound and block updates when Bob stands in the way.
* `shared-chest` measures the cursor and both views of the chest after creative middle drags. Bob then kills Alice with a named sword and both clients check the item tooltip.
* `using-items` compares spyglass interruptions, throw sounds and cooldowns in packet order.

## Menu clicks and distance

Run `tools/replays.sh record "$ref" menu-routes` and `tools/replays.sh run "$ref" menu-routes`.
A stale click requests all slots and the cursor after each shift click at an
anvil, loom, stonecutter, cartography table, beacon, brewing stand and horse.
The probe also checks when a chest, crafting table and furnace close as the
player moves away, including changes to block interaction range.

## Game rules

The `inhabited-time` replay compares saved counter changes around one and
two players at three view and simulation distances. A clean flush can
leave the old value on disk. Alternating stone and dirt under the plot
makes each later flush reveal the live count. The distant forced chunk
checks that ticking alone does not count as a player visit.

The `spawn-area` replay keeps the client at two chunks and simulation at
five. With server views of three and eight it checks loaded conditions,
pig ages, furnace timers, falling sand and leaf decay across three rings.

The `ticket-move` replay teleports Alice inside a tick function. It checks
both loaded conditions in the function and the next one, then which pigs
aged on each turn. After that the outer chunks can change a tick sooner or
later, so it only checks that one pig or the other has each turn, and which one in
the end.

The `peaceful-biomes` replay checks summon replies and results, custom
light limits on spawners, sulphur caves and a crimson forest plot above
the Nether roof. Keep spawning off in each level until the platform is
loaded and built. A fixed number of steps can leave the floor missing
while the probe counts piglins in the caves below. Compare the species
present. Counts are in the log.

The `peaceful-spawns` replay compares monster types at midnight, under a
roof and underwater, then checks ordinary spawners and summons across
difficulty changes. It keeps the counts in the recording log.

The `monster-rules` replay counts fresh night spawns after commands, management
updates and a restart. It runs difficulty changes from all three dimensions.
It compares presence across 40 steps, since pack sizes vary and killing
slimes during setup can leave smaller slimes.

Run `python3 tools/admin-probe/gamerules.py "$ref"` in the repository root with a fresh directory outside the checkout. This accepts the Minecraft EULA for two temporary offline servers on loopback: a stock world (58 active rules) and a world with `minecraft:minecart_improvements` enabled (all 59 rules). Set `GLOWBERRY_SERVER_JAR` to select another bundled jar. Replay both recordings with `GLOWBERRY_GAMERULE_TRACE="$ref" python3 tools/admin-probe/gamerules.py target/debug/glowberry`.

The probe records defaults, bounds, permission checks across levels 0 to 4, `/gamerule` query and set feedback (bare and namespaced forms) and `execute store result` values, reactive client packets on rule changes, authorised and unauthorised `set_game_rule` client packets and persistence across a restart.

CI records both worlds and replays them against the integration test binary.

## Neutral anger

Run `python3 tools/admin-probe/anger.py "$ref"` in the repository root with a fresh directory outside the checkout. This accepts the Minecraft EULA for a temporary offline server on loopback and writes `universal-anger.json` (the `universal_anger` and `forgive_dead_players` matrix) and `pack-alerts.json` (tick-stepped pack alert timing for wolves, zombified piglins and bees in both summon orders). Set `GLOWBERRY_SERVER_JAR` to select another bundled jar, or `MODE=matrix` / `MODE=pack` to record one file.

Replay both recordings against Glowberry with `GLOWBERRY_ANGER_TRACE="$ref/universal-anger.json" GLOWBERRY_PACK_ALERT_TRACE="$ref/pack-alerts.json" cargo test -p glowberry-server --lib game::tests::gamerules::`. `GLOWBERRY_PACK_ALERT_TRACE` also accepts a colon-separated list of recordings.

## Client tick end

Run `python3 tools/admin-probe/tick_end.py "$ref"` in the repository root with a fresh directory outside the checkout. This accepts the Minecraft EULA for a temporary offline server on loopback and writes `tick_end.json`. Set `GLOWBERRY_SERVER_JAR` to select another bundled jar. Replay against Glowberry with `GLOWBERRY_TICK_END_TRACE="$ref" python3 tools/admin-probe/tick_end.py target/debug/glowberry`.

The client checks position, position-and-rotation, rotation-only, status-only and vehicle movement packets, confirming that only `move_player_pos` and `move_player_pos_rot` count towards the one-per-client-tick limit, that only `client_tick_end` (and a new login) resets it rather than server ticks, teleport accepts, respawn or dimension changes, and that a second position packet disconnects with `multiplayer.disconnect.invalid_player_movement`.

## Command blocks

Run `python3 tools/admin-probe/command_blocks.py "$ref/<mode>" <mode>` in the repository root for each mode below, with a fresh `$ref` outside the checkout. This accepts the Minecraft EULA for temporary offline servers on loopback. Add a server binary after the mode to drive Glowberry, then run `python3 tools/admin-probe/command_blocks.py compare <vanilla.tsv> <glowberry.tsv>`.

| Mode | What it records |
| --- | --- |
| `players` | Opening, editing, breaking and copying a block at each permission level and game mode |
| `editor` | Every change of mode and flags on each kind of block, powered and not, and bad input |
| `placing` | Items with and without block entity data, at each level |
| `commands` | What a block may run, its name, its output and who hears of it |
| `carts` | The cart editor, its metadata and items with entity data |
| `restart` | A running chain and what is saved, before and after a restart |
| `watch` | What other players are sent of an item with a command in it, whether a player or a mob holds it, it lies on the ground or a block shows it. Edits of blocks and carts from far away, and merges that only change the id or coordinates |

Some steps race the server's ticks and can land one step later. Only creative operators get tag query replies in `players` and `carts`. Glowberry also differs on purpose where vanilla shows a command to players who can't edit it: pick block with data and a cart's metadata reach operators only, an item's entity data takes level 2, and `watch` finds no command in what other players are sent of an item.

## Damage while loading

Run `python3 tools/admin-probe/loading.py "$ref/loading"` in a fresh directory.
This accepts the EULA for a temporary offline server. Append a server binary
to drive it instead. In `loading.tsv`, each `hit` records the transition,
teleport confirmation flag, loaded flag, damage type, remaining health and
replies. A tick function tries void damage once per tick on Timer while
their health is full. Read the attempt count alongside health in `timeout`.

On join and death respawn, the first hit without a loaded packet lands on
attempt 61. On dimension change the player waits for teleport confirmation
even beyond that point. Ender pearl damage gets through during that transfer.
The `dead` spread recording below uses a ping to ensure the server has
processed Bob's confirmation before Alice kills him.

## Forced chunks, searches and spreads

Run `python3 tools/admin-probe/locations.py "$ref/<mode>" <mode>` in the repository root for each mode below, with a fresh `$ref` outside the checkout. This accepts the Minecraft EULA for temporary offline servers on loopback. Modes can run side by side. `locate` tries every structure, biome and tag from seven places and takes most of an hour. The others take a few minutes each.

| Mode | What it records |
| --- | --- |
| `force` | `/forceload` replies and results, what ticks in and around a forced chunk with a player online, with none and after a restart, and the saved file |
| `locate` | Every structure, biome and tag in all three dimensions on seed 42 |
| `worlds` | Searches in flat worlds and in one without structures |
| `poi` | Range, ties between equal distances, claimed sites and saved chunks that aren't loaded |
| `complete` | Tab completions for the three commands |
| `surfaces`, `heights` | Which blocks `/spreadplayers` lands on, and how `under` picks a floor |
| `spacing`, `teams`, `refusals` | Distances, team grouping, the world border, other dimensions and failures |
| `edges` | Spreads at, across and far beyond the edge of the world |
| `dead` | Spreads that name a player who has died, in their first second and after it |
| `far` | Searches and forced chunks from beyond the edge of the world |

Record the command trees with `tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref/tree" locations`. Then replay the lot:

```sh
GLOWBERRY_LOCATE_TRACE="$ref" cargo test --release -p glowberry-server --lib -- commands::replay world::locate world::poi
```

`/spreadplayers` is random, so the replay compares its reply without the distance. It then checks both recordings for range, spacing, shared team spots, the height landed on and that the distance adds up. Give `pace`, `floating` or an autosave mode a server binary after its name to drive that instead of vanilla.

Run `tools/azbot/run-e2e.sh locations <server> <bot>` as an operator in survival. The bot forces a chunk 4,000 blocks away and watches a hopper there before and after a restart, finds a village and a desert, and spreads itself near spawn.

## Teleports

Run `python3 tools/admin-probe/teleport.py "$ref/<mode>" <mode>` in the repository root for each mode below, with a fresh `$ref` outside the checkout. This accepts the Minecraft EULA for temporary offline servers on loopback. Modes can run side by side. The world is frozen, so each row shows what the command did before anything ticked. Two clients watch. Vanilla only shows a client the entities in chunks it has sent and waits for each batch to be acknowledged, so both answer every batch and the script starts once their chunks are in.

| Mode | What it records |
| --- | --- |
| `forms` | Every form of `/teleport` and `/tp`, with replies, results and errors |
| `mobs`, `flying`, `placed`, `others` | Every kind of entity moved near, far and to the Nether |
| `riders`, `players`, `turns` | Mounts, riders and players on either, and how a turn carries over |
| `leads`, `sleepers` | Leads pulled apart and a villager taken out of bed |
| `crossings`, `views`, `far` | Other dimensions, what viewers are sent and chunks nobody has loaded |
| `many` | Several targets at once, and functions that move a mob every tick |
| `carts` | A command cart that moves or kills others, itself or everyone, with a fuse on each to count its turns |
| `cart_trips` | What goes and comes back in one command, and carts that act on the other dimension |
| `cart_riders`, `cart_seats` | A cart with riders, on a mount or with a player in it |
| `cart_order` | Who comes after whom in the tick list afterwards |

Then replay the lot:

```sh
GLOWBERRY_TELEPORT_TRACE="$ref" cargo test -p glowberry-server --lib teleport::recorded
```

The replay skips the kinds Glowberry can't summon or select yet. [recorded.rs](../../crates/glowberry-server/src/commands/teleport/recorded.rs) lists those and every other known difference with its reason. A villager summoned asleep into an occupied bed walks back asleep after a teleport. One that took a free bed gets up beside it instead.

## World edits

Run `python3 tools/admin-probe/world_edit.py "$ref/<mode>" <mode>` in the repository root for each mode below, with a fresh `$ref` outside the checkout. This accepts the Minecraft EULA for temporary offline servers on loopback. Modes can run side by side and take a few minutes at most. The world is frozen and two clients watch.

| Mode | What it records |
| --- | --- |
| `setblock`, `fill`, `clone` | Every mode and filter with its reply, result, limits and refusals, and the blocks, block entities, events and drops each client was sent |
| `dimensions` | Clones into and out of the Nether, open and closed |
| `biomes` | `/fillbiome` with and without a filter, its limits and the packets |
| `gaps` | Edits whose corners are loaded and whose middle isn't |
| `wide` | A strict fill across 545 chunks. Vanilla changes all 8,705 blocks. Glowberry refuses before the first write because more than 512 chunks would have to stay loaded together. |
| `overhangs` | Layouts with a tree or a portal that reaches past every piece's box into a chunk nobody loaded |
| `template`, `jigsaw` | `/place template` under every turn, mirror, integrity and seed, and `/place jigsaw` at several depths |
| `features-0`, `features-1` | `/place feature` for one of each kind, twice on the ground and once in the air |
| `structures-0` to `structures-3` | `/place structure` for all of them |
| `complete` | Tab completions |

The well comparison checks every fixed block and one suspicious sand block
under the water at each depth, including replacements on the second attempt.
The bonus chest can land anywhere in the target chunk with torches on supported
sides. Only the automatic spawn chest keeps a block clear of the edge because
the neighbouring chunks may still be unloaded.

In `features-0`, vanilla accepts both spellings of `void_start_platform` and
a `simple_block` with `to_place:{id:"minecraft:gold_block"}`. Each returns 1
with `commands.place.feature.success.inline`. A bare gold block id names a
provider instead and fails to parse, as do the old `simple_state_provider`
form, an unknown type and a missing type. Glowberry refuses inline definitions
before placement. The [world edit limits](../../docs/features.md#world-editing-commands)
explain why.

In 26.4, `structures-2` includes `place structure nether_fossil 24 -60 24`.
Both attempts replace the grass at y = -61. The replay compares every bone
block the client sees, including its axis.

The same recording places trial chambers twice at 24 -60 24. The layout
fits below y 0 because the ten blocks of padding start at the dimension
floor, y -64. Compare every block. Loot and item drops vary. Classic Flat
does not enable this set. With the same layers and biome and
`"structure_overrides":["minecraft:trial_chambers"]`, seed 42 has a
313-piece start at chunk 17,7.

Record the command trees with `tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref/tree" edits`. Then replay the lot:

```sh
GLOWBERRY_WORLD_EDIT_TRACE="$ref" cargo test --release -p glowberry-server --lib edit::recorded
```

[recorded.rs](../../crates/glowberry-server/src/commands/edit/recorded.rs) says which features and structures come from the level's own random. For most of those the replay only compares the reply and whether anything changed. A few can fail or change nothing on a second try at the same spot, so it only runs them. It skips what Glowberry refuses to place. Vanilla also sends clients one more ring of chunks than Glowberry, so blocks out there aren't compared. The [redstone probe](../redstone-probe/README.md#world-edits) checks the order of updates.

## Structure and jigsaw blocks

Run `python3 tools/admin-probe/structure_blocks.py "$ref/<mode>" <mode>` in the repository root for each mode below, with a fresh `$ref` outside the checkout. This accepts the Minecraft EULA for temporary offline servers on loopback. Modes can run side by side and take about a minute each. The editing player and a watcher record what they are sent.

| Mode | What it records |
| --- | --- |
| `players-0` to `players-4` | Placing, editing, breaking and copying both blocks at each permission level and game mode |
| `actions` | Every button in every mode, with the state, data and messages that follow |
| `limits`, `loose` | Sizes, offsets, integrity and names past every limit, and data no editor would write |
| `detect`, `detect-names` | Finding a size from corner blocks: how far, how many, which names and in which mode |
| `power` | Redstone beside a block in each mode, and what it leaves in memory |
| `saving`, `creatures` | The saved file: blocks, order, palette, block entities and entities, and entities coming back out, also from a structure without blocks |
| `names`, `files` | Where a name puts its file, bad names, overwriting, missing and corrupt files, suggestions and names the jar has too |
| `loading`, `odd-0`, `odd-1` | Every turn, mirror, integrity and flag, and damaged or strange files |
| `dimensions` | A swamp hut, a street and Generate with kept jigsaws on a platform at y 159 in the End and Nether, including saved block entities, ticks, starts and references |
| `jigsaws`, `generate-0` to `generate-2` | The jigsaw editor's fields, and generating with levels, joints and kept jigsaws |
| `restart` | What a stop keeps |
| `swaps`, `memory`, `kinds` | Only to read. The first two change files under a running server, which vanilla notices after a `/reload` and Glowberry once the structure has left its small cache. `kinds` saves one of every block |

Replay the lot against a server binary, which takes a few minutes:

```sh
GLOWBERRY_STRUCTURE_BLOCK_TRACE="$ref" python3 tools/admin-probe/structure_blocks.py <server>
```

`tools/replays.sh run <folder> structure-blocks` does the same. Answers that wait for the disk can come a line later than vanilla's, so rows from the log are compared without their order. A kind of row the replay doesn't know is an error. Three things vanilla saves aren't kept: an empty entry for a lightning bolt, how a pig is being steered, and the yaw of an item frame turned on a floor or ceiling, which nobody can see.

## Test blocks and tag queries

Run `tools/replays.sh record "$ref" test-blocks` in the repository root with a fresh directory outside the checkout. This accepts the Minecraft EULA for a temporary offline server on loopback. Replay with `tools/replays.sh run "$ref" test-blocks`.

Two clients record placing, editing, copying and breaking test blocks, the four modes, input changes, lamps, log messages and a restart. They query a command block, an empty chest, air, a command cart and a missing entity. Vanilla answers level 2 in survival too. The replay requires silence there because commands can be inside items and passengers.

## Test instance blocks

Record with `tools/replays.sh record "$ref" test-instances` and replay with `tools/replays.sh run "$ref" test-instances`. This accepts the Minecraft EULA for temporary offline servers on loopback.

Two clients check permission levels 1 and 2 in creative and level 2 in survival. The replay compares block changes, saved data, copied items, screen descriptions, template sizes, files and replies. It includes packets aimed at air and an unloaded chunk, an unknown test, saving without air, a rotated reset, export and a restart. The comparison treats a line break in a text component list the same whether NBT wraps it in a compound or leaves it as a string.

## Pearl riders

Run `python3 tools/admin-probe/pearl_riders.py "$ref/pearl-riders"` in the repository root with a fresh output directory. This accepts the Minecraft EULA for temporary offline servers on loopback. The three traces cover a pig struck by its own mount, an owner leaving with a second player watching, and a stop whilst the owner is online. The last trace moves the pearl into the Nether and summons a second one with an explicit owner and passenger. Read the owner's `ender_pearls` as well as the entity queries. With the pig already loaded after logout or restart, vanilla logs a duplicate UUID and leaves the original pig dismounted.

## Game tests

Record with `tools/replays.sh record "$ref" game-tests` and compare with `tools/replays.sh run "$ref" game-tests`. This accepts the Minecraft EULA for a temporary offline server on loopback.

Two clients check the dedicated command tree through all 17 subcommands, completions, permission errors, stored successes and results, selection, the bytes of position highlights, the editor and a frozen run stepped one tick at a time. The comparison ignores elapsed milliseconds. For an indefinite repeat it checks that the test ran, since the stop can arrive a tick earlier or later. Verification runs 100 copies in each of four rotations.

For tests that need a pack, record and run `pack-tests` to compare the four editor descriptions, template sizes and finished runs including failure and timeout messages. It saves the generated command tree and checks the branches visible through `/help test`. A temporary pack supplies block tests for missing and oversized structures, success, failure, logging and timeout. The clients record the replies and the console reads the stored success and result. Two requests while frozen, a stop, and a save and restart with a running test show what survives. On 26.4 the status still says `running` after the restart. These cases are separate from the editor replay.

Run `python3 tools/admin-probe/test_environments.py "$ref/environments"` with a fresh directory. It accepts the Minecraft EULA for a temporary offline server. The probe runs a mixed selection twice, changes settings mid-test and records the effects of stopping, replacing, failing and saving a running test. The function hooks append to storage so their order survives the test.

Vanilla 26.4 runs each environment separately, starting each at batch zero. The order repeated within one server but differed between recordings. Glowberry uses first appearance order. A frozen run applies setup immediately. Stopping, replacing or finishing the test restores the named settings, even after an operator edits them. Unrelated function changes survive unless teardown undoes them. Vanilla saved the active overrides when stopped mid-test. Glowberry keeps the original named values on disk throughout, including on a forced stop.

Record and replay `test-timelines` with `tools/replays.sh`. A test adds tracks to its dimension. At midnight another day track multiplies the sky light from 4 to about 1.07. Two entries in one list both apply, but two definitions in an `all_of` replace the list. After a restart the test no longer affects the sky. The replay waits for the batch to start before reading the stored command result, since Glowberry can wait for the template while frozen.

Glowberry accepts the four stock timelines. Extra pack timelines can set sky light or multiply it, with linear or constant interpolation. They can also override monster burning, bee shelter, creaking activity, eyeblossom opening and patrol spawning. Other custom tracks are rejected before the batch starts.

To check repeated rounds and hooks that stop or replace their own test, record and replay in fresh directories.

```sh
python3 tools/admin-probe/test_environments.py "$ref/hooks" hooks
python3 tools/admin-probe/test_environments.py "$ref/replay" "$ref/hooks" "$CARGO_TARGET_DIR/debug/glowberry"
```

Setup and teardown run every round. With two overrides of the same rule, setup sees the last value and normal completion restores the original. A stop during setup still runs teardown, which sees the restored 7. A replacement during setup runs teardown with 23. In the recording, replacing a test during teardown restored 7 while the new test was running and left the rule at 23 afterwards. The replay checks the same sequence of calls and requires Glowberry to restore 7 in this case. Glowberry limits nesting to 16 levels below the root and each environment to 256 changes. A reset only needs the structure.

## Tick control, stopwatches and random numbers

Run `python3 tools/admin-probe/tick.py "$ref/<mode>" <mode>` in the repository root for each mode below, with a fresh `$ref` outside the checkout. This accepts the Minecraft EULA for temporary offline servers on loopback. Most modes take a few minutes.

| Mode | What it records |
| --- | --- |
| `replies` | Every form of `/tick`, its results, the packets two players get and what a restart keeps |
| `frozen` | Entities, mounts, blocks, clocks, borders, functions, deaths and portals in a frozen world, then one step, four more and forty |
| `living` | Sleeping, throwing pearls, eating, loading chunks and spawning while frozen |
| `more`, `edges` | Who hears each command, how steps count down, how rates round, freezing around a sprint and 5,000 stopwatches and sequences |
| `travel` | Where the two tick packets go on a change of dimension |
| `floating` | How long a survival player can hover at each rate, frozen and in a sprint |
| `stopwatch` | `/stopwatch` replies, `execute if stopwatch`, freezes, rates and the saved file |
| `random` | `/random` ranges, sequences, seeds and flags, who sees them and the saved file |
| `diagnostics` | `/debug`, `/perf`, `/jfr`, `/version` and the debug subscriptions before and after losing operator status |
| `diagnostic_limits` | Missing macro arguments, recursive and delayed function traces, two stops in one tick and the report after losing operator status |
| `pace` | Ticks, time packets and keep-alives at different rates and in a sprint. Run it alone |
| `autosave_<rate>`, `autosave_sprint`, `autosave_frozen` | When the world saves itself. These take ten minutes |

Record the command trees with `tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref/trees" ticks`. Run `python3 tools/admin-probe/diagnostics.py "$ref/perms"` to check the commands on a dedicated server with five clients, one per permission level. Level 3 gets `/debug` and level 4 gets `/perf`. The diagnostics replay checks feedback and stored results, allowing for elapsed times and generated filenames. A performance report arrives on a tick boundary and is recorded as separate chat even when it lands among the replies to a command.

```sh
GLOWBERRY_TICK_TRACE="$ref" cargo test -p glowberry-server --lib -- commands::tick commands::diagnostics
```

Subscription 0 sends a `debug_sample` each tick at operator levels 1 to 4. The list replaces the previous one. One last packet can arrive after unsubscribing. The replay checks the shape of the four nanosecond counters and the sample type. World overlays use separate block, chunk, entity and event packets. The five clients in `diagnostics.py` subscribe to neighbour updates and game events. The replay compares every neighbour and game event packet at each permission level. Damaging a pig produces no game event packet until a nearby sensor can hear it.

Vanilla reports a missing macro argument and a trace of zero commands in zero functions, leaving an empty file. Hitting the command limit leaves a partial trace with no completion message. Both stops in one tick succeed and only one report arrives. The starter still receives the timing and report filename after losing operator status.

Run `python3 tools/admin-probe/overlays.py "$ref/overlays"` to record the remaining registry entries with a client that acknowledges chunk batches. Each row in `values.tsv` gives the scene, packet name and body in hex. Compare with `GLOWBERRY_OVERLAY_TRACE="$ref/overlays" cargo test -p glowberry-server --lib commands::diagnostics::tests::`. The hive value includes the block id, number of occupants, honey and smoke. Repeating a subscription sends no unchanged hives. Removing one sends an absent value. Unloading sends nothing, and coming back gives a fresh snapshot, even across dimensions. The breeze value carries an optional target entity id and an optional jump position. The replay compares the idle breeze and the bee with a remembered hive and flower, ignoring only their allocated network ids. It checks the 27 section centres around the claimed site and an air marker at the player’s feet. The stock server can repeat the same village section for several sites. Glowberry sends each visible centre once and clears it when the last claim goes. The Nether at seed 42 has a fortress starting in (0, 0). Keep the recorded world beside the trace. Run `GLOWBERRY_OVERLAY_TRACE="$ref/overlays" cargo test -p glowberry-server --lib nether_structure_matches_vanilla` to compare the full chunk packet with the boxes from its saved start. Empty chunks and neighbouring references send no structure value. The raid overlay sends a list for each visible chunk, even when empty. The replay checks the origin before, during and after the raid, using the centre chosen by the villagers in the recording.

Structure bounds read only saved boxes and apply the usual terrain margin. Village sections follow raid claims within the world height, including neighbouring section centres below the floor. The recorded centre below the flat world is at y -72. On subscription, hive values precede the repeating intersection markers. Glowberry spends the remaining packet budget on intersections in chunks already sent to the viewer.

Bees report two optional positions, a travel counter and a list of excluded hives. Glowberry tracks return progress with nectar and has no exclusion list. Villager brain values carry the profession, XP, health, inventory, golem eligibility, activity, behaviours, memories, gossip and claimed and potential sites. Glowberry reports its own schedule and memories. The goal selector lists numbered priorities, including inactive goals. Glowberry has no such list. Block intersections repeat every tick, with 0 for block, 1 for fluid and 2 for air.

Record and replay `entity-paths` with `tools/replays.sh`. The husk starts on a straight route to the player. Compare its first route, cursor, waypoint tolerance and progress timer. Later it may wander when the player changes to spectator. Glowberry sends the actual route, with open or walkable cells, and clears it when navigation stops. It reuses the search queues, so it sends empty frontiers and zero penalties and scores.

Run `python3 tools/admin-probe/overlays.py "$ref/wires" --wires` to enable the stock redstone experiment. Powering and unpowering a line sends one orientation per wire in each direction of the change. The ordinary evaluator sends none. Glowberry has only the ordinary evaluator.

Vanilla reports game event listeners when they register. It sends no snapshot of existing sensors on subscription and no absent value on removal. In the `return` scene the calibrated sensor at (6, -60, 3) arrives before the hive values. Glowberry sends listeners each time it sends their chunk. In the stock recording, `back`, `death` and `cross_death` had no repeat packet for that sensor. The `after_death` and `after_cross` scenes check subscriptions after respawning in the same dimension and from the Nether. Both still receive tick samples, neighbour updates, game events and new listener, hive and breeze values without subscribing again. A newly placed sensor, shrieker or catalyst reports eight blocks, a calibrated sensor sixteen. An allay reports its vibration range before its jukebox range when entering a section.

The `forage` scene sends a worker home with nectar. Its bee packets count the journey separately from the saved pollination timer. Glowberry has no equivalent of the rejected hive list and shares the flight clock with other goals. The intersection packets report individual collision visits, including repeated visits to the same block. Sampling final positions would miss those visits. The wire changes in this plot produced no `redstone_wire_orientations` packet.

Record pearl expiry with `python3 tools/admin-probe/pearl_expiry.py "$ref/isolated" stationary` and `python3 tools/admin-probe/pearl_expiry.py "$ref/prepared" crossing`. Replay with `GLOWBERRY_PEARL_TRACE="$ref" cargo test -p glowberry-server --lib frozen_pearl_expiry`. The owner stays away so a teleport ticket cannot mask expiry. A tick function checks the centre before game time advances. The last loaded sample after a fresh renewal is 40, so the centre is gone after step 41. Renewals occur on flight ticks 1, 40 and 79. Crossing a chunk boundary on tick 11 moves the next renewal to tick 50. The crossing plot generates and saves the destination first to separate ticket expiry from pending chunk IO.

The `far` samples in `living` check the pig and chunk at the site of a killed pearl after the player teleports away, including 20 seconds of frozen time and five subsequent steps. Every sample in `frozen` and `living` says how many ticks the player has had since the scene began, so the replay asks at the same moment without a clock. The riding scenes mount Alice in the same function that resets her clock. Measured times are left out of the comparison. Give `pace`, `floating` or an autosave mode a server binary after its name to drive that instead of vanilla.

Run `tools/azbot/run-e2e.sh tick <server> <bot>` as an operator in survival. The bot hangs a diamond in a frozen world, steps until it lands, sprints through ten minutes and draws twice from the same seed.

## Input order

Run `tools/replays.sh record "$ref" input-order` and `tools/replays.sh run "$ref" input-order`. The offline operator sends an action and a state query in one write, then repeats the query after a console barrier. A slower tick gives the batch room to arrive together. The game time is asked for on both sides, and a batch that a tick ran through is set up and sent again, up to 20 times. Each pair in `order.json` records which queries saw the condition. The snowball and cow start with the condition true. The other actions make it true.

Both command packets see the state before movement, a held slot change, a container swap, digging, emptying a composter, throwing a snowball and hitting a cow. Neither a client tick boundary nor a separate write after a list reply makes the server apply the slot change early. Between two messages the unsigned command answers first. The signed command answers between the messages once chat is active. A cold first chat can arrive after either command. The signed command packet carries no argument signatures on this offline server. The chat probe covers signed arguments.

The completion case sends a tab request immediately before a list command. Stock replies with suggestions before the list reply.

## Gameplay

Run `python3 tools/admin-probe/gameplay.py /tmp/gameplay`, then
`GLOWBERRY_GAMEPLAY_TRACE=/tmp/gameplay python3 tools/admin-probe/gameplay.py target/debug/glowberry`.
Alice clicks lights in all four game modes while Bob listens for placement.
Alice leaves Spectator for Creative by the ground and high up, to see whether
she still flies. Water then flows one stepped tick at a time onto both players,
standing and flying in Creative. The recording fails unless they are. It has
the tick each hears the other splash, and whether Alice hears Bob push against
the current.
Bob moves 200 blocks away for the Wither charge, once with global sounds
and once without. The TNT cases check saved numbers and blast packets,
leaving the capped charge unexploded. A stick with death protection orders
two sounds around effect removal, teleportation and a new effect.

## Command results and suggestions

Run `tools/replays.sh record "$ref" command-values` then
`tools/replays.sh run "$ref" command-values`. Alice is an operator and Bob
is not. The probe compares their completion packets, error components and
both callbacks from each command. A value of -999 means the store never
ran. A successful command can return zero or a negative number.

Use `command-spaces` to compare empty team and objective names, trailing
spaces, stored results and the lists after each change. A small data pack
adds a mixed-case advancement criterion for the completion packets.

Run the same pair of commands with `command-fill-limits` to check oversized
fills along an axis and diagonally. It swaps the view and simulation
distances to distinguish their effects on the error at the far corner.

`command-arguments` uses one route per argument type in the generated
command report. It compares the raw replies for empty, partial and
namespaced input as an operator and as a player. It also sends `@z`
alone and with a trailing word to check error order, context and stores.
Some arguments accept arbitrary text, so those cases can succeed.

`command-perf` groups start and stop requests in two permission level
four functions. It checks only the six stored callbacks, ignoring any
profiling data the server writes in its disposable world.

## Sprint boundaries

Record with `tools/replays.sh record "$ref" command-sprints` and replay with
`tools/replays.sh run "$ref" command-sprints`. A tick function sends a marker
for each world tick. Count markers from the first state packet to the sprint
report, before another regular tick can slip in. The log retains the measured
speed and the JSON compares the report position, state and step packets and
stored results. Stop, replacement and pending steps use functions to issue
both commands in the same tick.

## Command target counts

Use `command-targets` with both replay commands. Three players run a pack
that stores success and result for empty, single, multiple and repeated
selections. The first Speed refresh runs in the original function. The
next runs after players have ticked. The final two rows record which
messages reached the operator before the following list reply.

Use `command-scores` to compare all nine scoreboard operations. Each row
keeps the visible score packets and chat in wire order, then the stored
success and result. The two sources are ordered by distance so the second
divisor is zero. Check the preceding score update even on failure.
The probe changes team colours before repeating equal writes. Compare the
decoded display compound as well as the number. A stored value of -999
means the callback never ran, as happens on a read-only swap.

Use `command-failures` for read-only writes inside functions and forks.
The log records the lines that ran before and after the write. Compare
the caller's replies and the command block's last output too. The next
tick and the next block in a chain start separate runs.

## Multipart command targets

Run `tools/replays.sh record "$ref" command-parts` and
`tools/replays.sh run "$ref" command-parts`. A frozen flat world holds one
tagged dragon with AI disabled. Its parts start at the origin. The probe
reads a part UUID from chat and tries it as a selector. It compares counts,
stored results, feedback keys, positions and the body's health. The raw log
keeps the per-session UUIDs and the full data reply.

The companion `command-more` case covers advancement scopes, item sources,
attributes, player and mob selectors, score displays and waypoint edits.
Each group writes a separate storage key. A missing callback stays absent,
including an empty execute branch. Single-entity arguments use an empty
selector with a limit of one, then the same player twice.
