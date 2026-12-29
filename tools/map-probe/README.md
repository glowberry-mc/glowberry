# Maps and navigation

Run from the repository root after `cargo xtask datagen` with JDK 25. Choose a fresh directory outside the repository. The recorder refuses to reuse a world.

```sh
ref="$(mktemp -d)"
tools/map-probe/run.sh "$ref"
GLOWBERRY_MAP_PROBE="$ref" cargo test -p glowberry-server --lib maps::
```

The recorder starts the 26.4 server offline on seed 42 with structures disabled. It saves flat and normal worlds. The flat plot has columns of water one to sixteen blocks deep and a red banner. At each scale from zero to four a survival player holds a fresh map for sixteen ticks, then moves 24 blocks east for another four ticks, turning throughout. Each tick records the 128 by 128 colour array and, when sent, the exact map packet body. The replay reads the saved terrain and banner, clears the pixels and compares both files each tick, including the absence of a packet.

Each world's `maps.txt` also lists the cartography output counts and actions for paper, an empty map and a glass pane. The frame and player NBT files capture a rotated framed map, a bound compass before and after removing its lodestone and a death location in another dimension. The [structure probe](../structure-probe/README.md) records starts separately in `starts.txt`. The shipwreck chest test checks the buried treasure marker against those starts and runs the missing destination case without a recording. A second test breaks an unopened abandoned camp chest and checks the name and destination of its swamp map.

The flat run also records 30 ticks on a fresh map with the player still for the first twelve ticks. Decorations arrive on ticks 0, 16, 21 and 26. The patch on tick 15 carries no decorations. A further 100 samples hold the player at yaw 90 in the Nether, advancing game time across three days and setting the daylight clock to three times game time. The normal run records the initial scale two exploration outline in `outline.pixels`, before any terrain survey.

The four flat `markers` series cross the map and viewer dimensions. Each runs
46 ticks from game time 10. Place the banner once, refresh the frame on
samples 0, 10 and 40 and move the player from 100 to 400 blocks away on
sample 30. The map dimension controls spin. A Nether banner keeps rotation
3 while the frame takes 3, 13 and 2. The distant player keeps their yaw on
the Overworld map. The replay checks packet bodies and silent ticks.

## Fitting the Nether patterns

The recordings give colours and directions. They cannot distinguish coefficients which differ by a multiple of the modulus. The fits use the quadratic form of the existing ceiling sampler and keep only the bits that affect the output.

* For the ceiling, use `flat/nether-99.pixels`. Subtract 64 from each pixel coordinate to obtain x and z, and skip zeros. Bytes 41 and 45 give bits 0 and 1. Fit bit 20 of `n * (a * n + b)` with `n = x + k * z`. On row z = 0, search a from 0 to 2²¹ minus one and b from -128 to 128. For each surviving pair, search k from 0 to 2²¹ minus one against row z = 1. Reject candidates on the first mismatch, then check the whole array. Only (1926993, 11, 231871) matched all 12,469 drawn pixels in that range.
* The `spin` lines of `flat/maps.txt` give the rotation before packet throttling. Changes fall on ten tick boundaries. With n equal to game time divided by ten and rounded down, fit bits 15 to 18 of the same quadratic. Searching a from 0 to 2¹⁹ minus one and b from 0 to 255 gives (108401, 121).

The recordings include vanilla worlds. Keep them outside Git.
