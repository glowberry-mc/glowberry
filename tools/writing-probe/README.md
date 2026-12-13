# Signs, books and lecterns

The probe starts a vanilla game test world with two local players. It records
the packet bodies for both sign faces, book edits and opening a book, the
saved tags and the sign update tags. It also checks packet limits, the reach
of the sign editor, command permissions, text resolution, copying a written
book until the recipe stops working and both readers' page updates.

Run from the repository root with Java 25 and the server files from
`cargo xtask datagen`. Use a fresh directory for each recording.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/writing-probe/WritingProbe.java "$work"
GLOWBERRY_WRITING_PROBE="$work/vanilla.tsv" cargo test -p glowberry-server writing_matches_vanilla
```

The Rust test sends the recorded edits through the packet handlers and
checks the resulting wire data and NBT after a save and reload. Compound
keys can arrive in any order. Keep the recording and world outside the
repository. The [redstone probe](../redstone-probe/README.md#lecterns)
checks the order of changes inside each tick.
