# glowberry-terrain

Vanilla 26.4 terrain for all three dimensions, block for block. This crate handles biomes,
noise terrain, aquifers, ore veins, surface rules, eroded badlands pillars and
frozen ocean icebergs. Carvers and features live in
`glowberry-features`, which works on this crate's chunks through the carving
handle below, and structures in `glowberry-structures`, which asks this crate
where the ground will be before any chunk exists.

```rust
let generator = glowberry_terrain::Generator::new(seed);
let mut scratch = glowberry_terrain::Scratch::default();
let chunk = generator.generate_with(&mut scratch, chunk_x, chunk_z);
let state = chunk.block(x, y, z);
```

Carvers work through `generate_carved`, which hands the finished chunk to a
closure with a `Carving` handle. Read through `Carving::block` to see the
original solid cover where surface rules made pools. A cut through the
cover exposes a new floor. A cut starting below it stays underground.
`opened` gives the aquifer's choice at zero density, or `None` where the
block stays solid. `floor_material` picks the surface of exposed ground.
The slope comes from the original noise heights, even
after a carver changes the column. `biome_cell` gives the quart cell a
block takes its biome from.

`Generator` is built once per world and shared between threads. A chunk
comes back as 24 sections of block state ids and biome registry ids.
`climate(x, y, z)` gives the six quantised climate values the spawn search
scores. `Scratch` holds nothing today; it is there so a later stage can keep
working memory per thread without changing callers.

The build script bakes the biome parameter lists from `cargo xtask
datagen`'s reports into the crate. The noises, density functions, material
rules and noise settings are baked at run time into the terrain image
(`src/bake.rs`), which the generators parse when they're built.

## How it works

1. **Biomes.** The climate noises are sampled at each 4 by 4 by 4 cell and
   the nearest parameter list entry wins (`climate.rs`). Ties happen, and
   vanilla settles them by its search order and its previous answer, so the
   search tree is rebuilt in vanilla's order and cells are looked up in
   vanilla's order too (`biome.rs`).
2. **Fill.** Each `upscale` node sets its sampling distance on each axis. The
   standard terrain samples corners 4 blocks apart across and 8 up (`density.rs`, `column.rs`). Where it is
   open, aquifers decide between water, lava and air (`aquifer.rs`).
3. **Surface.** Each column gets the eroded badlands pillar, then the
   material rule tree (`material.rs`), then the frozen ocean iceberg
   (`pillars.rs`). Icebergs melt a little in warm spots (`temperature.rs`).

Perlin and blended noise use double precision up to the fractional position
and single precision after it. Simplex rounds after adding the triangle's
three corners. Density functions are single precision throughout.

## Memory and speed

Nothing is kept between chunks. A chunk's working memory is about 100 KiB
(memos, lattice corners, the biome ring) on top of the 200 KiB chunk it
returns, and it is all freed when the chunk is done. The crate this replaced
kept a 3.1 MiB scratch per worker thread.

The server's terrain job includes carvers and conversion to the server's
chunk storage. Each run covered 81 chunks on one core of an i7-6700K under
shared load. CPU times are medians of five paired runs per area, with the
build order reversed in successive pairs. Callgrind counted instructions
over the same chunks.

| Area | CPU ms/chunk before and after | Million instructions/chunk before and after |
|---|---:|---:|
| Seed 42, near spawn | 35.85 → 31.20 | 168.17 → 156.72 |
| Seed 12345, around chunk (62500, -62500) | 37.70 → 31.79 | 170.38 → 159.31 |

What keeps it quick without changing a single value:

- Paired gradient noise and blended noise share a corner sampler that works out four
  pairs of gradients together. The coefficients are stored as floats, the
  lattice index and fraction come from one coordinate split, and small
  coordinates skip periodic wrapping.
- Values that only depend on x and z are remembered per column, and 3D
  `cache` nodes remember their last block, as a choice and its branch often
  ask for the same one.
- The density tree evaluates one column at a time. A choice passes only the
  height span that takes each branch. Interpolation reads the lattice for
  that span as it goes and keeps the original sequence of additions.
- The fill pass reuses each aquifer lookup across the heights that share
  its twelve centres. Centres with the same fluid skip the distance and
  pressure calculations.
- Surface rules look up biomes a section at a time. Columns in the same
  quart cell share the answer when its eight corners agree. Neighbouring
  chunks' tied cells start their search from a nearby known answer.

## The Nether

`Nether::new(seed).generate(chunk_x, chunk_z)` gives a Nether chunk up to
the surface: 16 sections from y 0, with the five biomes, the caverns, the
lava sea and each biome's floors and ceilings. It is the same machinery
reading the Nether's own noise settings, with what the harness showed to
differ:

- The Nether keeps the legacy random source. Noises looked up by name are
  seeded from the name's hash; the router's two climate noises take their
  octaves in sequence from the world seed, and sum one stack of octaves
  before the other.
- There are no aquifers: open space below the sea level is lava.
- The climate has two dimensions and ignores height, so a chunk's biomes
  come from 16 columns. Ties in the parameter list go to the cell looked up
  before, in vanilla's order.
- The surface depth takes its jitter from the legacy positional random.

`tools/worldgen-harness/run.sh <dir> nether all` writes the same files as
the overworld under `<dir>/nether/`: 66 chunks over four seeds, 414 density
points and the noises. The `nether::tests` read them and every value
matches.

## The End

`End::new(seed).generate(chunk_x, chunk_z)` returns 16 sections from y 0.
The noise settings fill only the bottom eight. The generator evaluates
nine columns of 33 lattice points, interpolates on 8 by 4 by 8 cells and
fills positive density with End stone. The outer islands use a legacy
simplex field. The central island and its vertical profile come from the
baked density functions.

Each chunk has a single noise biome. At a biome boundary the shared zoom
samples the adjacent chunks as well, at every block height. The
[worldgen harness](../../tools/worldgen-harness/README.md) compares the
five biomes both before and after zoom, including near the world border.

## The clean-room method

The biome search, noise and density evaluation, aquifers, ore veins, surface
rules, pillars and icebergs were implemented clean room. For biome temperature,
some noise seeds, scales and thresholds in `temperature.rs` were already known
to the implementer. The temperature calculation was written independently and
checked against the probe.

The clean-room work used these sources.

- the data pack (`data/generated`): noise parameters, density functions,
  material rules, the biome parameter list;
- public descriptions, mostly the Minecraft Wiki's pages on noise, density
  functions, aquifers, biomes and surface rules;
- vanilla as a black box through `tools/worldgen-harness`: `Harness.java`
  dumps reference values for the tests, and `Probe.java` answers one question
  per line (a noise at a point, a density function at a block, one of the
  aquifer's or material system's methods called with chosen arguments, a
  biome search's answer and which tree nodes it visits). Hypotheses were
  fitted against its answers until they matched.

Some of what came out:

- The biome search tree: each node splits its entries into buckets of the
  largest power of 19 below their count, sorted along whichever dimension
  gives the smallest total extent, buckets ordered by distance from zero.
  Found by dumping vanilla's tree and checking candidate rules until a build
  from the parameter list alone came out identical.
- Pillars and icebergs: varying one noise input at a time isolated the
  height and roof limits. Columns with air, stone and water at chosen
  heights showed which blocks could change. Tracing the position random
  draws pinned down the order of snow, ice and gaps. Columns near integer
  heights show that the ridge noise gain rounds to single precision before
  comparison with the double-precision surface gain. Deep water columns
  show that the iceberg's lower bound truncates towards zero before
  checking blocks.
- Simplex: the constructor's random draws matched the existing gradient
  shuffle. Samples at and around triangle corners pinned down the gradient
  lookup, the falloff and the output scale. Successive samplers also check
  how far each construction advances the random stream.
- Biome temperature: sampler fingerprints and controlled noise inputs
  checked the seeds, the order of the ocean's three octaves and the warm-patch
  thresholds. Samples at several sea
  levels give the altitude adjustment and its rounding. Above 16,777,216
  blocks, adjacent coordinates show that the altitude sampler receives
  positions rounded to single precision.
- The fluid picker: the harness reads the picker from vanilla's generator.
  Sweeping the height at several sea levels shows where it switches between
  its two fluid statuses, including when the sea level is lower than the
  lava level.

## Parity tests

```sh
ref=$(mktemp -d)
tools/worldgen-harness/run.sh "$ref"
tools/worldgen-harness/run.sh "$ref" nether all
tools/worldgen-harness/run.sh "$ref" end all
GLOWBERRY_WORLDGEN_REF="$ref" cargo test --release -p glowberry-terrain
tools/worldgen-harness/run.sh "$ref" wide  # replace the overworld chunk index
GLOWBERRY_WORLDGEN_REF="$ref" cargo test --release -p glowberry-terrain
```

Without `GLOWBERRY_WORLDGEN_REF` the tests that need dumps print a note and
pass. `GLOWBERRY_REF_ONLY=<text>` limits the chunk tests to lines of
`chunks.txt` containing it. Keep Mojang's output outside the checkout and
never commit it.

| File | Holds | Test |
|---|---|---|
| `random.txt` | Xoroshiro and legacy random sequences and generators seeded by position | `random_matches_vanilla` |
| `noise.txt` | every overworld noise at chosen points, as raw bits | `noise_matches_vanilla` |
| `simplex.txt` | raw samples from three successive simplex samplers on each seed | `simplex_matches_vanilla` |
| `density.txt` | the router's functions at single blocks | `points_match_vanilla` |
| `volumes.txt`, `volume_*.bin` | the router's functions over whole chunks | `volumes_match_vanilla` |
| `temperature.txt` | raw temperatures and snow and iceberg melt answers at several sea levels | `temperature_matches_vanilla` |
| `columns.txt` | isolated badlands and iceberg changes on columns with chosen ground and water levels | `surface_extensions_match_vanilla` |
| `fluids.txt` | vanilla's global fluid level and kind around the lava cutoff | `fluid_picker_matches_vanilla` |
| `carving.txt` | per chunk: the aquifer at density zero, columns dug down, then the top material near the surface | `carving_matches_vanilla` |
| `chunks.txt`, `chunk_*.bin`, `biomes.txt` | per chunk: quart biomes, blocks after the fill, surface heights, blocks after the surface | `biomes_match_vanilla`, `fill_matches_vanilla`, `surface_matches_vanilla` |

`all` writes 146 chunks over four seeds, including a negative one: fixed
spots out to the world border, and the nearest chunk to the origin holding
each of 45 biomes. `wide` adds 156 chunks up to a million blocks
out on seeds such as `i64::MIN` and `i64::MAX`. Every value in both
matches.

The server's `generated_chunks_match_worldgen_and_vanilla` reads the same
dumps, and its spawn tests (`world/spawn.rs`) cover the column search on top
of this crate.
