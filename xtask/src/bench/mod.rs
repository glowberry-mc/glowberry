//! Standard benchmark kit for Glowberry (`cargo xtask bench`).

mod scenarios;
mod schema;
mod servers;
mod stats;

#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

use scenarios::{RunContext, optional_data_dir, run_explore, run_memory, run_startup};
use schema::{
    BenchReport, BenchSettings, MEMORY_MEASURE_DESCRIPTION, MEMORY_MEASURE_NAME, MachineInfo,
    MetricDirection, MetricSummary, SCENARIO_VERSION, SCHEMA_VERSION, ScenarioResult,
    busy_load_limit, busy_machine_warning, collect_git_state, load_report, metric_spec,
    publishability_reasons, read_load_avg_or_zero,
};
use servers::Server;
use stats::{MIN_HEADLINE_SAMPLES, Verdict, compare_reports, headline_ratio};

use crate::{
    Result, generated_data_dir,
    process::{
        ProcessLimits, bake_glowberry, build_cargo, find_java, find_vanilla_jar, install_ctrlc,
        pause_ms,
    },
    workspace_root,
};

const LOAD_SETTLE_MAX_SECS: u64 = 90;

const USAGE: &str = "\
usage:
  cargo xtask bench [run] [options]
  cargo xtask bench compare <baseline.json> <candidate.json> [options]

run options:
  --quick                    Fast smoke run (~1.5 min, 1 trial, not for publishing)
  --trials N                 Trials per scenario (full default: 3, minimum: 3)
  --scenarios LIST           Comma-separated: startup,memory,explore (default: all)
  --servers LIST             Comma-separated: glowberry,vanilla (default: glowberry,vanilla)
  --binary PATH              Use an existing Glowberry binary instead of building
  --vanilla-jar PATH         Path to vanilla 26.4 server jar
  --java PATH                Java executable (defaults to JAVA_HOME/bin/java or PATH)
  --vanilla-heap MIB         Pass -Xmx<MIB>m to vanilla (default: JVM default heap)
  --memory-cap SIZE          Run servers in a systemd user scope with MemoryMax=SIZE
  --cpu-quota PCT            Run servers with systemd CPUQuota=PCT%
  --nice N                   Run servers with nice -n N (default: 15)
  --build-jobs N             Cargo build jobs when building before measuring (default: 4)
  --work-dir DIR             Parent directory for temporary trial worlds
  --out FILE                 Write versioned JSON results atomically on completion

compare options:
  --server ID                Compare only one server id (default: all matching servers)
  --threshold PCT            Regression threshold in percent (default: 10.0)
  --allow-mismatch           Compare even if settings, versions or machines differ

compare exit codes: 0 = pass, 1 = regression/missing/error, 2 = inconclusive (run more --trials)";

pub fn run(mut args: impl Iterator<Item = String>) -> Result<ExitCode> {
    match args.next().as_deref() {
        Some("compare") => run_compare(args),
        Some("run") => run_suite(args).map(|()| ExitCode::SUCCESS),
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => {
            run_suite(std::iter::once(other.to_owned()).chain(args)).map(|()| ExitCode::SUCCESS)
        }
        None => run_suite(std::iter::empty()).map(|()| ExitCode::SUCCESS),
    }
}

fn run_suite(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut quick = false;
    let mut trials: Option<usize> = None;
    let mut scenarios: Vec<String> = vec!["startup".into(), "memory".into(), "explore".into()];
    let mut server_ids: Vec<String> = vec!["glowberry".into(), "vanilla".into()];
    let mut binary: Option<PathBuf> = None;
    let mut vanilla_jar: Option<PathBuf> = None;
    let mut java_path: Option<PathBuf> = None;
    let mut vanilla_heap_mib: Option<u32> = None;
    let mut memory_cap: Option<String> = None;
    let mut cpu_quota_percent: Option<u32> = None;
    let mut nice: Option<i32> = Some(15);
    let mut build_jobs: usize = 4;
    let mut work_dir: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--quick" => quick = true,
            "--trials" => trials = Some(args.next().ok_or("--trials needs a count")?.parse()?),
            "--scenarios" => {
                let list = args.next().ok_or("--scenarios needs a list")?;
                scenarios = parse_csv(&list, &["startup", "memory", "explore"], "--scenarios")?;
            }
            "--servers" => {
                let list = args.next().ok_or("--servers needs a list")?;
                server_ids = parse_csv(&list, &["glowberry", "vanilla"], "--servers")?;
            }
            "--binary" => {
                binary = Some(
                    PathBuf::from(args.next().ok_or("--binary needs a path")?).canonicalize()?,
                );
            }
            "--vanilla-jar" => {
                vanilla_jar = Some(PathBuf::from(
                    args.next().ok_or("--vanilla-jar needs a path")?,
                ));
            }
            "--java" => java_path = Some(PathBuf::from(args.next().ok_or("--java needs a path")?)),
            "--vanilla-heap" => {
                let mib: u32 = args.next().ok_or("--vanilla-heap needs MiB")?.parse()?;
                if mib < 64 {
                    return Err("--vanilla-heap must be at least 64 MiB".into());
                }
                vanilla_heap_mib = Some(mib);
            }
            "--memory-cap" => {
                memory_cap = Some(args.next().ok_or("--memory-cap needs a size, e.g. 12G")?);
            }
            "--cpu-quota" => {
                let pct: u32 = args
                    .next()
                    .ok_or("--cpu-quota needs a percentage")?
                    .parse()?;
                if pct == 0 {
                    return Err("--cpu-quota must be positive".into());
                }
                cpu_quota_percent = Some(pct);
            }
            "--nice" => nice = Some(args.next().ok_or("--nice needs an integer")?.parse()?),
            "--no-nice" => nice = None,
            "--build-jobs" => {
                build_jobs = args.next().ok_or("--build-jobs needs a count")?.parse()?;
                if build_jobs == 0 {
                    return Err("--build-jobs must be positive".into());
                }
            }
            "--work-dir" => {
                work_dir = Some(PathBuf::from(args.next().ok_or("--work-dir needs a dir")?))
            }
            "--out" => out_path = Some(PathBuf::from(args.next().ok_or("--out needs a file")?)),
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown option {other}\n\n{USAGE}").into()),
        }
    }

    let trials = match (quick, trials) {
        (true, Some(0)) => return Err("--trials must be at least 1".into()),
        (true, Some(n)) => n,
        (true, None) => 1,
        (false, Some(n)) if n < 3 => {
            return Err(
                "full mode requires at least 3 trials (use --quick for a 1-trial check)".into(),
            );
        }
        (false, Some(n)) => n,
        (false, None) => 3,
    };

    install_ctrlc()?;
    let limits = ProcessLimits {
        memory_cap: memory_cap.clone(),
        cpu_quota_percent,
        nice,
    };
    limits.verify()?;

    let root = workspace_root();
    let target = env::var_os("CARGO_TARGET_DIR")
        .map(std::path::absolute)
        .transpose()?
        .unwrap_or_else(|| root.join("target"));
    let bot_target = if env::var_os("CARGO_TARGET_DIR").is_some() {
        target.join("azbot")
    } else {
        root.join("tools/azbot/target")
    };

    let prep_start = Instant::now();
    let mut servers = Vec::new();
    for id in &server_ids {
        match id.as_str() {
            "glowberry" => {
                let content = target.join("glowberry-content");
                let (bin, prebuilt, data) = if let Some(prebuilt_bin) = &binary {
                    (
                        prebuilt_bin.clone(),
                        true,
                        optional_data_dir(&root.join("data/generated"))?,
                    )
                } else {
                    let data = generated_data_dir()?;
                    eprintln!("Building glowberry-server (release)...");
                    build_cargo(
                        &root,
                        &target,
                        Some(build_jobs),
                        &["-p", "glowberry-server"],
                    )?;
                    (target.join("release/glowberry"), false, Some(data))
                };
                eprintln!("Baking Glowberry content images...");
                bake_glowberry(&bin, &content, data.as_deref())?;
                servers.push(Server::glowberry(bin, prebuilt, content, data));
            }
            "vanilla" => {
                let jar = find_vanilla_jar(&root, vanilla_jar.as_deref())?;
                let java = find_java(java_path.as_deref());
                eprintln!("Preparing vanilla server libraries...");
                servers.push(Server::vanilla(jar, java, vanilla_heap_mib, &target)?);
            }
            _ => unreachable!(),
        }
    }
    eprintln!("Building azbot (release)...");
    build_cargo(
        &root.join("tools/azbot"),
        &bot_target,
        Some(build_jobs),
        &[],
    )?;
    let bot_binary = bot_target.join("release/azbot");

    let machine = MachineInfo::collect();
    // If preparation ran a real build or raised load, wait for load to settle
    // before sampling load_avg_start and running timed trials.
    if !quick && prep_start.elapsed() >= Duration::from_secs(2) {
        wait_for_quiet_load(machine.logical_cores)?;
    }

    let settings = BenchSettings {
        trials,
        scenarios: scenarios.clone(),
        memory_bots: if quick { vec![0, 1] } else { vec![0, 1, 5, 20] },
        view_distance: 10,
        simulation_distance: 10,
        max_players: 32,
        flat_seed: 1,
        explore_seed: 42,
        explore_structures: true,
        explore_bots: if quick { 2 } else { 4 },
        explore_waypoints: if quick { 4 } else { 12 },
        explore_step_chunks: 4,
        memory_quiet_secs: if quick { 2 } else { 5 },
        memory_settle_secs: if quick { 3 } else { 20 },
        memory_measure: MEMORY_MEASURE_NAME.into(),
        memory_measure_description: MEMORY_MEASURE_DESCRIPTION.into(),
        memory_cap,
        cpu_quota_percent,
        nice,
        vanilla_heap_mib,
    };

    let (git_commit, git_dirty) = collect_git_state(&root);
    let load_avg_start = read_load_avg_or_zero();
    let busy_warning = busy_machine_warning(load_avg_start, machine.logical_cores);

    if quick {
        eprintln!("WARNING: --quick mode is a smoke check only and is NOT for publishing.");
    }
    if let Some(warning) = &busy_warning {
        eprintln!("WARNING: {warning}");
    }

    let ctx = RunContext::new(&bot_binary, work_dir.as_deref(), &settings, &limits);
    let mut results = Vec::new();
    for scenario in &scenarios {
        match scenario.as_str() {
            "startup" => results.extend(run_startup(&ctx, &servers)?),
            "memory" => results.extend(run_memory(&ctx, &servers)?),
            "explore" => results.extend(run_explore(&ctx, &servers)?),
            _ => unreachable!(),
        }
    }

    let load_avg_end = read_load_avg_or_zero();
    let blockers =
        publishability_reasons(quick, git_dirty, busy_warning.as_deref(), trials, &results);
    let report = BenchReport {
        schema_version: SCHEMA_VERSION,
        scenario_version: SCENARIO_VERSION,
        quick,
        publishable: blockers.is_empty(),
        git_commit,
        git_dirty,
        machine,
        load_avg_start,
        load_avg_end,
        busy_warning,
        settings,
        servers: servers.iter().map(Server::info).collect(),
        results,
    };

    if let Some(path) = &out_path {
        write_report_atomic(path, &report)?;
        eprintln!("Wrote benchmark results to {}", path.display());
    }
    print_report_table(&report, &blockers);
    Ok(())
}

fn wait_for_quiet_load(logical_cores: usize) -> Result<()> {
    let limit = busy_load_limit(logical_cores);
    let start = Instant::now();
    let mut announced = false;
    while start.elapsed() < Duration::from_secs(LOAD_SETTLE_MAX_SECS) {
        let load = read_load_avg_or_zero()[0];
        if load <= limit {
            if announced {
                eprintln!("Load settled to {load:.2} (limit {limit:.2}); starting trials.");
            }
            return Ok(());
        }
        if !announced {
            eprintln!(
                "Waiting for post-build load ({load:.2}) to settle below {limit:.2} (up to {LOAD_SETTLE_MAX_SECS}s)..."
            );
            announced = true;
        }
        pause_ms(2000)?;
    }
    Ok(())
}

fn run_compare(mut args: impl Iterator<Item = String>) -> Result<ExitCode> {
    let mut positional = Vec::new();
    let mut server_filter: Option<String> = None;
    let mut threshold_pct: f64 = 10.0;
    let mut allow_mismatch = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--server" => server_filter = Some(args.next().ok_or("--server needs an id")?),
            "--threshold" => threshold_pct = args.next().ok_or("--threshold needs PCT")?.parse()?,
            "--allow-mismatch" => allow_mismatch = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown compare option {other}\n\n{USAGE}").into());
            }
            other => positional.push(PathBuf::from(other)),
        }
    }
    if positional.len() != 2 {
        return Err("compare expects two result files: cargo xtask bench compare <A> <B>".into());
    }

    let baseline = load_report(&positional[0])?;
    let candidate = load_report(&positional[1])?;
    let cmp = compare_reports(
        &baseline,
        &candidate,
        server_filter.as_deref(),
        threshold_pct,
        allow_mismatch,
    )?;

    if !cmp.mismatches.is_empty() {
        eprintln!("WARNING: comparing mismatched files (--allow-mismatch):");
        for m in &cmp.mismatches {
            eprintln!("  - {m}");
        }
    }

    println!(
        "Comparison (threshold: {:.1}%, baseline commit: {}, candidate commit: {})",
        cmp.threshold_pct,
        short_commit(baseline.git_commit.as_deref(), baseline.git_dirty),
        short_commit(candidate.git_commit.as_deref(), candidate.git_dirty),
    );
    println!(
        "| Scenario | Server | Metric | Baseline med [min..max] | Candidate med [min..max] | Delta | Verdict |"
    );
    println!("| --- | --- | --- | ---: | ---: | ---: | --- |");

    for row in &cmp.rows {
        let spec = metric_spec(&row.metric);
        let fmt = |s: &Option<MetricSummary>| match s {
            Some(s) if s.valid_count > 0 => {
                format_summary(s, spec.display_divisor, spec.decimals, spec.unit)
            }
            _ => "-".into(),
        };
        let delta = match row.worse_pct {
            Some(pct) if row.overlap => {
                let sign = if pct >= 0.0 { "+" } else { "" };
                format!("{sign}{pct:.1}% (overlap)")
            }
            Some(pct) if pct >= 0.0 => format!("+{pct:.1}% worse"),
            Some(pct) => format!("{:.1}% better", -pct),
            None => "n/a".into(),
        };
        let verdict = match &row.note {
            Some(note) if row.verdict != Verdict::Unchanged => {
                format!("{} ({note})", row.verdict.label())
            }
            _ => row.verdict.label().to_owned(),
        };
        println!(
            "| {} | {} | {} | {} | {} | {} | {} |",
            row.scenario,
            row.server_id,
            row.metric,
            fmt(&row.baseline),
            fmt(&row.candidate),
            delta,
            verdict
        );
    }

    let failures = cmp.failure_count();
    let inconclusive = cmp.inconclusive_count();
    if failures > 0 {
        return Err(format!("{failures} regression or missing entry failure(s)").into());
    }
    if inconclusive > 0 {
        eprintln!(
            "INCONCLUSIVE: {inconclusive} metric(s) shifted past {:.1}% with overlapping trial ranges. Rerun both builds with more --trials (for example --trials 5).",
            cmp.threshold_pct
        );
        return Ok(ExitCode::from(2));
    }
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn write_report_atomic(path: &Path, report: &BenchReport) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("invalid output file name")?;
    let tmp = path.with_file_name(format!(".{name}.tmp.{}", std::process::id()));
    let write_res = (|| -> Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(report)?)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

fn print_report_table(report: &BenchReport, blockers: &[String]) {
    println!();
    if !report.publishable {
        println!("*** NOT PUBLISHABLE: {} ***", blockers.join("; "));
    }
    println!(
        "Glowberry bench (schema v{}, scenarios v{}, commit {}, trials={}, publishable={})",
        report.schema_version,
        report.scenario_version,
        short_commit(report.git_commit.as_deref(), report.git_dirty),
        report.settings.trials,
        report.publishable,
    );
    println!(
        "Machine: {} ({}), kernel {}, {}, {} logical cores, {} MiB RAM, governor {}",
        report.machine.os,
        report.machine.arch,
        report.machine.kernel,
        report.machine.cpu_model,
        report.machine.logical_cores,
        report.machine.ram_total_mib,
        report.machine.cpu_governor,
    );
    println!(
        "Load average: start {:.2} {:.2} {:.2}, end {:.2} {:.2} {:.2}",
        report.load_avg_start[0],
        report.load_avg_start[1],
        report.load_avg_start[2],
        report.load_avg_end[0],
        report.load_avg_end[1],
        report.load_avg_end[2],
    );
    println!("Memory measure: {}", report.settings.memory_measure);
    if let Some(warning) = &report.busy_warning {
        println!("Warning: {warning}");
    }
    println!();

    let mut order = Vec::new();
    let mut by_scenario: BTreeMap<String, Vec<&ScenarioResult>> = BTreeMap::new();
    for res in &report.results {
        if !by_scenario.contains_key(&res.scenario) {
            order.push(res.scenario.clone());
        }
        by_scenario
            .entry(res.scenario.clone())
            .or_default()
            .push(res);
    }

    let has_both = report.servers.iter().any(|s| s.id == "glowberry")
        && report.servers.iter().any(|s| s.id == "vanilla");
    if has_both {
        println!(
            "| Scenario | Metric | Glowberry med [min..max] | Vanilla med [min..max] | Comparison | Valid (G / V) |"
        );
        println!("| --- | --- | ---: | ---: | --- | --- |");
    } else {
        println!("| Scenario | Server | Metric | Median [min..max] | Raw values | Valid |");
        println!("| --- | --- | --- | ---: | --- | --- |");
    }

    for scenario in &order {
        let entries = &by_scenario[scenario];
        let metrics = preferred_metrics(scenario, entries);
        if has_both {
            let g = entries.iter().find(|e| e.server_id == "glowberry");
            let v = entries.iter().find(|e| e.server_id == "vanilla");
            for metric in metrics {
                let spec = metric_spec(&metric);
                let label = if spec.direction == MetricDirection::Informational {
                    format!("{metric} (info)")
                } else {
                    metric.clone()
                };
                let (g_sum, v_sum) = (
                    g.and_then(|e| e.summary.get(&metric)),
                    v.and_then(|e| e.summary.get(&metric)),
                );
                let fmt = |s: Option<&MetricSummary>| {
                    s.map_or_else(
                        || "INVALID".into(),
                        |s| format_summary(s, spec.display_divisor, spec.decimals, spec.unit),
                    )
                };
                let cmp = if spec.direction == MetricDirection::Informational {
                    "-".into()
                } else {
                    match (g_sum, v_sum) {
                        (Some(gs), Some(vs))
                            if gs.valid_count < MIN_HEADLINE_SAMPLES
                                || vs.valid_count < MIN_HEADLINE_SAMPLES =>
                        {
                            "<3 valid trials".into()
                        }
                        (Some(gs), Some(vs)) => {
                            headline_ratio(&metric, gs, vs).unwrap_or_else(|| {
                                if stats::ranges_overlap(gs.min, gs.max, vs.min, vs.max) {
                                    "ranges overlap".into()
                                } else {
                                    "near zero".into()
                                }
                            })
                        }
                        _ => "n/a".into(),
                    }
                };
                println!(
                    "| {scenario} | {label} | {} | {} | {cmp} | {} / {} |",
                    fmt(g_sum),
                    fmt(v_sum),
                    valid_fraction(g),
                    valid_fraction(v),
                );
            }
        } else {
            for entry in entries {
                let vf = valid_fraction(Some(entry));
                if entry.summary.is_empty() {
                    println!(
                        "| {scenario} | {} | (all) | INVALID | - | {vf} |",
                        entry.server_id
                    );
                    continue;
                }
                for metric in &metrics {
                    let Some(s) = entry.summary.get(metric) else {
                        continue;
                    };
                    let spec = metric_spec(metric);
                    let label = if spec.direction == MetricDirection::Informational {
                        format!("{metric} (info)")
                    } else {
                        metric.clone()
                    };
                    let raw: Vec<String> = s
                        .raw_values
                        .iter()
                        .map(|v| format!("{:.p$}", v / spec.display_divisor, p = spec.decimals))
                        .collect();
                    println!(
                        "| {scenario} | {} | {label} | {} | [{}] | {vf} |",
                        entry.server_id,
                        format_summary(s, spec.display_divisor, spec.decimals, spec.unit),
                        raw.join(", "),
                    );
                }
            }
        }
    }

    let mut invalid = Vec::new();
    for res in &report.results {
        for t in &res.trials {
            if !t.valid {
                invalid.push(format!(
                    "  - {} ({}) trial {}: {}",
                    res.scenario,
                    res.server_id,
                    t.trial + 1,
                    t.invalid_reason.as_deref().unwrap_or("unknown failure")
                ));
            }
        }
    }
    if !invalid.is_empty() {
        println!("\nInvalid trials (excluded from medians and ranges):");
        for line in invalid {
            println!("{line}");
        }
    }
}

fn preferred_metrics(scenario: &str, entries: &[&ScenarioResult]) -> Vec<String> {
    let ordered: &[&str] = if scenario.starts_with("startup") {
        &["startup_play_ms", "startup_first_chunk_ms"]
    } else if scenario.starts_with("memory_") {
        &["settled_memory_kib", "peak_memory_kib"]
    } else if scenario == "explore" {
        &[
            "elapsed_ms",
            "settled_memory_kib",
            "peak_memory_kib",
            "tick_mspt_mean",
            "tick_mspt_p95",
            "tick_mspt_p99",
            "corridor_wait_ms",
            "corridor_chunks_required",
            "unique_new_chunks",
            "cpu_time_ms",
        ]
    } else {
        &[]
    };
    let mut out: Vec<String> = ordered
        .iter()
        .filter(|&&k| entries.iter().any(|e| e.summary.contains_key(k)))
        .map(|&k| k.to_owned())
        .collect();
    if out.is_empty() {
        out.push(ordered.first().copied().unwrap_or("validity").to_owned());
    }
    out
}

fn valid_fraction(res: Option<&&ScenarioResult>) -> String {
    let Some(res) = res else {
        return "0/0".into();
    };
    let valid = res.trials.iter().filter(|t| t.valid).count();
    let total = res.trials.len();
    if valid == total {
        format!("{valid}/{total}")
    } else {
        format!("{valid}/{total} ({} INVALID)", total - valid)
    }
}

fn format_summary(s: &MetricSummary, divisor: f64, decimals: usize, unit: &str) -> String {
    let suffix = if unit.is_empty() {
        String::new()
    } else {
        format!(" {unit}")
    };
    format!(
        "{:.decimals$} [{:.decimals$}..{:.decimals$}]{suffix}",
        s.median / divisor,
        s.min / divisor,
        s.max / divisor,
    )
}

fn short_commit(commit: Option<&str>, dirty: Option<bool>) -> String {
    let base = commit
        .map(|c| c.chars().take(10).collect::<String>())
        .unwrap_or_else(|| "unknown".into());
    if dirty == Some(true) {
        format!("{base}-dirty")
    } else {
        base
    }
}

fn parse_csv(list: &str, allowed: &[&str], flag: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !allowed.contains(&item) {
            return Err(format!(
                "invalid value {item:?} for {flag} (expected {})",
                allowed.join(", ")
            )
            .into());
        }
        if !out.iter().any(|e| e == item) {
            out.push(item.to_owned());
        }
    }
    if out.is_empty() {
        return Err(format!("{flag} needs at least one value").into());
    }
    Ok(out)
}
