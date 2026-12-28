# Structure probe

Black-box probes of vanilla's structures for `glowberry-structures`. The
probe runs the local vanilla server jar and records random draws and world
access where they matter. Glowberry uses the data generator's JSON and the
template NBT files, and checks its structures against these dumps and real
vanilla worlds.

```sh
tools/structure-probe/run.sh <command> [arguments...] > out.txt
GLOWBERRY_STRUCTURE_PROBE=/tmp/probe cargo test --release -p glowberry-structures
```

Server log prefixes go to stdout too; strip them with
`sed 's/^\[[^]]*\] \[[^]]*\]: \[STDOUT\]: //'`. The tests read these files
from `GLOWBERRY_STRUCTURE_PROBE` and skip when it is unset. Keep the dumps
under `/tmp`: they never go in the repository.

| Command | File | What it shows |
| --- | --- | --- |
| `order` | | Every structure with its decoration step and its place in that step |
| `starts <seed> x1 z1 x2 z2 [ids] [pieces]` | `starts/<seed>.txt` | Every start in a box of chunks, with its box and, with `pieces`, the NBT vanilla would save. `ids` is a comma list of parts of structure ids, or `all` |
| `candidates <seed> <set> <radius>` | `candidates.txt` | The possible chunk from each random spread cell in a square, and whether frequency and exclusions allow it |
| `rings <set> <seed> [seed ...]` | `rings.txt` | Every chunk in a concentric structure set after the preferred biome search |
| `heights <seed> <count> <spread>` | | The generator's estimate of the ground at scattered columns, for both worldgen heightmaps |
| `columns <seed> x z [x z ...]` | | The estimate of whole columns |
| `biomes <seed> <count> <spread>` | | The biome source's biome at scattered cells |
| `rotations` | `rotations.txt` | Every block state under each rotation and mirror |
| `density` | `density.txt` | How a fixed box or junction changes terrain density for each adjustment |
| `place <structure> <seed> cx cz <terrain> <chunks>` | `place/<name>.txt` | A structure started in a chunk of a flat world and placed on a fake level, chunk by chunk |
| `decorate <structure> <seed> cx cz <terrain> <chunks>` | | The same through vanilla's own decoration of each chunk, which finds the box and seeds the random itself |
| `shuffle <seed> x y z <count>` | | The first draws of the random a world seed and a block make, and the numbers below `count` as vanilla shuffles them with it |
| `draws <structure> <seed> cx cz <terrain>` | | Every draw a start makes from its own random in a chunk of a flat world, then the pieces it led to. `<seed>` may be a range, `1..60` |
| `info` | | The dimension's heights and sea level as the probe's generators see them |
| `biomeat <seed> qx,qy,qz ...` | | The biome source's biome at the given cells |
| `blackstone` | | Every block state a Nether ruined portal's blackstone processor changes, with what it becomes |
| `spawn <entity> <count>` | `spawn/<name>.txt` | A mob spawned as a structure spawns it, `count` times, each with the level's random seeded with its number: every draw, then what the mob and whatever it rides would save |

`starts` runs vanilla's own start search over the real overworld generator,
so it needs no world: 512 by 512 chunks take a couple of minutes.

With `PROBE_DIMENSION=the_nether` every command works in the Nether: its
noise settings and biomes for `starts`, `columns` and `biomes`, and for
`place` a fake level from y 0 to 255 with a sea level of 32, whose layers
start at y 0. A dump made this way says `dimension the_nether` on its
second line, which the replay test reads. `PROBE_DEPTH` and `PROBE_SEA`
give the flat generator another depth or sea level, to see whether a start
follows them. Save Nether starts as `starts/nether_<seed>.txt`.

With `PROBE_DIMENSION=the_end`, the probe uses the End islands and their
biomes. Save the results as `starts/end_<seed>.txt`. The placement group
`end_` covers towers, ships, loot and shulkers on Normal and Peaceful.
Use `draws` for the order of branch choices, including rejected bridges.

For the floor under a structure, use seed 42 and chunk 0,0 with
`PROBE_DIMENSION=the_end`. Run `place` with `all` chunks, using
`air / 0..1 0..1 : stone*90` for both ocean ruins and
`air / 0..15 0..15 : stone*65` for the mansion. A ruin spanning the drop
can sink to y 2. A mansion’s supports end at y 1. Over pure void, a ruin
with no ground at its origin starts at y 0 instead.

```sh
mkdir -p "$ref/starts" "$ref/place"
PROBE_DIMENSION=the_end tools/structure-probe/run.sh starts 42 -256 -256 255 255 all pieces | sed 's/^.*\[STDOUT\]: //' > "$ref/starts/end_42.txt"
PROBE_DIMENSION=the_end tools/structure-probe/run.sh draws minecraft:end_city 1..100 0 0 'end_stone*65' > "$ref/draws.txt"
PROBE_DIMENSION=the_end PROBE_BIOME=minecraft:end_highlands tools/structure-probe/run.sh place minecraft:end_city 1..512 3 5 'end_stone*65' none | sed 's/^.*\[STDOUT\]: //' > "$ref/place/end_city.txt"
tools/structure-probe/places.sh "$ref" end_
GLOWBERRY_STRUCTURE_PROBE="$ref" GLOWBERRY_STRUCTURE_ONLY=end nice -n 15 cargo test -p glowberry-structures --test starts --test place
```

`place` and `decorate` run on a fake level: the same column of blocks
everywhere (`bedrock,stone*126,dirt*2,grass_block`, bottom up from y -64),
one biome (`PROBE_BIOME`, plains by default), and a flat generator over that
column for the start's own questions. Boxes of other columns can follow the
terrain, each as ` / x1..x2 z1..z2 : layers`, and a later box wins where two
overlap. The generator answers for the boxes too, so a start that looks at
several columns (`draws` shows a ruined portal sinking to its corners)
sees the same ground the level holds. `chunks` is `all` for every chunk the structure's box touches, or a
list such as `3:5,4:5` to choose the order. With `PROBE_TRACE=1` the dump has
every random draw, block read, block write and height read in order, draws
from the level's own random marked `level`. That random is seeded for each
chunk as a real chunk's decoration seeds it. With `PROBE_WHOLE=1` a chunk's
placement isn't held to the chunk, so one chunk shows the whole structure
in the order vanilla writes it. Without
it, it has what the replay test needs: the start's NBT before and after each
chunk, the blocks that differ from the terrain at the end, block entities,
entities and every block or fluid tick that was asked for
(`final tick x y z block|fluid <id>`).

`place` also accepts a seed range such as `1..64`. Pass `none` for its
chunks to capture just the start and piece records, in the same format the
placement replay reads.

Set `PROBE_PIECE` to a zero-based piece number or comma-separated list to
trace placement one piece at a time. Use `first` as the chunk selection with
`PROBE_WHOLE=1` to see the whole piece seeded from its first chunk.
`PROBE_MARKS=1` also prints the blocks marked for post-processing.

With `PROBE_SETTINGS=1` the template pieces' own placement settings get a
recording random before each chunk, so the trace shows what their
processors draw (`settings <piece> ...`), and each piece's processors are
printed afterwards as their JSON (`processors <piece> {...}`). The blocks
of such a run differ from a real one, which seeds those draws from each
block's position.

`PROBE_DIFFICULTY` (`peaceful`, `easy`, `normal` or `hard`; normal by
default) sets the difficulty of the fake level, which decides whether a
structure's hostile mobs appear at all.
`PROBE_BRIGHTNESS` sets the light seen by plants in placed templates.

`spawn` takes its biome from `PROBE_BIOME` too, which picks the variant of
what a mob rides. The replay test reads every file under `spawn/`:

```sh
PROBE_BIOME=minecraft:cold_ocean tools/structure-probe/run.sh spawn minecraft:drowned 8000 > /tmp/probe/spawn/drowned_cold.txt
```

`places.sh <directory> [prefix]` writes the dumps the replay test reads into
`<directory>/place`, four at a time, or only those whose names start with
the prefix. The `monument` group covers all four facings, dry ground
protruding through a frozen sea and a peaceful run without elder guardians.
The `mansion` group covers mirrored rooms, stepped foundations, loot and
mob markers, and a peaceful run.
The `camp_` group places each of the 18 abandoned camp variants on stepped
ground. The Nether's groups are `fossil_`, `nportal_`, `fortress_` and
`bastion_`: fossils with and without a dried ghast, portals on a cavern
floor, in the lava sea and on stepped ground, fortresses over a floor, a
void, lava and a hill, and each kind of bastion, two of them on peaceful.
`PROBE_CHUNK='0 0'` starts a dump's structure in another chunk than 3,5.

The placement replay saves and reads back desert pyramid and ocean ruin
starts between chunks. The spawn replay compares the base, operation,
id and amount of the follow range bonus as well as equipment, handedness
and mounts. Two cold ocean runs of 1,000 drowned matched on these fields.
Knockback resistance and reinforcement chance differed on all 1,000 pairs.

### Nether fossil biome ties

For `draws`, setting `PROBE_PREVIOUS_CELL` looks up a quart cell first
and enables the structure's real biome filter. On seed 42 the candidate
at quart cell (978, 0, -4862) is equally close to soul sand valley and
crimson forest. The preceding lookup chooses the winner.

```sh
for z in -4863 -4861; do
    PROBE_DIMENSION=the_nether PROBE_PREVIOUS_CELL="977,0,$z" \
        tools/structure-probe/run.sh draws minecraft:nether_fossil 42 244 -1216 normal
done
```

The first call writes the piece `fossil_12` at (3912, 90, -19445).
The second finds no start. Glowberry decides ties without worker history
and keeps that choice across saves. The starts replay reads back the
saved pieces for 1,953 matching fossils on seeds 1 and 42.

## What the fake level leaves out

- Vanilla joins fences, panes and the like to their neighbours when a chunk
  is finished. The probe stops before that, so built pieces show their
  fences unjoined. A real world shows them joined.
- Block entities are created by vanilla but some lose data the fake level
  has no registry for: the igloo's brewing stand comes out without its
  potion.
- Entities are logged as they are added, with a fresh identity each.

`cargo xtask worlddiff --structures` covers those against a real vanilla
world ([World generation comparisons](../../docs/worlddiff.md)).

## Guardian bounds and elders

The spawn probe presents the same start on both sides of each face.
Use the seed 1 basin so the boundary rows and saved pieces describe
the same monument. The replay reads the start, installs references in
the sampled chunks, checks the monster, axolotl and underground water
creature overrides and loads and resaves the elders.

```sh
tools/structure-probe/places.sh "$ref" monument_basin_1
tools/spawn-probe/run.sh monument "$ref/bounds" > "$ref/bounds.txt"
cat "$ref/place/monument_basin_1.txt" "$ref/bounds.txt" > "$ref/monument.txt"
GLOWBERRY_MONUMENT_TRACE="$ref/monument.txt" cargo test -p glowberry-server --lib guardian_bounds
```
