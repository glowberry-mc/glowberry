# Dedicated server administration

Run `tools/admin-probe/run.sh "$ref" "$bot"` with a fresh absolute directory outside the checkout and an Azalea bot built from this revision. This accepts the Minecraft EULA for the temporary server. Set `GLOWBERRY_SERVER_JAR` to use another bundled jar. The Java process has a hosts file with only localhost. On Linux you can also isolate the run with `unshare -Urn bash -c 'ip link set lo up && exec "$@"' bash tools/admin-probe/run.sh "$ref" "$bot"`.

The optional bot run uses loopback port 25659, overridable with `GLOWBERRY_TEST_PORT`. It records kick, player ban, IP ban and whitelist disconnects in separate logs. The watcher normally expects a promotion and demotion, so this probe inspects the disconnect packet in its log instead of its exit status. The server records command feedback in `disconnects.log`.

The console run pipes [commands.txt](commands.txt) into the dedicated server. Compare the English responses in `console.log` and run `GLOWBERRY_ADMIN_PROBE="$ref" cargo test -p glowberry-server --test content dedicated_console` to compare the four JSON lists, ignoring creation times. Vanilla can fail to fetch a profile by name without a reachable service even in offline mode. Glowberry deliberately resolves offline names locally. Online tests use a loopback fixture.
