#!/usr/bin/env bash
# Compiles one of the Java tools here against Mojang's server classes and runs
# it. Usage: run-java.sh <Tool.java> <working directory> [arguments...]
#
# The classes come from `cargo xtask datagen`'s download under data/, or from
# next to GLOWBERRY_DATA_DIR when that is set. GLOWBERRY_SERVER_JAR can select a
# bundled server jar directly. Mojang's logging writes logs/
# into the working directory, so keep that out of the repository.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
source="$(realpath "$1")"
work="$(realpath -m "$2")"
shift 2
if [ -n "${GLOWBERRY_DATA_DIR:-}" ]; then
    data="$(dirname "$(realpath "$GLOWBERRY_DATA_DIR")")/datagen-work"
else
    data="$repo/data/datagen-work"
fi
# A version bump can leave several servers and library versions in this directory.
if [ -n "${GLOWBERRY_SERVER_JAR:-}" ]; then
    bundle="$(realpath "$GLOWBERRY_SERVER_JAR")"
    data="$work/bundle"
    version="$(unzip -p "$bundle" version.json | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')"
else
    version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "${GLOWBERRY_DATA_DIR:-$repo/data/generated}/version.json")"
    bundle="$(dirname "$data")/server-$version.jar"
fi
classpath="$(python3 - "$bundle" "$data" <<'PYTHON'
from os import environ
from pathlib import Path
from sys import argv
from zipfile import ZipFile

with ZipFile(argv[1]) as bundle:
    jars = []
    for folder in ("versions", "libraries"):
        entries = bundle.read(f"META-INF/{folder}.list").decode().splitlines()
        for entry in entries:
            if not entry:
                continue
            _, _, path = entry.split("\t")
            name = f"{folder}/{path}"
            if environ.get("GLOWBERRY_SERVER_JAR"):
                bundle.extract(f"META-INF/{name}", argv[2])
                jars.append(Path(argv[2], "META-INF", name))
            else:
                jars.append(Path(argv[2], name))
    print(":".join(map(str, jars)))
PYTHON
)"
main="$(basename "$source" .java)"
classes="$repo/target/tools/$version/$main"
mkdir -p "$classes" "$work"
sources="$(dirname "$source")"
shared="$repo/tools/probe-common"
if [ ! -e "$classes/$main.class" ] || [ -n "$(find "$sources" "$shared" -maxdepth 1 -name '*.java' -newer "$classes/$main.class")" ]; then
    javac -nowarn -cp "$classpath" -sourcepath "$sources:$shared" -d "$classes" "$source"
fi
cd "$work"
exec nice -n 15 java -Xmx2g -cp "$classes:$classpath" "$main" "$@"
