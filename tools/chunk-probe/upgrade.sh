#!/usr/bin/env bash
# Usage: upgrade.sh <output directory> [older server jar]
#
# Creates a small vanilla world on an older version (default: data/server-26.3.jar),
# upgrades it with vanilla 26.4's --forceUpgrade into <out>/upgraded, then opens
# a copy normally in vanilla 26.4 to load and resave the chunks into <out>/resaved.
# Keep the output directory outside the repository.
set -euo pipefail

if [ $# -lt 1 ] || [ $# -gt 2 ]; then
    echo "usage: $0 <output directory> [older server jar]" >&2
    exit 1
fi

repo="$(cd "$(dirname "$0")/../.." && pwd)"
out="$(realpath -m "$1")"
if [ -e "$out/upgraded" ] || [ -e "$out/resaved" ]; then
    echo "$out/upgraded or $out/resaved exists; use a fresh directory" >&2
    exit 1
fi

old_jar="${2:-$repo/data/server-26.3.jar}"
if [ -n "${GLOWBERRY_SERVER_JAR:-}" ]; then
    new_jar="$(realpath "$GLOWBERRY_SERVER_JAR")"
else
    version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "${GLOWBERRY_DATA_DIR:-$repo/data/generated}/version.json")"
    new_jar="$repo/data/server-$version.jar"
fi

for jar in "$old_jar" "$new_jar"; do
    if [ ! -f "$jar" ]; then
        echo "missing server jar: $jar" >&2
        exit 1
    fi
done
old_jar="$(realpath "$old_jar")"
new_jar="$(realpath "$new_jar")"

mkdir -p "$out/work-old" "$out/work-upgrade" "$out/work-resave"

write_config() {
    local dir="$1"
    printf 'eula=true\n' > "$dir/eula.txt"
    cat > "$dir/server.properties" <<'PROPERTIES'
level-seed=42
generate-structures=true
online-mode=false
view-distance=3
simulation-distance=3
server-port=0
spawn-monsters=false
PROPERTIES
}

run_server() {
    local dir="$1"
    local jar="$2"
    local commands="$3"
    shift 3
    (
        cd "$dir"
        python3 - "$jar" "$commands" "$@" <<'PYTHON'
import subprocess, sys

jar = sys.argv[1]
commands = sys.argv[2]
extra = sys.argv[3:]
proc = subprocess.Popen(
    ["nice", "-n", "15", "java", "-Xmx2g", "-jar", jar, "--nogui", *extra],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=subprocess.STDOUT,
    text=True,
)
sent = False
for line in proc.stdout:
    if not sent and "Done (" in line:
        sent = True
        proc.stdin.write(commands)
        proc.stdin.flush()
rc = proc.wait()
if rc != 0:
    sys.exit(rc)
PYTHON
    )
}

# 1. Generate a small overworld, Nether and End world on the older server.
#    Forceload -48..48 (chunks -3..3) so the inner -2..2 area has finished neighbours.
write_config "$out/work-old"
old_cmds="$(cat <<'CMDS'
tick freeze
forceload add -48 -48 48 48
setblock 2 100 2 minecraft:chest[facing=north]{Items:[{Slot:0b,id:"minecraft:diamond",count:5}]}
setblock 3 100 2 minecraft:furnace[facing=south,lit=false]
setblock 4 100 2 minecraft:oak_sign[rotation=4]
setblock 5 100 2 minecraft:torch
summon minecraft:pig 2.5 101 2.5 {NoAI:1b}
execute in minecraft:the_nether run forceload add -48 -48 48 48
execute in minecraft:the_end run forceload add -48 -48 48 48
forceload remove all
execute in minecraft:the_nether run forceload remove all
execute in minecraft:the_end run forceload remove all
save-all
stop
CMDS
)"$'\n'
run_server "$out/work-old" "$old_jar" "$old_cmds"

# 2. Upgrade the whole world with 26.4 --forceUpgrade and snapshot before any chunks load.
write_config "$out/work-upgrade"
cp -a "$out/work-old/world" "$out/work-upgrade/world"
run_server "$out/work-upgrade" "$new_jar" $'stop\n' --forceUpgrade
cp -a "$out/work-upgrade/world" "$out/upgraded"

# 3. Open the upgraded world normally in 26.4, load the inner chunks and resave them.
write_config "$out/work-resave"
cp -a "$out/upgraded" "$out/work-resave/world"
resave_cmds="$(cat <<'CMDS'
tick freeze
forceload add -32 -32 32 32
execute in minecraft:the_nether run forceload add -32 -32 32 32
execute in minecraft:the_end run forceload add -32 -32 32 32
forceload remove all
execute in minecraft:the_nether run forceload remove all
execute in minecraft:the_end run forceload remove all
save-all
stop
CMDS
)"$'\n'
run_server "$out/work-resave" "$new_jar" "$resave_cmds"
cp -a "$out/work-resave/world" "$out/resaved"

rm -rf "$out/work-old" "$out/work-upgrade" "$out/work-resave"
echo "Recorded upgraded and resaved snapshots in $out"
