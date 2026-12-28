# Azbot

[Azbot](https://github.com/glowberry-mc/glowberry/tree/main/tools/azbot) is
Glowberry's end-to-end test client. It's built on
[Azalea](https://github.com/azalea-rs/azalea), an MIT-licensed Minecraft
client and bot framework written in Rust.

The bot joins a running server as a player. It sends commands, moves around
and checks what the server sends back. That catches problems a server test
can miss, like a block changing on the server while the client still sees
the old one.

## What it tests

The `client-config` mode checks the joining questions and a transfer. Set
`GLOWBERRY_CLIENT_PLUGIN` to the [example plugin](../../crates/glowberry-plugin/examples/client_config.rs)
built for WebAssembly to exercise a pack switch, cookie replies, report
details and a second configuration on the same connection. The
[remote probe](../remote-probe/README.md#extension-packets) has the commands.

Run `tools/azbot/run-end.sh --end <server> <bot>` from the repository root
to check both trips through an End portal. The [End test](src/end.rs)
checks the obsidian platform, End stone, a crystal on its spike and the
closed fountain. In `--end` it visits a ship, checks the brewing stand, item
frame and shulker, and earns the End city advancement. It kills the dragon
with a command, enters the exit it opens
and acknowledges the credits. The second trip skips them. Use `--end-eye` to check a thrown eye on a normal
world as well. The [dragon test](src/dragon.rs) stays for the fight: the bar, a
crystal, the kill and what it leaves, then a gateway both ways after a restart.

In the [hopper test](src/hopper.rs), the bot builds a smelting line. Hoppers
feed raw iron and coal into a furnace. The test fails if an iron ingot never
reaches the barrel below. The bot also checks that a powered hopper stays
locked and that a hopper can pick up dropped items.

The [storage test](src/storage.rs) checks a blocked shulker lid and inspects
the contents on the mined stack and in the replaced box. It deposits diamonds
in an ender chest in the Overworld and reads them in the Nether, then the
runner restarts the server and the bot checks them again.

The [copper test](src/copper.rs) checks wax, scraping, axe wear and a double
copper chest. The bot builds an oxidised golem, keeps it waxed until seven
diamonds reach a plain chest, then removes the wax and mines its statue.

The [sleep test](src/sleep.rs) checks a daytime refusal, sleeping until
dawn, dying and respawning beside the bed. In the Nether the bot uses two
glowstone blocks and checks that an immediate respawn leaves one charge.

Other modes cover walking and chat, crafting, redstone, mob behaviour and
travel through portals. The [test runner](run-e2e.sh) lists every mode.

## Running locally

You need Rust nightly for Azbot and Java 25 for data generation. From the
repository root, generate the server data once, then build both binaries.
The fetch script checks out Azalea in `data/azalea` and applies our patches.

```sh
cargo xtask datagen
cargo build --locked --release -p glowberry-server
tools/azbot/azalea/fetch.sh
(cd tools/azbot && cargo build --locked --release)
```

The runner sets `GLOWBERRY_EULA=true`. Only run it if you agree to the
[Minecraft EULA](https://aka.ms/MinecraftEULA).

```sh
tools/azbot/run-e2e.sh hopper target/release/glowberry tools/azbot/target/release/azbot
```

Replace `hopper` with `walk-seed-42` to try a walk in a normal Overworld.
Each run starts a fresh offline server on `127.0.0.1:25650` and removes
the temporary world afterwards. Set `GLOWBERRY_TEST_PORT` if the port is busy.

## Our patches

We pin [Azalea's 26.4 snapshot 8 revision](https://github.com/azalea-rs/azalea/commit/b596da0f7e2d37ace08cbc6e4001adfe6f5b7f27)
and adapt it to the 26.4 release. The patches cover offline login, packet
formats and how the client reads biomes and recipes. The bot connects
directly, so we also remove SOCKS5 support and its `socks5-impl` dependency.

See the [Azalea setup](azalea/README.md) for the full patch list and how
to update an existing checkout.

### Local worktree cache

On Linux, use `bot=$(tools/build-local.py)` from the repository root
and pass `"$bot"` as the bot path to the runner. The helper prepares the
pinned Azalea checkout and prints the executable path after a successful
build. It requires Python 3 and the normal nightly toolchain.

Only use this cache for trusted local checkouts. The key includes the bot
and patched dependency trees, Cargo configuration, compiler and build
environment. Local source edits use Cargo directly. Concurrent builds of
one key share a lock. Remove `glowberry/azbot` under your user cache
directory when finished with old builds. Use the ordinary Cargo command
above for custom targets or a clean verification build.

### Reusing a release build for review

After data generation, run `server=$(tools/build-local.py --server)` on
Linux and pass `"$server"` to the bot runner. This opt-in cache is for
trusted local worktrees. It checks the exact commit, generated file names
and contents, Cargo configuration, compiler and build environment. Dirty
trees use a normal Cargo build. Use an absolute path when overriding
`GLOWBERRY_DATA_DIR`. Remove the `glowberry/server` directory in your
user cache to discard old server builds.
