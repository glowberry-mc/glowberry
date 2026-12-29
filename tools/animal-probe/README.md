# Animal encounters

Use a local 26.4 server jar and generated data. The probe uses the admin
probe's offline server, accepts the EULA in a disposable world and binds
to a spare loopback port. Run from the repository root.

```sh
ref=$(mktemp -d)
tools/replays.sh record "$ref" animal-encounters
tools/replays.sh run "$ref" animal-encounters
```

The replay drives the built server with the same commands and interaction
packets. It compares experience eligibility, breeze rods, food effects and
the selected item, gateway heights in thousandths of a block, survival below
the void line and charged creeper heads. It uses a fresh attacker for each
head. The server test also checks repeated kills by one attacker.

The world stays frozen between steps. Wait for the animal's spawn packet
before clicking and let the interaction finish before querying it. Sending
the queries in the same batch can observe the previous state.
