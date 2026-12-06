# Feature probe


```sh
tools/feature-probe/run.sh <command> [arguments...] > out.txt
PATINAMC_FEATURE_PROBE=/tmp/probe cargo test --release -p patinamc-features
```

Server log prefixes go to stdout too; strip them with
`sed 's/^\[[^]]*\] \[[^]]*\]: \[STDOUT\]: //'`. The tests read these files
from `PATINAMC_FEATURE_PROBE` and skip when it is unset:

| Command | File | What it shows |
| --- | --- | --- |
| `pyramid` | | Each chunk status, the status its neighbours need and how far it writes |
| `seeds` | `seeds.txt` | Draws after each kind of seeding, for both random sources |
| `order` | | Every overworld placed feature with its step and index |
| `mth` | `mth.txt` | Vanilla's table sine and cosine, by angle |
| `providers <in>` | `providers.txt` | Samples of int, float and height providers given as JSON |
| `ellipsoids` | `ellipsoids.txt` | Cells one carver ellipsoid hands out, and the reach test |
| `carvers <name> <seed> <radius> <limit>` | `carvers_<name>.txt` | Every cell a carver's walks hand a target chunk |
| `carver <name> <seed> ox oz tx tz` | | One carver walk with its draws traced |

Never commit the dumps: they are Mojang's output.

## Vanilla worlds

`vanilla-world.sh <dir> <seed> x1 z1 x2 z2 [data pack]` runs the server jar
in `<dir>` on loopback (`PATINAMC_PROBE_PORT`, default 25791) with
structures off, freezes ticking, force loads the box of chunks given (at most
256), saves and stops. The world ends up in `<dir>/world`.
`datapack.py <data dir> <out> nofeatures` writes a pack with every biome's
feature list empty; `only <placed feature ids...>` keeps just those. Fluids
still flow in a frozen world, so the parity tests leave out water and lava
that flowed.

```sh
python3 tools/feature-probe/datapack.py data/generated /tmp/nofeatures nofeatures
tools/feature-probe/vanilla-world.sh /tmp/v42 42 -8 -8 7 7 /tmp/nofeatures
PATINAMC_CARVED_WORLD=/tmp/v42/world cargo test --release -p patinamc-server parity
```

## What the probes showed

- **Stages.** 26.3 runs noise, surface and carvers together as `terrain`,
  which needs only its neighbours' biomes and writes only itself. `features`
  needs the eight neighbours at `terrain` and writes into them. `light` needs
  its neighbours at `initialize_light`, so a full chunk's neighbours are all
  decorated.
- **Random sources.** Both carver and feature randoms draw with
  `java.util.Random`'s algorithms (`nextInt` by rejection, `nextLong` from two
  halves, Marsaglia's gaussian). The bits come from Java's LCG for carvers and
  from the top bits of Xoroshiro128++ for features.
- **Seeds.** The decoration seed comes from the world seed and the chunk's
  lowest block x and z; each feature adds its index and 10000 times its step.
  Carver `i` of a chunk is seeded from the world seed plus `i` and the chunk
  it starts in.
- **Providers.** Matched on all 5,800 samples, including how many draws each
  spends.
- **Carvers.** Walks reach seven chunks, and every chunk within eight is
  tried. They only mark cells. Each column is then carved top down: a marked
  cell becomes what the aquifer holds there at density zero, bedrock and the
  two lowest layers stay, and dirt under a run of marked cells that began at
  grass or mycelium takes the surface rule's top block.
