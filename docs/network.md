# Connection limits

Glowberry checks incoming traffic on the connection task before passing
decoded packets to the game thread. Invalid frames and malformed fields in
decoded packets close that connection. Login, configuration and play send a
disconnect reason when the socket can still write. Handshake and status
have no disconnect packet. Registered packet types whose behaviour is
unimplemented are discarded after framing and rate checks.

| Limit | Value |
| --- | --- |
| Frame | Three-byte length prefix, up to 2,097,151 bytes |
| Decompressed packet | 8 MiB, exact declared length and one complete zlib stream |
| Network NBT | 2 MiB of accounted data per tag, depth 512, 8 MiB across an untrusted item stack |
| Chat, commands and completion inputs | 256, 32,767 and 32,500 UTF-16 code units respectively |
| Handshake and status | 10 seconds each. One status response per connection |
| Login | 6 KiB per frame. 30 seconds, including the session lookup and login acknowledgement. At most 16 session lookups at a time |
| Configuration | 30 seconds in all, not counting time spent on a question, 64 packets and 8 MiB of decoded bodies. The registry response is sent once |
| Code of conduct and resource pack | 10 minutes to answer each, from when it is sent, in frames of up to 66 KiB, within the packet and byte limits above. The server checks on the client every 15 seconds and closes the connection if the last check went unanswered |
| Waiting on an answer | 256 connections, 16 per source IP with the same exemptions as pending connections. They give up their pending slot. Past either limit they keep it |
| Pending connections | 64 total, four per source IP, across handshake, status, login, configuration and player load. The per-IP cap exempts loopback and is disabled when `connection-burst=0` |
| Connection rate per source IP | Eight initially, then one slot refills every two seconds. Set `connection-burst` in `server.properties` or override it with `GLOWBERRY_CONNECTION_BURST`. Zero disables both per-IP limits. Loopback is exempt. The table stores up to 4,096 active addresses |
| Play packet rate | 160 packets per second with a burst allowance of 256, and about 2 MiB per second of packet bodies with an 8 MiB burst allowance |
| Debug data queries | 10 per second per connection with a burst of 20, shared by block entity and entity queries |
| Chat, command and completion rate | Chat and commands have independent limits. Each defaults to a threshold of ten seconds. Operators are exempt from both. 20 completion requests per second with a burst of 40 |
| `rate-limit` | Off by default. Once a player's packets, averaged over a few seconds, pass it, they are disconnected. It comes on top of the play packet rate above, which it can't raise |
| Play queue to the game | Up to 256 waiting or executing packets. Larger packets use more of the 4 MiB accounting budget. The reader waits for space |
| Play queue to the socket | Chunk batches and packets for newly visible entities wait at 1,024 packets or 1 MiB of packet bodies. Above 2,048 packets or 16 MiB, five seconds without writing bytes to the socket exhausts the queue's grace period. The absolute limits are 8,192 packets and 32 MiB. A blocked play write times out after 15 seconds without progress |
| Play keepalive | The server sends a challenge every 15 seconds and gives the client 15 seconds to reply with its id |
| Creative inventory drops | A burst of 74 dropped stacks, then one per 20 ticks |

With `allowed-connection-ids` set, an old ping or a handshake without a
matching ID closes without a reply. The last `_id` in the hostname query
wins. A plus means a space, percent escapes decode as UTF-8 and a malformed
escape anywhere in the query invalidates it. The handshake still has a
1,024 UTF-16 unit hostname limit. The ID is supplied by the client.

Bans, the whitelist, IP bans and the player limit are checked at login and
again on the game thread when the player joins, since a question can stay
open for minutes. A refused join leaves an older session of the same player
connected.

Declining a required resource pack disconnects at any time, even in play.
A late refusal of a removed stock pack is ignored. Other unsolicited final
answers disconnect during configuration and are ignored in play. A cookie response without a matching
request disconnects the player. A value over 5,120 bytes is malformed.
Clicks on custom buttons are checked against vanilla's limits (64 KiB, with
32 KiB of accounted NBT 16 levels deep) and dropped. Inline dialog input is
limited to 64 levels of nesting across buttons, lists, text and item
components. An unsolicited acknowledgement of reconfiguration disconnects
the player. Only [extensions](extensibility.md#client-updates) send custom
report details, ask for cookies, change packs or start reconfiguration. A
reload by itself does none of these.

A switch uses the normal departure and save path. Other players see a leave
and a join. The socket drains the old play queue and waits for the
configuration acknowledgement, discarding up to 256 in-flight frames within
the decompressed byte budget. The usual admission pools, registry
negotiation and question timeouts apply. The original code of conduct and
pack are not offered again. A refusal or timeout leaves the player saved and
offline. A newer login wins if it arrived during the switch. On return the
game checks admission again and loads the latest snapshot, including any
saved vehicle. A fresh play queue, teleport, chunk stream and entity
pairings replace the old ones. A new play handler starts with a fresh chat
session, an empty acknowledgement window and message index zero. Both spam
counters follow the socket.

Vanilla sends a pack hash, address or code of conduct that is too long for its
packet, and then nobody can join. Glowberry leaves out the hash or the pack
with a warning and won't start with such a code of conduct. Vanilla also waits
for an answer for as long as the client replies to its checks.

String lengths are checked in bytes before decoding UTF-8 and in UTF-16
code units afterwards. Lists and arrays check their field limit or byte
budget before reading entries. The receiver charges play packets using
their advertised decompressed size before inflating them. It pauses reads
when the rate budget runs out and disconnects if the excess persists for
five seconds. A full queue to the game thread pauses reads until the game
handles enough packets. The game processes queued events before each tick,
including after an overrun. Unknown custom
payload channels are limited to 32,767 payload bytes. The known mod list and
brand channels have their own field limits.

Both per-IP limits start at TCP accept, so status pings count too. When
admission is full the listener closes new sockets before starting a task.
An excessive movement packet sends the player back to their position at
the start of the tick. The allowed displacement is 30 blocks per tick
when `player_movement_check` is enabled.
A client may send at most one position-bearing movement packet between
`client_tick_end` packets; a second disconnects the player.
Glowberry stores `elytra_movement_check` for vanilla worlds. Elytra flight
simulation is still pending.
The game also limits nesting in command syntax and SNBT to protect its stack.

## Remote administration

[RCON, Query and the management server](running.md#remote-administration) are
off by default and start no task until enabled. Their tasks hand work to the
game thread through one queue of 32 requests, which it empties once per tick.

| Limit | Value |
| --- | --- |
| Connections, for each TCP service | 32 logging in, four of them per IPv4 address or IPv6 /64, and 16 logged in. More are closed at once, though the management server answers a client past the 16 with status 503 first |
| Login | 10 seconds. A wrong password or secret is answered after one second. RCON closes the connection after five refusals |
| RCON packet | 1,460 bytes with its length, finished within 10 seconds. Replies are cut at 1 MiB and sent 4,096 UTF-16 units at a time |
| RCON idle time | 10 minutes |
| Query replies | 200 per second for each kind after a burst of 200, across all addresses |
| Query token | Valid for 30 to 60 seconds and only for the address it was sent to |
| Management handshake | 8 KiB |
| Management message | 64 KiB across its fragments, finished within 10 seconds, with up to 64 requests in a batch |
| Management profile lookups | 64 per message and 20 seconds for all of them |
| Management keepalive | A ping after 30 quiet seconds, then 30 seconds to answer |
| Management notices | A client 1,024 behind is disconnected |
| Blocked write | 10 seconds |

Passwords and secrets are compared in constant time and never logged. Query
answers a stranger with a challenge of 24 bytes at most. Only an address that
repeats its token gets a status, so a spoofed source draws no more than the
challenge. Tokens are computed from the address and the time and nothing is
stored for each address.

Differences from vanilla:

- RCON accepts packets that arrive split or several at a time. Vanilla drops
  the connection.
- Vanilla's Query tokens last longer, and its replies use the session of the
  challenge even if the status request names another.
- The management server refuses numbers it can't use, such as a view distance
  of 100 or a player limit below zero. Vanilla stores them.
- It refuses dates that fall outside the years 0000 to 9999 in UTC, such as
  `9999-12-31T23:59:59-01:00`. A ban file can hold one, and that ban never ends.
- It checks every `Origin` header and reads several `Sec-WebSocket-Protocol`
  headers as one list. Vanilla reads the first of each.
- It only answers at `/`, and closes with code 1001 when the server stops.
- Glowberry has no whole-world upgrade step, so it sends no world upgrade notices.
- `rpc.discover` leaves out the descriptions.

## Fuzzing

The `fuzz/` manifest is a separate workspace. With nightly Rust,
`cargo-fuzz` and the generated game data in place, run one target for three
minutes from the repository root:

```sh
cargo +nightly fuzz run frame -- -max_total_time=180
cargo +nightly fuzz run decompression -- -max_total_time=180
cargo +nightly fuzz run serverbound -- -max_total_time=180
cargo +nightly fuzz run network_nbt -- -max_total_time=180
```

The serverbound target calls each phase's decoder. Fuzz corpora and crash
artifacts stay out of Git. Add a protocol regression test for each
confirmed crash before fixing it.

## Signed chat and filtering

Online startup requests the player certificate keys once. The status and play packets advertise enforcement when those keys are available and `enforce-secure-profile` is true (the default). Without a verified player key, enforcement prevents chat and commands with signed arguments. Other commands still work. Offline mode ignores sessions and relays unsigned messages. If the authority lookup fails, the server warns and runs without enforcement until restart. WebAssembly builds lack the RSA verifier and reject session proofs if authority keys are supplied.

A new certificate starts a fresh sender chain. Changing dimension, respawning or repeating the same key leaves it intact. The recipient's acknowledgement window is independent. It covers 20 positions and at most 4,096 positions including pending deliveries. To save RAM, the server sends full last-seen signatures instead of keeping a 128-entry signature cache per recipient. This saves about 1 KiB per recipient on a 64-bit build but can add 5 KiB of signature data per message per recipient (20 signatures of 256 bytes). Signatures compress poorly. Matching recipient indices and filter masks share one encoded packet. Different indices, masks or outgoing whisper targets require separate bodies.

On a 64-bit build the chat fields total 30 bytes before struct padding, including the packet index, both spam counters, two client settings and two optional pointers. An offline connection allocates no signing heap. A session adds 72 bytes and the encoded key and proof lengths. A vanilla client can accumulate about 64 pending messages alongside the 20 window positions before acknowledging. At steady traffic the inbox typically uses 1,064 bytes (40 bytes plus 128 eight-byte slots), growing to at most 4,096 slots. Recipients share one 272-byte reference-counted signature allocation per message. These figures exclude allocator overhead.

The client renders chat colours and registry decorations. Commands-only visibility suppresses player chat, including whispers. Hidden chat also suppresses system messages except overlays and the warning when trying to chat. Each accepted chat message and each command, including a command refused for a missing or invalid signature, adds 20 ticks to its counter. Each tick removes one. Reaching `chat-spam-threshold-seconds` or `command-spam-threshold-seconds` disconnects the sender. A non-positive threshold disables that check.

An empty `text-filtering-config` disables filtering. Otherwise the setting holds JSON. Version 0 uses `apiServer`, `apiKey` and an optional `endpoints.chat`. Version 1 uses `apiServer`, `apiPath`, `scope`, `applicationId`, `tenantId`, `certificatePath`, `certificatePassword` and `fullyFilteredEvents`. Select it with `text-filtering-version=1`. It requires OpenSSL on the server's search path to unpack a PKCS#12 certificate. Protect the properties file and certificate. Configured services receive the player's UUID, name and submitted text, including sign and book edits. Invalid configurations log a warning and disable filtering. A failed request hides the affected text for filtered recipients.

One worker processes text in order, with bounded queues and no requests on the game thread. The worker currently serialises requests regardless of `maxConcurrentRequests`. Only chat, message arguments, signs and books go to the worker. Acknowledgements, session changes and other commands run immediately unless an earlier packet from the same player is waiting. The game keeps up to 32 pending packets. On overflow or timeout it treats unanswered text as fully filtered and ignores late replies. The timeout covers the whole submission, including queue time and all pages of a book. It defaults to five seconds for version 0 and two seconds for version 1.
