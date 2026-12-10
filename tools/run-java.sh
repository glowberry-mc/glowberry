#!/usr/bin/env bash
# Compiles one of the Java tools here against Mojang's server classes and runs
# it. Usage: run-java.sh <Tool.java> <working directory> [arguments...]
#
# The classes come from `cargo xtask datagen`'s download under data/, or from
# next to SLABMC_DATA_DIR when that is set. Mojang's logging writes logs/
# into the working directory, so keep that out of the repository.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
source="$(realpath "$1")"
work="$(realpath -m "$2")"
shift 2
if [ -n "${SLABMC_DATA_DIR:-}" ]; then
    data="$(dirname "$(realpath "$SLABMC_DATA_DIR")")/datagen-work"
else
    data="$repo/data/datagen-work"
fi
# A version bump can leave several servers and library versions in this directory.
version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "${SLABMC_DATA_DIR:-$repo/data/generated}/version.json")"
bundle="$(dirname "$data")/server-$version.jar"
classpath="$(python3 - "$bundle" "$data" <<'PYTHON'
from pathlib import Path
from sys import argv
from zipfile import ZipFile

with ZipFile(argv[1]) as bundle:
    jars = []
    for folder in ("versions", "libraries"):
        entries = bundle.read(f"META-INF/{folder}.list").decode().splitlines()
        jars.extend(Path(argv[2], folder, entry.split("\t")[2]) for entry in entries if entry)
    print(":".join(map(str, jars)))
PYTHON
)"
main="$(basename "$source" .java)"
classes="$repo/target/tools/$version/$main"
mkdir -p "$classes" "$work"
if [ ! "$classes/$main.class" -nt "$source" ]; then
    javac -nowarn -cp "$classpath" -d "$classes" "$source"
fi
cd "$work"
exec nice -n 15 java -Xmx2g -cp "$classes:$classpath" "$main" "$@"
