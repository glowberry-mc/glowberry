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
