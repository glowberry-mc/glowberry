# Contributing

## Issues

Issues are very welcome. Bugs, crashes, missing features and anything that
behaves differently from vanilla all help. For a parity bug, say what vanilla
does and what Glowberry does instead; a seed, coordinates or a probe dump makes
it much quicker to fix. Pick a template when you open one.

## Pull requests

Help is welcome. Glowberry is kept deliberately narrow, so please check first:
open an issue or start a
[Discussion](https://github.com/glowberry-mc/glowberry/discussions) and wait for
a yes before you start, so you don't spend time on something that won't fit.
Small fixes to docs, typos and clear bugs are the easiest to accept. Keep each
pull request to one change.

If you have a fork with something useful in it, come and say hello.

Pull requests to lighting, world generation, fluids, features, structures,
spawning or redstone can't be accepted at all. Those parts are written clean
room against black-box probes, and we have no way to confirm an outside change
was written without reading the decompiled server.

Say how you checked the change and what you saw. "Tests pass" on its own isn't
enough.

Tests on pull requests from forks wait for approval before they run. Each
pull request also gets a size label and a `vouch` label. `vouch:unvouched` only
means we haven't worked together yet, and it doesn't count against your change.

## If you do send one

Glowberry is MIT licensed. Keep copyright notices for any permissively licensed
code you adapt. Do not consult or copy GPL or AGPL server sources. Do not copy
or translate Mojang's code, or commit its jars, assets or generated data.
[AGENTS.md](AGENTS.md#licence-rules) explains the licence rules. Find the
relevant probes in the [area guide](AGENTS.md#internal-docs-by-area). Use
British English in comments and user-facing text.

Install Java 25 and the Rust toolchain in `rust-toolchain.toml`, then run the
workspace checks from the repository root.

```sh
cargo xtask datagen
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Development and test builds keep file and line numbers for backtraces. For
local variables and type information in a debugger, use
`CARGO_PROFILE_DEV_DEBUG=full cargo build` or
`CARGO_PROFILE_TEST_DEBUG=full cargo test`.

## Iterating on server tests

Run related library tests together from the same worktree. For example,

```sh
tools/test-server.sh scoreboard redstone
```

Each argument is a substring. A test matching either runs once. The command
fails if the selection runs no tests. Keep the same Cargo target directory
and flags between edits so Cargo can reuse the build. Run the full workspace
checks above before submitting.

## Offline checks

To run the offline bot, install nightly Rust and build both binaries. Accept
the [Minecraft EULA](https://aka.ms/MinecraftEULA) before running the test.

```sh
tools/azbot/azalea/fetch.sh
cargo build --locked --release -p glowberry-server
(cd tools/azbot && cargo build --locked --release)
tools/azbot/run-e2e.sh walk-flat target/release/glowberry tools/azbot/target/release/azbot
```

## Running several bot checks locally

After generating the data and accepting the Minecraft EULA as described
above, run the build and the selected modes as one foreground job.

```sh
tools/azbot/check-local.sh walk-flat hopper
```

The command builds both binaries once, then starts a fresh offline world
for each mode. It stops on the first failure and prints the log path.
Use the process exit status or your task runner’s completion notification
to pick up the result. There is no need to poll the log.
