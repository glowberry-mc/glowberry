#!/usr/bin/env bash
# Usage: run.sh seeds <seed>... | trace <seed> | respawn <directory> | pearls <directory> | rabbit-spawns | wildlife-spawns | bat-spawns | water-spawns | bee-spawns | throw-spawns | surface-scan <directory> [seed|flooded] | spawners <directory> | trials <directory> | vaults <directory> | ominous <directory> | breezes <directory> | wardens <directory> | catalysts <directory> | sculk-spread <directory> | placements <entity>... | variant-spawns | winter-data | jockeys | slimes | score <x,z>... <continents> <ridges>
set -euo pipefail
here="$(dirname "$0")"
if [[ ${1:-} == monument ]]; then
    export GLOWBERRY_PROBE_WORK="${2:?Pass a fresh output directory}" PROBE_BIOME=minecraft:deep_ocean
    "$here/../structure-probe/run.sh" place minecraft:monument 1 3 5 'bedrock,stone*95,water*31' guardian-spawns |
        sed -n 's/^.*boundary /boundary /p'
    exit
fi
if [[ ${1:-} == portal-spawns || ${1:-} == egg-spawners ]]; then
    exec "$here/../mob-probe/run.sh" "${2:?Pass a fresh output directory}" "$1"
fi
if [ "${1:-}" = pearls ] || [ "${1:-}" = cart ] || [ "${1:-}" = categories ] || [ "${1:-}" = animal-light ]; then
    exec "$here/../run-java.sh" "$here/RespawnProbe.java" "${2:?Pass a fresh output directory}" "$1"
fi
if [ "${1:-}" = trials ] || [ "${1:-}" = vaults ] || [ "${1:-}" = ominous ] || [ "${1:-}" = breezes ] || [ "${1:-}" = catalysts ] || [ "${1:-}" = sculk-spread ]; then
    exec "$here/../run-java.sh" "$here/TrialProbe.java" "${2:?Pass a fresh output directory}" "$(realpath "$here/$1.txt")"
fi
if [ "${1:-}" = spawners ]; then
    exec "$here/../run-java.sh" "$here/SpawnerProbe.java" "${2:?Pass a fresh output directory}" "$(realpath "$here/spawners.txt")"
fi
if [ "${1:-}" = wardens ]; then
    exec "$here/../run-java.sh" "$here/TrialProbe.java" "${2:?Pass a fresh output directory}" "$(realpath "$here/shriekers.txt")" "$(realpath "$here/wardens.txt")"
fi
if [ "${1:-}" = respawn ]; then
    work="${2:?Pass a fresh output directory}"
    if [ -e "$work/worlds" ]; then
        echo "$work/worlds exists. Use a fresh directory." >&2
        exit 1
    fi
    "$here/../run-java.sh" "$here/RespawnProbe.java" "$work"
    exec "$here/../run-java.sh" "$here/RespawnProbe.java" "$work" reload
fi
if [ "${1:-}" = surface-scan ]; then
    work="$(realpath -m "${2:?Pass a fresh output directory for the surface scan}")"
    mkdir -p "$work"
    if [ -e "$work/world" ]; then
        echo "$work/world exists; use a fresh directory" >&2
        exit 1
    fi
    printf '%s\n' 'online-mode=false' > "$work/server.properties"
    if [ "${3:-}" = flooded ]; then
        # Keep the overworld climate search, but give every column open water.
        python3 - "$work" "${GLOWBERRY_DATA_DIR:-$here/../../data/generated}" <<'PYTHON'
import json
from pathlib import Path
import sys

work, data = map(Path, sys.argv[1:])
pack = work / "world/datapacks/flooded"
resource = Path("data/minecraft/worldgen/noise_settings/overworld.json")
settings = json.loads((data / resource).read_text())
version = json.loads((data / "version.json").read_text())["pack_version"]
format_version = [version["data_major"], version["data_minor"]]
settings["sea_level"] = 90
settings["noise_router"]["final_density"] = -1.0
settings["aquifers"]["fluid_level_floodedness"] = 1.0
settings["aquifers"]["fluid_level_spread"] = 0.0
settings["disable_mob_generation"] = True
(pack / resource).parent.mkdir(parents=True)
(pack / resource).write_text(json.dumps(settings))
(pack / "pack.mcmeta").write_text(json.dumps({"pack": {
    "description": "Flooded overworld spawn probe",
    "min_format": format_version,
    "max_format": format_version,
}}))
PYTHON
        set -- "$1" "$2" 42
    fi
    exec "$here/../run-java.sh" "$here/SurfaceScan.java" "$work" "${@:3}"
fi
if [ "${1:-}" = guardian-spawns ] || [ "${1:-}" = rabbit-spawns ] || [ "${1:-}" = wildlife-spawns ] || [ "${1:-}" = bat-spawns ] || [ "${1:-}" = trader-spawns ] || [ "${1:-}" = phantoms ] || [ "${1:-}" = patrols ] || [ "${1:-}" = mount-spawns ] || [ "${1:-}" = companion-spawns ] || [ "${1:-}" = farm-spawns ] || [ "${1:-}" = variant-spawns ] || [ "${1:-}" = water-spawns ] || [ "${1:-}" = jockeys ] || [ "${1:-}" = bee-spawns ] || [ "${1:-}" = throw-spawns ] || [ "${1:-}" = placements ] || [ "${1:-}" = winter-data ] || [ "${1:-}" = slimes ]; then
    work="$(mktemp -d)"
    trap 'rm -rf -- "$work"' EXIT
    "$here/../mob-probe/run.sh" "$work" "$@" >&2
    cat "$work/mobs.txt"
    exit
fi
exec "$here/../run-java.sh" "$here/SpawnProbe.java" "${TMPDIR:-/tmp}/glowberry-spawn-probe" "$@"
