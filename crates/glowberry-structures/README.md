# glowberry-structures

Vanilla's structures in all three dimensions: where each one starts,
the pieces it starts with, and the blocks, block entities and entities those
pieces place.

## What it covers

| Structure | Start | Blocks |
| --- | --- | --- |
| Igloo | yes | yes, with the basement, its chest's loot table and seed, and the villager and zombie villager |
| Swamp hut | yes | yes, with the witch and the black cat |
| Buried treasure | yes | yes, with the chest's loot table and seed and the packing around it |
| Desert pyramid | yes | yes, with its four chests, the buried room and its suspicious sand |
| Jungle temple | yes | yes, with both chests and both arrow traps |
| Shipwreck, beached shipwreck | yes | yes, with its chests' loot tables and seeds, the water its blocks hold and the ticks they ask for |
| Ocean ruins, cold and warm | yes, with the small ruins round a large one | yes, with what each layer loses, its suspicious gravel or sand, its chests and its drowned, down to what they hold and ride |
| Ruined portals, all six overworld kinds | yes | yes, with the ageing of each block, the chest's loot table and seed, the netherrack spread round them and their vines and leaves |
| Villages | yes | yes, including abandoned variants, terrain blending, streets and decorations |
| Pillager outposts | yes, including the village exclusion | yes, with the watchtower's overgrowth, loot chest, side buildings and caged mobs |
| Trail ruins | yes | yes, including buried terrain blending, the weathered brick and gravel, and archaeology loot |
| Ancient cities | yes | yes, with the city centre, walls and side rooms, weathering, sculk and seeded loot |
| Trial chambers | yes | yes, with the spawner pools, vault configurations, copper weathering and seeded loot |
| Strongholds | yes, in concentric rings | yes, including the library, prison and portal room, with its silverfish spawner and eyes |
| Mineshafts, including badlands | yes | yes, with rails, timber supports, hanging chains, cave spider spawners and seeded chest minecarts |
| Ocean monuments | yes | yes, with terraced walls, flooded rooms, wet sponges, the gold vault and elder guardians |
| Woodland mansions | yes | yes, with corridors, hidden rooms, foundations, loot chests, vindicators, evokers and groups of allays |
| Abandoned camps, all 18 biome variants | yes | yes, with their tents, campsites, seeded loot and vegetation |
| Nether fossils | yes | yes, with the dried ghast some keep beside them |
| Ruined portals in the Nether | yes | yes, turned to blackstone, in the lava sea or the caverns |
| Nether fortresses | yes | yes, with bridges carried down to the ground, blaze spawners, seeded chests, the lava well and nether wart |
| Bastion remnants, all four kinds | yes | yes, with their weathered blackstone, seeded chests, magma cube spawner, piglins, brutes and hoglins |
| End cities | yes | yes, including bridges, towers, seeded chests, shulkers and ships with a framed elytra |

A structure whose blocks aren't placed never starts in a world
(`Structures::overworld`, `Structures::nether`, `Structures::end`). Vanilla takes a saved start as built, so a start
Glowberry couldn't build would leave that structure out for good, even after
vanilla opened the world. `Structures::with_unbuilt` and
`Structures::nether_with_unbuilt` work those starts out all the same, for
checking them against vanilla.

## How it works

- **Starts are a pure function** of the world seed and the terrain's estimate
  of the ground (`glowberry-terrain`'s `base_height` and biome source). Nothing
  waits on chunks far away, and nothing is stored to find a start again: a
  small cache saves working the same one out for each chunk near it.
- **A set tries its structures in a drawn order.** Where two kinds of
  ruined portal could both start (a river running into the sea, a grove
  on a mountain), the first the chunk's random draws by weight wins.
  Vanilla's starts over four seeds settle it: drawn the other way round,
  six of them come out as the wrong kind.
- **A piece is small.** A template piece is a template number, a rotation and
  an origin; a built piece is the way it faces, its size and the few things
  it must remember. They save as vanilla's own piece NBT, in the chunk the
  structure starts in, so vanilla can carry on from a Glowberry world.
- **Pieces are placed chunk by chunk.** Each decorated chunk places the part
  of every piece that falls inside it, with a random seeded from the chunk,
  the structure and its step, before that step's features.
- **Structure settings are baked at run time.** The content image holds
  definitions, sets, jigsaw pools, elements and processor lists from the
  pinned jar or the generated data directory. The jigsaw tables share
  a section that loads when the server first generates or reads a jigsaw
  structure.
- **Templates are read on demand.** The structures image indexes templates
  by id and size. It reads connectors for jigsaw starts and blocks, palettes
  and NBT for placement, keeping each checked section for reuse.
- **Saved structures share the template code.** `saved.rs` reads and writes
  the `.nbt` files of structure blocks and turns one into a template. It
  bounds the unpacked file, the size, the palettes, the blocks and the
  entities before it allocates for them, so a damaged file is refused.
- **A template settles into the world as vanilla's does.** Blocks that can
  hold water take it from the sea they are set in, then from each other.
  Each block is told about its neighbours and the terrain beside it is told
  about the template, so stairs turn their corners, fences join, doors
  agree on their halves, and water, gravel and sand next to a wreck ask for
  the ticks vanilla schedules. `shape.rs` holds what each block does when
  told; a block it has no rule for keeps the state the template gave it.
- **A ruin is a template worn down.** Each block of an ocean ruin stays
  or goes by a random seeded from where it lands, and a few of the
  gravel or sand blocks left become suspicious, chosen by a shuffle the
  world seed and the template's origin decide (`template::Decay`).
- **A spawned mob follows the seed too.** Vanilla makes a ruin's drowned
  up from the level's own random, so `spawn.rs` draws as it does: which
  hand it favours, whether it is a baby, the trident, fishing rod or
  nautilus shell it holds, and the zombie nautilus or chicken it rides.
  On peaceful a structure's hostile mobs never appear, the witch and the
  igloo's zombie villager included.
- **A portal is a template aged and overrun.** A ruined portal's blocks
  go through its processors one by one, each on a random seeded from
  where the block lands: gold goes missing, lava hardens, bricks crumble
  into stairs and slabs and gather moss. One chunk, the one holding the
  middle of its box, then places all of it and spreads netherrack, vines
  and leaves round it from the decoration's random, reaching into the
  chunks beside it (`pieces/ruined_portal.rs`).
- **A jigsaw structure grows by connecting pieces.** The start shuffles each
  connector's weighted pool and its fallback, tries rotations and fits
  pieces into the available space. The start's junctions are saved with
  each piece. Rigid pieces and junctions adjust nearby terrain density
  before surface rules and carvers. Streets follow the terrain's worldgen
  heightmap, and some connectors place a feature such as a tree. An outpost's
  tower has a second template that places the surviving overgrowth. A trail
  ruin weathers its brick and gravel before choosing which blocks become
  suspicious. Its common and rare loot choose from the same shuffled order,
  without replacing gravel already made suspicious. An ancient city's
  centre lines up its named connector with the start height underground.
  The city's templates can have their own water, which does not waterlog
  the blocks alongside it during placement. Trial chambers sample their
  depth and choose their mob pools from the world seed and start position.
  Their templates drain the water they replace.
  Abandoned camps pick biome-specific tents, campsites and vegetation from
  the same pools, with foundations that blend into the surface.
- **Strongholds start in rings.** They search a square around each position
  for preferred biomes, and no search runs until generation approaches it.
  A stronghold retries its layout until it has a portal room. Its rooms
  reinforce the ground, then build their walls and doorways during decoration.
- **Mineshafts branch from a chamber.** Each corridor, crossing and stair is
  laid out before the next branch. Pieces leave flooded borders and deep
  dark alone. Platforms bear on logs or hang from chains, and each spider
  corridor keeps track of the spawner it placed.
- **Monuments keep one building record.** The start checks its surrounding
  biomes. Decoration rebuilds the rooms from the seed and draws which
  passages to close while retaining a route from each room to the entrance.
  The shell floods the building and steps out into the surrounding water,
  retaining its ice. Each room builds and places its contents inside the
  current chunk.
- **A dimension has its own structures.** A structure belongs to the Nether
  if its biomes are Nether biomes, and each dimension's `Structures` only
  looks at its own sets. Heights come from the terrain (`Terrain::min_y`,
  `Terrain::top_y`), so a start reads the Nether's 128 generated blocks.
- **End cities grow out from one roof.** The lowest of four corners
  sets the entrance height, as for a mansion. Each tower can send bridges
  out to new houses. The first piece a branch touches in its parent
  decides whether it fits. A rejected branch still uses its random draws
  and can take the only ship with it. Only placement loads the blocks.
  Sentries appear even on Peaceful.
- **A Nether fossil settles on a cavern floor.** It draws a column and a
  height, sinks to the first ground with air over it and gives up at the
  lava sea. Half of them keep a dried ghast at one edge, drawn from the world
  seed and the middle of the fossil's box.
- **A fortress branches like a stronghold.** Bridges grow from a crossing
  and the one gatehouse leads into corridors, each way out drawing from the
  list of its kind with limits on the rarer pieces. A way out that is too
  deep or too far ends in a broken bridge, whose ragged end comes from a seed
  the piece saves. The whole fortress then moves to a drawn height. Its
  pieces build in nether brick and carry their piers down through air and
  lava to the ground.
- **A bastion is a jigsaw with no ground to follow.** It starts at a fixed
  height and nothing shapes the terrain round it. One of its processors
  thins the top walls by a chance that grows with height above the bottom
  of the structure's first piece.
- **Mansions draw a floor plan before choosing templates.** Corridors grow
  around the entrance, rooms share edges with their neighbours, and stairs
  lead to a third floor where there is room. The exterior follows each
  floor's outline. Cobblestone carries the ground floor down to solid
  terrain.

## Reference data

The structure generator uses these sources.

- the data generator's JSON (`worldgen/structure`, `worldgen/structure_set`,
  biome tags) and the template NBT files, which are data;
- `tools/structure-probe`, our own Java, which calls Mojang's classes as a
  black box and prints what they return: every start in an area with its
  saved NBT, heights and biomes of the terrain's estimate, every block state
  under each rotation and mirror, and every read, write and random draw of a
  structure placed on a layered fake level, with the level's own random,
  the ticks it schedules, and a whole structure placed in one go where the
  order of writes matters; the draws of a start on flat or stepped
  ground, the processors of a template piece and what each draws, and
  thousands of mobs spawned as a structure spawns them;
- real vanilla worlds, through `cargo xtask worlddiff --structures`, which
  compares the saved starts, references and everything inside each shared
  structure's boxes.

## Checking against vanilla

```sh
tools/structure-probe/run.sh rotations > /tmp/probe/rotations.txt
tools/structure-probe/run.sh rings minecraft:strongholds 42 12345 > /tmp/probe/rings.txt
tools/structure-probe/run.sh starts 42 -256 -256 255 255 all pieces > /tmp/probe/starts/42.txt
PROBE_DIMENSION=the_nether tools/structure-probe/run.sh starts 42 -96 -96 95 95 all pieces > /tmp/probe/starts/nether_42.txt
PROBE_DIMENSION=the_end tools/structure-probe/run.sh starts 42 -256 -256 255 255 all pieces | sed 's/^.*\[STDOUT\]: //' > /tmp/probe/starts/end_42.txt
tools/structure-probe/places.sh /tmp/probe
GLOWBERRY_STRUCTURE_PROBE=/tmp/probe cargo test --release -p glowberry-structures
cargo xtask worlddiff --structures --seed 12345 --center 107,2 --radius 2
cargo xtask worlddiff --structures --dimension the_nether --seed 42 --center 0,2 --radius 6
cargo xtask worlddiff --structures --dimension the_end --seed 42 --center 3,-115 --radius 3
```

The tests skip without `GLOWBERRY_STRUCTURE_PROBE`. See
[the probe's README](../../tools/structure-probe/README.md) for the dump
formats and [World generation comparisons](../../docs/worlddiff.md) for the
second.

On seed 1, saving and loading the pyramid start between each pair of
chunk placements kept the suspicious sand at (66, 63, 92). The cold ruin
on seed 3 and warm ruin on seed 5 also kept the same blocks, block entities
and start records across those saves.

## Known gaps

- A desert pyramid over ground below y 0 looks for its ground again in
  every chunk, as vanilla's does, but vanilla also fills the buried room
  where the last chunk left it. No desert is that low.
- A template tells the terrain beside it that it has changed, and
  `shape.rs` knows what water, lava, sand, gravel, stairs, wooden fences,
  gates, walls, panes, leaves, grass and doors make of that. Other blocks
  beside a template keep their states. Templates and trees use the same
  leaf check. A neighbour one step nearer a log already accounts for the
  leaf's distance, so that face schedules no tick.
- The witch, the cat, the villager, the zombie villager and the drowned
  are saved as vanilla saves them and stay encoded until Glowberry has
  those mobs. Unsupported village and outpost mobs are kept in the same way.
  Outposts also set the area where pillagers spawn during play. Glowberry
  has no pillager simulation yet.
- A mansion mob, elder guardian, drowned or its mount saves the follow
  range bonus from the level's random. A drowned's knockback resistance
  and reinforcement chance vary even with the same draws from the level
  and are left at their defaults. A drowned is made up as Normal
  difficulty would in a chunk nobody has
  lived in; only Hard could also let it pick up loot there.
- When the start is outside the nine chunks lent to decoration or is
  already complete and unloaded, the chunk containing each small ruin's
  origin saves four integers per layer in `glowberry:ruin_heights` (start
  coordinates, piece index and height). The IO thread updates the start
  in either save order. Loading it after an interrupted save recovers
  heights from up to three chunks away and marks the start for saving.
  Vanilla checks the ground again in each decorated chunk. If later work
  changes the ground under a distant piece that crosses a chunk edge, its
  final recorded height can still differ.
- Where two biomes are equally near a cell's climate, vanilla keeps
  whichever its thread found last, so a Nether fossil whose biome check
  lands on such a cell can start in one world and not the other. One of
  2,446 fossil starts over three seeds did. The starts test names them.
- A fortress's blaze spawners and a bastion's magma cube spawner run, and
  a fortress sets where blazes, wither skeletons and the rest spawn during
  play. Zombified piglins are in its list but Glowberry has no such mob yet,
  so their draws are skipped.
- A bastion's piglins, piglin brutes and hoglins are saved as entity data
  until Glowberry has those mobs.
- A portal's vines and leaves depend on what stood in its box when its
  chunk was decorated. Two ticket-based runs can disagree on whether a
  neighbouring tree is present. With `worlddiff --exact-order --structures`,
  the seed 42 swamp portal at chunk `(-19, 11)` matches all 720 block states
  in its box, its saved start, its references and its chest seed.
- An ancient city's pieces match the placement replays, including sculk
  grown by its jigsaw features. The server checks marked veins against
  [neighbouring blocks](../../docs/worlddiff.md#growth-across-chunk-edges)
  when it finishes a chunk. In a full world, the surrounding deep
  dark also grows sculk across the city's rooms and walls. The seed 42
  comparison still finds sculk differences inside the piece boxes.
- Trial spawners and vaults keep their vanilla configuration on disk. The
  server runs them from that saved data.
- Ocean monuments save their elder guardians. Glowberry has no guardian
  simulation or monument-specific natural spawning during play.
- Mansion vindicators, evokers and allays load from the entity data saved
  with their rooms.
