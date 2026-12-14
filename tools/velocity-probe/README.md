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

## Boats and rafts

Run the recorder with Java 25 in a fresh directory outside Git.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/velocity-probe/BoatProbe.java "$work"
GLOWBERRY_BOAT_TRACE="$work/boats.txt" cargo test -p glowberry-server --lib game::boats
```

The probe uses every boat and raft item in survival on still and flowing
water, stone and all three kinds of ice. It records the hull position,
the result of two hits and the dropped stacks. A second course drops a
chest raft carrying a pig from ten heights between 3 and 80 blocks. In
26.4 the raft and pig both survive, even on stone.

For each motion tick the replay checks position, velocity, yaw, ground
contact, fall distance, passenger retention and removal. It also checks
the order of motion packets and changes to the paddles and bubble timer. Courses include slopes
in the water surface, a waterfall, submersion, both bubble directions,
land, ice, falls into water and collisions with a wall, a player or a
second boat.

A dedicated server waits for vehicle positions from a controlling player.
The player cases send paddle and input packets and withhold those positions.
The steering cases exercise the shared steering calculation separately
after a free movement tick with a pig aboard. The two-client bot run
checks the complete crossing using input on the server.
