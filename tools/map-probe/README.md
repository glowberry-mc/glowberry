# Maps and navigation

Run from the repository root after `cargo xtask datagen` with JDK 25. Choose a fresh directory outside the repository. The recorder refuses to reuse a world.

```sh
ref="$(mktemp -d)"
tools/map-probe/run.sh "$ref"
GLOWBERRY_MAP_PROBE="$ref" cargo test -p glowberry-server --lib maps::
```

The recorder starts the 26.4 server offline on seed 42 with structures disabled. It saves flat and normal worlds. The flat plot has columns of water one to sixteen blocks deep and a red banner. At each scale from zero to four a survival player holds a fresh map for sixteen ticks, then moves 24 blocks east for another four ticks, turning throughout. Each tick records the 128 by 128 colour array and, when sent, the exact map packet body. The replay reads the saved terrain and banner, clears the pixels and compares both files each tick, including the absence of a packet.

Each world's `maps.txt` also lists the cartography output counts and actions for paper, an empty map and a glass pane. The frame and player NBT files capture a rotated framed map, a bound compass before and after removing its lodestone and a death location in another dimension. The [structure probe](../structure-probe/README.md) records starts separately in `starts.txt`. The shipwreck chest test checks the buried treasure marker against those starts and runs the missing destination case without a recording. A second test breaks an unopened abandoned camp chest and checks the name and destination of its swamp map.

The recordings include vanilla worlds. Keep them outside Git.
