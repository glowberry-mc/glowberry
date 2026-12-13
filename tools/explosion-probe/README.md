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
GLOWBERRY_BLAST_TRACE="$work/respawn-blasts.txt" cargo test -p glowberry-server respawn_blasts_match_vanilla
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

## Wind charges

Fire a charge at stone with the player at eight distances. The trace records
the centre, radius, affected block count, particles, sound, motion and health.
Three landings measure the fall damage after a burst.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/explosion-probe/ExplosionProbe.java "$work" wind
GLOWBERRY_THROW_TRACE="$work" cargo test -p glowberry-server wind_motion_and_landings_match_vanilla
```

The replay checks the block count with the probe's seed and compares the
outgoing packets on the live impact path. The [redstone layouts](../redstone-probe/README.md#wind-charges)
check individual block interactions.
