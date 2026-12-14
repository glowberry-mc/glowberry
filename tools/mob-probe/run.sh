#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "$1")"
shift
if [[ ${1:-} == aquatic ]]; then
    "$here/../run-java.sh" "$here/MobProbe.java" "$work" aquatic
    "$here/../run-java.sh" "$here/MobProbe.java" "$work" aquatic-reload
    cat "$work/reload.txt" >> "$work/mobs.txt"
    exit
fi
exec "$here/../run-java.sh" "$here/MobProbe.java" "$work" "$@"
