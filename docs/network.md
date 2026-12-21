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
| Login | 30 seconds, including the session lookup and login acknowledgement. At most 16 session lookups at a time |
| Configuration | 30 seconds, 64 packets and 8 MiB of decoded bodies. The registry response is sent once |
| Pending connections | 64 total, four per source IP, across handshake, status, login, configuration and player load. The per-IP cap exempts loopback and is disabled when `connection-burst=0` |
| Connection rate per source IP | Eight initially, then one slot refills every two seconds. Set `connection-burst` in `server.properties` or override it with `GLOWBERRY_CONNECTION_BURST`. Zero disables both per-IP limits. Loopback is exempt. The table stores up to 4,096 active addresses |
| Play packet rate | 160 packets per second with a burst allowance of 256, and about 2 MiB per second of packet bodies with an 8 MiB burst allowance |
| Chat, command and completion rate | Chat and commands have independent limits. Each defaults to a threshold of ten seconds. Operators are exempt from both. 20 completion requests per second with a burst of 40 |
| Play queue to the game | Up to 256 waiting or executing packets. Larger packets use more of the 4 MiB accounting budget. The reader waits for space |
| Play queue to the socket | Chunk batches and packets for newly visible entities wait at 1,024 packets or 1 MiB of packet bodies. Above 2,048 packets or 16 MiB, five seconds without writing bytes to the socket exhausts the queue's grace period. The absolute limits are 8,192 packets and 32 MiB. A blocked play write times out after 15 seconds without progress |
| Play keepalive | The server sends a challenge every 15 seconds and gives the client 15 seconds to reply with its id |
| Creative inventory drops | A burst of 74 dropped stacks, then one per 20 ticks |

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
