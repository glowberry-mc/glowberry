# Dragon probe

Our own Java, run against the 26.4 server as a black box, for the ender dragon,
its fight, End crystals placed by hand, the dragon egg and End gateways. Each
mode boots a world with seed 42 on one thread, with no socket, and writes
`<mode>.txt` in its work directory. A comment above each mode in
`DragonProbe.java` says what it is for and what it takes.

```sh
tools/run-java.sh tools/dragon-probe/DragonProbe.java <directory> <mode> [arguments]
```

`run.sh` records what the replays read, each mode in a folder of its own.
Keep the folders outside the checkout.

```sh
tools/dragon-probe/run.sh <directory>/flight flight
tools/dragon-probe/run.sh <directory>/fight fight
GLOWBERRY_DRAGON_TRACE=<directory>/flight cargo test -p glowberry-server --lib vanilla::dragon
GLOWBERRY_FIGHT_TRACE=<directory>/fight cargo test -p glowberry-server --lib -- \
    game::dragon_fight mobs::dragon crystals_go_where portals::gateways
```

`tools/replays.sh` has both, as `dragon-flight` and `dragon-fight`. Its separate
`dragon-impacts` replay runs `impacts` and sets `GLOWBERRY_IMPACT_TRACE` to
the resulting `impacts.txt`. The `dragon-ceiling` replay checks the exit at the
build limit against `GLOWBERRY_CEILING_TRACE` from `ceiling.txt`. The
`dragon-mounted` replay reads `mounted.txt` through `GLOWBERRY_MOUNTED_TRACE`.

The `dragon-riders` replay reads `riders.txt` through `GLOWBERRY_DRAGON_RIDERS_TRACE`.
It checks the original part after the full death animation and after unloading
and reloading the dragon's chunk. The pig stays attached to the old part. A late viewer receives the original
part id once per rider. The probe also records fire, movement, despawning,
lethal damage and what remains after both players leave.

The `dragon-rider-trip` replay checks the ids on both dimension crossings,
the old head's age and the packets a late viewer receives through both
dismounts. It reads `rider-trip.txt` through `GLOWBERRY_DRAGON_TRIP_TRACE`.

## What has to match

- **Flight.** Every waypoint, the way between each two and the nearest one to a
  spread of places match exactly. So do the flight between random choices, the
  turn of the neck and tail and the eight parts' boxes. The first seeded leg tells us
  which way the dragon was circling. We check every leg and the next random
  draw. The 30,000 solo ticks cover repeated take-offs. If circling leads
  straight to landing, `flight` and `parts` record the last approach target
  after the missing landing target. The `turns` probe checks that waypoint
  against the seeded height draw. Record the flight set again if your traces
  predate these fields.
- **Fight.** The bar, a kill, the respawn and two more kills match event for
  event, block for block and tick for tick, with the experience, the gateway and
  the egg. Fires lit by the four blasts are left out, as they are down to chance.
- **Damage.** What each kind of damage does to each part in each phase, the
  wings' push, the head's bite and what losing a crystal costs. The push allows
  for a dragon in flight drifting up to 0.04 blocks to either side in a tick.
- **Blows.** A fist, a sword with and without enchantments, a mace, arrows and
  tridents on the head, body and tail, in the air and on the perch: the health
  left, the push, the wear and what becomes of the shot. A trident falling at two
  blocks per tick rebounds at 0.148 after air drag and gravity.
- **Fireballs.** Where one bursts and where its breath gathers, beside and on top
  of living things, boats, carts, crystals and the rest. It harms none of them.
  With a pig on either side of z 0, the breath gathers in chunk 0 before
  chunk -1. The `decor` replay has the frames,
  paintings and cushions.
- **Impacts.** Fireballs and wither skulls stop on crystals, vehicles, falling
  blocks and primed TNT. The probe records the impact height, vehicle damage,
  removals and number of explosions. Only a skull sets off the crystal itself.
  An extra summoned dragon pays 500 XP. Starting at `DragonDeathTime` 204
  pays 140 on the next tick, including the regular share at 205.
- **Mounted shots.** A fireball or skull passes through the shooter's vehicle
  and fellow passengers until it flies clear. It can hit them on the way back.
  Deflection preserves `LeftOwner`. A shot at another boat or cart strikes
  the rider from above and the vehicle from below.
- **Respawn.** One crystal goes at each of ten moments. Four worlds that vanilla
  saved partway through a respawn carry on to the tick, and so do its dragons in
  the air, on the perch and halfway through their death.
- **Crystals and the egg.** Where a crystal can go, by hand and from a dispenser,
  and where 60 seeded clicks send the egg.
- **Gateways.** Where each kind of visitor ends up and when, what a gateway
  saves and how long it rests after each one. A test without a recording holds
  five exits of the `exits` mode.

## Reading the other way

`halt` saves a world in the middle of a fight and `resume` carries on with it.
To check that vanilla takes over from Glowberry, put a Glowberry world in
`<directory>/worlds/halt` and run `resume 700` there. Try one with the dragon in
the air, one with it dying and one with a respawn under way.
