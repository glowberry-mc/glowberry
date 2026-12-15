#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
jar=${GLOWBERRY_SERVER_JAR:-"$root/data/server-$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "$root/data/generated/version.json").jar"}
jar=$(realpath "$jar")
bot=
if [[ $# == 2 ]]; then bot=$(realpath "$2"); fi
mkdir "$1"
cd "$1"
echo eula=true > eula.txt
echo "127.0.0.1 localhost" > hosts
cat > server.properties <<PROPS
online-mode=false
server-ip=127.0.0.1
server-port=0
level-type=minecraft:flat
level-seed=42
generate-structures=false
view-distance=2
simulation-distance=3
op-permission-level=2
enforce-whitelist=true
PROPS
cp "$root/tools/admin-probe/expiry.json" banned-players.json
if [[ -n $bot ]]; then
    python3 "$root/tools/admin-probe/disconnects.py" "$jar" "$bot"
fi
sed -i "/^white-list=/d" server.properties
echo white-list=true >> server.properties
java -Djdk.net.hosts.file=hosts -XX:ActiveProcessorCount=2 -Xmx1G -Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort=1 -jar "$jar" nogui < "$root/tools/admin-probe/commands.txt" >console.log 2>&1
