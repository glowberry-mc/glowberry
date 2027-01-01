#!/usr/bin/env python3
"""Helper for tools/replays.sh: sharding, input checks, result parsing and summary."""
import itertools
import json
import os
import pathlib
import re
import sys

INCOMPLETE_MARKER = "GLOWBERRY_INCOMPLETE_RECORDING"
# The only words of a script's last error that a public log may show.
CRASHES = {
    "AssertionError", "AttributeError", "BrokenPipeError", "CalledProcessError", "ConnectionRefusedError",
    "ConnectionResetError", "Disconnected", "EOFError", "FileNotFoundError", "IndexError", "KeyError", "OSError",
    "RuntimeError", "StopIteration", "TimeoutError", "TimeoutExpired", "TypeError", "ValueError", "error",
}


def has_nonempty_file(root: pathlib.Path) -> bool:
    for dirpath, _, filenames in os.walk(root, followlinks=True):
        for fn in filenames:
            try:
                if (pathlib.Path(dirpath) / fn).stat().st_size > 0:
                    return True
            except OSError:
                pass
    return False


def cmd_shard(args: list[str]) -> int:
    k, n = int(args[0]), int(args[1])
    items = sorted([(i, *l.rstrip("\n").split("\t")) for i, l in enumerate(sys.stdin)],
                   key=lambda r: (-int(r[2]), r[0]))
    loads, buckets = [0] * n, [[] for _ in range(n)]
    for _, name, w in items:
        s = min(range(n), key=lambda i: loads[i])
        buckets[s].append(name)
        loads[s] += int(w)
    print("\n".join(buckets[k - 1]))
    return 0


def cmd_programs(args: list[str]) -> int:
    pkg, path = args[0], args[1]
    for line in open(path):
        m = json.loads(line)
        if m.get("executable") and m["profile"]["test"]:
            print(pkg, m["executable"])
    return 0


def cmd_check_inputs(args: list[str]) -> int:
    # Print only fixed messages and hardcoded env var keys, never discovered filenames.
    for kv in args:
        k, _, v = kv.partition("=")
        if not v.startswith("/"):
            continue
        p = pathlib.Path(v)
        if not p.exists():
            print(f"missing recording input: {k}")
            return 1
        if p.is_file() and p.stat().st_size == 0:
            print(f"empty recording file: {k}")
            return 1
        if p.is_dir() and not has_nonempty_file(p):
            print(f"empty recording dir: {k}")
            return 1
    return 0


def crash_reason(lines: list[str]) -> str:
    """What stopped a script, and where in our own tools. Never its message, which can quote a recording."""
    scripts = {str(p) for p in pathlib.Path(__file__).resolve().parent.rglob("*.py")}
    reasons, place = [], ""
    for line in lines:
        if line == "Traceback (most recent call last):":
            place = ""
        elif m := re.fullmatch(r'  File "([^"\0]+)", line (\d+), in \S+', line):
            path = os.path.realpath(m.group(1))
            if path in scripts:
                place = f" at {os.path.basename(path)}:{m.group(2)}"
        elif place and (m := re.match(r"(?:\w+\.)*(\w+)(?::|$)", line)) and m.group(1) in CRASHES:
            reasons.append(m.group(1) + place)
            place = ""
    # A script that runs others only says that one of them failed.
    return next((r for r in reversed(reasons) if not r.startswith("CalledProcessError")), "".join(reasons[-1:]))


def cmd_parse_drive(args: list[str]) -> int:
    rc, log_path = int(args[0]), pathlib.Path(args[1])
    lines = [l.rstrip("\r") for l in log_path.read_text(errors="replace").splitlines() if l.strip()]
    m = re.fullmatch(r"DRIVE_RESULT (\d+) (\d+)", lines[-1]) if lines else None
    cases = [cm.group(1) for l in lines if (cm := re.fullmatch(r"FAIL_CASE ([A-Za-z0-9_.:/-]+)", l))]
    if rc == 1 and m and int(m.group(2)) > 0 and len(cases) == int(m.group(2)):
        print("normal_fail\t" + " ".join(cases))
    else:
        reason = crash_reason(lines)
        print(f"crash_fail\tdrive failed (exit {rc}{', ' if reason else ''}{reason})")
    return 0


def cmd_parse_tests(args: list[str]) -> int:
    allow = set(pathlib.Path(args[0]).read_text().splitlines())
    tp = tf = 0
    failed: list[str] = []
    res_re = re.compile(r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed;")
    for spec in args[1:]:
        rc_s, path = spec.split(":", 1)
        rc = int(rc_s)
        lines = pathlib.Path(path).read_text(errors="replace").splitlines()
        if rc != 0 and INCOMPLETE_MARKER in lines:
            print("crash_fail\tincomplete recording")
            return 0
        if rc not in (0, 101):
            print(f"crash_fail\texited {rc}")
            return 0
        idx = next((i for i in range(len(lines) - 1, -1, -1) if res_re.match(lines[i])), None)
        if idx is None:
            print("crash_fail\tincomplete test run")
            return 0
        st, p, f = res_re.match(lines[idx]).groups()
        p, f = int(p), int(f)
        if (rc == 0 and (st != "ok" or f != 0)) or (rc == 101 and (st != "FAILED" or f == 0)):
            print("crash_fail\tinconsistent test result")
            return 0
        tp += p
        tf += f
        if f > 0:
            fi = next((i for i in range(idx - 1, -1, -1) if lines[i] == "failures:"), None)
            matched = ([l[4:] for l in lines[fi + 1:idx] if l.startswith("    ") and l[4:] in allow]
                       if fi is not None else [])
            if len(matched) != f:
                print("crash_fail\tunmatched failure summary")
                return 0
            failed.extend(matched)
    if tp + tf == 0:
        print("config_fail\tran no tests")
    elif tf == 0:
        print("pass\t")
    else:
        print("normal_fail\t" + " ".join(sorted(set(failed))))
    return 0


def cmd_failures(args: list[str]) -> int:
    """What the named tests said before and as they failed, or how a drive's log ends: a few cut lines each, since they can quote a recording."""
    lines = pathlib.Path(args[0]).read_text(errors="replace").splitlines()
    shown = [] if args[1:] else [line for line in lines if line.strip()][-8:]
    for name in args[1:4]:
        start = next((i for i, l in enumerate(lines) if l.startswith(f"thread '{name}' ") and " panicked at " in l), None)
        if start is None:
            continue
        def spoken(rest):
            return itertools.takewhile(lambda l: not l.startswith(("note: run with", "test ", "thread '", "running ")), rest)

        before = [l for l in spoken(reversed(lines[:start])) if l.strip()]
        shown += [*before[11::-1], lines[start], *itertools.islice(spoken(lines[start + 1:]), 8)]
    for line in shown:
        # The bar keeps a line from being taken for a workflow command.
        print("  | " + "".join(c if c.isprintable() else " " for c in line)[:200])
    return 0


def cmd_summary(args: list[str]) -> int:
    label, wall, rdir = args[0], int(args[1]), pathlib.Path(args[2])
    chosen = args[3:]
    valid = {"passed", "unstable", "known", "fixed", "failed"}
    rows = []
    for name in chosen:
        p = rdir / f"{name}.tsv"
        if not p.exists():
            rows.append((name, "failed", 0, 0, "corrupt result: missing file"))
            continue
        lines = p.read_text(errors="replace").splitlines()
        parts = lines[0].split("\t") if len(lines) == 1 else []
        try:
            assert len(parts) == 5 and parts[0] == name and parts[1] in valid
            att, sec = int(parts[2]), int(parts[3])
            assert att >= 0 and sec >= 0 and (parts[1] != "unstable" or att >= 2)
            rows.append((parts[0], parts[1], att, sec, parts[4]))
        except (AssertionError, ValueError):
            rows.append((name, "failed", 0, 0, "corrupt result: invalid row"))

    by = {k: [r for r in rows if r[1] == k] for k in valid}
    partial = [r for r in by["known"] if "[recovered: " in r[4]]
    n_p, n_u, n_k, n_x, n_f = (len(by[k]) for k in ("passed", "unstable", "known", "fixed", "failed"))
    title = f"Nightly replays ({label})" if label else "Nightly replays"
    print(f"\n=== {title}: {n_p} passed, {n_u} unstable, {n_k} known failures, {n_x} newly passing, {n_f} failed (total {len(rows)}, {wall}s) ===")

    sections = [
        ("Unstable (needed retries)", by["unstable"]),
        ("Failed", by["failed"]),
        ("Known failures now passing", by["fixed"]),
        ("Partially recovered known failures", partial),
        ("Known failures", by["known"]),
    ]
    fmt = lambda r: (f"needed {r[2] - 1} retry(s), {r[3]}s" if r[1] == "unstable" else f"{r[3]}s") + (f": {r[4]}" if r[4] else "")
    for heading, items in sections:
        if items:
            print(f"\n{heading} ({len(items)}):\n" + "\n".join(f"  - {r[0]} ({fmt(r)})" for r in items))

    if os.environ.get("GITHUB_ACTIONS") == "true":
        for r in by["unstable"]:
            print(f"::warning::Replay {r[0]} unstable ({r[2] - 1} retry(s)): {r[4]}")
        for r in by["fixed"]:
            print(f"::notice::Known failure {r[0]} now passes ({r[4]}); remove it from tools/replays.sh")
        for r in partial:
            print(f"::notice::Known failure {r[0]} partially recovered ({r[4]}); narrow its list in tools/replays.sh")
        for r in by["failed"]:
            print(f"::error::Replay {r[0]} failed: {r[4]}")

    if sp := os.environ.get("GITHUB_STEP_SUMMARY"):
        out = [
            f"## {title}", "",
            "| Passed | Unstable | Known failures | Newly passing | Failed | Total | Wall |",
            "| ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
            f"| {n_p} | {n_u} | {n_k} | {n_x} | {n_f} | {len(rows)} | {wall}s |",
        ]
        for heading, items in sections:
            if items:
                out += [f"\n### {heading} ({len(items)})\n", *(f"- `{r[0]}` ({fmt(r)})" for r in items)]
        with open(sp, "a") as f:
            f.write("\n".join(out) + "\n")

    return 1 if by["failed"] else 0


COMMANDS = {
    "shard": cmd_shard,
    "programs": cmd_programs,
    "check-inputs": cmd_check_inputs,
    "parse-drive": cmd_parse_drive,
    "parse-tests": cmd_parse_tests,
    "failures": cmd_failures,
    "summary": cmd_summary,
}

if __name__ == "__main__":
    sys.exit(COMMANDS[sys.argv[1]](sys.argv[2:]))
