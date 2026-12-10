# Mob movement probe

The probe ticks vanilla's 26.3 mobs on a flat, offline game-test world at
Normal difficulty. It records an adult and baby zombie chasing a stationary
player from 20 blocks away, a bow skeleton walking into range, a cow following
wheat from eight blocks away, and a cow wandering. The adult chase also runs on
ice. A zombie with a speed attribute of 1.5 checks the full input limit.
The skeleton gets a longer detection range so it starts outside bow range.
The probe assigns the hostile mobs their target and triggers the cow's normal
stroll goal to take random waiting time out of the acceleration measurement.

Run `cargo xtask datagen` first, then use a fresh directory under `/tmp`.

```sh
work="$(mktemp -d)"
tools/movement-probe/run.sh "$work"
cargo test -p glowberry-server mob_movement_trace -- --ignored --nocapture > "$work/glowberry.txt"
```

`vanilla.txt` and `glowberry.txt` record the position and velocity after each
movement tick. Hit rows record the attacker's pre-movement Z position, centre
distance, nearest hitbox distance and distance to the last sent position.
Vanilla also measures the melee boundary by moving the target along an axis,
towards a corner, above and below the zombie.

Vanilla packet rows show the decoded position supplied to the client. Glowberry
packet rows show its full-precision base for relative packets. They measure
position delivery separately from the client's rendering and interpolation.
Compare horizontal movement relative to the first moving tick for wandering,
since the two servers choose different routes. The height of the turf also
differs between the two flat worlds.
