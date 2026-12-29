# Remote administration and joining

Run `python3 tools/remote-probe/remote.py "$ref"` in the repository root with a fresh directory outside the checkout. This accepts the Minecraft EULA for temporary offline servers on loopback, two at a time, and writes `rcon.json`, `query.json`, `management.json`, `joining.json` and `client-commands.json`. Set `GLOWBERRY_SERVER_JAR` to select another bundled jar and `GLOWBERRY_REMOTE_PARTS=rcon,query` to record some of the parts. Replay with `GLOWBERRY_REMOTE_TRACE="$ref" python3 tools/remote-probe/remote.py target/debug/glowberry`. CI does both.

- `rcon`: logins, malformed and oversized packets, command output, replies split at 4,096 UTF-16 units, what operators and the log see, an `op-permission-level` below zero and a stop over RCON.
- `query`: challenges, basic and full status with and without a player and requests that get no reply.
- `management`: handshakes, WebSocket and JSON-RPC errors, parameter checks, settings and what they leave in `server.properties`, player lists, bans and the dates they end, kicks, messages in the game, notices of changes made by commands and settings that stop the server from starting.
- `joining` (`joining.py`): the server link, code of conduct and resource pack on the way in, every answer to them in and out of turn, keep-alives with and without a reply, unsolicited cookies during login, configuration and play, an unsolicited configuration acknowledgement, and custom clicks at and past their limits, transferred logins, settings that can't be used, and what `/transfer` and `/dialog` answer and send.
- `client-commands`: packet contents and feedback for `/posteffect`, inline dialogs (including nested buttons and lists, multiline inputs, custom payloads and named items nested in containers and pot decorations, partial predicates for every registered type, reversed integer and decimal ranges, a reversed range inside a container predicate and a component presence test) and the effect list on rejoining, death, respawn and dimension changes. Death keeps the list without a packet. Respawn and changing dimension both resend it. Change and remove the configured resource pack across two reloads and check both existing and new clients. Stock keeps the starting offer throughout. Neither reload starts reconfiguration or sends cookies or custom report details.

Lists that a stock server sends in hash order are sorted first. The probe leaves out the [deliberate differences](../../docs/network.md#remote-administration), and only compares the code and message of parameter errors that vanilla words after its own codecs. For malformed packets it compares that the client is disconnected, not the wording.

`live.py` checks all three services while a bot is online. Run it with `tools/azbot/run-e2e.sh remote <server> <bot>`. `clients.py` holds the clients both scripts use.

Run `python3 tools/remote-probe/startup.py "$work"` with a fresh directory to connect during world creation. Append the server binary to observe Glowberry. Use a cold cache so there is time to connect. On stock 26.4 the six requests return error -32600 naming the method, followed by saving, saved and started notices. Glowberry has no initial world save at that point and only sends started. The management socket test checks the transition without a race against world generation.

## Extension packets

A stock server has no command for these operations. Drive the packet codecs from its bundled jar and compare both phases with the same payloads.

```sh
tools/run-java.sh tools/remote-probe/ClientPackets.java "$ref/codecs" > "$ref/packets.txt"
GLOWBERRY_CLIENT_PACKETS="$ref/packets.txt" cargo test -p glowberry-protocol client_updates_match_the_stock_packet_codecs
```

For a socket round trip, build the server and its sibling plugin compiler, then run the optional fixture. The bot removes all packs, accepts a replacement, echoes a binary cookie and acknowledges the switch. It checks a removal by UUID and report details during configuration, answers a missing cookie and waits for the plugin to confirm the reply after the second play login.

```sh
cargo build --release --target wasm32-unknown-unknown -p glowberry-plugin --example client_config
GLOWBERRY_CLIENT_PLUGIN=target/wasm32-unknown-unknown/release/examples/client_config.wasm tools/azbot/run-e2e.sh client-config <server> <bot>
```
