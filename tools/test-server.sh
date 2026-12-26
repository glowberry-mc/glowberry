#!/usr/bin/env bash
# Pass all filters to one libtest process so the server only builds once.
set -euo pipefail
cd "$(dirname "$0")/.."
if (( !$# )); then
    echo "Usage: $0 <test substring> [more substrings ...]" >&2
    exit 2
fi
for filter in "$@"; do
    if [[ -z $filter || $filter == -* ]]; then
        echo "Expected a non-empty test substring: $filter" >&2
        exit 2
    fi
done

cargo test --locked -p glowberry-server --lib -- "$@" | awk '
    { print; fflush() }
    /^test result: ok\. [1-9][0-9]* passed;/ { passed = 1 }
    /^test result: ok\. 0 passed;/ { empty = 1 }
    END {
        if (empty && !passed) {
            print "No server tests ran. Check the filters." > "/dev/stderr"
            exit 1
        }
    }
'
