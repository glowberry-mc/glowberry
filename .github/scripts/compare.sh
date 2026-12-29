#!/usr/bin/env bash
# The probes use separate workspaces and ephemeral loopback ports.
set -euo pipefail

(
    python3 tools/remote-probe/remote.py "$RUNNER_TEMP/remote"
    GLOWBERRY_REMOTE_TRACE="$RUNNER_TEMP/remote" python3 tools/remote-probe/remote.py target/debug/glowberry
) > "$RUNNER_TEMP/remote.log" 2>&1 &
remote=$!

(
    python3 tools/admin-probe/modes.py "$RUNNER_TEMP/modes"
    GLOWBERRY_MODE_TRACE="$RUNNER_TEMP/modes" python3 tools/admin-probe/modes.py target/debug/glowberry
    python3 tools/admin-probe/gamerules.py "$RUNNER_TEMP/gamerules"
    GLOWBERRY_GAMERULE_TRACE="$RUNNER_TEMP/gamerules" python3 tools/admin-probe/gamerules.py target/debug/glowberry
) &
admin=$!

status=0
wait "$admin" || status=1
echo '::group::Remote administration'
wait "$remote" || status=1
cat "$RUNNER_TEMP/remote.log"
printf '\n::endgroup::\n'
exit "$status"
