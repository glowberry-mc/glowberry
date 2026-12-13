# Signs, books and lecterns

The probe starts a vanilla game test world with two local players. It records
the packet bodies for both sign faces, book edits and opening a book, the
saved tags and the sign update tags. It also checks packet limits, the reach
of the sign editor, command permissions, text resolution, copying a written
book until the recipe stops working and both readers' page updates.

The probe opens fresh copies of the same book at permission levels 0, 1,
2 and 4. The game test server grants level 0 by default, so the probe sets
each operator's level explicitly. The pages distinguish the reader from a
lectern by using the executing player and the nearest player. Sign cases
cover a wall gaining a post on placement, unchanged and waxed edits, dye
with and without command permission, selectors by name and UUID, siblings
after resolved components and the colours of NBT values. With `interpret`
enabled, strings stay literal and structured components resolve recursively.

The `load` rows show the saved tags unpacked by a chunk before and after
players join. The last column records whether unpacking marked the chunk
for saving. The server test `loading_a_chunk_does_not_evaluate_saved_text`
also saves and reopens a world before ticking it with no players.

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
