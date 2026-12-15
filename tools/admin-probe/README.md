# Dedicated server administration

Run `tools/admin-probe/run.sh "$ref" "$bot"` with a fresh absolute directory outside the checkout and an Azalea bot built from this revision. This accepts the Minecraft EULA for the temporary server. Set `GLOWBERRY_SERVER_JAR` to use another bundled jar. The Java process has a hosts file with only localhost. On Linux you can also isolate the run with `unshare -Urn bash -c 'ip link set lo up && exec "$@"' bash tools/admin-probe/run.sh "$ref" "$bot"`.

The bot uses loopback port 25659, overridable with `GLOWBERRY_TEST_PORT`. It records an expiring login ban, kick, player ban, IP ban and an unlisted operator being disconnected by whitelist enforcement. The watcher normally expects a promotion and demotion, so the probe checks the disconnect packet in its log instead of its exit status. The server records command feedback in `disconnects.log`. The packet trace in `kick.log` includes the console announcement, emote and whisper before the kick.

Run `GLOWBERRY_ADMIN_PROBE="$ref" cargo test -p glowberry-server -- game::tests::admin expiring_ban dedicated_console` in the same time zone. The tests compare the three disguised chat packets byte for byte, the expiry text, the ordered English responses to [commands.txt](commands.txt) in `console.log` and all four JSON lists. They ignore creation times on new bans. Without a bot, run just the `dedicated_console` comparison.

Vanilla asks Mojang for names even in offline mode and uses the premium UUID when available. Glowberry derives the offline login UUID locally. Asynchronous profile lookups are tested separately from the console transcript. Online tests use a loopback fixture.
