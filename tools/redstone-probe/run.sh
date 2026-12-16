#!/usr/bin/env bash
# Runs the redstone layouts on vanilla. Usage:
#   run.sh <working directory> [layouts file]         writes <work>/vanilla.txt
#   run.sh bench <working directory> <layouts file>   writes <work>/vanilla-bench.txt
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
mode=trace
if [ "$1" = bench ]; then
    mode=bench
    shift
fi
work="$(realpath -m "$1")"
layouts="$(realpath "${2:-$here/layouts.txt}")"
if [ -n "${GLOWBERRY_DATA_DIR:-}" ]; then
    data="$(dirname "$(realpath "$GLOWBERRY_DATA_DIR")")/datagen-work"
else
    data="$repo/data/datagen-work"
fi
jar="$(find "$data/versions" -name 'server-*.jar' 2>/dev/null | head -n 1)"
if [ -z "$jar" ]; then
    echo "no server jar under $data/versions: run cargo xtask datagen first" >&2
    exit 1
fi
classpath="$jar:$(find "$data/libraries" -name '*.jar' | sort | paste -sd :)"
classes="$repo/target/tools/RedstoneProbe"
agent="$classes/agent.jar"
mkdir -p "$classes" "$work"
if [ ! "$agent" -nt "$here/RedstoneProbe.java" ] || [ ! "$agent" -nt "$here/ProbeAgent.java" ]; then
    javac -nowarn -cp "$classpath" -d "$classes" "$here/RedstoneProbe.java" "$here/ProbeAgent.java"
    printf 'Premain-Class: ProbeAgent\n' > "$classes/manifest.txt"
    jar --create --file "$agent" --manifest "$classes/manifest.txt" -C "$classes" ProbeAgent.class \
        $(cd "$classes" && ls | grep '^ProbeAgent\$' | sed "s|^|-C $classes |")
fi
output="$work/vanilla.txt"
if [ "$mode" = bench ]; then
    output="$work/vanilla-bench.txt"
fi
# A world left by an earlier run would still hold its layouts.
rm -rf "$work/worlds"
cd "$work"
if grep -q " restart$" "$layouts"; then
    nice -n 15 java -Xmx2g -javaagent:"$agent" -cp "$classes:$classpath" RedstoneProbe "$mode" "$layouts" "$output"
    mode=resume
fi
exec nice -n 15 java -Xmx2g -javaagent:"$agent" -cp "$classes:$classpath" RedstoneProbe "$mode" "$layouts" "$output"
