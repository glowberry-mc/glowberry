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
An invalid list, including a player's numeric position, produces empty text.
In a valid list the remaining components follow the first component's
existing siblings. An interpreted component with a malformed style,
click event or hover event becomes empty text. Trailing characters after
a selector or block position invalidate the whole sign face in `messages`.
Content of the wrong type, such as `{translate:42}`, makes way for other
content in the same component that can be read, and is invalid on its own.
An invalid `filtered_messages` list is dropped on its own. Vanilla logs
warnings for these malformed inputs.

The `load` rows show the saved tags unpacked by a chunk before and after
players join. The last column records whether unpacking marked the chunk
for saving. The server test `loading_a_chunk_does_not_evaluate_saved_text`
also saves and reopens a world before ticking it with no players.

Run from the repository root with Java 25 and the server files from
`cargo xtask datagen`. Use a fresh directory for each recording.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/writing-probe/WritingProbe.java "$work"
GLOWBERRY_WRITING_PROBE="$work/vanilla.tsv" cargo test -p glowberry-server --lib writing_matches_vanilla
```

The Rust test sends the recorded edits through the packet handlers and
checks the resulting wire data and NBT after a save and reload. Compound
keys can arrive in any order. Keep the recording and world outside the
repository. The [redstone probe](../redstone-probe/README.md#lecterns)
checks the order of changes inside each tick.

## Glowberry resolution limits

Glowberry limits the work that a single sign or book can demand in one
tick. Both faces, all pages and their filtered variants share one allowance.
There are 128 lookups, counting each selector search and each block or
player read, even for plain NBT or a missing path. The size allowance is
1 MiB. Each tag costs 96 bytes plus its strings, keys and array data.
This counts the input, source snapshots, styled NBT tokens, interpreted
values, selector results and every copy of a separator. Before copying a
block entity or held item, the resolver checks its live data against the
remaining allowance. It charges the larger of the live and saved sizes
once per source, even if the path is missing. Later lookups in the same
book or sign reuse that snapshot. Reading a player's position does not
copy their held item. Other reads of a player or an entity take a copy of
everything it saves. Text stays unread past 64 component levels, and clients
show nothing for it. Resolution stops at 128 levels of nested NBT.

If a limit is exceeded, Glowberry replaces the current line or page variant
and all remaining entries with empty text. Completed entries are kept.
These are local safeguards. The probe does not establish vanilla limits
for expanding text.
