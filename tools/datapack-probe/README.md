# Data pack probe

Loads the vanilla data pack as a new world would, with no experiments and
without starting a server, and records the tags a joining client is sent:

- `update_tags.bin`: the body of the configuration phase's `update_tags`
  packet, byte for byte.
- `tags.txt`: the same as text, one tag per line as `<registry> <tag> <ids>`,
  sorted by registry and tag. The ids are in the order vanilla sends them.

```sh
tools/datapack-probe/run.sh /tmp/datapack-ref
GLOWBERRY_DATAPACK_PROBE=/tmp/datapack-ref cargo test -p glowberry-protocol update_tags_match_vanilla
```

Vanilla keeps the registries and each registry's tags in hash maps, so their
order in the packet means nothing and changes between runs. The test reads
both packets into sorted maps and compares those; a tag's member order is
kept, since the client shows and picks members in it.

It needs Java 25 and the server jar from `cargo xtask datagen`, either in
`data/` or next to `GLOWBERRY_DATA_DIR`. Keep the dumps outside the repository.
