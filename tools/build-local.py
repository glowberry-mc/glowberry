#!/usr/bin/env python3
"""Build a local release binary, reusing matching builds across trusted worktrees."""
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


def cache_key():
    # Never publish edits from a working tree under its committed tree ID.
    if output(ROOT, "git", "status", "--porcelain", "--untracked-files=all", "--",
              "tools/azbot", ".cargo"):
        return None
    azalea = ROOT / "data/azalea"
    if output(azalea, "git", "diff", "--name-only") or output(
            azalea, "git", "ls-files", "--others", "--exclude-standard"):
        return None

    digest = hashlib.sha256()
    digest.update(output(ROOT, "git", "rev-parse", "HEAD:tools/azbot", "HEAD:.cargo"))
    # fetch.sh stages the patches. Include the actual patched dependency tree.
    digest.update(output(azalea, "git", "write-tree"))
    digest.update(output(BOT, "rustc", "-vV"))
    digest.update(output(BOT, "cargo", "-Vv"))
    for name, value in sorted(os.environ.items()):
        if name.startswith(("CARGO_", "RUST", "CC", "CXX", "AR_", "LD_")) or name in ("PATH", "LDFLAGS"):
            digest.update(os.fsencode(f"{name}={value}") + b"\0")
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    for directory in (home, BOT, *BOT.parents):
        for name in ("config", "config.toml"):
            path = directory / name if directory == home else directory / ".cargo" / name
            if path.is_file():
                digest.update(name.encode() + b"\0" + path.read_bytes() + b"\0")
    return digest.hexdigest()


def build():
    messages = output(BOT, "cargo", "build", "--locked", "--release", "--target-dir", "target",
                      "--message-format=json-render-diagnostics")
    for line in messages.splitlines():
        item = json.loads(line)
        if item.get("executable") and item["target"]["name"] == "azbot":
            return Path(item["executable"])
    raise RuntimeError("Cargo did not report the Azbot executable")


def main():
    subprocess.run([BOT / "azalea/fetch.sh"], cwd=ROOT, check=True)
    key = cache_key()
    if key is None:
        return build()

    cache = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "glowberry/azbot"
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    binary = cache / key
    with (cache / (key + ".lock")).open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if cache_key() != key:
            return build()
        if binary.is_file() and os.access(binary, os.X_OK):
            return binary
        result = build()
        if cache_key() != key:
            return result
        with tempfile.TemporaryDirectory(dir=cache) as staging:
            copy = Path(staging) / "azbot"
            shutil.copy(result, copy)
            copy.replace(binary)
        return binary


if __name__ == "__main__":
    print(main())
