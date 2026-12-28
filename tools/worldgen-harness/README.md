# Worldgen harness

The clean-room record for `glowberry-terrain`. The harness samples world
generation from the local vanilla server jar as a black box.

`Harness.java` dumps reference values for the terrain crate's parity tests
and the server's generation test:

```sh
ref=$(mktemp -d)
tools/worldgen-harness/run.sh "$ref"
tools/worldgen-harness/run.sh "$ref" nether all
tools/worldgen-harness/run.sh "$ref" end all
GLOWBERRY_WORLDGEN_REF="$ref" cargo test --release -p glowberry-terrain
tools/worldgen-harness/run.sh "$ref" wide  # replace the overworld chunk index
GLOWBERRY_WORLDGEN_REF="$ref" cargo test --release -p glowberry-terrain
```

Put `nether` before the mode for the Nether's noise settings and biomes.
Its files go under `nether/`.
For the End, `tools/worldgen-harness/run.sh "$ref" end all` writes
`end/density.txt`, the biome index and 66 chunks over four seeds.
Each chunk appends the zoomed biome id for every block to the usual
terrain record, in y, z, x order. Run
`GLOWBERRY_WORLDGEN_REF="$ref" cargo test --release -p glowberry-terrain end::tests`
to replay just the End files. The full suite needs all three dimensions.

Use `run.sh /tmp/worldgen-one chunk 0 5 7` to dump a single chosen chunk.

`run.sh` also takes `random`, `noise`, `simplex`, `temperature`, `fluids`,
`columns`, `density`, `volumes`, `chunks` and `carving` to write one set of files.
The terrain crate's README describes each file. `fluids` samples the picker
held by vanilla's overworld generator at several sea levels. The fill and
carving dumps also obtain their picker from the generator.

`temperature` samples both sides of the first coordinates that lose precision
as floats, at positive and negative positions. `columns` includes pillars and
icebergs close to an integer height and icebergs with a keel below y 0.

To check another area, `columns-scan` writes a standalone `columns.txt` for a
rectangle of block coordinates. Choose `badlands`, `iceberg` or `deep-iceberg`
for the column profile.

```sh
tools/worldgen-harness/run.sh /tmp/worldgen-scan columns-scan 42 deep-iceberg 3035 250 50 50
GLOWBERRY_WORLDGEN_REF=/tmp/worldgen-scan cargo test --release -p glowberry-terrain surface_extensions_match_vanilla
```

`Probe.java` answers one question per line on standard input, for working
out behaviour: a noise or density function at a point, the biome search's
answer and the tree nodes it visits, one of the aquifer's or material
system's own methods called with chosen arguments, a column step run on a
column described layer by layer, and so on. The comment at the top of the
file lists every question.

```sh
printf 'state 42\nclimate 0 64 0\n' | tools/run-java.sh tools/worldgen-harness/Probe.java /tmp/worldgen-probe
```

Never commit the dumps or probe output: they are Mojang's output.

It needs Java 25 and `cargo xtask datagen`'s download in `data/` (or next to
`GLOWBERRY_DATA_DIR`). `tools/run-java.sh` compiles it into `target/tools`.

With the data pack probe's generation overrides, run
`PROBE_PACK=/tmp/dims/overrides tools/worldgen-harness/run.sh /tmp/dim-terrain chunk 42 0 0`.
The harness loads the directory above vanilla and writes the selected
registry entries through their codecs to `overrides.tsv`. Compare the
chunk with a separate run without the pack. The chunk covers terrain
through the surface. The registry rows also show which carvers, features,
structures, sets, processors and pools loaded. Use decorated worlds to
test their placement.
