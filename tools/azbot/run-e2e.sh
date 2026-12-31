#!/usr/bin/env bash
# Run one bot mode against a fresh offline world.
set -euo pipefail

if [[ $# != 3 ]]; then
    echo "Usage: $0 <mode> <glowberry binary> <azbot binary>" >&2
    exit 2
fi
mode=$1
server=$(realpath "$2")
bot=$(realpath "$3")
end_runner=$(dirname "$(realpath "$0")")/run-end.sh
root=$(realpath "$(dirname "$end_runner")/../..")
generated=$root/data/generated
if [[ -z ${GLOWBERRY_DATA_DIR:-} && -z ${GLOWBERRY_SERVER_JAR:-} && -d $generated ]]; then
    GLOWBERRY_DATA_DIR=$(realpath "$generated")
    export GLOWBERRY_DATA_DIR
fi

level=flat
structures=true
args=("--$mode")
case "$mode" in
    client-config|settings|scoreboard|chat|sleep|damage|glide|throw|projectiles|enchant|enchant-effects|fish|combat|ride|minecart|boat) ;;
    border|execute|world-edit|functions|data|datapacks|tick|command-blocks|structure-blocks|admin|storm|mounts|village-mobs|far-mobs) structures=false ;;
    walk-flat|remote) args=() ;;
    walk-seed-42) level=normal; args=() ;;
    nether|portal-entities) level=normal; structures=false ;;
    piglin|ghast|strider|spawning|locations) level=normal ;;
    shulkers|dragon|armour-stands|displays|mannequin|decor|cushions|utility|wildlife|special-mobs|stats|advancements|survival|craft|special-crafting|maps|effects|beacon|brew|smelt|bucket|aquatic|sulphur-cube|sulphur-spring|guardian|sea-life|hopper|brush|crafter|shelves|loot|bundles|storage|copper|trials|wither|cauldron|plants|bees|farm|transform|adventure|interact|consume|growth|trees|spread|fire|natural|gravity|villager|village|villager-breed|breed|raid|companions|farm-animals|mob|path|zombie|zombie-variants|illagers|creeper|hostiles|skeleton|slime|spider|enderman|piston-entities|redstone|sculk|warden|allay-sniffer|goat-fox|happy-ghast|fortress|recipe|workstations|signs|timber|end|end-eye) ;;
    *) echo "Unknown bot mode: $mode" >&2; exit 2 ;;
esac

work=$(mktemp -d)
pid=
observer=
cleanup() {
    local status=$?
    if [[ -n $observer ]]; then
        kill -TERM "$observer" 2>/dev/null || true
        wait "$observer" || true
    fi
    if [[ -n $pid ]]; then
        kill -TERM "$pid" 2>/dev/null || true
        wait "$pid" || true
    fi
    if (( status != 0 )); then
        find "$work" \( -name '*server.log' -o -name pregen.log \) -print -exec tail -50 {} \; >&2
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [[ $mode == client-config && -n ${GLOWBERRY_CLIENT_PLUGIN:-} ]]; then
    mkdir "$work/plugins"
    cp "$GLOWBERRY_CLIENT_PLUGIN" "$work/plugins/client_config.wasm"
fi
cd "$work"
if [[ $mode == timber ]]; then
    mkdir mods
    cp -R "$root/examples/mods/timber" mods/
    export GLOWBERRY_AUTO_BUILD=false
fi
export GLOWBERRY_ONLINE_MODE=false GLOWBERRY_WHITELIST=false GLOWBERRY_GAMEMODE=survival
export GLOWBERRY_EULA=true
export GLOWBERRY_VIEW_DISTANCE=6 GLOWBERRY_WORLDGEN_THREADS=2
export RUST_LOG=info NO_COLOR=1
port=${GLOWBERRY_TEST_PORT:-25650}
address=127.0.0.1:$port

status=0
if [[ $mode == end || $mode == end-eye ]]; then
    TMPDIR="$work" "$end_runner" "${args[0]}" "$server" "$bot" > bot.log 2>&1 || status=$?
else
    # Offline UUID for alice. The two walks and unaided survival use a regular player.
    if [[ $mode != walk-* && $mode != survival ]]; then
        cat > ops.json <<'JSON'
[{"uuid":"40f5db53-a47a-33ee-b1f6-db0e20deded4","name":"alice","level":4,"bypassesPlayerLimit":false}]
JSON
    fi

    run_visit() {
        if [[ $mode == admin ]]; then
            mkfifo console
            exec 9<>console
        fi
        # The walks and interaction plots start at fixed coordinates.
        echo 'gamerule respawn_radius 0' > console
        GLOWBERRY_BIND="$address" GLOWBERRY_WORLD="$work/world" GLOWBERRY_LEVEL_TYPE="$level" \
            GLOWBERRY_SEED=42 GLOWBERRY_GENERATE_STRUCTURES="$structures" "$server" < console > server.log 2>&1 &
        pid=$!
        deadline=$((SECONDS + 300))
        until [[ -f server.log ]] && grep -Fq 'net: listening on' server.log &&
            grep -Eq 'Game rule respawn_radius is (now|already) set to 0' server.log; do
            if ! kill -0 "$pid" 2>/dev/null || (( SECONDS >= deadline )); then
                echo 'Glowberry did not finish spawn setup' >&2
                exit 1
            fi
            sleep 1
        done

        if [[ ${1:-} == --scoreboard || $mode == admin || $mode == chat || $mode == glide || $mode == fish || $mode == combat || ${1:-} == --boat ]]; then
            local ready='Watching for a fishing line'
            if [[ $mode == scoreboard ]]; then ready="Ready for scoreboard"; fi
            if [[ $mode == glide ]]; then ready='Watching for a glider'; fi
            if [[ $mode == combat ]]; then ready='Ready for combat'; fi
            if [[ $mode == admin ]]; then ready="Ready for admin"; fi
            if [[ $mode == chat ]]; then ready="Ready for chat"; fi
            if [[ $mode == boat ]]; then ready='Watching for a boat'; fi
            timeout 90 "$bot" observer "$address" "--$mode-watch" > observer.log 2>&1 &
            observer=$!
            until grep -Fq "$ready" observer.log; do
                if ! kill -0 "$observer" 2>/dev/null; then
                    cat observer.log >&2
                    exit 1
                fi
                sleep 0.1
            done
        fi
        if [[ $mode == remote ]]; then
            timeout 90 python3 "$root/tools/remote-probe/live.py" "$port" $((port + 1)) $((port + 2)) > observer.log 2>&1 &
            observer=$!
        fi
        timeout 300 "$bot" alice "$address" "$@" >> bot.log 2>&1 || status=$?
        if [[ ( $mode == mounts || $mode == goat-fox || $mode == happy-ghast ) && $status == 0 ]]; then
            deadline=$((SECONDS + 30))
            until grep -Fq "left name=alice" server.log; do
                if (( SECONDS >= deadline )); then echo "Mount rider did not log out" >&2; exit 1; fi
                sleep 0.1
            done
        fi
        if [[ -n $observer ]]; then
            if (( status != 0 )); then kill -TERM "$observer" 2>/dev/null || true; fi
            wait "$observer" || status=1
            observer=
            cat observer.log >> bot.log
        fi
        if [[ ${1:-} == --far-mobs ]]; then
            # What the save wrote has to be enough on its own.
            kill -KILL "$pid"
            wait "$pid" 2>/dev/null || true
        elif ! kill -TERM "$pid" 2>/dev/null || ! wait "$pid"; then
            echo 'Glowberry exited unexpectedly' >&2
            status=1
        fi
        pid=
    }
    # Protect the bot during setup, including the fortress trip, until it can set the game rules.
    case "$mode" in
        special-mobs|maps|village|villager|villager-breed|village-mobs|fortress|hopper|illagers|glide|fish|wither|spider|trials|creeper|brew|smelt|enchant|ghast|zombie|skeleton|redstone|sculk|warden|enderman|locations|allay-sniffer|happy-ghast) echo 'difficulty=peaceful' > server.properties ;;
        admin)
            printf "enforce-whitelist=true\nop-permission-level=2\n" > server.properties
            printf '%s\n' '[{"uuid":"40f5db53-a47a-33ee-b1f6-db0e20deded4","name":"alice"}]' > whitelist.json
            ;;
        chat) echo "chat-spam-threshold-seconds=4" > server.properties ;;
        client-config)
            cat > server.properties <<'PROPERTIES'
resource-pack=http\://127.0.0.1\:9/pack.zip
require-resource-pack=true
bug-report-link=https\://example.com/bugs
enable-code-of-conduct=true
accepts-transfers=true
PROPERTIES
            mkdir codeofconduct
            printf 'Be kind\r\nto others\n' > codeofconduct/en_us.txt
            ;;
        settings) printf 'hide-online-players=true\npause-when-empty-seconds=1\n' > server.properties ;;
        remote)
            cat > server.properties <<PROPERTIES
enable-query=true
query.port=$port
enable-rcon=true
rcon.port=$((port + 1))
rcon.password=swordfish
management-server-enabled=true
management-server-port=$((port + 2))
management-server-secret=0123456789abcdefghijABCDEFGHIJ0123456789
management-server-tls-enabled=false
PROPERTIES
            ;;
    esac
    if [[ $mode == functions ]]; then
        pack=world/datapacks/bot
        mkdir -p "$pack/data/bot/function" "$pack/data/minecraft/tags/function"
        echo '{"pack":{"description":"","min_format":129,"max_format":129}}' > "$pack/pack.mcmeta"
        echo '{"values":["bot:load"]}' > "$pack/data/minecraft/tags/function/load.json"
        echo '{"values":["bot:tick"]}' > "$pack/data/minecraft/tags/function/tick.json"
        cd "$pack/data/bot/function"
        printf '%s\n' 'scoreboard objectives add probe dummy' 'scoreboard players set late probe 0' > load.mcfunction
        echo 'scoreboard players add ticks probe 1' > tick.mcfunction
        echo 'execute if score ticks probe matches 20.. run give @a clock' > check_ticks.mcfunction
        echo 'scoreboard players set late probe 1' > late.mcfunction
        printf '%s\n' '# Macros' '$give @s $(item) \' '  $(count)' 'return 7' > kit.mcfunction
        printf '%s\n' 'scoreboard players add runaway probe 1' 'function bot:runaway' > runaway.mcfunction
        cd "$work"
    fi
    if [[ $mode == enchant ]]; then
        # The expected offers come from the enchanting probe with seed 42.
        python3 - "$generated/version.json" <<'PYTHON'
import gzip
import json
import os
from pathlib import Path
import struct
import sys

player = Path("world/players/data/40f5db53-a47a-33ee-b1f6-db0e20deded4.dat")
player.parent.mkdir(parents=True, exist_ok=True)
version = int(os.getenv("GLOWBERRY_WORLD_VERSION") or json.loads(Path(sys.argv[1]).read_text())["world_version"])
with gzip.open(player, "wb") as data:
    data.write(b"\x0a\0\0")
    for key, value in [(b"DataVersion", version), (b"XpSeed", 42), (b"XpLevel", 33)]:
        data.write(struct.pack(">BH", 3, len(key)) + key + struct.pack(">i", value))
    data.write(b"\0")
PYTHON
    fi
    if [[ $mode == datapacks ]]; then
        pack=world/datapacks/bot
        mkdir -p "$pack"/data/bot/{recipe,tags/item,damage_type,enchantment}
        echo '{"message_id":"bot.zap","scaling":"never","exhaustion":0.1}' > "$pack/data/bot/damage_type/zap.json"
        cat > "$pack/data/bot/enchantment/keen.json" <<'JSON'
{"description":"Keen","supported_items":"minecraft:diamond_sword","weight":1,"max_level":2,
 "min_cost":{"base":1,"per_level_above_first":1},"max_cost":{"base":10,"per_level_above_first":1},
 "anvil_cost":1,"slots":["mainhand"],"effects":{"minecraft:damage":[{"effect":{"type":"minecraft:add","value":3}}]}}
JSON
        echo '{"pack":{"description":"","min_format":129,"max_format":129}}' > "$pack/pack.mcmeta"
        echo '{"values":["dirt"]}' > "$pack/data/bot/tags/item/fuel.json"
        echo '{"type":"minecraft:crafting_shapeless","ingredients":["#bot:fuel"],"result":{"id":"minecraft:emerald"}}' \
            > "$pack/data/bot/recipe/made.json"
        mkdir -p "$pack"/data/{minecraft/loot_table/blocks,bot/{predicate,item_modifier}}
        echo '{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:amethyst_shard"}]}]}' \
            > "$pack/data/minecraft/loot_table/blocks/sand.json"
        echo '{"type":"minecraft:random_chance","chance":1}' > "$pack/data/bot/predicate/lucky.json"
        echo '{"type":"minecraft:set_count","count":3}' > "$pack/data/bot/item_modifier/more.json"
    fi
    if [[ $mode == special-mobs ]]; then
        mkdir -p world/players/stats
        echo '{"stats":{"minecraft:custom":{"minecraft:time_since_rest":1000000000}}}' > world/players/stats/40f5db53-a47a-33ee-b1f6-db0e20deded4.json
    fi
    if [[ $mode == admin || $mode == village || $mode == mounts || $mode == far-mobs ]]; then
        export GLOWBERRY_VIEW_DISTANCE=3
    fi
    if [[ $mode == storm ]]; then
        # Keep spawn in plains for lightning. With structures on, decorating
        # it would also save the snow plot before the biome changes.
        GLOWBERRY_WORLD="$work/world" GLOWBERRY_LEVEL_TYPE=flat GLOWBERRY_SEED=42 \
            GLOWBERRY_GENERATE_STRUCTURES="$structures" \
            "$server" pregen 0 0 0 0 > pregen.log 2>&1
        python3 - <<'PYTHON'
import gzip
from pathlib import Path

settings = Path("world/data/minecraft/world_gen_settings.dat")
data = gzip.decompress(settings.read_bytes())
def string(value):
    return len(value).to_bytes(2, "big") + value

old = string(b"minecraft:plains")
assert data.count(old) == 1
settings.write_bytes(gzip.compress(data.replace(old, string(b"minecraft:snowy_plains"))))
PYTHON
    fi
    run_visit "${args[@]}"
    if [[ ( $mode == border || $mode == locations || $mode == scoreboard || $mode == advancements || $mode == loot || $mode == armour-stands || $mode == displays || $mode == mannequin || $mode == decor || $mode == cushions || $mode == bundles || $mode == functions || $mode == datapacks || $mode == data || $mode == storage || $mode == village || $mode == raid || $mode == wither || $mode == boat || $mode == mounts || $mode == goat-fox || $mode == happy-ghast || $mode == far-mobs || $mode == structure-blocks || $mode == warden || $mode == dragon ) && $status == 0 ]]; then
        mv server.log first-server.log
        if [[ $mode == wither ]]; then
            # Keep the difficulty chosen by the bot so the boss survives the restart.
            echo "difficulty=normal" > server.properties
        fi
        if [[ $mode == warden ]]; then
            # Three more shrieks and their rests would take most of a minute.
            python3 - world/players/data/40f5db53-a47a-33ee-b1f6-db0e20deded4.dat <<'PYTHON'
import gzip
import sys
from pathlib import Path

path = Path(sys.argv[1])
data = gzip.decompress(path.read_bytes())
for key, before, after in ((b"warning_level", 1, 3), (b"cooldown_ticks", None, 0)):
    start = data.index(key) + len(key)
    assert before in (None, int.from_bytes(data[start : start + 4], "big"))
    data = data[:start] + after.to_bytes(4, "big") + data[start + 4 :]
path.write_bytes(gzip.compress(data))
PYTHON
        fi
        run_visit "--$mode-restart"
    fi
fi

# Strip terminal colours before matching the tracing level and the bot's own errors.
sed -E $'s/\x1b\\[[0-9;]*m//g' bot.log > bot.txt
cat bot.txt
if grep -Eq '(^|[[:space:]])ERROR([[:space:]]|:|$)|^\[[^]]+\] (.* )?(failed[: ]|disconnected:)' bot.txt; then
    echo "Bot reported an error in $mode" >&2
    status=1
fi
if grep -rEq --include='*server.log' --include=pregen.log 'panicked' .; then
    echo "Glowberry panicked in $mode" >&2
    status=1
fi
if (( status != 0 )); then
    echo "Bot run failed in $mode (exit $status)" >&2
    exit "$status"
fi

case "$mode" in
    walk-flat|walk-seed-42)
        if [[ $mode == walk-flat ]]; then
            spawn='x: 0.5, y: -60.0, z: 0.5'
            finish='x: 0\.5, y: -60\.0, z: (19|2[0-3])\.'
        else
            spawn='x: -31.5, y: 71.0, z: 0.5'
            finish='x: -31\.5, y: 71\.0, z: 1\.[67]'
        fi
        if ! grep -Fxq "[alice] spawned at Ok(Vec3 { $spawn })" bot.txt ||
            ! grep -Fxq '[alice] chat: <alice> hello from alice' bot.txt ||
            ! grep -Eq "^\[alice\] after walking: Ok\(Vec3 \{ $finish" bot.txt ||
            ! grep -Fxq '[alice] done' bot.txt; then
            echo "Bot did not complete the expected walk in $mode" >&2
            exit 1
        fi
        ;;
    timber)
        if ! grep -Fq "Timber's furnace recipe produced leather x1" bot.txt; then
            echo 'The Timber test did not finish' >&2
            exit 1
        fi
        ;;
    remote)
        grep -Fq "chat: [Rcon] hello over RCON" bot.txt
        grep -Fq "chat: hello from a panel" bot.txt
        ;;
    settings) grep -Fq "Hidden players, a pause and an idle kick verified" bot.txt ;;
    shulkers)
        grep -Fq "Took Levitation, collected a shell and bottled dragon's breath" bot.txt
        ;;
    dragon)
        grep -Fq "Killed the dragon for its experience, an egg, the exit and a gateway" bot.txt
        grep -Fq "Came back beside the first gateway" bot.txt
        ;;
    utility) grep -Fq "Spawned and named a cow in survival" bot.txt ;;
    wildlife)
        grep -Fq "Bat roosted and took flight when the ceiling was removed" bot.txt
        grep -Fq "Fed two salt and pepper rabbits and tracked their baby" bot.txt
        ;;
    piston-entities) grep -Fq "Checked piston lift, honey drag, slime launch and packed shulker" bot.txt ;;
    transform) grep -Fq "Stripped, tilled, flattened, extinguished, scraped and waxed with expected wear" bot.txt ;;
    armour-stands)
        [[ $(grep -Eo '^(Dressed|Found) stands .*' bot.txt | cut -d' ' -f2- | sort -u | wc -l) == 1 ]]
        grep -Fq "Stands kept their armour over the restart and one broke into its drops" bot.txt
        ;;
    displays)
        [[ $(grep '^Displays \[' bot.txt | sort -u | wc -l) == 1 ]]
        grep -Fq "Edited, moved and clicked displays and hung one over a pig" bot.txt
        grep -Fq "Displays, clicks and the marker survived the restart" bot.txt
        ;;
    mannequin)
        [[ $(grep '^Mannequin ' bot.txt | sort -u | wc -l) == 1 ]]
        grep -Fq "Posed, found and hit a mannequin" bot.txt
        grep -Fq "The mannequin survived the restart" bot.txt
        ;;
    decor)
        [[ $(grep -c '^Painting ' bot.txt) == 2 ]]
        [[ $(grep '^Painting ' bot.txt | sort -u | wc -l) == 1 ]]
        ;;
    cushions)
        [[ $(grep -c '^Cushion ' bot.txt) == 2 ]]
        [[ $(grep '^Cushion ' bot.txt | sort -u | wc -l) == 1 ]]
        grep -Fq "Sat on a cushion and shot a diamond out of its frame" bot.txt
        grep -Fq "The cushion was still there to sit on after the restart" bot.txt
        ;;
    maps) grep -Fq "explored, zoomed, locked and framed a map and checked both compass targets" bot.txt ;;
    village)
        grep -Fq 'one farmer claimed the composter' bot.txt
        grep -Fq 'paused claim survived and map points to the village' bot.txt
        ;;
    raid)
        grep -Fq 'The same two raiders came back after the restart' bot.txt
        grep -Fq 'Won the raid after the restart' bot.txt
        ;;
    warden)
        grep -Fq "Only the shrieker that can summon gave a warning" bot.txt
        grep -Fq "A warden climbed out, followed the footsteps, roared and struck" bot.txt
        ;;
    allay-sniffer)
        grep -Fq "An allay fetched diamonds for a player and a note block, danced and was copied" bot.txt
        grep -Fq "Two sniffers bred, their egg hatched on moss and a seed they dug up was planted" bot.txt
        ;;
    goat-fox)
        grep -Fq "A goat rammed the bot off its feet" bot.txt
        grep -Fq "A fox fetched an emerald and carries it" bot.txt
        grep -Fq "Brushed a scute off an armadillo" bot.txt
        grep -Fq "A panda sat down with its bamboo" bot.txt
        grep -Fq "Found the goat with one horn and the fox with its emerald after the restart" bot.txt
        grep -Fq "Found the panda and its hidden gene after the restart" bot.txt
        ;;
    happy-ghast)
        grep -Fq "Harnessed the grown ghast and flew it up" bot.txt
        grep -Fq "Kept the seat over the restart and stood on a still ghast" bot.txt
        ;;
    sculk)
        grep -Fq "Sculk sensor lit the lamp for footsteps and a goat horn" bot.txt
        grep -Fq "A death beside a catalyst spread sculk" bot.txt
        ;;
    wither)
        grep -Fq "Wither charged, exploded and took damage" bot.txt
        grep -Fq "The same damaged Wither fired again after the restart" bot.txt
        ;;
    scoreboard) grep -Fq "Sidebar, team and bossbar survived restart" bot.txt ;;
    border) grep -Fq "Moving border survived restart" bot.txt ;;
    locations) grep -Fq "A forced chunk kept its hopper running before and after the restart" bot.txt ;;
    tick)
        grep -Fq "Freeze, step, sprint, stopwatch and random verified" bot.txt
        grep -Fq "Sprint completed with" bot.txt
        ;;
    structure-blocks)
        grep -Fq "Saved, loaded turned, grew a street, ran a test and refused a survival player" bot.txt
        grep -Fq "The saved structure loaded again after the restart" bot.txt
        ;;
    world-edit) grep -Fq "Strict fill, biomes, template and a clone into the Nether verified" bot.txt ;;
    datapacks)
        grep -Fq "Pack tag, recipe and loot followed an edit, a reload and a disable" bot.txt
        grep -Fq "Pack sword and damage type survived restart" bot.txt
        ;;
    functions)
        grep -Fq "Macro, return, recursion limit and tick tag verified" bot.txt
        grep -Fq "Scheduled function survived restart" bot.txt
        ;;
    data)
        grep -Fq "Pig named, lit and moved" bot.txt
        grep -Fq "Slots set and an open chest filled and emptied" bot.txt
        grep -Fq "Storage written and slots cleared" bot.txt
        grep -Fq "Attributes, damage, turns, seats, enchanting and sums checked" bot.txt
        grep -Fq "Storage, the edited pig and an attribute survived restart" bot.txt
        ;;
    execute) grep -Fq "Execute forks, tags, scores and Nether verified" bot.txt ;;
    admin) grep -Fq "Permission changes and whitelist disconnect verified" bot.txt ;;
    chat) grep -Fq "Chat spam disconnect" bot.txt ;;
    stats) grep -Fq "Checked mining, pickup and experience" bot.txt ;;
    advancements)
        grep -Fq 'advancement granted and revoked' bot.txt
        grep -Fq 'saved progress and recipe removal survived restart' bot.txt
        ;;
    bundles) grep -Fq "Bundles and equipment survived restart" bot.txt ;;
    loot) grep -Fq "Unopened loot matched all 27 slots after restart" bot.txt ;;
    brush) grep -Fq "Checked brush, decay, pot crafting, transfers and sherds" bot.txt ;;
    crafter) grep -Fq "Checked crafter slots, comparator and output" bot.txt ;;
    shelves) grep -Fq "Checked targeted shelves, comparators and two song starts" bot.txt ;;
    storage)
        if [[ $(grep -Fc 'found 7 diamonds in the Nether ender chest' bot.txt) != 2 ]]; then
            echo 'Missing ender inventory before or after restart' >&2
            exit 1
        fi
        ;;
    survival)
        if ! grep -Fq '[alice] inventory ["minecraft:dirt x1"],' bot.txt; then
            echo 'Bot did not collect the dirt block' >&2
            exit 1
        fi
        ;;
esac
