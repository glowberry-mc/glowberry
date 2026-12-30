use std::{collections::BTreeMap, env, fs, process::Command};

use super::{
    scenarios::{alternated_order, scan_fatal_server_log},
    schema::{
        BenchReport, BenchSettings, MEMORY_MEASURE_DESCRIPTION, MEMORY_MEASURE_NAME, MachineInfo,
        MetricSummary, SCENARIO_VERSION, SCHEMA_VERSION, ScenarioResult, ServerInfo, TrialRecord,
        ValidityCheck, busy_machine_warning, load_report, publishability_reasons,
    },
    servers::{scrub_glowberry_env, scrub_jvm_env},
    stats::{
        Verdict, check_compatibility, compare_metric, compare_reports, failure_rate_regressed,
        headline_ratio, median_min_max, ranges_overlap, summarise_trials,
    },
    write_report_atomic,
};
use crate::process::TrialDir;

fn sample_machine() -> MachineInfo {
    MachineInfo {
        os: "Linux".into(),
        arch: "x86_64".into(),
        kernel: "6.12.0".into(),
        cpu_model: "Test CPU".into(),
        logical_cores: 16,
        physical_cores: Some(8),
        ram_total_mib: 32768,
        cpu_governor: "performance".into(),
    }
}

fn sample_settings() -> BenchSettings {
    BenchSettings {
        trials: 3,
        scenarios: vec!["startup".into(), "memory".into(), "explore".into()],
        memory_bots: vec![0, 1, 5, 20],
        view_distance: 10,
        simulation_distance: 10,
        max_players: 32,
        flat_seed: 1,
        explore_seed: 42,
        explore_structures: true,
        explore_bots: 4,
        explore_waypoints: 12,
        explore_step_chunks: 4,
        memory_quiet_secs: 5,
        memory_settle_secs: 20,
        memory_measure: MEMORY_MEASURE_NAME.into(),
        memory_measure_description: MEMORY_MEASURE_DESCRIPTION.into(),
        memory_cap: Some("12G".into()),
        cpu_quota_percent: None,
        nice: Some(15),
        vanilla_heap_mib: None,
    }
}

fn make_summary(values: &[f64], invalid_count: usize) -> MetricSummary {
    let (median, min, max) = median_min_max(values).expect("non-empty");
    MetricSummary {
        median,
        min,
        max,
        valid_count: values.len(),
        invalid_count,
        raw_values: values.to_vec(),
    }
}

fn make_trials(metric: &str, vals: &[Option<f64>]) -> Vec<TrialRecord> {
    vals.iter()
        .enumerate()
        .map(|(i, v)| match v {
            Some(val) => TrialRecord {
                trial: i,
                run_order_index: 0,
                valid: true,
                checks: vec![],
                invalid_reason: None,
                metrics: BTreeMap::from([(metric.into(), *val)]),
            },
            None => TrialRecord {
                trial: i,
                run_order_index: 0,
                valid: false,
                checks: vec![ValidityCheck {
                    name: "check".into(),
                    passed: false,
                    detail: "failed".into(),
                }],
                invalid_reason: Some("failed".into()),
                metrics: BTreeMap::new(),
            },
        })
        .collect()
}

fn sample_report(settled_kib: &[Option<f64>], elapsed_ms: &[Option<f64>]) -> BenchReport {
    let mem_trials = make_trials("settled_memory_kib", settled_kib);
    let exp_trials = make_trials("elapsed_ms", elapsed_ms);
    let mem_summary = summarise_trials(&mem_trials);
    let exp_summary = summarise_trials(&exp_trials);

    BenchReport {
        schema_version: SCHEMA_VERSION,
        scenario_version: SCENARIO_VERSION,
        quick: false,
        publishable: true,
        git_commit: Some("1234567890abcdef".into()),
        git_dirty: Some(false),
        machine: sample_machine(),
        load_avg_start: [0.3, 0.2, 0.1],
        load_avg_end: [0.4, 0.3, 0.2],
        busy_warning: None,
        settings: sample_settings(),
        servers: vec![ServerInfo {
            id: "glowberry".into(),
            label: "Glowberry".into(),
            version: "glowberry 0.1.0 (mc 26.4)".into(),
            binary_source: "workspace".into(),
            binary_sha1: Some("deadbeef".into()),
        }],
        results: vec![
            ScenarioResult {
                scenario: "memory_0".into(),
                server_id: "glowberry".into(),
                trials: mem_trials,
                summary: mem_summary,
            },
            ScenarioResult {
                scenario: "explore".into(),
                server_id: "glowberry".into(),
                trials: exp_trials,
                summary: exp_summary,
            },
        ],
    }
}

#[test]
fn statistics_handle_odd_even_and_empty_slices() {
    assert_eq!(median_min_max(&[]), None);
    assert_eq!(median_min_max(&[42.0]), Some((42.0, 42.0, 42.0)));
    assert_eq!(
        median_min_max(&[30.0, 10.0, 20.0]),
        Some((20.0, 10.0, 30.0))
    );
    assert_eq!(
        median_min_max(&[40.0, 10.0, 20.0, 30.0]),
        Some((25.0, 10.0, 40.0))
    );
}

#[test]
fn invalid_trials_are_excluded_from_summaries_and_counted() {
    let mut trials = make_trials(
        "settled_memory_kib",
        &[Some(20_000.0), None, Some(22_000.0)],
    );
    // Even if an invalid trial captured a huge metric, summary must ignore it.
    trials[1]
        .metrics
        .insert("settled_memory_kib".into(), 9_999_999.0);
    let summary = summarise_trials(&trials);
    let mem = &summary["settled_memory_kib"];
    assert_eq!(mem.median, 21_000.0);
    assert_eq!(mem.min, 20_000.0);
    assert_eq!(mem.max, 22_000.0);
    assert_eq!(mem.valid_count, 2);
    assert_eq!(mem.invalid_count, 1);
    assert_eq!(mem.raw_values, vec![20_000.0, 22_000.0]);

    assert!(summarise_trials(&[trials[1].clone()]).is_empty());
}

#[test]
fn publishability_requires_clean_quiet_full_valid_runs() {
    let ok_res = sample_report(
        &[Some(18_000.0), Some(18_100.0), Some(18_200.0)],
        &[Some(10_000.0), Some(10_100.0), Some(10_200.0)],
    )
    .results;
    assert!(publishability_reasons(false, Some(false), None, 3, &ok_res).is_empty());
    assert!(!publishability_reasons(true, Some(false), None, 3, &ok_res).is_empty());
    assert!(!publishability_reasons(false, Some(true), None, 3, &ok_res).is_empty());
    assert!(!publishability_reasons(false, Some(false), Some("busy"), 3, &ok_res).is_empty());
    assert!(!publishability_reasons(false, Some(false), None, 2, &ok_res).is_empty());

    let partial = sample_report(
        &[Some(18_000.0), None, Some(18_200.0)],
        &[Some(10_000.0), Some(10_100.0), Some(10_200.0)],
    )
    .results;
    assert!(!publishability_reasons(false, Some(false), None, 3, &partial).is_empty());
}

#[test]
fn headline_ratio_requires_three_valid_trials_disjoint_ranges_and_floor() {
    assert!(ranges_overlap(10.0, 20.0, 20.0, 30.0));
    assert!(!ranges_overlap(10.0, 19.9, 20.0, 30.0));

    // Fewer than 3 valid trials must never produce a ratio headline.
    let two_fast = make_summary(&[10.0, 11.0], 0);
    let two_slow = make_summary(&[100.0, 110.0], 0);
    assert_eq!(headline_ratio("elapsed_ms", &two_fast, &two_slow), None);

    // Overlapping ranges must never produce a ratio headline.
    let a = make_summary(&[100.0, 120.0, 200.0], 0);
    let b = make_summary(&[180.0, 240.0, 260.0], 0);
    assert_eq!(headline_ratio("elapsed_ms", &a, &b), None);

    // Informational metrics (including corridor_wait_ms) never get a headline ratio.
    let fast = make_summary(&[10.0, 11.0, 12.0], 0);
    let slow = make_summary(&[100.0, 110.0, 120.0], 0);
    assert_eq!(headline_ratio("corridor_wait_ms", &fast, &slow), None);
    assert_eq!(headline_ratio("cpu_time_ms", &fast, &slow), None);
    assert_eq!(headline_ratio("unique_new_chunks", &fast, &slow), None);
    assert_eq!(
        headline_ratio("elapsed_ms", &fast, &slow).as_deref(),
        Some("10.0x lower")
    );
}

#[test]
fn comparison_flags_regressions_inconclusive_overlaps_lost_validity_and_missing_entries() {
    // Disjoint regression past threshold -> Regression.
    let base = make_summary(&[100.0, 101.0, 102.0], 0);
    let worse = make_summary(&[124.0, 126.0, 128.0], 0);
    assert_eq!(
        compare_metric(
            "memory_0",
            "glowberry",
            "settled_memory_kib",
            Some(&base),
            Some(&worse),
            10.0
        )
        .verdict,
        Verdict::Regression
    );

    // [100, 100, 200] vs [150, 150, 150]: median +50% worse, ranges overlap -> Inconclusive (NOT Ok!).
    let wide = make_summary(&[100.0, 100.0, 200.0], 0);
    let shifted = make_summary(&[150.0, 150.0, 150.0], 0);
    let inc = compare_metric(
        "memory_0",
        "glowberry",
        "settled_memory_kib",
        Some(&wide),
        Some(&shifted),
        10.0,
    );
    assert_eq!(inc.verdict, Verdict::Inconclusive);
    assert!(inc.overlap);

    // Near-zero metric below ratio_floor stays Unchanged.
    let z0 = make_summary(&[0.01, 0.02, 0.03], 0);
    let z1 = make_summary(&[0.05, 0.06, 0.07], 0);
    assert_eq!(
        compare_metric(
            "explore",
            "glowberry",
            "tick_mspt_mean",
            Some(&z0),
            Some(&z1),
            10.0
        )
        .verdict,
        Verdict::Unchanged
    );

    // Candidate losing valid trials (2/3 vs 3/3) must fail comparison.
    let rep_full = sample_report(
        &[Some(20_000.0), Some(20_100.0), Some(20_200.0)],
        &[Some(10_000.0), Some(10_100.0), Some(10_200.0)],
    );
    let rep_lost = sample_report(
        &[Some(20_000.0), None, Some(20_200.0)],
        &[Some(10_000.0), Some(10_100.0), Some(10_200.0)],
    );
    let lost_cmp = compare_reports(&rep_full, &rep_lost, None, 10.0, false).unwrap();
    assert!(lost_cmp.failure_count() >= 1);
    assert!(
        lost_cmp
            .rows
            .iter()
            .any(|r| r.metric == "validity" && r.verdict == Verdict::Regression)
    );

    // Failure rate comparison: 2 failures in 10 (20%) must NOT look worse than 1 in 3 (33.3%).
    assert!(!failure_rate_regressed(1, 3, 2, 10));
    assert!(failure_rate_regressed(0, 3, 1, 10));
    assert!(failure_rate_regressed(1, 10, 1, 3));
    let rep_1_of_3 = sample_report(
        &[Some(20_000.0), None, Some(20_200.0)],
        &[Some(10_000.0), Some(10_100.0), Some(10_200.0)],
    );
    let rep_2_of_10 = sample_report(
        &[
            Some(20_000.0),
            None,
            Some(20_050.0),
            Some(20_100.0),
            Some(20_100.0),
            None,
            Some(20_150.0),
            Some(20_150.0),
            Some(20_200.0),
            Some(20_200.0),
        ],
        &[Some(10_000.0), Some(10_100.0), Some(10_200.0)],
    );
    let rate_cmp = compare_reports(&rep_1_of_3, &rep_2_of_10, None, 10.0, false).unwrap();
    assert_eq!(
        rate_cmp.failure_count(),
        0,
        "2/10 invalid rate (20%) must not fail against 1/3 (33.3%)"
    );

    // Missing scenario in candidate must be reported and fail, not silently dropped.
    let mut rep_missing = rep_full.clone();
    rep_missing.results.pop();
    let miss_cmp = compare_reports(&rep_full, &rep_missing, None, 10.0, false).unwrap();
    assert!(miss_cmp.failure_count() >= 1);
    assert!(
        miss_cmp
            .rows
            .iter()
            .any(|r| r.scenario == "explore" && r.verdict == Verdict::MissingInCandidate)
    );

    // Extra scenario in candidate is reported as MissingInBaseline, not dropped.
    let extra_cmp = compare_reports(&rep_missing, &rep_full, None, 10.0, false).unwrap();
    assert_eq!(extra_cmp.failure_count(), 0);
    assert!(
        extra_cmp
            .rows
            .iter()
            .any(|r| r.scenario == "explore" && r.verdict == Verdict::MissingInBaseline)
    );
}

#[test]
fn comparison_refuses_mismatched_files_unless_overridden() {
    let base = sample_report(
        &[Some(20_000.0), Some(20_200.0), Some(20_400.0)],
        &[Some(10_000.0), Some(10_100.0), Some(10_200.0)],
    );
    let mut same = base.clone();
    same.git_commit = Some("fedcba0987654321".into());
    same.load_avg_start = [0.9, 0.8, 0.7];
    assert!(check_compatibility(&base, &same).is_empty());
    let ok = compare_reports(&base, &same, None, 10.0, false).unwrap();
    assert_eq!(ok.failure_count(), 0);
    assert_eq!(ok.inconclusive_count(), 0);

    let mut bad_ver = base.clone();
    bad_ver.scenario_version += 1;
    assert!(compare_reports(&base, &bad_ver, None, 10.0, false).is_err());

    let mut bad_vd = base.clone();
    bad_vd.settings.view_distance = 12;
    assert!(compare_reports(&base, &bad_vd, None, 10.0, false).is_err());

    let mut bad_machine = base.clone();
    bad_machine.machine.cpu_governor = "powersave".into();
    assert!(compare_reports(&base, &bad_machine, None, 10.0, false).is_err());
    let forced = compare_reports(&base, &bad_machine, None, 10.0, true).unwrap();
    assert!(!forced.mismatches.is_empty());
}

#[test]
fn env_scrubbing_clears_jvm_and_glowberry_overrides() {
    let mut jvm_cmd = Command::new("java");
    scrub_jvm_env(&mut jvm_cmd);
    let removed: Vec<_> = jvm_cmd
        .get_envs()
        .filter(|&(_, v)| v.is_none())
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    for expected in [
        "JAVA_TOOL_OPTIONS",
        "JDK_JAVA_OPTIONS",
        "_JAVA_OPTIONS",
        "JAVA_OPTS",
        "CLASSPATH",
    ] {
        assert!(
            removed.iter().any(|k| k == expected),
            "expected {expected} to be removed from JVM command"
        );
    }

    // Any GLOWBERRY_* currently in the process environment must be removed by scrub_glowberry_env.
    let mut gb_cmd = Command::new("glowberry");
    scrub_glowberry_env(&mut gb_cmd);
    let gb_removed: Vec<_> = gb_cmd
        .get_envs()
        .filter(|&(_, v)| v.is_none())
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    for (k, _) in env::vars() {
        if k.starts_with("GLOWBERRY_") || k == "RUST_LOG" {
            assert!(
                gb_removed.contains(&k),
                "inherited {k} was not scrubbed from Glowberry command"
            );
        }
    }
}

#[test]
fn atomic_report_write_load_and_helpers() {
    let dir = TrialDir::new("glowberry-bench-test").unwrap();
    let out = dir.0.join("results.json");
    let report = sample_report(
        &[Some(19_500.0), Some(19_600.0), Some(19_700.0)],
        &[Some(10_000.0), Some(10_050.0), Some(10_100.0)],
    );
    write_report_atomic(&out, &report).unwrap();
    assert_eq!(load_report(&out).unwrap(), report);
    assert_eq!(alternated_order(2, 0), vec![0, 1]);
    assert_eq!(alternated_order(2, 1), vec![1, 0]);
    assert!(busy_machine_warning([0.5, 0.4, 0.3], 32).is_none());
    assert!(busy_machine_warning([2.5, 1.0, 0.5], 32).is_some());
    assert!(scan_fatal_server_log("[INFO] Done").is_none());
    assert!(scan_fatal_server_log("OutOfMemoryError").is_some());
}

#[test]
fn collected_machine_metadata_excludes_personal_details() {
    let json = serde_json::to_string(&MachineInfo::collect()).unwrap();
    if let Ok(home) = env::var("HOME")
        && !home.is_empty()
    {
        assert!(!json.contains(&home), "leaked HOME: {json}");
    }
    if let Ok(user) = env::var("USER")
        && user.len() >= 4
    {
        assert!(!json.contains(&user), "leaked USER: {json}");
    }
    if let Ok(host) = fs::read_to_string("/proc/sys/kernel/hostname") {
        let host = host.trim();
        if host.len() >= 4 {
            assert!(!json.contains(host), "leaked hostname: {json}");
        }
    }
}
