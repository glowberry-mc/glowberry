# Enchantment probe

The probe starts Mojang's game test server in an isolated working
directory. It opens the real enchanting and anvil menus and runs the
vanilla enchantment and armour calculations. It does not start a listener.

Run `cargo xtask datagen` first to fetch the jar and its libraries. Then
run the probe and the focused comparison from the repository root.

```sh
probe=$(mktemp -d /tmp/glowberry-enchantment.XXXXXX)
tools/run-java.sh tools/enchantment-probe/EnchantmentProbe.java "$probe"
GLOWBERRY_ENCHANTMENT_PROBE="$probe/vanilla.tsv" cargo test -p glowberry-server --lib enchantment_outcomes_match_vanilla
```

The dump contains 240 offer rows, including the clue and full enchantment
list, eight anvil combinations, three grindstone cases, six melee damage cases and 25 armour
cases. The output stays outside the repository.

## Crossbows

`tools/run-java.sh tools/enchantment-probe/EnchantmentProbe.java "$ref" projectiles`
records the first successful release and automatic loading tick at each
Quick Charge level. For ordinary arrows, spectral arrows and rockets,
it records ammunition use, wear and mean speed and angle for each shot
over 256 launches with and without Multishot. The
[combined recording](../velocity-probe/README.md#crossbows-and-tridents)
runs this alongside the flight and impact probes.

## Gameplay effects

Use a fresh directory outside the checkout. Each recording starts its own
world. The environment variables enable the corresponding Rust replays.

```sh
ref=$(mktemp -d)
tools/run-java.sh tools/enchantment-probe/EnchantmentProbe.java "$ref/effects" effects
tools/mob-probe/run.sh "$ref/combat" combat
tools/velocity-probe/record-projectiles.sh "$ref/projectiles"
GLOWBERRY_ENCHANTMENT_EFFECTS="$ref/effects/vanilla.tsv" \
GLOWBERRY_COMBAT_TRACE="$ref/combat/mobs.txt" \
GLOWBERRY_PROJECTILE_TRACE="$ref/projectiles" \
cargo test -p glowberry-server --lib -- game::combat game::bows game::enchantment_effects
cargo test -p glowberry-data every_vanilla_enchantment_bakes
```

The effects recording follows Soul Speed III from stone to soul sand,
through the air, back to stone and onto soul soil. It compares both movement
attributes and their slot-qualified modifier ids. A stationary pig ticks
once after the floor changes to stone and again
after its boots take damage. Another 4,000 durability changes on soul sand
measure how often Soul Speed adds wear. A pig supplies the sound
source and particle bounds, and its horizontal velocity on soul sand with
and without the boots. Frost Walker runs mounted and on foot. Lunge uses a 30 degree pitch at six and seven food points for
each level. The replay checks the motion packet, exhaustion and wear.
The item cases cover fishing time and luck together, Loyalty, Riptide,
Piercing, charging and spin sounds, equipment slots and modifier ids,
both curses, ammunition, Silk Touch, Mending, ignition, Slowness, knockback,
equipment drops and Thorns. Unbreaking compares the number of points lost
out of 60,000 for armour and a sword, allowing for independent random draws.

The combat trace measures collateral damage with and without sprinting,
Breach with and without armour, Density on either side of the smash
threshold and Wind Burst at and below its minimum fall. The projectile
trace checks loading, flight, return, spin and Channeling on entities and
rods. Fortune uses the loot tables. The data test loads all 43 registered
definitions through the same baker used by the server.

For the client check run
`tools/azbot/run-e2e.sh enchant-effects <server> <bot>`. It uses a fresh
flat survival world and an operator.

## Pack value effects

Run `tools/replays.sh record "$ref" enchantment-values` and
`tools/replays.sh run "$ref" enchantment-values`. The probe decodes
[the test enchantment](values.json) and applies it to two points of sword
wear at three levels. Each row gives the level, seed, decisions below
0.5 (1 for yes) and final wear. Reseeding and finding the next float
counts even the draw on the empty group. The replay finds equivalent
decisions in Glowberry's stream and checks the next draw as well as wear.

Use `enchantment-actions` for [the bow fixture](actions.json). Each row
records the bow's damage, fire ticks after three nested ignition actions
and wear after checking the bow's damage component.

Use `enchantment-tools` for [tool predicates](tools.json). The first 36 rows
record ammunition used by a damaged bow for two arrow types, six stack sizes
and three damage states. The last six record pickaxe wear and block experience.
A damage value of `-1` means the component is absent. The replay also fires
the bow at both ends of the count range and just outside it.
