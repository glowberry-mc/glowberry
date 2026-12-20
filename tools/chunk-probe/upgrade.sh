#!/usr/bin/env bash
# Usage: upgrade.sh <output directory> [older server jar]
#
# Creates a small vanilla world on 26.3 (downloaded and SHA-1 verified into the
# cache outside the repository unless an older jar is passed), upgrades it with
# vanilla 26.4's --forceUpgrade into <out>/upgraded, then opens a copy normally
# in vanilla 26.4 to load and resave the chunks into <out>/resaved.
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

old_version="26.3"
cache_dir="${GLOWBERRY_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/glowberry}"

if [ $# -eq 2 ]; then
    old_jar="$2"
    if [ ! -f "$old_jar" ]; then
        echo "missing server jar: $old_jar" >&2
        exit 1
    fi
else
    old_jar="$cache_dir/$old_version/server.jar"
    python3 - "$old_version" "$old_jar" <<'PYTHON'
import hashlib, json, os, sys, tempfile, urllib.request

version, dest = sys.argv[1], sys.argv[2]
manifest_url = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json"

def sha1_of(path):
    h = hashlib.sha1()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()

def fetch_json(url):
    with urllib.request.urlopen(url) as resp:
        return json.load(resp)

manifest = fetch_json(manifest_url)
entry = next((v for v in manifest["versions"] if v["id"] == version), None)
if entry is None:
    sys.exit(f"{version} is not in Mojang's version manifest")
meta = fetch_json(entry["url"])
server = meta["downloads"]["server"]
url, expected_sha1, expected_size = server["url"], server["sha1"], server["size"]

if os.path.isfile(dest) and os.path.getsize(dest) == expected_size and sha1_of(dest) == expected_sha1:
    sys.exit(0)

os.makedirs(os.path.dirname(dest), exist_ok=True)
print(f"downloading {version} server jar to {dest}", file=sys.stderr)
fd, tmp = tempfile.mkstemp(prefix="server.jar.part-", dir=os.path.dirname(dest))
try:
    h = hashlib.sha1()
    written = 0
    with os.fdopen(fd, "wb") as out, urllib.request.urlopen(url) as resp:
        while True:
            chunk = resp.read(1 << 20)
            if not chunk:
                break
            out.write(chunk)
            h.update(chunk)
            written += len(chunk)
    if written != expected_size or h.hexdigest() != expected_sha1:
        sys.exit("downloaded server jar size or SHA-1 mismatch")
    os.replace(tmp, dest)
except BaseException:
    if os.path.exists(tmp):
        os.unlink(tmp)
    raise
PYTHON
fi

if [ -n "${GLOWBERRY_SERVER_JAR:-}" ]; then
    new_jar="$(realpath "$GLOWBERRY_SERVER_JAR")"
else
    version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "${GLOWBERRY_DATA_DIR:-$repo/data/generated}/version.json")"
    new_jar="$repo/data/server-$version.jar"
fi

if [ ! -f "$new_jar" ]; then
    echo "missing server jar: $new_jar" >&2
    exit 1
fi
old_jar="$(realpath "$old_jar")"
new_jar="$(realpath "$new_jar")"

mkdir -p "$out"

python3 - "$out" "$old_jar" "$new_jar" <<'PYTHON'
import os, queue, re, shutil, subprocess, sys, threading, time

out, old_jar, new_jar = sys.argv[1:4]
# Seed 20261220 places a plains village start at chunk (5, 12) (block 80, y, 192).
SEED = "20261220"

def write_config(directory):
    os.makedirs(directory, exist_ok=True)
    with open(os.path.join(directory, "eula.txt"), "w") as f:
        f.write("eula=true\n")
    with open(os.path.join(directory, "server.properties"), "w") as f:
        f.write(
            f"level-seed={SEED}\n"
            "generate-structures=true\n"
            "online-mode=false\n"
            "view-distance=3\n"
            "simulation-distance=3\n"
            "server-port=0\n"
            "spawn-monsters=false\n"
        )

class Server:
    def __init__(self, directory, jar, extra=()):
        self.proc = subprocess.Popen(
            ["nice", "-n", "15", "java", "-Xmx2g", "-jar", jar, "--nogui", *extra],
            cwd=directory,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
        )
        self.lines = queue.Queue()
        self.tail = []
        threading.Thread(target=self._pump, daemon=True).start()

    def _pump(self):
        for line in self.proc.stdout:
            self.tail.append(line)
            if len(self.tail) > 40:
                self.tail.pop(0)
            self.lines.put(line)

    def wait(self, pattern, timeout=600):
        end = time.time() + timeout
        rx = re.compile(pattern)
        while True:
            rem = end - time.time()
            if rem <= 0:
                raise queue.Empty(pattern)
            line = self.lines.get(timeout=rem)
            if rx.search(line):
                return line

    def cmd(self, text, expect=None, timeout=120):
        self.proc.stdin.write(text + "\n")
        self.proc.stdin.flush()
        if expect is not None:
            return self.wait(expect, timeout)

    def ready(self, check, timeout=600):
        end = time.time() + timeout
        while time.time() < end:
            try:
                self.cmd(check + " run say ready-ok", r"ready-ok", timeout=3)
                return
            except queue.Empty:
                time.sleep(2)
        sys.exit(f"chunks never loaded: {check}\n" + "".join(self.tail))

    def save(self):
        self.cmd("save-all flush", r"Saved the game", timeout=600)

    def stop(self):
        self.cmd("stop")
        rc = self.proc.wait(timeout=300)
        if rc != 0:
            sys.exit(f"server exited with {rc}\n" + "".join(self.tail))

# 1. Generate overworld (around the plains village at chunk 5, 12), Nether and End on 26.3.
work_old = os.path.join(out, "work-old")
write_config(work_old)
s = Server(work_old, old_jar)
s.wait(r"Done \(")
s.cmd("tick freeze")
s.cmd("forceload add 32 144 127 239")
s.ready("execute if loaded 32 0 144 if loaded 127 0 239 if loaded 80 0 192 if loaded 32 0 239 if loaded 127 0 144")
for command in [
    'setblock 79 106 191 minecraft:chest[facing=north]{Items:[{Slot:0b,id:"minecraft:diamond",count:5}]}',
    "setblock 80 106 192 minecraft:furnace[facing=south,lit=false]",
    "setblock 81 106 192 minecraft:oak_sign[rotation=4]",
    "setblock 82 106 192 minecraft:torch",
    "summon minecraft:pig 80.5 107 192.5 {NoAI:1b}",
    "fillbiome 70 90 185 90 110 200 minecraft:mushroom_fields",
]:
    s.cmd(command)
s.cmd("execute in minecraft:the_nether run forceload add -32 -32 31 31")
s.ready("execute in minecraft:the_nether if loaded -32 0 -32 if loaded 31 0 31")
s.cmd('execute in minecraft:the_nether run setblock 0 100 0 minecraft:chest{Items:[{Slot:0b,id:"minecraft:gold_ingot",count:4}]}')
s.cmd("execute in minecraft:the_nether run fillbiome -8 20 -8 8 60 8 minecraft:basalt_deltas")
s.cmd("execute in minecraft:the_end run forceload add -32 -32 31 31")
s.ready("execute in minecraft:the_end if loaded -32 0 -32 if loaded 31 0 31")
s.cmd("execute in minecraft:the_end run fillbiome -8 40 -8 8 80 8 minecraft:end_barrens")
s.save()
s.cmd("forceload remove all")
s.cmd("execute in minecraft:the_nether run forceload remove all")
s.cmd("execute in minecraft:the_end run forceload remove all")
s.save()
s.stop()

# 2. Upgrade the whole world with 26.4 --forceUpgrade and snapshot before any chunks load.
work_upgrade = os.path.join(out, "work-upgrade")
write_config(work_upgrade)
shutil.copytree(os.path.join(work_old, "world"), os.path.join(work_upgrade, "world"))
s = Server(work_upgrade, new_jar, ("--forceUpgrade",))
s.wait(r"Done \(", timeout=1800)
s.stop()
shutil.copytree(os.path.join(work_upgrade, "world"), os.path.join(out, "upgraded"))

# 3. Open the upgraded world normally in 26.4, load the inner chunks and resave them.
work_resave = os.path.join(out, "work-resave")
write_config(work_resave)
shutil.copytree(os.path.join(out, "upgraded"), os.path.join(work_resave, "world"))
s = Server(work_resave, new_jar)
s.wait(r"Done \(")
s.cmd("tick freeze")
s.cmd("forceload add 48 160 111 223")
s.ready("execute if loaded 48 0 160 if loaded 111 0 223 if loaded 80 0 192")
s.cmd("execute in minecraft:the_nether run forceload add -16 -16 15 15")
s.ready("execute in minecraft:the_nether if loaded -16 0 -16 if loaded 15 0 15")
s.cmd("execute in minecraft:the_end run forceload add -16 -16 15 15")
s.ready("execute in minecraft:the_end if loaded -16 0 -16 if loaded 15 0 15")
s.save()
s.cmd("forceload remove all")
s.cmd("execute in minecraft:the_nether run forceload remove all")
s.cmd("execute in minecraft:the_end run forceload remove all")
s.save()
s.stop()
shutil.copytree(os.path.join(work_resave, "world"), os.path.join(out, "resaved"))

for name in ("work-old", "work-upgrade", "work-resave"):
    shutil.rmtree(os.path.join(out, name))
print(f"Recorded upgraded and resaved snapshots in {out}")
PYTHON
