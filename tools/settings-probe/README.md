# Server settings

Run `python3 tools/settings-probe/settings.py "$ref"` in the repository root with a fresh directory outside the checkout. This accepts the Minecraft EULA for temporary offline servers on loopback, two at a time, and writes a JSON file for each part. Set `GLOWBERRY_SERVER_JAR` to select another bundled jar and `GLOWBERRY_SETTINGS_PARTS=idle,pause` to record some of the parts. Replay with `GLOWBERRY_SETTINGS_TRACE="$ref" python3 tools/settings-probe/settings.py target/debug/glowberry`.

| Part | What it records |
| --- | --- |
| `joins` | Where new players start in each game mode, at radius zero and over water, and where a returning player resumes |
| `ids` | Status, login, transfer and legacy pings with a connection ID allowlist. Includes repeated keys, encoded keys and values, missing IDs and malformed escapes. |
| `lists` | The status with listed, unlisted and hidden players, replies turned off and on by the management server, pings from old clients, icons that work and ones that don't, and whether `log-ips` keeps an address out of the log |
| `idle` | One player for each thing a client can send, on foot or in a boat, repeated for a minute, and who is still there at the end. `/setidletimeout` and what it writes |
| `pause` | How long an empty server runs on, what holds it awake or wakes it, changes to the setting, and what a kill during the pause leaves |
| `updates` | How far power gets along a line of redstone wire with each `max-chained-neighbor-updates` and where the first update was skipped |
| `files` | The compression of chunks written before and after a change of `region-file-compression` |
| `experiments` | Pack lists and attempts to enable or disable rebalanced trades and experimental redstone, separately and with improved minecarts, before and after restart |
| `packs` | The packs of a new world for each pair of `initial-enabled-packs` and `initial-disabled-packs`, and of the same world started again |
| `ranges` | The furthest of a row of entities, vehicles with riders and tied leads a player hears of at 100, 50, 10 and 200 percent of the broadcast range |

`idle` waits for a real minute. The others take as long as their servers need to start. `players.py` holds the clients.

What was recorded by hand, because Glowberry differs on purpose:

- Vanilla takes `false` for a switch it can't read and the default for most numbers, and writes that to the file. Glowberry doesn't start.
- An icon too large for a status breaks vanilla's server list entry. Glowberry leaves it out and logs it.
- Both watchdogs log the long tick, write to `crash-reports/` and exit with code 1. The report itself is Glowberry's own, with the state of each thread in place of Java's stack traces.

The `ids` recording uses the query string the stock server's public connection details codec produces. For example, `host?_id=a+b` matches the entry `a b`. Only the last `_id` counts. A bad escape in another field also closes the socket.

Run `python3 tools/settings-probe/connections.py` for a separate stock server observation. The online cases stop at the first key packet, without submitting credentials or completing login. Three immediate logins advertised one distinct public key with the default period (60 seconds) and with a one second period, and three with zero or negative one. The probe only reports counts.
