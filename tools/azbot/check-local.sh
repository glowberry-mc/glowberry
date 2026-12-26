#!/usr/bin/env bash
# Keep one foreground job for the whole check, including server shutdown.
set -euo pipefail
cd "$(dirname "$0")/../.."
if (( !$# )); then
    echo "Usage: $0 <mode> [more modes ...]" >&2
    exit 2
fi

log=$(mktemp "${TMPDIR:-/tmp}/glowberry-check.XXXXXXXX")
echo "Check log: $log" >&2
finish() {
    local rc=$?
    if (( rc == 0 )); then
        rm -f -- "$log"
        echo "All bot checks passed."
    else
        tail -n 40 "$log" >&2
        echo "Check failed ($rc). Full log: $log" >&2
    fi
}
trap finish EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

echo 'Preparing Azalea and building the server and bot...'
{
    tools/azbot/azalea/fetch.sh
    cargo build --locked --release -p glowberry-server --target-dir target
    (cd tools/azbot && cargo build --locked --release --target-dir target)
} >>"$log" 2>&1
for mode in "$@"; do
    echo "Checking $mode..."
    tools/azbot/run-e2e.sh "$mode" target/release/glowberry tools/azbot/target/release/azbot >>"$log" 2>&1
done
