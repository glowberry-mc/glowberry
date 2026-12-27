# Workstation probe

Run `cargo xtask datagen` first. From the repository root, run the probe in
a fresh directory and point the Rust comparison at the resulting file.

```sh
probe=$(mktemp -d)
tools/run-java.sh tools/workstation-probe/WorkstationProbe.java "$probe"
GLOWBERRY_WORKSTATION_PROBE="$probe/vanilla.tsv" cargo test -p glowberry-server --lib workstation_outcomes_match_vanilla
tools/run-java.sh tools/workstation-probe/WorkstationProbe.java "$probe/clicks" clicks
GLOWBERRY_MENU_CLICKS="$probe/clicks/clicks.tsv" cargo test -p glowberry-server --lib menu_clicks_match_vanilla
GLOWBERRY_CRAFTING_PROBE="$probe/crafting.tsv" cargo test -p glowberry-server --lib special_crafting_matches_vanilla
```

The probe starts vanilla's game test server without a network listener.
It records the stonecutter displays as sent on join, the three smithing
ingredient sets and the actual menu results. The dump stays outside the
repository. Each stack is the optional network stack in hexadecimal.

* The click recording covers Ctrl+Q in both crafting grids, the workstations
  and a trade that runs out of stock. It also checks grindstone routing and
  furnace output with and without enough space on the cursor.
* The stonecutter tries every registered item and clicks every visible
  button in order. On 26.4 this gives 382 cuts across 86 inputs.
* The smithing table tries an enchanted, damaged and named sword with a
  prior repair cost, missing and invalid ingredients, repeated and changed
  trims and an upgrade of already trimmed armour.
* The loom tries all 32 ordinary patterns, all ten special items, and
  successive layers up to the rejected seventh layer on a named banner.

The comparison checks the stonecutter display bytes and the saved form of
every result component after network decoding. It also reloads each result
to check the components remain visible to a returning player.

## Crafting

Keep the generated world beside `crafting.tsv`. The comparison copies the
source maps into a temporary world and checks the new maps and id counter
against the originals. Start with a fresh directory so map ids begin at zero.

* The probe records the book entries for all 64 special, dye, imbue, pot
  and transmute recipes, including those with no display. It also places
  recipes from the book, with and without shift, including a ghost recipe.
* The two grids take results with ordinary and shift clicks. Each row
  records the initial grid, preview, final grid, cursor and inventory.
  The Rust replay compares encoded stacks in component id order and checks
  the saved components against vanilla's NBT.
* Layouts exercise all dye colours, named and filled containers, all banner
  colours, shield patterns, book generations, map ids and scales, potion
  arrows, pottery faces, durability and curses, firework modifiers and
  remainders. Invalid inputs include duplicate modifiers, misplaced centre
  items, missing components and full-size maps.
