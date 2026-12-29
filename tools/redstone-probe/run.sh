#!/usr/bin/env bash
# Runs the redstone layouts on vanilla. Usage:
#   run.sh <working directory> [layouts file]         writes <work>/vanilla.txt
#   run.sh wires <working directory> <layouts file>  adds callbacks and features.txt
#   run.sh bench <working directory> <layouts file>   writes <work>/vanilla-bench.txt
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
mode=trace
if [[ "$1" = bench || "$1" = wires ]]; then
    mode=$1
    shift
fi
work="$(realpath -m "$1")"
layouts="$(realpath "${2:-$here/layouts.txt}")"
if [ -n "${GLOWBERRY_DATA_DIR:-}" ]; then
    data="$(dirname "$(realpath "$GLOWBERRY_DATA_DIR")")/datagen-work"
else
    data="$repo/data/datagen-work"
fi
# A version bump can leave several servers and library versions there.
version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "$(dirname "$data")/generated/version.json")"
bundle="$(dirname "$data")/server-$version.jar"
jar="$data/versions/$version/server-$version.jar"
if [ ! -f "$jar" ]; then
    echo "no $jar: run cargo xtask datagen first" >&2
    exit 1
fi
libraries="$(unzip -p "$bundle" META-INF/libraries.list | awk -F '\t' -v base="$data/libraries/" 'NF { print base $3 }' | paste -sd :)"
classpath="$jar:$libraries"
classes="$repo/target/tools/RedstoneProbe"
if [ "$mode" = wires ]; then
    classes="$work/classes"
fi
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
cd "$work"
probe() {
    nice -n 15 java -Xmx2g -javaagent:"$agent=$mode" -cp "$classes:$classpath" RedstoneProbe "$@"
}

# Each restart needs its own world and pair of JVMs. Keep the traces in
# file order so the replay sees one continuous recording.
if grep -q " restart$" "$layouts"; then
    if [ "$mode" = wires ]; then
        echo "The experimental wire probe needs a continuous layout without restarts" >&2
        exit 1
    fi
    count=$(awk '/^case / { n++ } n { print > ("case-" n ".txt") } END { print n }' "$layouts")
    : > "$output"
    for ((i=1; i<=count; i++)); do
        rm -rf "$work/worlds"
        probe "$mode" "case-$i.txt" case.trace
        if grep -q " restart$" "case-$i.txt"; then
            probe resume "case-$i.txt" case.trace
        fi
        cat case.trace >> "$output"
    done
else
    rm -rf "$work/worlds"
    probe "$mode" "$layouts" "$output"
fi
