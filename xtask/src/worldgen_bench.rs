//! Repeatable benchmark for fresh decorated Overworld generation:
//! native multithreaded, native single-threaded and wasm32-wasip1.

use std::{path::Path, process::Command};

use serde_json::Value;

use crate::{Result, generated_data_dir, workspace_root};

const USAGE: &str = "usage: cargo xtask worldgen-bench [--runs N] [--seed N] [--radius N] [--threads N] [--native-only] [--wasm-only] [--wasm-runtime node|wasmtime] [--verify-hash HEX] [--stages]";

#[derive(Clone, Copy, PartialEq, Eq)]
enum WasmRuntime {
    Node,
    Wasmtime,
}

struct Sample {
    init_ms: f64,
    first_ms: f64,
    all_ms: f64,
    rss_mib: f64,
    peak_rss_mib: f64,
    chunk_heap_mib: f64,
    terrain_ms: f64,
    begin_ms: f64,
    decorate_ms: f64,
    shapes_ms: f64,
    light_ms: f64,
    populate_ms: f64,
    hash: Option<String>,
}

pub fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut runs: usize = 5;
    let mut seed: i64 = 42;
    let mut radius: i32 = 7;
    let mut threads: Option<usize> = None;
    let mut native_only = false;
    let mut wasm_only = false;
    let mut wasm_runtime = WasmRuntime::Node;
    let mut verify_hash: Option<String> = None;
    let mut show_stages = true;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => {
                runs = args.next().ok_or("--runs needs a count")?.parse()?;
                if runs == 0 {
                    return Err("--runs must be at least 1".into());
                }
            }
            "--seed" => seed = args.next().ok_or("--seed needs an integer")?.parse()?,
            "--radius" => radius = args.next().ok_or("--radius needs an integer")?.parse()?,
            "--threads" => {
                threads = Some(args.next().ok_or("--threads needs an integer")?.parse()?);
            }
            "--native-only" => native_only = true,
            "--wasm-only" => wasm_only = true,
            "--wasm-runtime" => {
                wasm_runtime = match args.next().as_deref() {
                    Some("node") => WasmRuntime::Node,
                    Some("wasmtime") => WasmRuntime::Wasmtime,
                    _ => return Err("--wasm-runtime needs node or wasmtime".into()),
                };
            }
            "--verify-hash" => {
                verify_hash = Some(args.next().ok_or("--verify-hash needs a hex string")?);
            }
            "--stages" => show_stages = true,
            "--no-stages" => show_stages = false,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown option {other}\n{USAGE}").into()),
        }
    }

    if native_only && wasm_only {
        return Err("cannot combine --native-only and --wasm-only".into());
    }

    let root = workspace_root();
    let target = root.join("target");
    let content = target.join("glowberry-content");
    let data = generated_data_dir()?;

    let binary = target.join("release/glowberry");
    if !wasm_only {
        let status = Command::new("cargo")
            .current_dir(&root)
            .args(["build", "--release", "-p", "glowberry-server"])
            .status()?;
        if !status.success() {
            return Err("building glowberry-server failed".into());
        }

        // Pre-bake content images once before any timed run so trials exclude baking.
        let status = Command::new(&binary)
            .arg("bake")
            .env("GLOWBERRY_CACHE", &content)
            .env("GLOWBERRY_DATA_DIR", &data)
            .env("GLOWBERRY_EULA", "true")
            .status()?;
        if !status.success() {
            return Err("baking content images failed".into());
        }
    }

    let first_chunks = (2 * radius.min(2) + 1).pow(2);
    let total_chunks = (2 * radius + 1).pow(2);
    println!(
        "Overworld worldgen benchmark: seed={seed}, radius={radius} (first {first_chunks}, all {total_chunks}), runs={runs}"
    );
    println!();

    if !wasm_only {
        let mut multi_samples = Vec::with_capacity(runs);
        let mut multi_threads = 0usize;
        for _ in 0..runs {
            let mut cmd = Command::new(&binary);
            cmd.args([
                "worldgen-bench",
                "--mode",
                "multi",
                "--seed",
                &seed.to_string(),
                "--radius",
                &radius.to_string(),
                "--json",
            ])
            .env("GLOWBERRY_CACHE", &content)
            .env("GLOWBERRY_DATA_DIR", &data)
            .env("GLOWBERRY_EULA", "true");
            if let Some(t) = threads {
                cmd.args(["--threads", &t.to_string()]);
            }
            let json = run_json(&mut cmd)?;
            multi_threads = json["threads"].as_u64().unwrap_or(0) as usize;
            multi_samples.push(parse_native_sample(&json));
        }
        print_summary(
            &format!("native-multi ({multi_threads}T)"),
            &multi_samples,
            first_chunks,
            total_chunks,
            false,
        );

        let mut single_samples = Vec::with_capacity(runs);
        let mut reference_hash: Option<String> = None;
        for run_idx in 0..runs {
            let mut cmd = Command::new(&binary);
            cmd.args([
                "worldgen-bench",
                "--mode",
                "single",
                "--seed",
                &seed.to_string(),
                "--radius",
                &radius.to_string(),
                "--stages",
                "--json",
            ])
            .env("GLOWBERRY_CACHE", &content)
            .env("GLOWBERRY_DATA_DIR", &data)
            .env("GLOWBERRY_EULA", "true");
            if run_idx == 0 || verify_hash.is_some() {
                cmd.arg("--hash");
            }
            if let Some(expected) = &verify_hash {
                cmd.args(["--verify-hash", expected]);
            }
            let json = run_json(&mut cmd)?;
            let sample = parse_native_sample(&json);
            if let Some(h) = &sample.hash {
                if let Some(prev) = &reference_hash {
                    if prev != h {
                        return Err(format!("non-deterministic native hash: {prev} vs {h}").into());
                    }
                } else {
                    reference_hash = Some(h.clone());
                }
            }
            single_samples.push(sample);
        }
        print_summary(
            "native-single (1T)",
            &single_samples,
            first_chunks,
            total_chunks,
            show_stages,
        );
        if let Some(h) = reference_hash {
            println!("  golden hash (all): {h}");
        }
        println!();
    }

    if !native_only {
        let wasm_dir = root.join("tools/worldgen-wasm-bench");
        let wasm_target = target.join("worldgen-wasm-bench");
        let status = Command::new("cargo")
            .current_dir(&wasm_dir)
            .args([
                "build",
                "--release",
                "--target",
                "wasm32-wasip1",
                "--target-dir",
            ])
            .arg(&wasm_target)
            .env("GLOWBERRY_DATA_DIR", &data)
            .status()?;
        if !status.success() {
            return Err("building tools/worldgen-wasm-bench for wasm32-wasip1 failed".into());
        }
        let wasm_bin = wasm_target.join("wasm32-wasip1/release/worldgen-wasm-bench.wasm");
        bake_wasm(wasm_runtime, &wasm_bin, &content, &data)?;

        let mut wasm_samples = Vec::with_capacity(runs);
        let mut wasm_hash: Option<String> = None;
        for run_idx in 0..runs {
            let hash_flag = run_idx == 0;
            let json = run_wasm(wasm_runtime, &wasm_bin, &content, seed, radius, hash_flag)?;
            let sample = parse_wasm_sample(&json);
            if let Some(h) = &sample.hash
                && !h.is_empty()
            {
                wasm_hash = Some(h.clone());
            }
            wasm_samples.push(sample);
        }
        let label = match wasm_runtime {
            WasmRuntime::Node => "wasm32-wasip1 (node)",
            WasmRuntime::Wasmtime => "wasm32-wasip1 (wasmtime)",
        };
        print_summary(
            label,
            &wasm_samples,
            first_chunks,
            total_chunks,
            show_stages,
        );
        if let Some(h) = wasm_hash {
            println!("  wasm blocks+light hash: {h}");
        }
    }

    Ok(())
}

fn bake_wasm(
    runtime: WasmRuntime,
    wasm_bin: &Path,
    cache_dir: &Path,
    data_dir: &Path,
) -> Result<()> {
    let wasm_args = [
        "worldgen-wasm-bench",
        "--bake",
        "--cache",
        "/cache",
        "--data",
        "/data",
    ];
    let status = match runtime {
        WasmRuntime::Node => {
            let script = r#"
import { readFileSync } from 'node:fs';
import { WASI } from 'node:wasi';
const [wasmPath, cacheDir, dataDir, ...args] = process.argv.slice(1);
const wasi = new WASI({
  version: 'preview1',
  args,
  preopens: { '/cache': cacheDir, '/data': dataDir },
});
const wasm = await WebAssembly.compile(readFileSync(wasmPath));
const instance = await WebAssembly.instantiate(wasm, wasi.getImportObject());
wasi.start(instance);
"#;
            Command::new("node")
                .args(["--input-type=module", "-e", script])
                .arg(wasm_bin)
                .arg(cache_dir)
                .arg(data_dir)
                .args(wasm_args)
                .status()?
        }
        WasmRuntime::Wasmtime => Command::new("wasmtime")
            .arg("run")
            .arg("--dir")
            .arg(format!("{}::/cache", cache_dir.display()))
            .arg("--dir")
            .arg(format!("{}::/data", data_dir.display()))
            .arg(wasm_bin)
            .args(&wasm_args[1..])
            .status()?,
    };
    if !status.success() {
        return Err(format!("baking wasm content images exited with {status}").into());
    }
    Ok(())
}

fn run_wasm(
    runtime: WasmRuntime,
    wasm_bin: &Path,
    cache_dir: &Path,
    seed: i64,
    radius: i32,
    hash: bool,
) -> Result<Value> {
    let mut wasm_args = vec![
        "worldgen-wasm-bench".to_owned(),
        "--seed".to_owned(),
        seed.to_string(),
        "--radius".to_owned(),
        radius.to_string(),
        "--cache".to_owned(),
        "/cache".to_owned(),
    ];
    if hash {
        wasm_args.push("--hash".to_owned());
    }
    match runtime {
        WasmRuntime::Node => {
            let script = r#"
import { readFileSync } from 'node:fs';
import { WASI } from 'node:wasi';
const [wasmPath, cacheDir, ...args] = process.argv.slice(1);
const wasi = new WASI({
  version: 'preview1',
  args,
  preopens: { '/cache': cacheDir },
});
const wasm = await WebAssembly.compile(readFileSync(wasmPath));
const instance = await WebAssembly.instantiate(wasm, wasi.getImportObject());
wasi.start(instance);
"#;
            let mut cmd = Command::new("node");
            cmd.args(["--input-type=module", "-e", script])
                .arg(wasm_bin)
                .arg(cache_dir)
                .args(&wasm_args);
            run_json(&mut cmd)
        }
        WasmRuntime::Wasmtime => {
            let mut cmd = Command::new("wasmtime");
            cmd.arg("run")
                .arg("--dir")
                .arg(format!("{}::/cache", cache_dir.display()))
                .arg(wasm_bin)
                .args(&wasm_args[1..]);
            run_json(&mut cmd)
        }
    }
}

fn run_json(cmd: &mut Command) -> Result<Value> {
    let output = cmd.output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "benchmark exited with {}:\n{stdout}\n{stderr}",
            output.status
        )
        .into());
    }
    let stdout = String::from_utf8(output.stdout)?;
    let line = stdout
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with('{'))
        .ok_or_else(|| format!("no JSON output from benchmark:\n{stdout}"))?;
    Ok(serde_json::from_str(line)?)
}

fn parse_native_sample(v: &Value) -> Sample {
    let mib = |key: &str| v[key].as_f64().unwrap_or(0.0) / (1024.0 * 1024.0);
    let stages = &v["stages"];
    Sample {
        init_ms: v["init_ms"].as_f64().unwrap_or(0.0),
        first_ms: v["first_ms"].as_f64().unwrap_or(0.0),
        all_ms: v["all_ms"].as_f64().unwrap_or(0.0),
        rss_mib: mib("rss_bytes"),
        peak_rss_mib: mib("peak_rss_bytes"),
        chunk_heap_mib: mib("chunk_heap_bytes"),
        terrain_ms: stages["terrain_ms"].as_f64().unwrap_or(0.0),
        begin_ms: stages["begin_structures_ms"].as_f64().unwrap_or(0.0),
        decorate_ms: stages["decorate_ms"].as_f64().unwrap_or(0.0),
        shapes_ms: stages["shapes_ms"].as_f64().unwrap_or(0.0),
        light_ms: stages["light_ms"].as_f64().unwrap_or(0.0),
        populate_ms: stages["populate_ms"].as_f64().unwrap_or(0.0),
        hash: v["hashes"]["all"].as_str().map(str::to_owned),
    }
}

fn parse_wasm_sample(v: &Value) -> Sample {
    let mem_mib = v["wasm_memory_bytes"].as_f64().unwrap_or(0.0) / (1024.0 * 1024.0);
    let stages = &v["stages"];
    Sample {
        init_ms: v["init_ms"].as_f64().unwrap_or(0.0),
        first_ms: v["first_ms"].as_f64().unwrap_or(0.0),
        all_ms: v["all_ms"].as_f64().unwrap_or(0.0),
        rss_mib: mem_mib,
        peak_rss_mib: mem_mib,
        chunk_heap_mib: 0.0,
        terrain_ms: stages["terrain_ms"].as_f64().unwrap_or(0.0),
        begin_ms: stages["begin_structures_ms"].as_f64().unwrap_or(0.0),
        decorate_ms: stages["decorate_ms"].as_f64().unwrap_or(0.0),
        shapes_ms: 0.0,
        light_ms: stages["light_ms"].as_f64().unwrap_or(0.0),
        populate_ms: 0.0,
        hash: v["hash"].as_str().map(str::to_owned),
    }
}

fn stats(values: impl Iterator<Item = f64>) -> (f64, f64, f64) {
    let mut v: Vec<f64> = values.collect();
    v.sort_by(f64::total_cmp);
    let min = v[0];
    let max = *v.last().unwrap();
    let mid = v.len() / 2;
    let median = if v.len() % 2 == 1 {
        v[mid]
    } else {
        (v[mid - 1] + v[mid]) * 0.5
    };
    (median, min, max)
}

fn print_summary(
    label: &str,
    samples: &[Sample],
    first_chunks: i32,
    total_chunks: i32,
    show_stages: bool,
) {
    let (init_med, init_min, init_max) = stats(samples.iter().map(|s| s.init_ms));
    let (first_med, first_min, first_max) = stats(samples.iter().map(|s| s.first_ms));
    let (all_med, all_min, all_max) = stats(samples.iter().map(|s| s.all_ms));
    let (rss_med, _, _) = stats(samples.iter().map(|s| s.rss_mib));
    let (peak_med, peak_min, peak_max) = stats(samples.iter().map(|s| s.peak_rss_mib));
    let (heap_med, _, _) = stats(samples.iter().map(|s| s.chunk_heap_mib));

    println!("{label}:");
    println!("  init:       {init_med:8.1} ms  [{init_min:.1} .. {init_max:.1}]");
    println!("  first {first_chunks:<3}:  {first_med:8.1} ms  [{first_min:.1} .. {first_max:.1}]");
    println!("  all {total_chunks:<4}:   {all_med:8.1} ms  [{all_min:.1} .. {all_max:.1}]");
    if heap_med > 0.0 {
        println!(
            "  memory:     rss={rss_med:.1} MiB  peak_rss={peak_med:.1} MiB [{peak_min:.1} .. {peak_max:.1}]  chunks={heap_med:.1} MiB"
        );
    } else {
        println!("  memory:     wasm_linear={peak_med:.1} MiB [{peak_min:.1} .. {peak_max:.1}]");
    }
    if show_stages {
        let (t, _, _) = stats(samples.iter().map(|s| s.terrain_ms));
        let (b, _, _) = stats(samples.iter().map(|s| s.begin_ms));
        let (d, _, _) = stats(samples.iter().map(|s| s.decorate_ms));
        let (sh, _, _) = stats(samples.iter().map(|s| s.shapes_ms));
        let (l, _, _) = stats(samples.iter().map(|s| s.light_ms));
        let (p, _, _) = stats(samples.iter().map(|s| s.populate_ms));
        println!(
            "  stages med: terrain={t:.1}ms  begin_struct={b:.1}ms  decorate={d:.1}ms  shapes={sh:.1}ms  light={l:.1}ms  populate={p:.1}ms"
        );
    }
}

const PREGEN_USAGE: &str = "usage: cargo xtask pregen-bench [--threads 1,2,4,8] [--runs N] [--seed N] [--warmup-blocks N] [--centre-x N] [--centre-z N] [--radius-blocks N]";

pub fn run_pregen(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut thread_counts: Vec<usize> = vec![1, 2, 4, 8];
    let mut runs: usize = 3;
    let mut seed: i64 = 114_862_964_781_274_189;
    let mut warmup_blocks: i32 = 512;
    let mut centre_x: i32 = 1_000_000;
    let mut centre_z: i32 = 1_000_000;
    let mut radius_blocks: i32 = 1024;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--threads" => {
                let list = args
                    .next()
                    .ok_or("--threads needs a comma-separated list")?;
                thread_counts = list
                    .split(',')
                    .map(|s| s.trim().parse::<usize>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                if thread_counts.is_empty() || thread_counts.contains(&0) {
                    return Err("--threads must list positive counts".into());
                }
            }
            "--runs" => {
                runs = args.next().ok_or("--runs needs a count")?.parse()?;
                if runs == 0 {
                    return Err("--runs must be at least 1".into());
                }
            }
            "--seed" => seed = args.next().ok_or("--seed needs an integer")?.parse()?,
            "--warmup-blocks" => {
                warmup_blocks = args
                    .next()
                    .ok_or("--warmup-blocks needs an integer")?
                    .parse()?;
            }
            "--centre-x" => {
                centre_x = args.next().ok_or("--centre-x needs an integer")?.parse()?;
            }
            "--centre-z" => {
                centre_z = args.next().ok_or("--centre-z needs an integer")?.parse()?;
            }
            "--radius-blocks" => {
                radius_blocks = args
                    .next()
                    .ok_or("--radius-blocks needs an integer")?
                    .parse()?;
            }
            "-h" | "--help" => {
                println!("{PREGEN_USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown option {other}\n{PREGEN_USAGE}").into()),
        }
    }

    let root = workspace_root();
    let target = root.join("target");
    let content = target.join("glowberry-content");
    let data = generated_data_dir()?;
    let binary = target.join("release/glowberry");

    let status = Command::new("cargo")
        .current_dir(&root)
        .args(["build", "--release", "-p", "glowberry-server"])
        .status()?;
    if !status.success() {
        return Err("building glowberry-server failed".into());
    }

    let status = Command::new(&binary)
        .arg("bake")
        .env("GLOWBERRY_CACHE", &content)
        .env("GLOWBERRY_DATA_DIR", &data)
        .env("GLOWBERRY_EULA", "true")
        .status()?;
    if !status.success() {
        return Err("baking content images failed".into());
    }

    println!(
        "Native pregen benchmark: seed={seed}, warmup={warmup_blocks}b at (0,0), timed={radius_blocks}b at ({centre_x},{centre_z}), runs={runs}"
    );
    println!(
        "| Threads | Chunks/s (med [range]) | Elapsed (ms) | CPU (ms) | Peak RSS | Settled RSS | Written |"
    );
    println!("|---|---|---|---|---|---|---|");

    for threads in thread_counts {
        let mut rates = Vec::with_capacity(runs);
        let mut elapsed = Vec::with_capacity(runs);
        let mut cpus = Vec::with_capacity(runs);
        let mut peaks = Vec::with_capacity(runs);
        let mut settled = Vec::with_capacity(runs);
        let mut written = Vec::with_capacity(runs);

        for _ in 0..runs {
            let output = Command::new(&binary)
                .args([
                    "pregen-bench",
                    "--seed",
                    &seed.to_string(),
                    "--threads",
                    &threads.to_string(),
                    "--warmup-blocks",
                    &warmup_blocks.to_string(),
                    "--centre-x",
                    &centre_x.to_string(),
                    "--centre-z",
                    &centre_z.to_string(),
                    "--radius-blocks",
                    &radius_blocks.to_string(),
                    "--json",
                ])
                .env("GLOWBERRY_CACHE", &content)
                .env("GLOWBERRY_DATA_DIR", &data)
                .env("GLOWBERRY_EULA", "true")
                .output()?;
            if !output.status.success() {
                return Err(format!(
                    "pregen-bench failed:\n{}",
                    String::from_utf8_lossy(&output.stderr)
                )
                .into());
            }
            let stdout = String::from_utf8(output.stdout)?;
            let line = stdout
                .lines()
                .rev()
                .find(|l| l.starts_with('{'))
                .ok_or("no JSON output from glowberry pregen-bench")?;
            let json: Value = serde_json::from_str(line)?;
            rates.push(json["chunks_per_sec"].as_f64().unwrap_or(0.0));
            elapsed.push(json["elapsed_ms"].as_f64().unwrap_or(0.0));
            cpus.push(json["cpu_ms"].as_f64().unwrap_or(0.0));
            peaks.push(json["peak_rss_bytes"].as_f64().unwrap_or(0.0) / (1024.0 * 1024.0));
            settled.push(json["settled_rss_bytes"].as_f64().unwrap_or(0.0) / (1024.0 * 1024.0));
            written.push(json["bytes_written"].as_f64().unwrap_or(0.0) / (1024.0 * 1024.0));
        }

        let (rate_med, rate_min, rate_max) = stats(rates.into_iter());
        let (el_med, _, _) = stats(elapsed.into_iter());
        let (cpu_med, _, _) = stats(cpus.into_iter());
        let (peak_med, _, _) = stats(peaks.into_iter());
        let (set_med, _, _) = stats(settled.into_iter());
        let (wr_med, _, _) = stats(written.into_iter());
        println!(
            "| {threads} | {rate_med:.1} [{rate_min:.1}..{rate_max:.1}] | {el_med:.1} | {cpu_med:.1} | {peak_med:.1} MiB | {set_med:.1} MiB | {wr_med:.2} MiB |"
        );
    }
    Ok(())
}
