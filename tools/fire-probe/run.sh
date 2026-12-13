#!/usr/bin/env bash
set -euo pipefail
if [[ $# != 1 && ( $# != 2 || $2 != storm ) ]]; then
    echo "Usage: $0 <fresh directory> [storm]" >&2
    exit 2
fi
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "$1")"
mkdir -p "$work/agent"
if [[ -e "$work/worlds" || -e "$work/fire.txt" ]]; then
    echo "Choose a fresh directory for the fire probe" >&2
    exit 1
fi
javac -d "$work/agent" "$here/../redstone-probe/ProbeAgent.java"
printf 'Premain-Class: ProbeAgent\n' > "$work/manifest.txt"
jar --create --file "$work/agent.jar" --manifest "$work/manifest.txt" -C "$work/agent" .
export JDK_JAVA_OPTIONS="-javaagent:$work/agent.jar=fire"
if [[ ${2:-} == storm ]]; then
    exec "$here/../run-java.sh" "$here/FireProbe.java" "$work" storm
fi
for mode in plots reload; do
    "$here/../run-java.sh" "$here/FireProbe.java" "$work" "$mode"
done
