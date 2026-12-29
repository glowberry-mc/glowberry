"""Run two modes at a time and keep each mode's output together in Actions."""

from concurrent.futures import ThreadPoolExecutor, as_completed
import os
from queue import SimpleQueue
import shutil
import subprocess
import sys
import tempfile
import time


# Remote also uses the two ports above its game port. End inherits the same env.
base = int(os.environ.get("GLOWBERRY_TEST_PORT", 25650))
ports = SimpleQueue()
ports.put(base)
ports.put(base + 3)


def run(mode, log):
    port = ports.get()
    try:
        server = "e2e-bin/glowberry-timber" if mode == "timber" else "e2e-bin/glowberry"
        print(f"Starting {mode}", flush=True)
        start = time.monotonic()
        result = subprocess.run(
            # The longest mode takes about 75 seconds. Stop a stuck one so its log is shown.
            ["timeout", "-k", "30", "600", "tools/azbot/run-e2e.sh", mode, server, "tools/azbot/target/release/azbot"],
            env=dict(os.environ, GLOWBERRY_TEST_PORT=str(port)),
            stdout=log, stderr=subprocess.STDOUT,
        )
        return result.returncode, time.monotonic() - start
    finally:
        ports.put(port)


modes = os.environ["BOT_MODES"].split()
if not modes:
    sys.exit("No bot modes selected")
failed = []
with ThreadPoolExecutor(max_workers=2) as pool:
    logs = {}
    for mode in modes:
        log = tempfile.TemporaryFile()
        logs[pool.submit(run, mode, log)] = mode, log
    for future in as_completed(logs):
        mode, log = logs[future]
        status, elapsed = future.result()
        print(f"::group::{mode} ({elapsed:.1f}s)", flush=True)
        with log:
            log.seek(0)
            shutil.copyfileobj(log, sys.stdout.buffer)
        print()  # Commands need their own line, even after a cut-off log.
        if status:
            failed.append(mode)
            print(f"::error title=e2e ({mode})::Bot mode {mode} failed")
        print("::endgroup::", flush=True)
if failed:
    sys.exit("Failed modes: " + " ".join(failed))
