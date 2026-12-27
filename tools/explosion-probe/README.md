# Explosion probe

This runs Minecraft's server explosion and packet codecs as a black
box. It prints the count and coordinate hash of blocks removed by four
seeded blasts, pig damage and knockback with and without cover, the fate
of dry and waterlogged slabs, and the bytes for an explosion packet and
charged creeper metadata.

Run it with Java 25 and the server jar from `cargo xtask datagen`.

```sh
work="$(mktemp -d /tmp/glowberry-explosion-probe.XXXXXX)"
tools/run-java.sh tools/explosion-probe/ExplosionProbe.java "$work"
GLOWBERRY_BLAST_TRACE="$work/respawn-blasts.txt" cargo test -p glowberry-server --lib respawn_blasts_match_vanilla
```

The probe also uses ordinary and straw beds in the Nether and End, and
charged anchors in the overworld with and without water. It tests each
water level from 0 to 15 beside the anchor, first above dirt and then
above another water block. The replay checks
the blast centre, power, affected count and every removed dirt block.
Straw beds disappear without an explosion.

It opens no network socket. Keep the temporary world and output outside
the repository. Rust tests compare against the probe values using the same
seed and Java random source. Live gameplay uses Glowberry's gameplay RNG.

## Container drops

Run `tools/replays.sh record "$ref" container-drops` and
`tools/replays.sh run "$ref" container-drops` with an absolute directory
outside the checkout. The probe disables `block_drops` and compares item
totals from TNT and mob explosions, Survival mining and Creative mining.
Only Creative mining returns a filled shulker box. The other containers
release their contents in all four cases.

## End crystals and the exit

Use fresh directories outside the checkout for both runs.

```sh
tools/run-java.sh tools/explosion-probe/ExplosionProbe.java "$ref/fight" end active
GLOWBERRY_END_PROBE="$ref/fight" cargo test -p glowberry-server --lib -- game::crystals world::dragon_fight game::portals::end
tools/run-java.sh tools/explosion-probe/ExplosionProbe.java "$ref/torch" end torch
```

The first run places an active fountain before a player triggers the fight
scan. No dragon appears. The replay compares the entire saved fight compound
on seed 0, including the order of the twenty unused gateways. The torch run
instead adds a torch on top of End stone at y 80 and reports the exit height
after a kill. The exit remains at y 80.

The crystal replay loads a vanilla save with the base hidden and a beam
aimed at (-42, 99, 7). It compares the saved NBT and both packet payloads,
then checks the fire, blast centre and power and the fate of a neighbouring
crystal. A hit breaks both crystals in one blast.

## Wind charges

Fire a charge at stone with the player at eight distances. The trace records
the centre, radius, affected block count, particles, sound, motion and health.
Three landings measure the fall damage after a burst.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/explosion-probe/ExplosionProbe.java "$work" wind
GLOWBERRY_THROW_TRACE="$work" cargo test -p glowberry-server --lib wind_motion_and_landings_match_vanilla
```

The replay checks the block count with the probe's seed and compares the
outgoing packets on the live impact path. The [redstone layouts](../redstone-probe/README.md#wind-charges)
check individual block interactions.

## Wind Charged

Run `tools/run-java.sh tools/explosion-probe/ExplosionProbe.java "$ref" charged`
in the repository root with a fresh absolute directory in `ref`. Set
`GLOWBERRY_CHARGED_TRACE="$ref/charged.txt"` for
`cargo test -p glowberry-server --lib charged_matches_vanilla`.
The first pig is a control. Eight seeded kills record the delay, centre,
radius, impulse at a player two blocks away, particle and sound. The replay
uses each recorded radius to separate exposure and knockback from the
choice of random source. The [mob probe](../mob-probe/README.md#status-effects)
covers the other reactions.

## Wither

Run `tools/run-java.sh tools/explosion-probe/ExplosionProbe.java "$ref" wither`
in a fresh directory. The player records the spawn blast and two skulls
striking obsidian. Replay the flight positions, blast centres, radii and
surviving blocks with `GLOWBERRY_WITHER_BLASTS="$ref/wither.txt" cargo test -p glowberry-server --lib wither_blasts_match_vanilla`.
A second blue skull hits the wall with mob griefing off. The recording and replay both check that the obsidian survives.
