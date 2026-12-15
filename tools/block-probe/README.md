# Block probe

Records which blocks share behaviour using the vanilla block registry, then
runs a temporary headless game test server without opening a port.
It changes the block above each wall connection pattern and records whether
the wall keeps its post. It also breaks both halves of doors and tall plants
in creative and survival, recording the lower half after the pre-break hook
and both halves after the full break.

```sh
tools/block-probe/run.sh /tmp/block-ref
GLOWBERRY_VANILLA_DUMP=/tmp/block-ref cargo test -p glowberry-server block::tests::families_match_vanilla -- --ignored
GLOWBERRY_VANILLA_DUMP=/tmp/block-ref cargo test -p glowberry-server block::tests::wall_posts_match_vanilla -- --ignored
GLOWBERRY_VANILLA_DUMP=/tmp/block-ref cargo test -p glowberry-server block::tests::tall_breaks_match_vanilla -- --ignored
```

It needs Java 25 and the server jar from `cargo xtask datagen`, either in
`data/` or next to `GLOWBERRY_DATA_DIR`. Keep the dumps outside the repository.

## Special encounters

The usual `tools/block-probe/run.sh <fresh-directory>` also writes
`encounters.txt`. It runs the heart's scheduled update and block entity
ticker with each log axis at noon and midnight, then breaks infested stone
in creative and survival. Set `GLOWBERRY_SPECIAL_BLOCKS` to that file for
`cargo test -p glowberry-server --lib special_blocks_match_vanilla`.
