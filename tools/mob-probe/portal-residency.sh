#!/usr/bin/env bash
# Run a real dedicated server with no players and only the source chunk forced.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../.." && pwd)"
jar="$(realpath "${GLOWBERRY_SERVER_JAR:-$repo/data/server-26.4.jar}")"
mkdir "${1:?Pass a new working directory}"
cd "$1"
echo 'eula=true' >eula.txt
cat >server.properties <<'PROPERTIES'
server-ip=127.0.0.1
server-port=0
online-mode=false
level-type=minecraft:flat
level-seed=42
generate-structures=false
pause-when-empty-seconds=-1
PROPERTIES
pack=world/datapacks/probe
mkdir -p "$pack"/data/{minecraft/tags/function,probe/function}
echo '{"pack":{"description":"Portal test","min_format":129,"max_format":129}}' >"$pack/pack.mcmeta"
echo '{"values":["probe:tick"]}' >"$pack/data/minecraft/tags/function/tick.json"
cat >"$pack/data/probe/function/tick.mcfunction" <<'FUNCTION'
scoreboard players add clock probe 1
execute in minecraft:the_nether positioned 0 80 0 if loaded ~ ~ ~ run scoreboard players operation loaded probe = clock probe
execute in minecraft:the_nether as @e[type=item,limit=1,distance=0..] unless score first probe matches 0.. run scoreboard players operation first probe = clock probe
execute in minecraft:the_nether as @e[type=item,limit=1,distance=0..] run scoreboard players operation visible probe = clock probe
execute in minecraft:the_nether as @e[type=item,limit=1,distance=0..] store result score age probe run data get entity @s Age
execute if score age probe > last probe unless score started probe matches 0.. run scoreboard players operation started probe = clock probe
execute if score age probe > last probe run scoreboard players operation changed probe = clock probe
execute if score clock probe matches 1500 run say ProbeFinished
scoreboard players operation last probe = age probe
FUNCTION
mkfifo input
exec 3<>input
java -XX:ActiveProcessorCount=3 -Xmx2G -jar "$jar" nogui <&3 >server.log 2>&1 &
pid=$!
trap 'echo stop >&3' EXIT
await_log() {
    for ((i=0; i<600; i++)); do
        if grep -q "$1" server.log; then return; fi
        kill -0 "$pid"
        sleep 0.5
    done
    tail server.log >&2
    exit 1
}
await_log 'Done ('
echo 'forceload add 0 0' >&3
if [[ ${2:-} == warm ]]; then
    echo 'execute in minecraft:the_nether run forceload add 0 0' >&3
fi
echo 'tick sprint 50' >&3
await_log 'Sprint completed'
if [[ ${2:-} == warm ]]; then
    sleep 8
    cat >&3 <<'COMMANDS'
tick freeze
execute in minecraft:the_nether run fill 0 99 0 3 103 0 obsidian
execute in minecraft:the_nether run fill 1 100 0 2 102 0 air
execute in minecraft:the_nether run setblock 1 100 0 fire
execute in minecraft:the_nether run forceload remove 0 0
COMMANDS
else
    echo 'tick freeze' >&3
fi
cat >&3 <<'COMMANDS'
gamerule minecraft:spawn_mobs false
fill 6 99 8 9 103 8 obsidian
fill 7 100 8 8 102 8 air
setblock 7 100 8 fire
summon item 7.6 101 8.4 {Item:{id:stone,count:1},Motion:[0.0d,0.0d,0.0d]}
scoreboard objectives add probe dummy
scoreboard players set clock probe 0
tick unfreeze
COMMANDS
await_log 'ProbeFinished'
for key in first started changed age visible loaded clock; do
    echo "scoreboard players list $key" >&3
done
echo stop >&3
trap - EXIT
wait "$pid"
grep -E 'has 1 score|\[probe\]:' server.log
