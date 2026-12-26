#!/usr/bin/env python3
"""Build a local release binary, reusing matching builds across trusted worktrees."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BOT = ROOT / "tools/azbot"


def output(directory, *args):
    return subprocess.check_output(args, cwd=directory)


def bot_inputs(digest):
    # Never publish edits from a working tree under its committed tree ID.
    if output(ROOT, "git", "status", "--porcelain", "--untracked-files=all", "--",
              "tools/azbot", ".cargo"):
        return None
    azalea = ROOT / "data/azalea"
    if output(azalea, "git", "diff", "--name-only") or output(
            azalea, "git", "ls-files", "--others", "--exclude-standard"):
        return None

    digest.update(output(ROOT, "git", "rev-parse", "HEAD:tools/azbot", "HEAD:.cargo"))
    # fetch.sh stages the patches. Include the actual patched dependency tree.
    digest.update(output(azalea, "git", "write-tree"))
    return True


def server_inputs(digest):
    if output(ROOT, "git", "status", "--porcelain", "--untracked-files=all"):
        return False
    # The server embeds the revision and compiles tables from ignored inputs.
    digest.update(output(ROOT, "git", "rev-parse", "HEAD"))
    data = Path(os.environ.get("GLOWBERRY_DATA_DIR", ROOT / "data/generated"))
    if not data.is_absolute() or not (data / "version.json").is_file():
        return False
    for path in sorted(data.rglob("*")):
        if path.is_symlink():
            return False
        if path.is_file():
            digest.update(os.fsencode(path.relative_to(data)) + b"\0")
            digest.update(hashlib.sha256(path.read_bytes()).digest())
    return True


def cache_key(directory):
    digest = hashlib.sha256()
    inputs = bot_inputs if directory == BOT else server_inputs
    if not inputs(digest):
        return None
    digest.update(output(directory, "rustc", "-vV"))
    digest.update(output(directory, "cargo", "-Vv"))
    for name, value in sorted(os.environ.items()):
        if name.startswith(("CARGO_", "RUST", "CC", "CXX", "AR_", "LD_", "GLOWBERRY_")) or name in ("PATH", "LDFLAGS"):
            if name == "GLOWBERRY_DATA_DIR":
                continue  # Hash contents, not the worktree-specific path.
            digest.update(os.fsencode(f"{name}={value}") + b"\0")
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    for parent in (home, directory, *directory.parents):
        for name in ("config", "config.toml"):
            path = parent / name if parent == home else parent / ".cargo" / name
            if path.is_file():
                digest.update(name.encode() + b"\0" + path.read_bytes() + b"\0")
    return digest.hexdigest()


def build(directory, name):
    package = ["-p", "glowberry-server"] if directory == ROOT else []
    messages = output(directory, "cargo", "build", "--locked", "--release", "--target-dir", "target",
                      "--message-format=json-render-diagnostics", *package)
    for line in messages.splitlines():
        item = json.loads(line)
        if item.get("executable") and item["target"]["name"] == name:
            return Path(item["executable"])
    raise RuntimeError(f"Cargo did not report the {name} executable")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", action="store_true", help="build the server instead of Azbot")
    args = parser.parse_args()
    directory, name = (ROOT, "glowberry") if args.server else (BOT, "azbot")
    if args.server:
        os.environ.setdefault("GLOWBERRY_DATA_DIR", str(ROOT / "data/generated"))
    else:
        subprocess.run([BOT / "azalea/fetch.sh"], cwd=ROOT, check=True)
    key = cache_key(directory)
    if key is None:
        return build(directory, name)

    cache = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "glowberry" / ("server" if args.server else "azbot")
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    binary = cache / key
    with (cache / (key + ".lock")).open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if cache_key(directory) != key:
            return build(directory, name)
        if binary.is_file() and os.access(binary, os.X_OK):
            return binary
        result = build(directory, name)
        if cache_key(directory) != key:
            return result
        with tempfile.TemporaryDirectory(dir=cache) as staging:
            copy = Path(staging) / name
            shutil.copy(result, copy)
            copy.replace(binary)
        return binary


if __name__ == "__main__":
    print(main())
