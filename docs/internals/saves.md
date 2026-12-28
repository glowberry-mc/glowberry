# Saving a world

## One instant, several queues

A save must look like one tick across every dimension. Queue level files,
players and entities between ticks or after the last dimension. Mark changed
chunks at the same instant. Let later ticks copy them in small batches.
An unload before a chunk's turn still uses the snapshot clock. Deadlines
such as hopper cooldowns, hive stays and jukebox playback would otherwise
disagree with the saved level time.

Go through [Chunks](../../crates/glowberry-server/src/world/chunks.rs) for
every mutation. A mutable borrow can trigger an early copy even if the
caller ends up doing nothing. Check for actual work first. Use
`light_scratch` for transient lighting state. Checking a shared face or
waiting at a border with an already due tick should leave a clean chunk
clean. A positive delay counting down does change the save.

A copy stays in the memory budget until written. Above the budget the
writer prioritises copies. Never stall an autosave or plain `save-all` to
enforce the budget. A mutation can always force another early copy.
`save-all flush` may block and must drain and sync every queue before
replying. This also applies with synchronous chunk writes disabled.

Keep level files on the overworld IO queue. A direct write could overtake
a queued snapshot and then be undone by it. Dimension files such as the
portal index travel through their own IO queue. Rebuild portal entries on
block changes and chunk loads so imported portals become searchable.

## Failed reads and interrupted writes

* Recheck failed chunks at copy time. Keep chunks read from pending writes
  dirty in case those writes fail. Preserve unrecognised NBT, including item
  components with no wire encoding and entire unsupported passenger trees.
* For a recoverable level or dimension file read error, make a numbered backup immediately
  before the first replacement. If the backup fails, block the write.
  Release `session.lock` explicitly on close. A child may hold the descriptor.
* A corrupt `random_sequences.dat` is the exception. Use temporary
  sequences for the session and leave the file untouched.
* A chunk midway through generation needs its noise biomes for neighbouring
  edges. During 26.4 biome retrogen the border comes from neighbouring noise
  cells, converted cell corners or the chunk itself if absent. Load order
  matters. Keep noise cells until full status. Reject unknown retrogen and
  data versions before interpreting the payload. See the
  [upgrade probe](../../tools/chunk-probe/README.md).

## Moving entities

Chunk residency and entity residency share `entity_chunks::Holds`. Extend
that test when adding a reason to hold chunks. A distant summon can be live
outside loaded terrain. Selectors skip it, but a save still needs a spare
until the unload pass hands it over.

[Entity storage](../../crates/glowberry-server/src/world/entity_storage.rs)
hides the last good copy until removal or a successful write at the new
home, even across dimensions. A queued write, spare or carried copy proves
nothing about delivery. Retain failed writes for retry. On a duplicate UUID,
the live copy wins and rejected riders can return dismounted. This only
protects against duplicates while the first copy remains live.

Save a tree in its root chunk unless a single player owns it through
`RootVehicle`. `Attach` identifies the immediate mount. Stage live trees
before removing them from a player file. Replace only that player's UUIDs.
A different dimension must attempt the handover before the file proceeds.
It can fail and retry later. A crash in that interval can lose a mount.
A dead mount must never delay an inventory save. Rejoins need the latest
queued snapshot. Leave undecodable trees intact, but discard a decoded tree
with duplicate IDs or no valid seat so the next mount can save.

Player pearls can own riders too. Stage dismounted copies on departure.
A seated player records their own seat. Never infer pearl ownership from a
chunk load. After a crash during sleep, hold exit chunks and recheck
admission before freeing the bed.

## Round trips

Set `GLOWBERRY_VANILLA_WORLD` to a disposable world of the target version.
For entity coverage freeze ticks, force a chunk, summon an item, XP orb,
pig, cow, sheep, chicken, creeper and a mounted pair, then save and stop.
Supply `GLOWBERRY_VANILLA_SAMPLES` for block comparisons and
`GLOWBERRY_VANILLA_PLAYER` for a creative overworld player's file.
These tests skip when their inputs are absent.
