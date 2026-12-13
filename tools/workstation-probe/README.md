# Workstation probe

Run `cargo xtask datagen` first. From the repository root, run the probe in
a fresh directory and point the Rust comparison at the resulting file.

```sh
probe=$(mktemp -d)
tools/run-java.sh tools/workstation-probe/WorkstationProbe.java "$probe"
GLOWBERRY_WORKSTATION_PROBE="$probe/vanilla.tsv" cargo test -p glowberry-server workstation_outcomes_match_vanilla
```

The probe starts vanilla's game test server without a network listener.
It records the stonecutter displays as sent on join, the three smithing
ingredient sets and the actual menu results. The dump stays outside the
repository. Each stack is the optional network stack in hexadecimal.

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
