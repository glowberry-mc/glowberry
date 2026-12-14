#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "${1:?provide a fresh work directory}")"
for visit in first restart; do
    "$here/../run-java.sh" "$here/AdvancementProbe.java" "$work" "$visit"
    cp "$work"/worlds/probe/players/advancements/*.json "$work/$visit.json"
done
