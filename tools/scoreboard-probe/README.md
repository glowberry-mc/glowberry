# Scoreboards, teams, bossbars and locator icons

Run from the repository root with a fresh absolute directory outside the checkout.

```sh
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref"
GLOWBERRY_SCOREBOARD_WORLD="$ref/worlds/scoreboard" cargo test -p glowberry-server --lib scoreboard -- --nocapture
```

The probe joins alice and witness on a game test server. It writes the packet bodies
without IDs in hexadecimal to `vanilla.tsv`, interleaved with the commands,
feedback, errors and sampled distances. The boss event UUID changes on each run.
Only alice belongs to the bar. Both players belong to the team. Alice gets credit
for a zombie and a pig. Both zombie selectors match the
plain name `Zombie`, while damage and kill feedback show `[Red]Zombie`. The jump
award comes after the commands.

The probe seeds a score for a missing objective. Vanilla logs the holder and
objective and skips that score. It still saves the new scores. The operation
cases cover both signs and zero on both sides of `%=`.

The `tree` row is the vanilla command packet for the five roots in isolation.
This keeps the wire indices independent of unrelated commands. The replay
compares all 174 nodes, including flags, argument properties and suggestions.

For each view distance the probe changes the client setting before the server
setting so the server recalculates the tracked chunks. It moves alice to the
opposite side of witness between samples. The replay compares the position
payload at 856 distances across eight views. On the positive X axis, block
positions end at the edge of the last visible chunk. From 333 blocks away
the marker shows a direction even with a larger view. Gradual movement can
keep an existing marker type for longer. The equipment replay checks removal
and restoration for a carved pumpkin and a zombie head.

The Rust tests check the packet bodies, omitting the random boss event UUID.
The optional world check reads the saved scores, team and custom boss event,
then adds a field to a score and checks its next snapshot in memory.
Keep the recording and the world outside version control.

Run `tools/azbot/run-e2e.sh scoreboard <server> <bot>` for two clients in a fresh
flat world and a second visit after a server restart. Use an operator named
alice and a regular player named observer. The script supplies both.

## Execute chains

Use a fresh directory outside the checkout. The optional final argument selects
the command fixture instead of the scoreboard and waypoint recording.

```sh
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref" execute
GLOWBERRY_EXECUTE_TRACE="$ref/vanilla.tsv" cargo test -p glowberry-server --lib execute_
```

`functions`, `data` and `entities` instead of `execute` record only the command trees
of those groups at each permission level, for the [data pack probe](../datapack-probe/README.md).

The fixture waits for the plot to tick before summoning the pigs. It records
each command, every success flag and integer result delivered by vanilla,
feedback, entity positions and command storage. A failed terminal test reports
a failure. A branch filtered out before the terminal command has no callback.
The replay checks ordered callbacks, conditional messages, errors and non-axis
positions. Vanilla suppresses errors after a fork even with one surviving branch.
This includes errors in a condition with a continuation. A terminal condition
and a standalone summon still report failures.

The plots compare item counts and slots on vehicles, a frame, a villager, a
donkey, piglin, pillager, wandering trader and block containers. They exercise
passenger, controller, owner, origin and attacker relations, including jockeys
and vehicles with AI disabled.
The replay checks root, named and list compound filters and compares command
storage after both matching and mismatched writes. It reads the same entity
snapshots for the frame and age queries as it does for `if data`, since
Glowberry lacks `data get`. The replay records explicit differences for
unsupported live stores: `Fuse` on cows and `Invulnerable` on pigs.

The replay reads the cows' health, position, yaw and
vertical speed, furnace timer, placed block and storage compound from the trace.
After a restart it checks the storage again and loads the Nether chicken that
was outside the selector's view when summoned.

The command packet contains only the execute root. Keeping the dispatcher's
original root preserves the back edge from run. Each permission level has a
packet and completion rows for the first keyword, relations, conditions and
store destinations. The replay checks the packet body byte for byte and the
sorted literal completions. Keep the recording and world out of version control.

Run `tools/azbot/run-e2e.sh execute <server> <bot>` on a fresh flat survival world.
The operator checks that each pig has exactly one tagged cow a block above it,
that a terminal count reaches the scoreboard and that a tagged chicken summoned in
the Nether from the overworld is nearby after the dimension change.

The `ticks` mode records the trees of `/tick`, `/stopwatch`, `/random`, `/time` and
`/version` for the [admin probe](../admin-probe/README.md#tick-control-stopwatches-and-random-numbers).
The `functions` mode records the trees of `/function`, `/return` and `/schedule`
at each permission level for the
[data pack probe](../datapack-probe/README.md#functions). `data` does the same for
`/data`, `/clear` and `/item`.

The `locations` mode records the `/forceload`, `/locate` and `/spreadplayers`
trees at each permission level and the point of interest behind every block
state. The [admin probe](../admin-probe/README.md#forced-chunks-searches-and-spreads)
replays them.

## World borders

Choose five fresh absolute paths outside the checkout for `ref`, `extra`, `shots`, `spawn` and
`portal`. Keep the worlds and packet recordings outside version control.

```sh
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref" border
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$extra" border-extra
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$shots" border-shots
GLOWBERRY_BORDER_TRACE="$ref" GLOWBERRY_BORDER_EXTRA="$extra/extra.tsv" GLOWBERRY_BORDER_SHOTS="$shots/shots.tsv" cargo test -p glowberry-server --lib border
GLOWBERRY_BORDER_PLOT=1 tools/spawn-probe/run.sh respawn "$spawn"
GLOWBERRY_RESPAWN_TRACE="$spawn" cargo test -p glowberry-server --lib world_spawn_radius_matches_vanilla
GLOWBERRY_BORDER_PLOT=1 tools/block-probe/run.sh "$portal" portals
GLOWBERRY_PORTAL_BLOCKS="$portal/mobs.txt" cargo test -p glowberry-server --lib recorded_portal_creation_in_a_cold_nether
```

The border fixture isolates the command tree and captures command results,
feedback, errors and packet bodies for a joining player. It changes the size,
centre, damage settings and warnings, tries unchanged values and tests the
dedicated server's size limit. It checks digging across the edge, movement
from each side and twelve ticks of health at each of five positions.

After 25 ticks of a 100 tick shrink, alice visits the Nether and comes back.
The Nether has a fixed diameter of 42. The overworld has 75 ticks left to
shrink from 48.75 to 15. The replay compares the initialisation packets and
both saved compounds, then opens the saved world again.

The second recording tests fractional edges, placement across a face, item
movement, arrows and thrown items. The push on an item just outside the
edge is random, so the replay checks the first push against its range.
It also records where a pearl leaves its owner. Two command blocks start a
shrink during the overworld tick. The Nether takes its first step that tick,
the overworld on the next. The replay checks both sizes and command results
through the end of the shrink.

The third recording follows arrows and snowballs across fractional edges
and back in from outside. The replay checks positions, velocity along the
shot axis and removal, including the ticks after an arrow bounces. The
remaining projectile and explosion rows are for manual comparison.

The optional spawn plot repeats the dry and flooded columns inside a four
block border. The portal plot moves the Nether border so the usual exit is
outside it and checks every block of the replacement frame and opening.

Run `tools/azbot/run-e2e.sh border <server> <bot>` to check an operator in a
fresh survival world. The bot tries to walk through the border, teleports
outside it to take damage and rejoins during a timed shrink after a restart.

## Time and `data get entity`

Use a fresh directory outside the checkout:

```sh
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref" time-data
GLOWBERRY_TIME_DATA_TRACE="$ref/vanilla.tsv" cargo test -p glowberry-server --lib time_and_data_get_match_vanilla
```

The `time-data` fixture records wire `ClientboundSystemChatPacket` bodies,
plain feedback and command outcomes for `/time set` (ticks, units, named
markers and already-at-value failures), `/time add`, `/time query` (`day`,
`time`, `gametime`) and `data get entity` on players and non-player entities
(no path, path, scaled path, missing path, multiple matches and selector
errors). Keep the recording and world outside version control.

## World clocks and timelines

Use a fresh directory outside the checkout and run both phases against it:

```sh
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref" time-clocks
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref" time-clocks-restart
GLOWBERRY_TIME_CLOCKS_TRACE="$ref" cargo test -p glowberry-server --lib time_clocks_match_vanilla
```

The `time-clocks` fixture isolates the `/time` command tree at all five
permission levels and records feedback packets, outcomes, `SetTime` packets,
sky darkening and daylight detectors across `set` (ticks and markers), `add`,
`query` (`time`, `gametime`, timelines and `repetition`), `pause`, `resume`,
`rate`, `of <clock>`, `gamerule advance_time`, the Nether
(`commands.time.no_default_clock`) and the End (`minecraft:the_end`). It saves
non-default rate, pause and partial-tick state to `world_clocks.dat`, and
`time-clocks-restart` reopens the same world to verify persistence across a
restart. Keep the recording and world outside version control.

## Skipping the night

Use a fresh directory outside the checkout:

```sh
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref" sleep-clock
GLOWBERRY_SLEEP_CLOCK_TRACE="$ref/vanilla.tsv" cargo test -p glowberry-server --lib skipping_the_night_matches_vanilla_clock
```

The `sleep-clock` fixture puts one player to bed and runs whole server ticks
until they wake, four times: with the clock running, with it paused, with
`advance_time` off and during a thunderstorm. After each tick it records the
game time, the overworld clock, sky darkening and the rain and thunder levels,
and between ticks the complete `SetTime` packets. Joining, travelling to the
Nether and back and changing the time by command send the current game time.
The regular sync and the morning clock carry the time at the start of the tick.
The sync goes out after the tick functions. It follows the server's own tick
count, so a freeze leaves it at a different point of the game time.
Keep the recording and world outside version control.

The `edits` mode records the command trees for `/setblock`,
`/fill`, `/clone`, `/fillbiome` and `/place`. The [admin
probe](../admin-probe/README.md#world-edits) replays them.

## Command audiences and player victims

Run `tools/replays.sh record "$ref" audiences helmets` and
`tools/replays.sh run "$ref" audiences helmets`.

The audiences recording puts witness in the Nether at the same coordinates as
alice in the overworld. Each command runs from the console and as alice.
The rows give recipients, resolved text, feedback and the command result.
The selector names the sender and the wildcard score belongs to the reader.

The `feedback` replay checks command trees at all five permission levels,
the help lines for those roots, completions, errors and results. It compares
each viewer's particle and sound bytes (apart from the random sound seed),
then runs commands as a pig and moves one recipient to the Nether.
Run `tools/replays.sh record "$ref" feedback` and `tools/replays.sh run "$ref" feedback`.

The `locator` replay walks a marker across the limits of block, chunk and
angle tracking at three view distances, including a walk behind a wall.
It also checks full text components in command feedback and score packets
for players, named mobs and made-up score holders.

The helmets recording uses a fresh world for each wearer of an iron helmet.
Alice deals a lethal hit to witness with inventory kept. The four criteria in
[helmet.json](helmet.json) check the victim of the hit and kill, the source
of the damage and the source and direct entity of the killing blow.

The `body` replay records each player tick after `/kill` through the removal of the body. The `deaths` plot of the entity command probe also records what both viewers see.
