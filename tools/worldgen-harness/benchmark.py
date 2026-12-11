#!/usr/bin/env python3
"""Measure the normal generation pipeline in fresh worlds on Linux."""

import argparse
import os
from pathlib import Path
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from time import monotonic


def measure(server, seed, workers, radius):
    with TemporaryDirectory(prefix="glowberry-worldgen-bench-", dir="/tmp") as tmp:
        env = os.environ | {
            "GLOWBERRY_EULA": "true",
            "GLOWBERRY_LEVEL_TYPE": "normal",
            "GLOWBERRY_ONLINE_MODE": "false",
            "GLOWBERRY_SEED": str(seed),
            "GLOWBERRY_WORLD": str(Path(tmp) / "world"),
            "GLOWBERRY_WORLDGEN_THREADS": str(workers),
        }
        if "GLOWBERRY_DATA_DIR" not in env and "GLOWBERRY_SERVER_JAR" not in env:
            env["GLOWBERRY_DATA_DIR"] = str(Path(__file__).resolve().parents[2] / "data/generated")
        bounds = [str(-radius)] * 2 + [str(radius)] * 2
        start = monotonic()
        with open(Path(tmp) / "server.log", "w+") as log:
            child = subprocess.Popen(
                [server, "pregen", *bounds], env=env, cwd=tmp,
                stdout=log, stderr=subprocess.STDOUT,
            )
            try:
                _, status, cpu = os.wait4(child.pid, 0)
            except KeyboardInterrupt:
                child.kill()
                child.wait()
                raise
            child.returncode = os.waitstatus_to_exitcode(status)
            if child.returncode:
                log.seek(0)
                raise SystemExit(f"{server} exited with {child.returncode}\n{log.read()}")
        # Linux wait4 sums scheduled user and system CPU time from all
        # server threads, including workers that shut down before the main one.
        wall = monotonic() - start
        chunks = (2 * radius + 1) ** 2
        return (cpu.ru_utime + cpu.ru_stime) * 1000 / chunks, chunks / wall, cpu.ru_maxrss / 1024


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", nargs="+", type=Path)
    parser.add_argument("--radius", type=int, default=20)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--seeds", type=int, nargs="+", default=[42, 12345])
    parser.add_argument("--workers", type=int, nargs="+", default=[1, 2])
    args = parser.parse_args()
    if args.radius < 0 or args.runs < 1 or any(n < 1 for n in args.workers):
        parser.error("radius must be non-negative and runs and workers positive")
    servers = [path.resolve(strict=True) for path in args.server]

    for seed in args.seeds:
        for workers in args.workers:
            readings = {server: [] for server in servers}
            for trial in range(args.runs):
                order = servers if trial % 2 == 0 else reversed(servers)
                for server in order:
                    cpu, throughput, peak = measure(server, seed, workers, args.radius)
                    readings[server].append((cpu, throughput, peak))
                    print(
                        f"{server} seed {seed} workers {workers} run {trial + 1}"
                        f"   {cpu:.2f} CPU ms/chunk   {throughput:.2f} chunks/s"
                        f"   {peak:.1f} MiB peak RSS",
                        flush=True,
                    )
            for server, samples in readings.items():
                cpu, throughput, peak = (median(values) for values in zip(*samples))
                print(
                    f"{server} seed {seed} workers {workers} median"
                    f"   {cpu:.2f} CPU ms/chunk   {throughput:.2f} chunks/s"
                    f"   {peak:.1f} MiB peak RSS",
                    flush=True,
                )


if __name__ == "__main__":
    main()
