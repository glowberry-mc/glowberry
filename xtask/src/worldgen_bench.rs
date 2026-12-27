//! Repeatable benchmark for fresh decorated Overworld generation:
//! native multithreaded, native single-threaded and wasm32-wasip1.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::{Value, json};

use crate::{Result, generated_data_dir, workspace_root};

const USAGE: &str = "usage: cargo xtask worldgen-bench [--runs N] [--seed N] [--radius N] [--threads N] [--native-only] [--wasm-only] [--wasm-runtime node|wasmtime] [--verify-hash HEX] [--verify-wasm-hash HEX] [--stages]";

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
    let mut verify_wasm_hash: Option<String> = None;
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
            "--verify-wasm-hash" => {
                verify_wasm_hash =
                    Some(args.next().ok_or("--verify-wasm-hash needs a hex string")?);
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

    if native_only && verify_wasm_hash.is_some() {
        return Err("--verify-wasm-hash requires a WASI run".into());
    }
    if wasm_only
        && let Some(expected) = verify_hash.take()
        && verify_wasm_hash.replace(expected).is_some()
    {
        return Err("supply only one expected WASI digest with --wasm-only".into());
    }

    let root = workspace_root();
    let target = root.join("target");
    let content = target.join("glowberry-content");
    let data = generated_data_dir()?;

    let binary = target.join("release/glowberry");
    if !wasm_only {
        let status = Command::new("cargo")
            .current_dir(&root)
            .args([
                "build",
                "--release",
                "-p",
                "glowberry-server",
                "--target-dir",
            ])
            .arg(&target)
            .status()?;
        if !status.success() {
            return Err("building glowberry-server failed".into());
        }

        // Pre-bake content images once before any timed run so trials exclude baking.
        let status = Command::new(&binary)
            .current_dir(&target)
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
                "--locked",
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
        std::fs::create_dir_all(&content)?;
        println!(
            "WASI uses flat chunk arrays and omits promotion, shape updates, population, scheduled ticks and structure entities."
        );

        // WASI linear memory cannot shrink after baking. Start each sample in a fresh instance.
        let wasm = || wasm_command(wasm_runtime, &wasm_bin, &content, &data);
        if !wasm().arg("--bake").status()?.success() {
            return Err("baking WASI content images failed".into());
        }
        let mut wasm_samples = Vec::with_capacity(runs);
        let mut wasm_hash: Option<String> = None;
        for _ in 0..runs {
            let json = run_json(wasm().args([
                "--seed",
                &seed.to_string(),
                "--radius",
                &radius.to_string(),
                "--hash",
            ]))?;
            let sample = parse_wasm_sample(&json);
            let actual = sample
                .hash
                .as_deref()
                .filter(|h| !h.is_empty())
                .ok_or("missing WASI blocks and light digest")?;
            if let Some(expected) = verify_wasm_hash.as_ref().or(wasm_hash.as_ref())
                && actual != expected
            {
                return Err(format!(
                    "WASI blocks and light hash mismatch, expected {expected}, got {actual}"
                )
                .into());
            }
            wasm_hash = Some(actual.to_owned());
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

fn wasm_command(
    runtime: WasmRuntime,
    wasm_bin: &Path,
    cache_dir: &Path,
    data_dir: &Path,
) -> Command {
    match runtime {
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
process.exitCode = wasi.start(instance);
"#;
            let mut cmd = Command::new("node");
            cmd.args(["--input-type=module", "-e", script])
                .arg(wasm_bin)
                .arg(cache_dir)
                .arg(data_dir)
                .arg("worldgen-wasm-bench");
            cmd
        }
        WasmRuntime::Wasmtime => {
            let mut cmd = Command::new("wasmtime");
            cmd.arg("run")
                .arg("--dir")
                .arg(format!("{}::/cache", cache_dir.display()))
                .arg("--dir")
                .arg(format!("{}::/data", data_dir.display()))
                .arg(wasm_bin);
            cmd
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
        let (l, _, _) = stats(samples.iter().map(|s| s.light_ms));
        print!("  stages med: terrain={t:.1}ms  begin_struct={b:.1}ms  decorate={d:.1}ms");
        if heap_med > 0.0 {
            let (sh, _, _) = stats(samples.iter().map(|s| s.shapes_ms));
            let (p, _, _) = stats(samples.iter().map(|s| s.populate_ms));
            println!("  shapes={sh:.1}ms  light={l:.1}ms  populate={p:.1}ms");
        } else {
            println!("  light={l:.1}ms");
        }
    }
}

const PREGEN_USAGE: &str = "usage: cargo xtask pregen-bench [--preset far] [--binary PATH] [--json-out FILE] [--fingerprint | --record-reference FILE | --check-reference FILE] [--threads 1,2,4,8] [--runs N] [--seed N] [--warmup-blocks N] [--centre-x N] [--centre-z N] [--radius-blocks N]";

// The leaf may not exist yet. Resolve symlinks in its parent before
// comparing destinations, and refuse dangling symlinks at the leaf.
fn destination(path: &Path) -> Result<PathBuf> {
    match path.symlink_metadata() {
        Ok(_) => Ok(path.canonicalize()?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let name = path.file_name().ok_or("expected a file name")?;
            let parent = Path::new(".").join(path.parent().unwrap());
            Ok(parent.canonicalize()?.join(name))
        }
        Err(error) => Err(error.into()),
    }
}

fn check_files(reference: &str, record: bool, output: Option<&str>) -> Result<()> {
    let reference = destination(Path::new(reference))?;
    if record && reference.try_exists()? {
        return Err(format!("reference {} already exists", reference.display()).into());
    }
    if let Some(output) = output {
        let output = destination(Path::new(output))?;
        let collision = reference == output;
        #[cfg(unix)]
        let collision = collision || {
            use std::os::unix::fs::MetadataExt;
            matches!((reference.metadata(), output.metadata()), (Ok(a), Ok(b))
                if (a.dev(), a.ino()) == (b.dev(), b.ino()))
        };
        if collision {
            return Err("use different files for the reference and JSON results".into());
        }
    }
    Ok(())
}

// Cargo sets the workspace default even on a checkout without generated
// data. An override must identify usable data, including for a prebuilt server.
fn prebuilt_data_dir(default: &Path, configured: Option<PathBuf>) -> Result<Option<PathBuf>> {
    let path = configured.as_deref().unwrap_or(default);
    if path.join("version.json").is_file() {
        return Ok(Some(path.canonicalize()?));
    }
    if path == default {
        return Ok(None);
    }
    Err(format!("GLOWBERRY_DATA_DIR {} lacks version.json", path.display()).into())
}

pub fn run_pregen(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut far = false;
    let mut binary = None;
    let mut json_out = None;
    let mut fingerprint = Vec::new();
    let mut thread_counts = None;
    let mut runs: usize = 3;
    let mut seed: i64 = 114_862_964_781_274_189;
    let mut warmup_blocks: i32 = 512;
    let mut centre_x: i32 = 1_000_000;
    let mut centre_z: i32 = 1_000_000;
    let mut radius_blocks: i32 = 1024;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--preset" => {
                if args.next().as_deref() != Some("far") {
                    return Err("--preset expects far".into());
                }
                far = true;
            }
            "--binary" => {
                binary =
                    Some(Path::new(&args.next().ok_or("--binary needs a path")?).canonicalize()?)
            }
            "--json-out" => json_out = Some(args.next().ok_or("--json-out needs a file")?),
            "--fingerprint" | "--record-reference" | "--check-reference" => {
                if !fingerprint.is_empty() {
                    return Err("choose only one fingerprint option".into());
                }
                if arg != "--fingerprint" {
                    fingerprint.push(arg);
                    fingerprint.push(args.next().ok_or("missing reference path")?);
                } else {
                    fingerprint.push(arg);
                }
            }
            "--threads" => {
                let list = args
                    .next()
                    .ok_or("--threads needs a comma-separated list")?;
                let counts = list
                    .split(',')
                    .map(|s| s.trim().parse::<usize>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                if counts.iter().any(|n| !(1..=64).contains(n)) {
                    return Err("--threads must list counts from 1 to 64".into());
                }
                thread_counts = Some(counts);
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
    // The far preset uses the usual geometry but selects a single worker
    // count. Explicit overrides apply in either argument order.
    let thread_counts =
        thread_counts.unwrap_or_else(|| if far { vec![28] } else { vec![1, 2, 4, 8] });
    if let Some(reference) = fingerprint.get(1) {
        check_files(
            reference,
            fingerprint[0] == "--record-reference",
            json_out.as_deref(),
        )?;
    }
    let (binary, data) = if let Some(binary) = binary {
        let data = prebuilt_data_dir(
            &root.join("data/generated"),
            std::env::var_os("GLOWBERRY_DATA_DIR").map(PathBuf::from),
        )?;
        (binary, data)
    } else {
        let data = generated_data_dir()?;
        let status = Command::new("cargo")
            .current_dir(&root)
            .args([
                "build",
                "--release",
                "-p",
                "glowberry-server",
                "--target-dir",
            ])
            .arg(&target)
            .status()?;
        if !status.success() {
            return Err("building glowberry-server failed".into());
        }
        (target.join("release/glowberry"), Some(data))
    };
    let server = || {
        let mut command = Command::new(&binary);
        command
            .env("GLOWBERRY_CACHE", &content)
            .env("GLOWBERRY_EULA", "true");
        if let Some(dir) = &data {
            command.env("GLOWBERRY_DATA_DIR", dir);
        } else {
            // Cargo also supplies this variable on a checkout without generated data.
            command.env_remove("GLOWBERRY_DATA_DIR");
        }
        command
    };
    // The process high water mark includes its entire lifetime.
    if !server().arg("bake").status()?.success() {
        return Err("baking benchmark content failed".into());
    }
    let mut results = Vec::new();
    println!(
        "Native pregen benchmark on minecraft:normal with structures, seed={seed}, warmup={warmup_blocks}b at (0,0), timed={radius_blocks}b at ({centre_x},{centre_z}), runs={runs}"
    );
    println!(
        "| Threads | Chunks/s (med [range]) | Elapsed (ms) | Timed CPU (ms) | Peak RSS | Settled RSS | Directory growth through shutdown |"
    );
    println!("|---|---|---|---|---|---|---|");

    for threads in thread_counts {
        let mut samples = Vec::new();
        for _ in 0..runs {
            let sample = run_json(
                server()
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
                    .args(&fingerprint),
            )?;
            if sample["level_type"] != "minecraft:normal"
                || sample["structures"] != true
                || sample["threads"] != threads
                || sample["seed"] != seed
                || sample["warmup_blocks"] != warmup_blocks
                || sample["radius_blocks"] != radius_blocks
                || sample["centre_x"] != centre_x
                || sample["centre_z"] != centre_z
            {
                return Err("unexpected pregeneration world settings".into());
            }
            if !fingerprint.is_empty() && sample["correct"] != true {
                return Err("benchmark did not confirm the fingerprint".into());
            }
            if fingerprint
                .first()
                .is_some_and(|s| s == "--record-reference")
            {
                fingerprint[0] = "--check-reference".into();
            }
            samples.push(sample);
        }
        let summary = pregen_summary(&samples)?;
        let rate = &summary["chunks_per_sec"];
        let median = |key: &str| summary[key]["median"].as_f64().unwrap_or_default();
        let mib = |key| median(key) / (1024.0 * 1024.0);
        let cpu = summary["timed_cpu_ms"]["median"]
            .as_f64()
            .map_or_else(|| "n/a".into(), |v| format!("{v:.1}"));
        println!(
            "| {threads} | {:.1} [{:.1}..{:.1}] | {:.1} | {cpu} | {:.1} MiB | {:.1} MiB | {:.2} MiB |",
            median("chunks_per_sec"),
            rate["min"].as_f64().unwrap(),
            rate["max"].as_f64().unwrap(),
            median("elapsed_ms"),
            mib("peak_rss_bytes"),
            mib("settled_rss_bytes"),
            mib("directory_growth_bytes")
        );
        results.push(json!({"threads": threads, "summary": summary, "runs": samples}));
    }
    for result in &results {
        for key in ["stages", "queue_peaks"] {
            if let Some(metrics) = result["summary"][key].as_object() {
                println!("{} threads, median {key}", result["threads"]);
                for (name, stat) in metrics {
                    println!("  {name} {:.1}", stat["median"].as_f64().unwrap());
                }
            }
        }
    }
    if let Some(path) = json_out {
        let report = json!({"commit": results[0]["runs"][0]["commit"], "results": results});
        fs::write(path, serde_json::to_vec_pretty(&report)?)?;
    }
    Ok(())
}

fn pregen_summary(samples: &[Value]) -> Result<Value> {
    let summarise = |values: Vec<f64>| {
        let (median, min, max) = stats(values.into_iter());
        json!({"median": median, "min": min, "max": max})
    };
    let mut summary = json!({});
    for key in [
        "chunks_per_sec",
        "elapsed_ms",
        "timed_cpu_ms",
        "peak_rss_bytes",
        "settled_rss_bytes",
        "bytes_written",
        "directory_growth_bytes",
    ] {
        let values: Option<Vec<_>> = samples.iter().map(|sample| sample[key].as_f64()).collect();
        match values {
            Some(values) => summary[key] = summarise(values),
            None if matches!(key, "timed_cpu_ms" | "bytes_written") => summary[key] = Value::Null,
            None => return Err(format!("benchmark did not report {key}").into()),
        }
    }
    for group in ["stages", "queue_peaks"] {
        if let Some(metrics) = samples[0][group].as_object() {
            for key in metrics.keys() {
                let values: Option<Vec<_>> = samples
                    .iter()
                    .map(|sample| sample[group][key].as_f64())
                    .collect();
                summary[group][key] =
                    summarise(values.ok_or_else(|| format!("benchmark did not report {key}"))?);
            }
        }
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_missing_cargo_default_can_fall_back_to_the_jar() {
        let default = Path::new("missing-generated-data");
        assert_eq!(prebuilt_data_dir(default, None).unwrap(), None);
        assert_eq!(
            prebuilt_data_dir(default, Some(default.into())).unwrap(),
            None
        );
        for path in [".", "typo"] {
            let error = prebuilt_data_dir(default, Some(path.into())).unwrap_err();
            assert!(error.to_string().contains("version.json"));
        }
    }

    #[test]
    fn reject_aliases_before_creating_the_reference() {
        let name = "new-pregen-reference.json";
        assert!(check_files(name, true, Some("./new-pregen-reference.json")).is_err());
        assert!(check_files("Cargo.toml", true, None).is_err());
        assert!(check_files(name, true, Some("Cargo.toml")).is_ok());
    }

    #[test]
    fn summarise_each_counter_independently_with_missing_cpu_time() {
        let mut samples = [1, 10, 3].map(|n| {
            json!({
                "chunks_per_sec": n, "elapsed_ms": 30 / n, "timed_cpu_ms": 4,
                "peak_rss_bytes": 100, "settled_rss_bytes": 50, "bytes_written": n * 100,
                "directory_growth_bytes": 40, "stages": {"terrain_ms": n * 2},
                "queue_peaks": {"pending_writes": 11 - n},
            })
        });
        samples[1]["timed_cpu_ms"] = Value::Null;
        let report = pregen_summary(&samples).unwrap();
        assert_eq!(
            report["chunks_per_sec"],
            json!({"min": 1.0, "median": 3.0, "max": 10.0})
        );
        assert_eq!(report["stages"]["terrain_ms"]["median"], 6.0);
        assert_eq!(report["queue_peaks"]["pending_writes"]["median"], 8.0);
        assert_eq!(report["bytes_written"]["median"], 300.0);
        assert!(report["timed_cpu_ms"].is_null());
        samples[0]["chunks_per_sec"] = Value::Null;
        assert!(pregen_summary(&samples).is_err());
    }
}
