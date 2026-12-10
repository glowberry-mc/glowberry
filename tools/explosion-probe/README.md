# Explosion probe

This runs Minecraft 26.3's server explosion and packet codecs as a black
box. It prints the count and coordinate hash of blocks removed by four
seeded blasts, pig damage and knockback with and without cover, the fate
of dry and waterlogged slabs, and the bytes for an explosion packet and
charged creeper metadata.

Run it with Java 25 and the server jar from `cargo xtask datagen`.

```sh
work="$(mktemp -d /tmp/glowberry-explosion-probe.XXXXXX)"
tools/run-java.sh tools/explosion-probe/ExplosionProbe.java "$work"
```

It opens no network socket. Keep the temporary world and output outside
the repository. Rust tests compare against the probe values using the same
seed and Java random source. Live gameplay uses Glowberry's gameplay RNG.
