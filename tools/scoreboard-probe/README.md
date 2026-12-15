# Scoreboards, teams, bossbars and locator icons

Run from the repository root with a fresh absolute directory outside the checkout.

```sh
tools/run-java.sh tools/scoreboard-probe/ScoreboardProbe.java "$ref"
GLOWBERRY_SCOREBOARD_WORLD="$ref/worlds/scoreboard" cargo test -p glowberry-server --lib game::tests::scoreboard -- --nocapture
```

The probe joins alice and witness on a game test server. It writes the packet bodies
without IDs in hexadecimal to `vanilla.tsv`, interleaved with the commands,
feedback, errors and sampled distances. The boss event UUID changes on each run.
Only alice belongs to the bar. Both players belong to the team. The last damage
command credits alice with the pig kill. The jump award comes after the commands.

The Rust tests check the packet bodies, omitting the random boss event UUID.
The optional world check reads the saved scores, team and custom boss event,
then adds a field to a score and checks its next snapshot in memory.
Keep the recording and the world outside version control.

Run `tools/azbot/run-e2e.sh scoreboard <server> <bot>` for two clients in a fresh
flat world and a second visit after a server restart. Use an operator named
alice and a regular player named observer. The script supplies both.
