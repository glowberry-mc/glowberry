#!/usr/bin/env bash
# Compiles one of the Java tools here against Mojang's server classes and runs
# it. Usage: run-java.sh <Tool.java> <working directory> [arguments...]
#
# The classes come from `cargo xtask datagen`'s download under data/, or from
# next to PATINAMC_DATA_DIR when that is set. Mojang's logging writes logs/
# into the working directory, so keep that out of the repository.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
source="$(realpath "$1")"
work="$(realpath -m "$2")"
shift 2
if [ -n "${PATINAMC_DATA_DIR:-}" ]; then
    data="$(dirname "$(realpath "$PATINAMC_DATA_DIR")")/datagen-work"
else
    data="$repo/data/datagen-work"
fi
jar="$(find "$data/versions" -name 'server-*.jar' 2>/dev/null | head -n 1)"
if [ -z "$jar" ]; then
    echo "no server jar under $data/versions: run cargo xtask datagen first" >&2
    exit 1
fi
classpath="$jar:$(find "$data/libraries" -name '*.jar' | sort | paste -sd :)"
main="$(basename "$source" .java)"
classes="$repo/target/tools/$main"
mkdir -p "$classes" "$work"
if [ ! "$classes/$main.class" -nt "$source" ]; then
    javac -nowarn -cp "$classpath" -d "$classes" "$source"
fi
cd "$work"
exec nice -n 15 java -Xmx2g -cp "$classes:$classpath" "$main" "$@"
