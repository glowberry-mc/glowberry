# Block support probe

Run `cargo xtask datagen` and use Java 25. This probe reuses the offline game-test world from the fluid probe. It changes the supports on the ticks listed in each layout, then records block-state changes after each tick with random ticks disabled.

```sh
work="$(mktemp -d)"
tools/block-support-probe/run.sh "$work"
GLOWBERRY_BLOCK_SUPPORT_TRACE="$work/vanilla.txt" cargo test -p glowberry-server --lib matches_vanilla_block_support_trace
```

Cane, cactus, kelp and bamboo each lose one segment per tick. Bamboo saplings and vines break on the support edit itself. Kelp and waterlogged hanging roots leave source water. The server tests check loot from the same column segments, and Azbot's plant mode collects the drops in a running server.

The farmland layout replaces moist farmland with dirt on tick one. Wheat, carrots, potatoes, beetroot, torchflower crop and both halves of the pitcher crop break on that edit.

The pods and fruit layout replaces a jungle log, soul sand and dirt under
or beside mature plants. Removing a pumpkin and melon leaves mature stems
until the next edit removes their farmland. The cave vine layout removes
the ceiling above two fruiting segments and records both scheduled breaks.
