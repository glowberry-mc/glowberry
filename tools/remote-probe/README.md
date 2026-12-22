# Remote administration

Run `python3 tools/remote-probe/remote.py "$ref"` in the repository root with a fresh directory outside the checkout. This accepts the Minecraft EULA for temporary offline servers on loopback, two at a time, and writes `rcon.json`, `query.json` and `management.json`. Set `GLOWBERRY_SERVER_JAR` to select another bundled jar and `GLOWBERRY_REMOTE_PARTS=rcon,query` to record some of the parts. Replay with `GLOWBERRY_REMOTE_TRACE="$ref" python3 tools/remote-probe/remote.py target/debug/glowberry`. CI does both.

- `rcon`: logins, malformed and oversized packets, command output, replies split at 4,096 UTF-16 units, what operators and the log see, an `op-permission-level` below zero and a stop over RCON.
- `query`: challenges, basic and full status with and without a player and requests that get no reply.
- `management`: handshakes, WebSocket and JSON-RPC errors, parameter checks, settings and what they leave in `server.properties`, player lists, bans and the dates they end, kicks, messages in the game, notices of changes made by commands and settings that stop the server from starting.

Lists that a stock server sends in hash order are sorted first. The probe leaves out the [deliberate differences](../../docs/network.md#remote-administration), and only compares the code and message of parameter errors that vanilla words after its own codecs.

`live.py` checks all three services while a bot is online. Run it with `tools/azbot/run-e2e.sh remote <server> <bot>`. `clients.py` holds the clients both scripts use.
