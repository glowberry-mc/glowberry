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

## Functions

`functions.py` starts a vanilla server with packs of functions and records what
a client is told, one mode per fresh directory:

```sh
for mode in run macros limits depth forks ticks loading levels high_levels bad_levels contexts queues \
  pending long overflow_calls overflow_lines overflow_tags overflow_ifs; do
  python3 tools/datapack-probe/functions.py "$ref/$mode" "$mode"
done
GLOWBERRY_FUNCTION_TRACE="$ref" cargo test --release -p glowberry-server --lib functions::tests
```

| Mode | What it records |
| --- | --- |
| `run` | Feedback, stores, returns, conditions, tags, errors and completions |
| `macros` | Every type of argument, `with` sources and lines that don't parse once filled in |
| `limits`, `depth`, `forks` | What each command costs, where recursion stops and the fork limit |
| `ticks` | The load and tick tags, `/schedule` and its place in the tick, and the saved file over a restart |
| `loading` | Comments, continuations, bad lines and tag files, with the server's log |
| `levels`, `high_levels`, `bad_levels` | `function-permission-level` from -1 to 5 |
| `contexts` | The console, RCON, signs and advancement rewards |
| `queues` | Which functions share a command budget, and when a reward runs |
| `pending` | When the branches of a command read their arguments and store a failure |
| `long` | Macro and continued lines longer than a command may be |
| `overflow_calls`, `overflow_lines`, `overflow_tags`, `overflow_ifs` | How much can wait in a run before it stops |

Each takes one to two minutes. The `overflow` modes keep a core and 3 GB busy for
up to three, and are split so that they can run side by side. Replay them with
`--release`. A server binary as the third argument is driven
instead of vanilla, to compare logs or the `queues` mode, whose advancements
the replay can't load. `rewards_run_before_what_earned_them` checks their order. The command trees come from the scoreboard probe:

```sh
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref/trees" functions
```

Vanilla fails to suggest anything for `/schedule clear` while a tag is
scheduled. Glowberry suggests the functions. Its log has no stack traces but
gives the same reasons.
