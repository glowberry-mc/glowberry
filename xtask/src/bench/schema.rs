//! Versioned result schema and privacy-safe machine metadata for `cargo xtask bench`.

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::Path,
    process::Command,
};

use serde::{Deserialize, Serialize};

use crate::{Result, process::load_average_values};

pub(crate) const SCHEMA_VERSION: u32 = 1;
pub(crate) const SCENARIO_VERSION: u32 = 3;
pub(crate) const MEMORY_MEASURE_NAME: &str = "process_tree_rss_kib";
pub(crate) const MEMORY_MEASURE_DESCRIPTION: &str = "Sum of Linux /proc/<pid>/status VmRSS across all live processes in the server cgroup (or process tree); peak is max(sampled sum, root VmHWM). Shared pages between parent and child processes are counted per process.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BenchReport {
    pub schema_version: u32,
    pub scenario_version: u32,
    pub quick: bool,
    pub publishable: bool,
    pub git_commit: Option<String>,
    pub git_dirty: Option<bool>,
    pub machine: MachineInfo,
    pub load_avg_start: [f64; 3],
    pub load_avg_end: [f64; 3],
    pub busy_warning: Option<String>,
    pub settings: BenchSettings,
    pub servers: Vec<ServerInfo>,
    pub results: Vec<ScenarioResult>,
}

/// Hardware and OS description. Deliberately excludes hostname, username,
/// filesystem paths and IP addresses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MachineInfo {
    pub os: String,
    pub arch: String,
    pub kernel: String,
    pub cpu_model: String,
    pub logical_cores: usize,
    pub physical_cores: Option<usize>,
    pub ram_total_mib: u64,
    pub cpu_governor: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BenchSettings {
    pub trials: usize,
    pub scenarios: Vec<String>,
    pub memory_bots: Vec<usize>,
    pub view_distance: u8,
    pub simulation_distance: u8,
    pub max_players: u32,
    pub flat_seed: i64,
    pub explore_seed: i64,
    pub explore_structures: bool,
    pub explore_bots: usize,
    pub explore_waypoints: usize,
    pub explore_step_chunks: i32,
    pub memory_quiet_secs: u64,
    pub memory_settle_secs: u64,
    pub memory_measure: String,
    pub memory_measure_description: String,
    pub memory_cap: Option<String>,
    pub cpu_quota_percent: Option<u32>,
    pub nice: Option<i32>,
    pub vanilla_heap_mib: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ServerInfo {
    pub id: String,
    pub label: String,
    pub version: String,
    pub binary_source: String,
    pub binary_sha1: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ScenarioResult {
    pub scenario: String,
    pub server_id: String,
    pub trials: Vec<TrialRecord>,
    pub summary: BTreeMap<String, MetricSummary>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TrialRecord {
    pub trial: usize,
    pub run_order_index: usize,
    pub valid: bool,
    pub checks: Vec<ValidityCheck>,
    pub invalid_reason: Option<String>,
    pub metrics: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ValidityCheck {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MetricSummary {
    pub median: f64,
    pub min: f64,
    pub max: f64,
    pub valid_count: usize,
    pub invalid_count: usize,
    pub raw_values: Vec<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MetricDirection {
    LowerIsBetter,
    Informational,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct MetricSpec {
    pub direction: MetricDirection,
    pub unit: &'static str,
    pub display_divisor: f64,
    pub decimals: usize,
    /// Minimum baseline magnitude before computing a percentage or ratio.
    pub ratio_floor: f64,
}

pub(crate) fn metric_spec(name: &str) -> MetricSpec {
    match name {
        "startup_play_ms" | "startup_first_chunk_ms" | "elapsed_ms" => MetricSpec {
            direction: MetricDirection::LowerIsBetter,
            unit: "ms",
            display_divisor: 1.0,
            decimals: 1,
            ratio_floor: 1.0,
        },
        "corridor_wait_ms" => MetricSpec {
            // On fast servers direct gate wait is 0 to a few server ticks, so
            // tick-boundary jitter creates large relative swings on identical
            // builds. Keep it informational; elapsed_ms is the headline metric.
            direction: MetricDirection::Informational,
            unit: "ms",
            display_divisor: 1.0,
            decimals: 1,
            ratio_floor: 50.0,
        },
        "settled_memory_kib" | "peak_memory_kib" => MetricSpec {
            direction: MetricDirection::LowerIsBetter,
            unit: "MiB",
            display_divisor: 1024.0,
            decimals: 2,
            ratio_floor: 1.0,
        },
        "tick_mspt_mean" | "tick_mspt_p50" | "tick_mspt_p95" | "tick_mspt_p99" => MetricSpec {
            direction: MetricDirection::LowerIsBetter,
            unit: "ms",
            display_divisor: 1.0,
            decimals: 2,
            ratio_floor: 0.1,
        },
        "cpu_time_ms" => MetricSpec {
            direction: MetricDirection::Informational,
            unit: "ms",
            display_divisor: 1.0,
            decimals: 0,
            ratio_floor: 1.0,
        },
        "unique_new_chunks" | "corridor_chunks_required" => MetricSpec {
            direction: MetricDirection::Informational,
            unit: "chunks",
            display_divisor: 1.0,
            decimals: 0,
            ratio_floor: 1.0,
        },
        _ => MetricSpec {
            direction: MetricDirection::Informational,
            unit: "",
            display_divisor: 1.0,
            decimals: 2,
            ratio_floor: 1.0,
        },
    }
}

/// Returns publishability blockers; a run is publishable only when the list is empty.
pub(crate) fn publishability_reasons(
    quick: bool,
    git_dirty: Option<bool>,
    busy_warning: Option<&str>,
    trials: usize,
    results: &[ScenarioResult],
) -> Vec<String> {
    let mut reasons = Vec::new();
    if quick {
        reasons.push("--quick mode".into());
    }
    if git_dirty != Some(false) {
        reasons.push("dirty or unknown git working tree".into());
    }
    if busy_warning.is_some() {
        reasons.push("machine was busy at start".into());
    }
    if trials < 3 {
        reasons.push(format!("fewer than 3 trials ({trials})"));
    }
    if results.is_empty() {
        reasons.push("no scenarios ran".into());
    }
    for res in results {
        let valid = res.trials.iter().filter(|t| t.valid).count();
        if valid != res.trials.len() || (trials >= 3 && res.trials.len() < 3) {
            reasons.push(format!(
                "{} ({}) had {valid}/{} valid trials",
                res.scenario,
                res.server_id,
                res.trials.len()
            ));
        }
    }
    reasons
}

/// Busy host threshold: 10% of logical cores, clamped to `[0.75, 2.0]`.
pub(crate) fn busy_load_limit(logical_cores: usize) -> f64 {
    (logical_cores as f64 * 0.10).clamp(0.75, 2.0)
}

pub(crate) fn busy_machine_warning(load_avg: [f64; 3], logical_cores: usize) -> Option<String> {
    let limit = busy_load_limit(logical_cores);
    if load_avg[0] > limit {
        Some(format!(
            "Machine appears busy at benchmark start (1m load {:.2} exceeds {:.2} limit for {logical_cores} logical cores); results may be noisy.",
            load_avg[0], limit
        ))
    } else {
        None
    }
}

impl MachineInfo {
    pub(crate) fn collect() -> Self {
        let os = fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|t| {
                t.lines()
                    .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                    .map(|v| v.trim().trim_matches('"').to_owned())
            })
            .unwrap_or_else(|| env::consts::OS.to_owned());
        let kernel = Command::new("uname")
            .arg("-r")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".into());
        let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let cpu_model = cpuinfo
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                matches!(k.trim(), "model name" | "Model" | "Hardware")
                    .then(|| v.trim().to_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "unknown".into());
        let logical_cores = std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1);
        let physical_cores = parse_physical_cores(&cpuinfo);
        let ram_total_mib = fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| {
                t.lines()
                    .find_map(|l| l.strip_prefix("MemTotal:"))
                    .and_then(|r| r.split_whitespace().next())
                    .and_then(|s| s.parse::<u64>().ok())
                    .map(|kib| kib / 1024)
            })
            .unwrap_or(0);
        Self {
            os,
            arch: env::consts::ARCH.to_owned(),
            kernel,
            cpu_model,
            logical_cores,
            physical_cores,
            ram_total_mib,
            cpu_governor: read_cpu_governor(),
        }
    }
}

pub(crate) fn collect_git_state(root: &Path) -> (Option<String>, Option<bool>) {
    let run_git = |args: &[&str]| {
        Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
    };
    let commit = run_git(&["rev-parse", "HEAD"])
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let dirty = run_git(&["status", "--porcelain"]).map(|s| !s.trim().is_empty());
    (commit, dirty)
}

pub(crate) fn read_load_avg_or_zero() -> [f64; 3] {
    load_average_values().unwrap_or([0.0, 0.0, 0.0])
}

fn parse_physical_cores(cpuinfo: &str) -> Option<usize> {
    let mut pairs = BTreeSet::new();
    let (mut phys, mut core) = (None, None);
    for line in cpuinfo.lines() {
        if line.trim().is_empty() {
            if let (Some(p), Some(c)) = (phys.take(), core.take()) {
                pairs.insert((p, c));
            }
        } else if let Some((k, v)) = line.split_once(':') {
            match k.trim() {
                "physical id" => phys = Some(v.trim().to_owned()),
                "core id" => core = Some(v.trim().to_owned()),
                _ => {}
            }
        }
    }
    if let (Some(p), Some(c)) = (phys, core) {
        pairs.insert((p, c));
    }
    (!pairs.is_empty()).then_some(pairs.len())
}

fn read_cpu_governor() -> String {
    let mut govs = BTreeSet::new();
    if let Ok(entries) = fs::read_dir("/sys/devices/system/cpu") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name
                .to_str()
                .is_some_and(|n| n.starts_with("cpu") && n[3..].bytes().all(|b| b.is_ascii_digit()))
                && let Ok(g) = fs::read_to_string(entry.path().join("cpufreq/scaling_governor"))
            {
                let t = g.trim();
                if !t.is_empty() {
                    govs.insert(t.to_owned());
                }
            }
        }
    }
    if govs.is_empty() {
        "unknown".into()
    } else {
        govs.into_iter().collect::<Vec<_>>().join(",")
    }
}

pub(crate) fn file_sha1_opt(path: &Path) -> Option<String> {
    crate::file_sha1(path).ok()
}

pub(crate) fn load_report(path: &Path) -> Result<BenchReport> {
    let text = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&text)
        .map_err(|e| format!("failed to parse {}: {e}", path.display()))?)
}
