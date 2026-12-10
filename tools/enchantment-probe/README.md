# Enchantment probe

The probe starts Mojang's 26.3 game test server in an isolated working
directory. It opens the real enchanting and anvil menus and runs the
vanilla enchantment and armour calculations. It does not start a listener.

Run `cargo xtask datagen` first to fetch the jar and its libraries. Then
run the probe and the focused comparison from the repository root.

```sh
probe=$(mktemp -d /tmp/glowberry-enchantment.XXXXXX)
tools/run-java.sh tools/enchantment-probe/EnchantmentProbe.java "$probe"
GLOWBERRY_ENCHANTMENT_PROBE="$probe/vanilla.tsv" cargo test -p glowberry-server enchantment_outcomes_match_vanilla
```

The dump contains 240 offer rows, including the clue and full enchantment
list, eight anvil combinations, three grindstone cases, six melee damage cases and 25 armour
cases. The output stays outside the repository.
