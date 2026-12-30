# Versions and releases

Develop on `main` for the newest Minecraft release. Cherry-pick applicable
changes to `mc/<version>` branches. Cut those from main or a final marker
and adapt down. Each needs its own `MC_VERSION`, guide version, generated
data and probe recordings. Probes before 26.1 need Mojang's mappings.

## Updating Minecraft

Mark the last old commit `mc-<version>-final`. Keep the historic `v26.3`
marker. Neither form publishes packages. Bump `MC_VERSION`, regenerate
data and check build scripts, tests, probes and [worlddiff](../worlddiff.md).
Recheck [the comparison](../comparison.md#other-servers) against the
projects' READMEs and date it. The licence restrictions still apply.

## Publishing a build

Use `v<minecraft version>.<build>`, starting at 1 for each Minecraft
version. For example, `v26.4.1` publishes the first build for 26.4. The
workflow checks the version against the tagged checkout. Pin the source
revision and scan both packaged executables for embedded generator output.
Keep the portable release on Ubuntu 24.04 for older CPUs and glibc.

Fork workflows can restore main's caches. Keep jars, generated files and
baked images out of them. The bot cache depends on its sources. The server
cache uses the workflow run ID so retries find the same binary. A mod build
must merge into a staging copy and leave cached stock inputs intact.

The [CI workflow](../../.github/workflows/ci.yml) runs the bot shards on
code pull requests. An experiment skips the bots and must stay unmergeable.
[Nightly replays](../../.github/workflows/nightly-replays.yml) records and
replays `tools/replays.sh` on `main` each night without caching or uploading
recordings, jars, build outputs or generated data.
The repository runner setting affects cost because the default runner bills
whole minutes per job. Keep small checks in existing jobs where possible.
