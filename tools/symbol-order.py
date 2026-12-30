#!/usr/bin/env python3
"""Generate an LLD --symbol-ordering-file for `glowberry` from LLVM PGO profiles.

Regeneration workflow (stock Glowberry, no source changes required):
  1. Build a profile-generating release binary:
       RUSTFLAGS="-C profile-generate=/tmp/gb-pgo" \\
         cargo build --release -p glowberry-server --bin glowberry
  2. Run a representative session (startup, join, play, explore, save, stop)
     against that binary so it writes `*.profraw` files under `/tmp/gb-pgo`.
  3. Build the normal release binary (without `-C profile-generate`):
       cargo build --release -p glowberry-server --bin glowberry
  4. Map the recorded function counts onto the normal binary's exact mangled
     symbols and write `crates/glowberry-server/symbol-order.txt`:
       python3 tools/symbol-order.py target/release/glowberry /tmp/gb-pgo \\
         crates/glowberry-server/symbol-order.txt
  5. Rebuild the release binary (`crates/glowberry-server/build.rs` passes
     `-Wl,--symbol-ordering-file=...` and `-Wl,--no-warn-symbol-ordering`
     automatically on `x86_64-unknown-linux-gnu` release builds).

If `/tmp/gb-pgo` contains phase-labelled files `prof_<NN>_<phase>.profraw`,
symbols are tiered by lifecycle phase (`core_play` -> `save_unload` ->
`worldgen` -> `boot_join` -> `active_play` -> `commands_other`); otherwise all
`*.profraw` files are merged and sorted by descending execution count.
Optional `--extra-symbols` appends symbols observed on faulted pages via
`/proc/<pid>/pagemap` (covering precompiled `std`/`core`/`alloc` sysroot
functions that `-C profile-generate` does not instrument). Passing
`--callgraph-filter` intersects `--extra-symbols` with the static direct call
graph reachable from the PGO-executed symbols (`objdump -d`), keeping real
sysroot/outlined callees while dropping dead neighbours pulled in by Linux
64 KiB `fault_around`.
"""
import argparse
import glob
import os
import re
import subprocess
import sys
from collections import defaultdict


def demangle_batch(syms):
    if not syms:
        return {}
    cleaned = []
    for s in syms:
        c = s.split(";", 1)[1] if ";" in s else s
        c = re.sub(r"\.llvm\.\d+$", "", c)
        cleaned.append(c)
    unique = list(dict.fromkeys(cleaned))
    proc = subprocess.run(
        ["llvm-cxxfilt"],
        input="\n".join(unique) + "\n",
        text=True,
        capture_output=True,
        check=True,
    )
    demangled = proc.stdout.splitlines()
    mapping = {}
    for orig, dm in zip(unique, demangled):
        dm = re.sub(r"::h[0-9a-f]{16}$", "", dm)
        mapping[orig] = dm
    return {s: mapping.get(c, c) for s, c in zip(syms, cleaned)}


def load_profraw_phases(raw_dir):
    prof_files = sorted(glob.glob(os.path.join(raw_dir, "prof_[0-9][0-9]_*.profraw")))
    generic_mode = False
    if not prof_files:
        prof_files = sorted(glob.glob(os.path.join(raw_dir, "*.profraw")))
        generic_mode = True
    if not prof_files:
        sys.exit(f"No *.profraw files found in {raw_dir}")
    raw_fn_phases = defaultdict(dict)
    for pf in prof_files:
        if generic_mode:
            ph = "quiet_play"
        else:
            m = re.match(r"prof_(\d+)_(.+)\.profraw$", os.path.basename(pf))
            if not m:
                continue
            ph = m.group(2)
        out = subprocess.check_output(
            ["llvm-profdata", "show", "--all-functions", "--counts", pf], text=True
        )
        cur_sym = None
        for line in out.splitlines():
            if line.startswith("  ") and not line.startswith("    ") and line.endswith(":"):
                raw = line.strip()[:-1]
                clean = raw.split(";", 1)[1] if ";" in raw else raw
                clean = re.sub(r"\.llvm\.\d+$", "", clean)
                cur_sym = clean
            elif cur_sym and "Block counts:" in line:
                nums = [int(x) for x in re.findall(r"\d+", line)]
                cnt = max(nums) if nums else 0
                if cnt > 0:
                    raw_fn_phases[cur_sym][ph] = raw_fn_phases[cur_sym].get(ph, 0) + cnt
    pgo_dm = demangle_batch(list(raw_fn_phases.keys()))
    fn_phases = defaultdict(dict)
    for raw_sym, ph_map in raw_fn_phases.items():
        dm = pgo_dm.get(raw_sym, raw_sym)
        dst = fn_phases[dm]
        for ph, cnt in ph_map.items():
            dst[ph] = dst.get(ph, 0) + cnt
    return fn_phases


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("binary", help="Normal release `glowberry` ELF binary")
    ap.add_argument("profraw_dir", help="Directory containing `*.profraw` files")
    ap.add_argument("output", help="Destination path for LLD --symbol-ordering-file")
    ap.add_argument(
        "--extra-symbols",
        help="Optional newline-separated extra symbols (e.g. from pagemap/perf for sysroot std/core)",
    )
    ap.add_argument(
        "--callgraph-filter",
        action="store_true",
        help="Restrict --extra-symbols to callees reachable from PGO symbols via objdump -d",
    )
    args = ap.parse_args()

    fn_phases = load_profraw_phases(args.profraw_dir)

    out = subprocess.check_output(["nm", "-S", "--defined-only", args.binary], text=True)
    sym_sizes = defaultdict(int)
    for line in out.splitlines():
        p = line.split()
        if len(p) < 4 or p[2] not in ("t", "T", "w", "W"):
            continue
        sym_sizes[p[3]] += int(p[1], 16)

    dm_map = demangle_batch(list(sym_sizes.keys()))

    core_play = {"quiet_play", "empty"}
    active_play = {"building", "mobs_redstone", "returning"}
    save_phases = {"saving", "player_left"}
    gen_phases = {"generating", "exploring", "second_player"}
    boot_phases = {"first_join", "startup"}

    rows = []
    tier_stats = defaultdict(lambda: [0, 0])
    for raw_sym, sz in sym_sizes.items():
        dm = dm_map.get(raw_sym, raw_sym)
        ph_map = fn_phases.get(dm)
        if not ph_map:
            continue
        core_hits = sum(ph_map.get(p, 0) for p in core_play)
        active_hits = sum(ph_map.get(p, 0) for p in active_play)
        save_hits = sum(ph_map.get(p, 0) for p in save_phases)
        gen_hits = sum(ph_map.get(p, 0) for p in gen_phases)
        boot_hits = sum(ph_map.get(p, 0) for p in boot_phases)
        total_hits = sum(ph_map.values())
        if core_hits > 0:
            tier, key_hits = 0, core_hits
        elif save_hits > 0:
            tier, key_hits = 1, save_hits
        elif gen_hits > 0:
            tier, key_hits = 2, gen_hits
        elif boot_hits > 0:
            tier, key_hits = 3, boot_hits
        elif active_hits > 0:
            tier, key_hits = 4, active_hits
        else:
            tier, key_hits = 5, total_hits
        rows.append((tier, -key_hits, -total_hits, raw_sym))
        tier_stats[tier][0] += 1
        tier_stats[tier][1] += sz

    rows.sort()
    emitted = [sym for _, _, _, sym in rows]
    seen = set(emitted)
    extra_count = 0
    extra_bytes = 0
    if args.extra_symbols:
        raw_extra = []
        with open(args.extra_symbols) as ef:
            for line in ef:
                sym = line.strip()
                if sym and sym not in seen and sym in sym_sizes:
                    raw_extra.append(sym)
        if args.callgraph_filter and raw_extra:
            pmap_set = set(raw_extra)
            hdr_re = re.compile(r"^([0-9a-f]+) <([^>]+)>:$")
            tgt_re = re.compile(
                r"\b(?:call|jmp|jne|je|ja|jb|jg|jl|jge|jle|jae|jbe|js|jns)\s+[0-9a-f]+\s+<([^>+]+)"
            )
            edges = defaultdict(set)
            cur = None
            proc = subprocess.Popen(
                ["objdump", "-d", "--no-show-raw-insn", args.binary],
                stdout=subprocess.PIPE,
                text=True,
            )
            for line in proc.stdout:
                if line and line[0] != " ":
                    m = hdr_re.match(line)
                    cur = m.group(2) if m else None
                elif cur is not None:
                    m = tgt_re.search(line)
                    if m and m.group(1) != cur:
                        edges[cur].add(m.group(1))
            proc.wait()
            frontier = list(seen) + [
                s
                for s in pmap_set
                if s in ("_start", "main", "_init", "frame_dummy")
                or s.startswith(("_ZN3std2rt", "_RNvNtCs"))
            ]
            filtered = []
            visited = set(seen)
            for _ in range(12):
                nxt = []
                for u in frontier:
                    for v in edges.get(u, ()):
                        if v not in visited and v in pmap_set:
                            visited.add(v)
                            filtered.append(v)
                            nxt.append(v)
                if not nxt:
                    break
                frontier = nxt
            raw_extra = filtered
        for sym in raw_extra:
            if sym not in seen:
                seen.add(sym)
                emitted.append(sym)
                extra_count += 1
                extra_bytes += sym_sizes[sym]

    os.makedirs(os.path.dirname(os.path.abspath(args.output)), exist_ok=True)
    with open(args.output, "w") as f:
        for sym in emitted:
            f.write(sym + "\n")

    total_text = sum(sym_sizes.values())
    ordered_bytes = sum(v[1] for v in tier_stats.values()) + extra_bytes
    print(f"Wrote {len(emitted)} symbols ({ordered_bytes/1048576:.2f} / {total_text/1048576:.2f} MiB) -> {args.output}")
    if extra_count:
        print(f"  extra (pagemap/std): {extra_count:5d} funcs  {extra_bytes/1048576:5.2f} MiB")
    names = {
        0: "core_play",
        1: "save_unload",
        2: "worldgen",
        3: "boot_join",
        4: "active_play",
        5: "commands_other",
    }
    for t in sorted(tier_stats):
        cnt, b = tier_stats[t]
        print(f"  tier {t} ({names[t]:<14}): {cnt:5d} funcs  {b/1048576:5.2f} MiB")


if __name__ == "__main__":
    main()
