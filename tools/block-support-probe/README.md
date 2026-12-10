# Block support probe

Run `cargo xtask datagen` and use Java 25. This probe reuses the offline game-test world from the fluid probe. It removes each support at tick zero, then records block-state changes after each tick with random ticks disabled.

```sh
work="$(mktemp -d)"
tools/block-support-probe/run.sh "$work"
GLOWBERRY_BLOCK_SUPPORT_TRACE="$work/vanilla.txt" cargo test -p glowberry-server matches_vanilla_block_support_trace
```

Cane, cactus, kelp and bamboo each lose one segment per tick. Bamboo saplings and vines break on the support edit itself. Kelp and waterlogged hanging roots leave source water. The server tests check loot from the same column segments, and Azbot's plant mode collects the drops in a running server.
