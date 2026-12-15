# Scoreboards, teams, bossbars and locator icons

Run from the repository root with a fresh absolute directory outside the checkout.

```sh
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref"
GLOWBERRY_SCOREBOARD_WORLD="$ref/worlds/scoreboard" cargo test -p glowberry-server --lib scoreboard -- --nocapture
```

The probe joins alice and witness on a game test server. It writes the packet bodies
without IDs in hexadecimal to `vanilla.tsv`, interleaved with the commands,
feedback, errors and sampled distances. The boss event UUID changes on each run.
Only alice belongs to the bar. Both players belong to the team. Alice gets credit
for a zombie and a pig. Both zombie selectors match the
plain name `Zombie`, while damage and kill feedback show `[Red]Zombie`. The jump
award comes after the commands.

The probe seeds a score for a missing objective. Vanilla logs the holder and
objective and skips that score. It still saves the new scores. The operation
cases cover both signs and zero on both sides of `%=`.

The `tree` row is the vanilla command packet for the five roots in isolation.
This keeps the wire indices independent of unrelated commands. The replay
compares all 174 nodes, including flags, argument properties and suggestions.

For each view distance the probe changes the client setting before the server
setting so the server recalculates the tracked chunks. It moves alice to the
opposite side of witness between samples. The replay compares the position
payload at 856 distances across eight views. On the positive X axis, block
positions end at the edge of the last visible chunk. From 333 blocks away
the marker shows a direction even with a larger view. Gradual movement can
keep an existing marker type for longer. The equipment replay checks removal
and restoration for a carved pumpkin and a zombie head.

The Rust tests check the packet bodies, omitting the random boss event UUID.
The optional world check reads the saved scores, team and custom boss event,
then adds a field to a score and checks its next snapshot in memory.
Keep the recording and the world outside version control.

Run `tools/azbot/run-e2e.sh scoreboard <server> <bot>` for two clients in a fresh
flat world and a second visit after a server restart. Use an operator named
alice and a regular player named observer. The script supplies both.
