# Compact velocity probe

Prints the bytes that vanilla's low precision vector codec emits for the
inputs used by the Rust fixtures in `crates/glowberry-protocol/src/codec.rs`.
The probe calls the codec directly through the public vector API.

Run with Java 25 and the files from `cargo xtask datagen` in `data/` or next
to `GLOWBERRY_DATA_DIR`.

```sh
tools/run-java.sh tools/velocity-probe/VelocityProbe.java "$(mktemp -d)"
```

Keep the server files and probe output outside version control. The Rust
tests store just the expected bytes for the chosen inputs.

## Hunger and consumables

Use a fresh directory for the offline player and an observer.

```sh
work="$(mktemp -d)"
printf 'level-seed=42\ngenerate-structures=false\nonline-mode=false\n' > "$work/server.properties"
tools/run-java.sh tools/velocity-probe/PlayerProbe.java "$work" hunger
GLOWBERRY_HUNGER_TRACE="$work/players.txt" cargo test -p glowberry-server --lib game::food
```

The first rows measure exhaustion after walking, sprinting, both jumps,
wading, swimming, taking and dealing damage and eating cake. Fresh players
then start hungry or hurt on each difficulty, with natural regeneration on
and off. Each tick records health, food, saturation and exhaustion.

The use rows compare duration, interruption, full hunger, held remainders,
effects, sound packets for both listeners and the cooldown packets. The bottle
cases compare amplifier, duration, particles, icon and sound with an existing
stronger or weaker omen. A patched potion combines stew and potion effects
with a final clear, a 36 tick use and a cooldown shared with a patched pearl.
A wind charge cools independently.
Stew identifies how many draws the shared eating effects consume on the
last tick. The dry riding case uses seed 1 so the first attempt lands
from the seat. The other cases use seed 42. The next draw after teleporting
marks the end of the attempts. Replay checks landings on foot, at the world
border, on a pig over dry and flooded floors and above a Nether bedrock roof.
It checks the teleport sound against each landing and the bottle disposal
sound against the centre of the player's block.

## Player statistics and experience

Use a fresh directory. The offline connection fills all but two spaces in
a dirt stack, touches seven dropped dirt twice, drops one item, mines dirt,
walks 0.256 blocks and tries to eat at full hunger. The first touch leaves
five dirt on the ground. Only the second touch awards a pickup, for five.
The recording includes the statistics packet before logout, two requests
after rejoining and dying, and the saved JSON. The replay compares the
packet entries in sorted order because the wire map has no defined order.

```sh
work="$(mktemp -d)"
printf 'online-mode=false\nenforce-secure-profile=false\nview-distance=2\nsimulation-distance=2\n' > "$work/server.properties"
tools/run-java.sh tools/velocity-probe/PlayerProbe.java "$work" stats
actions="$(mktemp -d)"
cp "$work/server.properties" "$actions/"
tools/run-java.sh tools/velocity-probe/PlayerProbe.java "$actions" actions
GLOWBERRY_STATS_TRACE="$work/players.txt" GLOWBERRY_STATS_ACTIONS="$actions/players.txt" \
  cargo test -p glowberry-server --lib statistics_match_vanilla
```

The actions recording saves a JSON snapshot after each step. The replay checks
the whole document, including time counters, tool use on instant breaks and
failed harvests, a broken pickaxe, melee hits, kills and a fall after a
zombie hit. It compares survival and creative block interactions, normal and
shift-click crafting, trades, stonecutting and an anvil rename. Quick moves
at the merchant and the stonecutter leave a zero entry for crafted air.
Only the merchant also counts the goods transferred.

The movement sequence covers sprinting, crouching, flight, a supported
ladder, wading, walking underwater, swimming, gliding, falling and riding a
skeleton horse. A move of 0.4 blocks across and 0.3 vertically distinguishes
horizontal distance (40 cm) from the full distance (50 cm). Surfacing and
diving change the distance category on the next tick.

Each XP row records the level, total, bar fraction, points within the
level, held item damage and action. The commands cross level boundaries
in both directions and try setting points exactly at the next threshold.
A six point orb repairs a pickaxe with five damage before logout. The
second connection loads the same player file before the death check.

## Player movement and gliding

The `movement-edges` replay starts one block inside each limit so the speed
check can distinguish a clamped step from an impossible jump. It records
the final position on foot and in a boat after a report 40 million blocks
from the origin on each axis, in both directions.

`PlayerProbe.java` runs a stock 26.4 dedicated server offline. Two in-process
connections play the pilot and the observer. The pilot feeds movement and
gliding packets to the server. The observer records the tracker’s pose and
shared flags. Run in a fresh directory, once with each value of `allow-flight`.

```sh
for flight in false true; do
    work="$(mktemp -d)"
    printf 'level-seed=42\ngenerate-structures=false\nonline-mode=false\nallow-flight=%s\n' "$flight" > "$work/server.properties"
    tools/run-java.sh tools/velocity-probe/PlayerProbe.java "$work"
    GLOWBERRY_PLAYER_TRACE="$work/players.txt" cargo test -p glowberry-server --lib game::movement
done
```

The trace covers corrections with both movement rules, stepping, jumping,
climbing, sneaking at a ledge, slow blocks, falls, sliding and a launch
of 11 blocks per tick. Falls onto beds and slime blocks record position,
damage and vertical speed with and without sneaking. The scaffolding
trials cover walking in, standing inside, climbing and sneaking down.
The probe samples support heights for scaffolding and powder snow with
different footwear, fall distances and sneaking states.

It records eye and hitbox dimensions with each pose. A crawl has the
swimming pose without the swimming flag. A low ceiling can force the
crouching pose without setting the sneaking flag.

The start trials distinguish entering water, lava or vines during a glide
from trying to take off inside them. Ladders and scaffolding accept the
request and switch to climbing on the next tick. Each equipment slot gets
a glider with a matching slot and one with a mismatched slot. The replay
checks flight and wear after one second.

The two 41 tick flights hold the reported position still to isolate the
server’s velocity. One changes pitch and the other uses a rocket. The replay
uses the lifetime rolled by vanilla and compares the rocket’s removal,
velocity and position, wear every 20 ticks and damage at five impact speeds.
The hovering client is kicked after 81 ticks with flight disabled. The
[glide bot](../azbot/modes.md#players-and-packets) checks the moving client and its observer.
Azalea simulates gliding and the bot adds the predicted boost for the
lifetime of the attachment sent by the server.

### Jumps

The `jumps` mode sends the packets of a client that holds jump, walking and
sprinting. After each packet it records the jump statistic and exhaustion, and
after each tick whether the server has the player on the ground.

```sh
work="$(mktemp -d)"
printf 'level-seed=42\ngenerate-structures=false\nonline-mode=false\n' > "$work/server.properties"
tools/run-java.sh tools/velocity-probe/PlayerProbe.java "$work" jumps
GLOWBERRY_JUMP_TRACE="$work/players.txt" cargo test -p glowberry-server --lib jumps_match_vanilla
```

The courses cover flat ground, a step up, a slab, a low ceiling, Jump Boost,
slime, honey, soul sand, a puddle, deep water, lava, a ladder and powder snow.
They also cover creative, flight, spectators, riding and gliding. In the
`paired` courses two client ticks share a server tick. In the `late` ones some
ticks have no packet. Vanilla ignores a jump while the server still has the
player in the air. That happens after a bounce on slime, straight after landing
from a shallow glide or creative flight, and after some landings in the
`paired` courses. The `snap` courses land one tick after takeoff, and only the
first jump counts.

## Thrown items

Run from the repository root with Java 25 after data generation. Use a fresh
directory outside the checkout. The recorder gives each probe its own world.

```sh
work="$(mktemp -d)"
tools/velocity-probe/record-throws.sh "$work"
GLOWBERRY_THROW_TRACE="$work" cargo test -p glowberry-server --lib game::fireballs
```

For flight alone, run
`tools/run-java.sh tools/velocity-probe/ThrowProbe.java "$work"` and select
`launch_and_flight_match_vanilla` with the same environment variable.
`flight.txt` covers both hands and game modes, stack counts, ownership,
cooldowns, four ticks at a fixed initial velocity and 1,024 dispenser
launches per item. Main hand throws start level and stationary. Offhand
throws use yaw 40 and pitch -35 with movement on all axes, once airborne
and once grounded. The probe also saves a newly summoned wind charge to
check its default acceleration. The replay compares the mean and spread of
dispenser launches because the servers draw from independent random streams.

The combined replay also reads `mobs.txt`, `spawns.txt`, `wind.txt` and
`pearls.txt`. See the [redstone probe](../redstone-probe/README.md#wind-charges)
for the ordered changes within each tick.

## Fishing

After data generation, run the Java 25 probe in a fresh directory outside
the checkout. The Rust tests skip the replay unless the variable points at
the recording.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/velocity-probe/FishingProbe.java "$work"
GLOWBERRY_FISH_TRACE="$work/fishing.txt" cargo test -p glowberry-server --lib game::fishing
```

The probe samples 512 launches at each of four pitches. For the flight
comparison it fixes the angler's position, the launch velocity and both
random seeds, then ticks only the hook. Each row records position, velocity,
open water, the bite flag and ground contact. The cases cover clear weather,
rain, a shallow spot, a wall, a lily pad, flowing water, seagrass and Lure III.
The shallow casts reel in on the bite and when it pulls the hook down to
the bottom. The flowing water lies under the ripples, clear of the hook.
The last cast misses a bite before reeling in the next one.

Retrieval checks rod wear, item velocity and the position and value of
the experience orb. Separate casts check hooking a pig and a dropped
item, the line's distance limit, reeling in over land and the lifetime
of a hook held against the ground.

The `impact` rows follow five casts at a stone wall for 16 ticks, including
one starting on the face and one with the hook just touching it.
They give the initial gap, tick, position, velocity and ground contact.
The cast from a quarter of a block away reaches the wall on tick three
and the floor on tick 16.
The [fixture plots](../mob-probe/README.md#fixture-interactions) cover what
the hook pulls and what sculk hears when the angler reels it in.

The loot replay uses the actual hook during a bite in open and shallow
water, in plains and jungle biomes. It gives the fishing table 2,048 seeds
at each of three luck values and checks the item, stack size, damage,
potion and every enchantment, including stored book enchantments. The loot
and flight rolls are independent.

## Minecarts

Use a fresh directory and Java 25. The recorder runs the same courses twice,
enabling the minecart experiment and its speed rule for the second pass.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/velocity-probe/CartProbe.java "$work"
GLOWBERRY_CART_TRACE="$work/carts.txt" cargo test -p glowberry-server --lib game::carts
```

The movement replay checks positions, velocities, boarding and packet
order each tick. It decodes every weighted step in experimental packets.
The loops run for 80 ticks at limits of 8 and 40 blocks per second. The
straight sprint uses 20. Standard carts ignore the speed rule. The rider
push and stationary courses last 125 ticks to cover the speed threshold
and two periodic position updates. The powered rail starts against stone
and glass distinguish a kick from a stationary cart.

The fall trials record distance just before landing, the tick of impact
and whether the TNT cart and the stone beneath it survive. Some start with
a saved fall distance. Hopper trials cover the edges of both pickup boxes,
a competing item beside the cart and an item settled on a stone floor.
Empty the probe cart before discarding it. Otherwise its drops compete
with the next trial's items.

The probe uses only the vanilla pack so the trade experiment cannot add
a loot pool to mineshaft chests. The replay checks eight seeds by slot,
item and count. It also checks the first activation of summoned and
loaded command carts with `allow_op_features` absent, false or true.

The `passenger` rows follow stacks on a powered activator rail for eight
ticks. Each command can see the block the cart below it just placed.
A player or pig rides the middle cart in two plots. Others kill or move
the cart or its mount. A cart that comes off before its own place in the
tick list gets another turn there. The last four plots check furnace fuel,
hopper activation, the TNT fuse and the spawner delay.

The `sibling` rows check that an earlier passenger can dismount a cart
or teleport a player before their seat comes up. The cart gets just its
ordinary turn later that tick. The `riding` rows follow a chest cart on
a moving cart for five ticks. A passenger can slow a standard cart. On
improved rails it never blocks its mount, even when placed just ahead
of it. On the ground both modes allow a push. Neither sends the rider's
temporary path to viewers. The `unseat` rows measure the fall distance
a TNT cart builds up on a stationary pig over 80 ticks. It explodes on
landing in both modes.

## Boats and rafts

Run the recorder with Java 25 in a fresh directory outside Git.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/velocity-probe/BoatProbe.java "$work"
GLOWBERRY_BOAT_TRACE="$work/boats.txt" cargo test -p glowberry-server --lib game::boats
```

The probe places every boat and raft with a custom name in survival on
still and flowing water, stone and all three kinds of ice. It checks the
position and the name on the drop. The fist run sends attack packets,
including a weak second punch, and follows damage, decay and wobble until
the boat breaks. A chest raft and its pig survive all ten falls from 3 to
80 blocks onto stone in 26.4.

The dismount runs check the player's position and height on land, in open
water, at a shore, beside a wall and under two low ceilings. With one block
of headroom the player crawls beside the hull. With a block and a half
they crouch. The probe also checks switching from a cart and using a
submerged chest boat before and after it stops taking riders.

The `float` rows follow a boat with `NoGravity` for three ticks from seven
starting heights. It stays still in air and rises in water, even when
fully submerged.

For each motion tick the replay checks position, velocity, yaw, ground
contact, fall distance, passenger retention and removal. It also checks
motion packet order, paddles and the bubble timer. The courses include a
waterfall, sloping water, open and covered bubble columns, ice, land and
collisions with blocks, another boat, a player, a minecart and mobs.
A chicken boards on the tick the hull stops against it. A skeleton horse
is too wide and gets pushed away. A boat passes through an End crystal
at the same speed as on clear ice. The crystal stays put.

A dedicated server waits for vehicle positions from a controlling player.
The player cases send paddle and input packets and withhold those positions.
For the steering cases the probe keeps simulation on the server with a
player aboard and invokes steering just before the move. The replay feeds
the same keys through the normal game tick, covering clients that never
send vehicle positions. The two-client bot run checks the whole crossing.

## Crossbows and tridents

Record three vanilla 26.4 runs outside the checkout, then replay them together.

```sh
ref=$(mktemp -d)
tools/velocity-probe/record-projectiles.sh "$ref"
GLOWBERRY_PROJECTILE_TRACE="$ref" cargo test -p glowberry-server --lib game::bows
```

The `projectiles` mode of `ThrowProbe` records the launch and saved entity,
including the sideways motion inherited from a moving player. It then
fixes the initial velocity to remove random spread. Each tick in
`flight.txt` gives position, velocity, ground contact, removal and the
number of cows hit. The runs include two Piercing hits in one tick,
spectral arrows, rocket bursts on contact with a wall or cow, tridents
in air and water and two Loyalty levels returning from a wall. The rocket
replay starts with the recorded launch angles and checks the rotation
saved after five ticks. The Riptide rows measure the lift and velocity on
release and the spin flag, pose, height and wear through tick 21. A connected player
reports their own movement after launch.

The [mob probe](../mob-probe/README.md#projectile-impacts) supplies
`mobs.txt` and the [enchantment probe](../enchantment-probe/README.md#crossbows)
supplies `vanilla.tsv`. Keep the recordings and worlds out of Git.

## Vehicle impacts

Run `tools/replays.sh record "$ref" vehicle-shots` and then
`tools/replays.sh run "$ref" vehicle-shots`. The replay compares impacts
on each boat, raft and cart, including drops and projectile motion. The
probe fixes the approach and removes the random critical bonus from the
Piercing shot. The draw samples keep their launch speed and critical bonus.
For thrown items, the replay checks isolated impact packets and vibrations,
including their order and the positions of game events. It checks the boat
driver's impulse separately from the vehicle's motion. Hatch counts vary,
so compare the chick's position when an egg hatches.
Read the seat, storm, victim, return, late viewer and reload rows beside
the impact they describe. The TNT explosion changes the shot's velocity
by a random amount. Compare removal and damage there instead.
