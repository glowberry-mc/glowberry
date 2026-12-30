# Running Glowberry

Run the `glowberry` binary from the directory where you want the server files. On Linux it needs glibc 2.36 or newer.

Accept the [Minecraft EULA](https://aka.ms/MinecraftEULA) by setting `eula=true` in `eula.txt` in the working directory or starting with `GLOWBERRY_EULA=true`.

After checking the EULA, Glowberry downloads and verifies Mojang's Minecraft 26.4 server jar in `cache/26.4/server.jar` when it needs to bake content images. It checks the EULA and the images on every start.

- `GLOWBERRY_SERVER_JAR`: path to a local copy of the pinned server jar
- `GLOWBERRY_CACHE`: directory for the jar, baked content images and generated mod build inputs
- `glowberry bake [--jar <path>]`: prepares the content images and exits without opening a world

Running the stock server needs no Java installation. Building from source or generating vanilla inputs for compiled mods requires JDK 25.

## Building from source

Install Rust using the pinned toolchain and Java 25, then run:

```sh
cargo xtask datagen
cargo build --release -p glowberry-server
```

This builds `target/release/glowberry`. In a checkout, `cargo run --release -p glowberry-server` uses `data/generated` by default. When running the binary directly, set `GLOWBERRY_DATA_DIR="$PWD/data/generated"` to use that directory.

The default x86_64 build works on baseline CPUs. No CPU override is needed for datagen or the server.

## Linux packages

Find the Linux archives on [GitHub Releases](https://github.com/glowberry-mc/glowberry/releases). Tags use `v<minecraft version>.<build>`, so `v26.4.1` and `v26.4.2` are the first two Glowberry builds for Minecraft 26.4. Choose the highest build number for your version. Tags such as `mc-26.4-final` and the older `v26.3` mark the last commit for a Minecraft version and do not publish packages.

Manual builds provide temporary workflow artefacts. Pull requests that change packaging test both archives without uploading them. Extract the tar archive to keep both executables together with their permissions intact.

* Choose **glowberry-linux-x86-64** by default. The workflow runs the packaged server and plugin compiler on an emulated Core 2 Duo.
* Choose **glowberry-linux-x86-64-v3** only on machines that support the complete x86-64-v3 level. This includes the v2 features, AVX, AVX2, BMI1, BMI2, F16C, FMA, LZCNT, MOVBE and OS support for saving AVX registers. On glibc systems, check that the dynamic loader lists `x86-64-v3` as supported when you run `/lib64/ld-linux-x86-64.so.2 --help`.

Both packages include `glowberry`, `glowberry-plugc`, `LICENSE` and `THIRD-PARTY-NOTICES.txt`. The CPU selection applies to both tools and their target dependencies for that release build only.

## Why the data step

Glowberry's own code is MIT. `cargo xtask datagen` runs Mojang's data generator on your machine and extracts the structure templates Glowberry uses. The build uses that local data for its static tables, and Glowberry also bakes content such as registry payloads, recipe displays and world generation definitions into a local cache.

## Server settings

On first start, Glowberry writes `server.properties` in its working directory with the defaults for the settings it supports. It adds missing settings on later starts, keeps unknown entries and logs each unknown key once per start.

| Property | Default | Environment override |
| --- | --- | --- |
| `server-ip`, `server-port` | Blank IP (all IPv4 interfaces), `25565` | `GLOWBERRY_BIND` takes an IP and port |
| `motd`, `status-contact-details` | `A Minecraft Server`, no contact text | `GLOWBERRY_MOTD`, `GLOWBERRY_CONTACT` |
| `enable-status`, `enable-legacy-status`, `hide-online-players` | `true`, `true`, `false`. See [server lists](#server-lists) | |
| `view-distance`, `simulation-distance` | `10` each, both accept 2 to 32 chunks | `GLOWBERRY_VIEW_DISTANCE` |
| `entity-broadcast-range-percentage` | `100`, clamped to 10 through 1000. How far away players see entities, as a percentage of the usual and never beyond the view distance. A vehicle is seen from as far as anyone riding it. Players always see each other | |
| `allow-flight` | `false` | `GLOWBERRY_ALLOW_FLIGHT` |
| `player-idle-timeout` | `0` minutes. See [idle players and empty servers](#idle-players-and-empty-servers) | |
| `pause-when-empty-seconds` | `60` | |
| `max-tick-time` | `60000` milliseconds. See [the watchdog](#the-watchdog) | |
| `max-chained-neighbor-updates` | `1000000`. The rest of a longer chain of block updates is skipped and logged. A negative value has no limit | |
| `allowed-connection-ids` | Blank. Comma-separated, case-sensitive IDs for status, login and transfer. A client supplies its own ID in the hostname, for example `play.example.org?_id=demo`. Anyone can copy an ID. Keep authentication enabled. | |
| `key-rotation-period-seconds` | `60`. How long online logins share the server's public key. Zero or less generates a new key for every login. | |
| `prevent-proxy-connections` | `false`. In online mode, tells Mojang's session server the address each player joins from | |
| `log-ips` | `true`. `false` keeps player addresses out of the log | |
| `rate-limit` | `0` packets a second for each player, for no limit beyond [Glowberry's own](network.md) | |
| `online-mode`, `white-list` | `true` each | `GLOWBERRY_ONLINE_MODE`, `GLOWBERRY_WHITELIST` |
| `level-name` | `world` | `GLOWBERRY_WORLD` |
| `level-type`, `level-seed`, `generate-structures` | `minecraft:normal`, random seed, `true` | `GLOWBERRY_LEVEL_TYPE`, `GLOWBERRY_SEED`, `GLOWBERRY_GENERATE_STRUCTURES` |
| `generator-settings` | `{}` | `GLOWBERRY_GENERATOR_SETTINGS` |
| `initial-enabled-packs`, `initial-disabled-packs` | `vanilla`, blank. Only for a new world. See [data packs](#data-packs) | |
| `region-file-compression`, `sync-chunk-writes` | `deflate`, `true`. See [worlds and saves](#worlds-and-saves) | |
| `gamemode` | `survival` | `GLOWBERRY_GAMEMODE` |
| `force-gamemode` | `false` | `GLOWBERRY_FORCE_GAMEMODE` |
| `hardcore` | `false` | `GLOWBERRY_HARDCORE` |
| `difficulty` | `easy` | |
| `op-permission-level` | `4` (0 to 4) | `GLOWBERRY_OP_PERMISSION_LEVEL` |
| `function-permission-level` | `2` (0 to 4) | `GLOWBERRY_FUNCTION_PERMISSION_LEVEL` |
| `enforce-whitelist` | `false` | `GLOWBERRY_ENFORCE_WHITELIST` |
| `broadcast-console-to-ops` | `true` | `GLOWBERRY_BROADCAST_CONSOLE_TO_OPS` |
| `max-players` | `20` | |
| `max-world-size` | `29999984` blocks from zero on each horizontal axis, clamped to 1 through 29999984. Each dimension has its own `/worldborder` inside this limit | |
| `spawn-protection` | `16` blocks around Overworld spawn with operators present. `0` disables it | |
| `network-compression-threshold` | `256` bytes. A negative value disables compression | |
| `enable-rcon`, `rcon.port`, `rcon.password`, `broadcast-rcon-to-ops` | `false`, `25575`, blank, `true`. See [remote administration](#remote-administration) | |
| `enable-query`, `query.port` | `false`, `25565` | |
| `management-server-enabled`, `-host`, `-port`, `-secret`, `-allowed-origins` | `false`, `localhost`, `0` (any free port, logged at startup), made on first use, blank | |
| `management-server-tls-enabled`, `-tls-keystore`, `-tls-keystore-password` | `true`, blank, blank | `MINECRAFT_MANAGEMENT_TLS_KEYSTORE_PASSWORD` for the password |
| `resource-pack`, `-id`, `-sha1`, `-prompt`, `require-resource-pack` | Blank and `false`. See [joining](#what-players-see-when-they-join) | |
| `bug-report-link` | Blank | |
| `enable-code-of-conduct` | `false` | |
| `accepts-transfers` | `false` | |
| `status-heartbeat-interval` | `0` seconds between status notices to management clients. `0` turns them off | |
| `connection-burst` | `8` connections per address before throttling. `0` disables the per-address throttle and pending connection cap | `GLOWBERRY_CONNECTION_BURST` |

Setting `allow-flight=true` disables the floating kick. Only creative and spectator players have the flight ability.

Glowberry corrects a single player move of more than 128 blocks along any axis, even with `player_movement_check` or `elytra_movement_check` off. This is deliberately stricter than vanilla. It bounds the collision scan without letting a long move skip a wall. Spectators and teleports are exempt.

Text in the server log, console replies and command errors stops at 128 KiB. In name selectors such as `@e[name=...]`, a name built from more than about 1,200 separately styled pieces doesn't count as a match. Vanilla allows more in both cases.

Online mode checks players with Mojang's session server. Set `online-mode=false` for offline UUIDs and no account checks. With the whitelist enabled, add allowed players to `whitelist.json` or set `white-list=false` to allow players without an entry. Operators can join either way. Changes from `/whitelist on` or `off` are saved to the file. If a write fails, the server logs a warning and uses the settings for the current session. Environment overrides apply on each start and are kept out of the file.

The seed can be a number or text, which is hashed. An existing world keeps the seed and generator it was made with, whatever the file says. Players normally keep their saved game mode. Use `/gamemode` to change an individual player or `/defaultgamemode` to change the default until the next start. With `force-gamemode=true`, the default also applies to returning players and changing it updates everyone online.

A setting with a value the server can't use stops the start and says which one it was. Spaces around a value don't count. Vanilla mostly uses the default, or `false`, and carries on.

### Server lists

- `enable-status=false` closes the connection of anyone who asks for the server's status, so it looks offline in server lists. Players can still join. Query is separate and still answers.
- `enable-legacy-status=false` ignores the pings of clients older than Minecraft 1.7.
- `hide-online-players=true` leaves out the names. The number of players still shows. Query still lists the names.
- `status-contact-details` adds a contact to the status.
- A `server-icon.png` beside `server.properties`, or `icon.png` in the world folder, shows in the list. It has to be a PNG of 64 by 64 pixels and at most 18414 bytes. Otherwise the log says why it was left out. It is read at startup.

A status names up to twelve players, picked at random. Someone who has turned off "Allow Server Listings" counts as "Anonymous Player".

### Idle players and empty servers

With `player-idle-timeout` above zero, a player who does nothing for that many minutes is disconnected, whatever their game mode or operator level. Moving (or steering a mount or boat), chatting, commands and using or clicking things all count. Looking around and being moved don't. `/setidletimeout <minutes>` changes it at once and in the file, at level 3.

After `pause-when-empty-seconds` with nobody online, the server saves the world and stands still until somebody joins. Forced chunks, scheduled functions, mobs and clocks wait too. Server lists, the console, RCON and the management server still get answers, and a paused server uses next to no processor time. What a command changes meanwhile is saved within five minutes, or at once with `save-all`. `0` keeps the world running.

### The watchdog

A tick that takes longer than `max-tick-time` milliseconds ends the server with exit code 1, so that whatever runs it can start it again. It writes a report to `crash-reports/` first. The world is left as a kill would leave it, with everything up to the last save. Starting up, `save-all flush` and time the whole process spent stopped don't count. `0` or less turns the watchdog off.

### World types

The Nether and [the End](features.md#the-end) open when needed. Older Glowberry builds could save empty chunks in the End, and those stay empty. New chunks generate normally. Players who logged out there return to their saved positions. They may need to bridge from the arrival platform to solid ground. If the centre is empty, the exit fountain can appear at y 1. An exit that was already open counts as a defeated dragon.

To start the End afresh, first bring everyone back to the overworld, including anyone who last logged out in the End. Stop the server and back up the whole world. Check the backup, then move the entire `dimensions/minecraft/the_end` directory out of the world folder. This sets aside all End builds, entities, dragon fight progress, forced chunks and the End's world border together. Player files keep spawn points and ender pearls saved in the End. Restart the server. The next visit generates a fresh End.

`level-type` picks the generator of a new world. As in vanilla the `minecraft:` can be left out, and any other name gives a normal world.

| `level-type` | World |
| --- | --- |
| `minecraft:normal` | The usual overworld |
| `minecraft:amplified` | Mountains up to the height limit |
| `minecraft:large_biomes` | Biomes four times as wide |
| `minecraft:single_biome_surface` | Plains everywhere |
| `minecraft:flat` | Superflat, see below |
| `minecraft:flat_all_dimensions` | A flat desert, with a flat Nether and End |
| `minecraft:debug_all_block_states` | Every block state on a grid, with time stopped |

`generator-settings` holds the layers of a `minecraft:flat` world as JSON. Leave it empty for grass, two layers of dirt and bedrock with villages.

```properties
level-type=minecraft:flat
generator-settings={"biome":"minecraft:desert","layers":[{"block":"minecraft:bedrock","height":1},{"block":"minecraft:sandstone","height":60},{"block":"minecraft:sand","height":3}],"features":true,"lakes":false,"structure_overrides":["minecraft:villages","minecraft:desert_pyramids"]}
```

- `layers` run from the bottom of the world up. Anything above the top of the world is cut off.
- `features` adds the biome's trees, plants and ores, and `lakes` adds lava lakes.
- `structure_overrides` names the only structure sets to use. Leave it out for every set the biome allows, or give `[]` for none.

Vanilla's rules for mistakes apply. An unknown block or a height outside 0 to 4064 leaves out that layer, an unknown biome becomes plains, and settings without a list of `layers` give the default world. The server logs a warning for each. It won't start if the setting isn't a JSON object.

Glowberry also limits a new superflat world to 1 MiB of settings, 4,064 layers and 256 structure sets. Beyond that it says which limit was passed and creates nothing. Vanilla has no limits here. Other world types and existing worlds ignore the setting.

Start a new world with `--bonusChest` to place a chest of supplies near the spawn. It stays with the first spawn point, even if you move the spawn before anyone has been there.

`hardcore=true` creates a hardcore world. Existing worlds keep the hardcore flag in `level.dat`. Hardcore worlds stay on Hard. After death, choosing to spectate switches the player to spectator mode and turns off `spectators_generate_chunks`.

These settings use environment variables only:

- `GLOWBERRY_WORLDGEN_THREADS` sets the maximum number of terrain workers per dimension (1 to 64). The default is half the available logical cores, rounded down, with a minimum of two and a maximum of four. A single logical core gets one worker. Workers start on demand, release scratch memory before waiting and exit after ten seconds idle.
- `GLOWBERRY_TAB_STATS=true`: shows tick time, chunk generation and memory under the player list

### Settings Glowberry leaves out

These stay in the file and do nothing:

- `enable-jmx-monitoring` reports to the Java runtime's own monitoring, which Glowberry doesn't have. The log has tick times once a minute, and so do management clients with `status-heartbeat-interval`.
- `use-native-transport` picks between Java's network libraries. Glowberry always uses the system's own.

`/publish` and `/unpublish` open a singleplayer world to the network. Vanilla's dedicated server doesn't have them either.

For framing bounds, rate limits and queue caps, see [Connection limits](network.md).

## Console and operators

Type one command per line on standard input. A leading slash is optional. The console runs at permission level 4 at the lower corner of the overworld spawn block. Console `say`, `me` and `msg` use disguised chat, so players with chat set to Commands Only do not see them. Give commands such as `gamemode creative alice` an explicit player. Use `list` to see players across dimensions and `stop` to save and shut down. Closing standard input leaves the server running.

Use `op alice` to grant the configured level and `deop alice` to revoke it. Existing entries in `ops.json` keep their level. Only entries with `bypassesPlayerLimit` set to true can join a full server. Operators see console feedback when both `broadcast-console-to-ops` and the `send_command_feedback` game rule are on. The `log_admin_commands` game rule controls logging of player admin feedback.

Use `whitelist add alice`, `whitelist list` and `whitelist remove alice`, or edit `whitelist.json` and run `whitelist reload`. With `enforce-whitelist=true` and the whitelist on, enabling or reloading the list, removing a name or revoking operator access disconnects everyone missing from the list, including operators. An unlisted operator can still log back in. Bans in `banned-players.json` and `banned-ips.json` apply to operators too. Use `banlist`, `pardon alice` and `pardon-ip 192.0.2.1` to inspect or remove them.

An entry the server can't use in any of these four files is ignored and logged with its position. It keeps its place in the file for you to correct. The server won't start if it can't read `banned-players.json` or `banned-ips.json` at all, since that would lift every ban. If `ops.json` or `whitelist.json` can't be read, that list starts empty, so an enabled whitelist lets only operators in. The first change keeps the old file beside the new one as `ops.json.unreadable-1` or `whitelist.json.unreadable-1`. A failed `whitelist reload` keeps the list already in use, even if the file has gone. Changes to read-only lists last only in memory.

At level 2 or above, use `fetchprofile name alice`, `fetchprofile id <uuid>` or `fetchprofile entity @p`. Online lookups run in the background. The dedicated server keeps the 1,000 most recently used profiles in `usercache.json` beside `ops.json`. A join or a successful lookup sets the expiry to one calendar month later. Using a cached name does not extend it. A UUID lookup can still find an expired entry until a name lookup removes it.

Protect this file like the admin lists. Online commands trust an unexpired name until a join or lookup replaces it. A name can change hands in the meantime. A new owner replaces the previous mapping and a rename drops the old name. A damaged cache is backed up before replacement.

Offline joins keep the spelling used at login. For an unknown name, vanilla tries Mojang first. Glowberry skips the network and uses vanilla's fallback, deriving the UUID from the lowercased name. For a mixed case name, let the player join before granting permissions so the cache has their case-sensitive login UUID. A UUID alone needs a known profile in offline mode.

Tab completion lists names even when the server can no longer resolve them to the listed UUID. If `deop`, `whitelist remove` or `pardon` cannot remove an entry, stop the server and remove that UUID's object from `ops.json`, `whitelist.json` or `banned-players.json` respectively before restarting. For the whitelist alone you can edit the file and run `whitelist reload` instead.

## What players see when they join

- **Resource pack.** Set `resource-pack` to an address players can download from. Glowberry never fetches it. Restart to change or remove the offer. As in vanilla, `/reload` leaves it alone for connected and new players alike. Set `resource-pack-sha1` to the file's SHA-1 so clients notice a new version, and `resource-pack-id` to a UUID of your own so a new address still replaces the old pack. `resource-pack-prompt` takes a JSON text component. With `require-resource-pack=true`, anyone who declines is disconnected. A player whose download fails still gets in, as in vanilla. The log says which settings it couldn't use.
- **Bug reports.** `bug-report-link` adds an `http` or `https` link to the pause menu and the disconnect screen.
- **Code of conduct.** Set `enable-code-of-conduct=true` and put one text file per language in `codeofconduct/` beside `server.properties`, such as `en_us.txt`. Players see the one for their language, or `en_us.txt`, and have to accept it to join. The server won't start if the folder is missing or a file isn't UTF-8 or is longer than 32,767 characters.
- **Transfers.** `/transfer example.com 25565 @a` sends players to another server. That server has to let them in with `accepts-transfers=true`. They log in there as usual, so its bans and whitelist still apply.

All of these are read at startup except `accepts-transfers`, which the management server can change.

## Remote administration

RCON, Query and the management server are off by default. A disabled service opens no port. RCON and Query listen on the address in `server-ip`. See [their limits](network.md#remote-administration).

**RCON** runs console commands over TCP with full operator access. It has no encryption, so the password and every command cross the network in plain text. Keep `rcon.port` behind a firewall, or bind the server to a private address and connect through a VPN or an SSH tunnel. Use a long random password. With a blank password the port stays closed. Operators see what RCON changes unless `broadcast-rcon-to-ops=false`.

**Query** answers server lists over UDP on `query.port`. Anyone who can reach the port can read the message of the day, the world name, the address in `server-ip` and the names of everyone online.

**The management server** speaks JSON-RPC over WebSocket with vanilla's method names. A client sends the 40 character secret as `Authorization: Bearer <secret>`. Browsers offer the subprotocols `minecraft-v1` and the secret instead, and their page's origin has to be in `management-server-allowed-origins`. The secret gives full control of the server. Glowberry writes one to `server.properties` if it is blank, so keep that file private.

TLS is on by default and needs a PKCS#12 keystore and the `openssl` command. The server will not start if it can't read the keystore. Turn TLS off only when the port stays on this machine or behind a proxy that adds it. To make a self-signed keystore for testing:

```sh
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 365 \
  -subj /CN=localhost -addext subjectAltName=DNS:localhost -keyout key.pem -out cert.pem
openssl pkcs12 -export -inkey key.pem -in cert.pem -out management.p12
```

Settings changed through the API are saved to `server.properties`. Glowberry writes a temporary file beside the target and replaces it in one rename, following any symbolic link. `rpc.discover` lists the methods.

## Worlds and saves

Glowberry stores worlds in vanilla's 26.4 Anvil layout. It opens worlds saved by vanilla 26.4 and vanilla opens Glowberry's. A folder without a `level.dat` becomes a new world, spawning where vanilla would for its seed. Every [world type](#world-types) can be moved either way. Glowberry won't open a world whose generator comes from a data pack, and says which one it is.

`region-file-compression` picks how chunks are written: `deflate`, `lz4` for less work and bigger files, or `none`. Glowberry reads all of them, along with gzip, so it can change at any time. A chunk keeps its old form until it is next saved. Any other name is logged and `deflate` used.

`sync-chunk-writes=true` waits for the disk at each step of a write. With `false` a save is easier on a slow disk. The writes keep their order, so a crash or a kill of the server still loses nothing that was written. A power cut or a crash of the whole machine can lose or damage chunks from the last minute or so, and can lose or double an entity that crossed between two of them. `save-all flush` and stopping the server still wait for the disk either way.

As in vanilla, player files, entities and blocks are written separately. Killing the server after a rider dismounts and logs out can lose the mount. A bee entering a hive can be lost too. A parrot landing on a shoulder, a fish caught in a bucket or an item picked up can be saved twice. Use `stop` and let the server finish saving.

If a player file fails to write, Glowberry keeps the latest copy in memory and tries again at the next save or flush, even after logout. A player who rejoins meanwhile gets that copy. If a dimension's IO thread panics, Glowberry logs the dimension, finishes pending saves on the other threads and exits with code 1.

If Glowberry cannot read game rules, clocks, weather, portals, claims or lodestones, the first save that would replace the file keeps a copy beside it with a numbered suffix such as `.unreadable-1`. If the copy fails, the original stays in place.

Upgrade a world from an older version by starting vanilla 26.4 once with `--forceUpgrade`. Vanilla leaves finished chunks waiting for their biomes to be worked out again, and Glowberry does that as it loads them. A chunk still in an older format appears empty and is never saved over.

Chunks are saved finished, as vanilla saves its own, so chunks generated now will not gain features added later. Vanilla opening the world generates the same terrain wherever Glowberry has not been.

## Compiled mods

Install a trusted Rust mod crate in `mods/` beside the world. Glowberry compiles it with Cargo, caches the resulting server in `mods/.build/` and starts it automatically. Run `glowberry build` to prepare the binary separately, or set `GLOWBERRY_AUTO_BUILD=false` to require that step before startup.

Install Rust and Cargo on the build host. Release binaries contain compiled facts only. The first mod build runs Mojang's data generator and Glowberry's extractor locally with JDK 25 using the verified server jar. Later builds reuse the inputs in `cache/<version>/mod-data/`. You can also supply `GLOWBERRY_DATA_DIR` from a matching checkout.

By default, `glowberry build` produces a baseline x86-64 server even when you start it from the x86-64-v3 package. Starting a cached mod build needs neither Java nor Rust.

To try [Timber](../examples/mods/timber) with a local Glowberry build, run the following from the checkout after datagen:

```sh
mkdir -p run/mods
cp -R examples/mods/timber run/mods/
cd run
GLOWBERRY_SOURCE="$(realpath ..)" GLOWBERRY_EULA=true ../target/release/glowberry
```

Timber fells connected natural logs when you sneak and break one with an axe, and adds a furnace recipe that turns rotten flesh into leather. See [Extensibility](extensibility.md#3-mods) for the manifest, API and supported data files.

## Plugins

Put ABI v1 `.wasm` files in a `plugins/` folder in the server's working directory, and install the matching `glowberry-plugc` binary beside `glowberry`. On startup the server uses the helper to compile new files and stores the results in its private `plugins/.cache/` directory. Keep that directory under the server user's exclusive control. Install plugins as `.wasm` and leave cache creation to the server.

`/rtp` is the example plugin. It sends a level 2 operator to a random spot at y 150, within 10,000 blocks of the origin on each axis, keeping their facing. To build and install it from a checkout:

```sh
cargo build --release --locked --manifest-path tools/glowberry-plugc/Cargo.toml --target-dir target
rustup target add wasm32-unknown-unknown
cargo build --release --locked --target wasm32-unknown-unknown -p glowberry-rtp
mkdir -p plugins
cp target/wasm32-unknown-unknown/release/rtp.wasm plugins/
```

A level 4 operator can run `/glowberry reload rtp` to install or replace it while the server is running. To unload it, remove `rtp.wasm` and run the same command. The `plugins` Cargo feature is enabled by default; build `glowberry-server` with `--no-default-features` for a server without the runtime. See [plugin ABI and limits](extensibility.md#2-plugins).

## Data packs

Glowberry finds directory and ZIP data packs in the world's `datapacks/` folder and in the server's `mods/` folder. It loads their tags, recipes, advancements, functions, loot tables, predicates and item modifiers and reports what it can't use yet. After changing a pack, run `/reload`. The world keeps running while the packs load, and if one is broken the server keeps what it had and says why. `/datapack enable`, `disable`, `list` and `create` work as in vanilla. A pack in `mods/` is always on.

A pack that changes world generation or adds a dimension stops the world from opening, or fails the `/reload`. Changes to vanilla's own block and fluid tags do the same for now. Glowberry would generate vanilla terrain into that world and the seams would stay. Take the pack out of its folder to start without it. Loading registry entries from packs is [planned in stages](extensibility.md#data-packs).

A new world starts with every pack in its `datapacks/` folder on. `initial-disabled-packs` names those to leave off, such as `file/extras.zip`, and `initial-enabled-packs` those to put first, in order. Existing worlds ignore both settings.

To start a new world with rebalanced trades, set `initial-enabled-packs=vanilla,trade_rebalance`. For experimental redstone, set `initial-enabled-packs=vanilla,redstone_experiments`. You can combine both with `minecart_improvements`. The world keeps its experiments across restarts. You can't turn them on or off with `/datapack`. A world with rebalanced trades needs vanilla's `server.jar` at every start and `/reload`, so keep the copy Glowberry downloads.

With experimental redstone, dust settles across a circuit before notifying neighbouring blocks. Rotating the circuit can rotate the update order. Operators can subscribe to `redstone_wire_orientations` to see which way each change travelled. Embedded servers honour the flag in an existing world. New embedded worlds use ordinary redstone.
