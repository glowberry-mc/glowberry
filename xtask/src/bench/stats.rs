//! Summary statistics, overlap guards and noise-aware report comparisons.

use std::collections::{BTreeMap, BTreeSet};

use super::schema::{
    BenchReport, MetricDirection, MetricSummary, ScenarioResult, TrialRecord, metric_spec,
};
use crate::Result;

pub(crate) const MIN_HEADLINE_SAMPLES: usize = 3;

pub(crate) fn median_min_max(values: &[f64]) -> Option<(f64, f64, f64)> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    let median = if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) * 0.5
    };
    Some((median, sorted[0], *sorted.last()?))
}

/// Summarises valid trials only; invalid trials are counted and excluded.
pub(crate) fn summarise_trials(trials: &[TrialRecord]) -> BTreeMap<String, MetricSummary> {
    let valid: Vec<&TrialRecord> = trials.iter().filter(|t| t.valid).collect();
    let invalid_count = trials.len() - valid.len();
    let names: BTreeSet<&String> = trials.iter().flat_map(|t| t.metrics.keys()).collect();

    names
        .into_iter()
        .filter_map(|name| {
            let raw: Vec<f64> = valid
                .iter()
                .filter_map(|t| t.metrics.get(name).copied())
                .filter(|v| v.is_finite())
                .collect();
            let (median, min, max) = median_min_max(&raw)?;
            Some((
                name.clone(),
                MetricSummary {
                    median,
                    min,
                    max,
                    valid_count: raw.len(),
                    invalid_count,
                    raw_values: raw,
                },
            ))
        })
        .collect()
}

pub(crate) fn ranges_overlap(a_min: f64, a_max: f64, b_min: f64, b_max: f64) -> bool {
    a_min <= b_max && b_min <= a_max
}

/// Returns a ratio headline only with >= 3 valid trials on both sides, disjoint
/// ranges, a non-informational metric, and medians above `ratio_floor`.
pub(crate) fn headline_ratio(
    metric: &str,
    subject: &MetricSummary,
    reference: &MetricSummary,
) -> Option<String> {
    let spec = metric_spec(metric);
    if spec.direction == MetricDirection::Informational
        || subject.valid_count < MIN_HEADLINE_SAMPLES
        || reference.valid_count < MIN_HEADLINE_SAMPLES
        || ranges_overlap(subject.min, subject.max, reference.min, reference.max)
        || subject.median < spec.ratio_floor
        || reference.median < spec.ratio_floor
    {
        return None;
    }
    if subject.median < reference.median {
        Some(format!("{:.1}x lower", reference.median / subject.median))
    } else {
        Some(format!("{:.1}x higher", subject.median / reference.median))
    }
}

/// Checks whether two reports share schema, scenario version, settings and
/// machine hardware.
pub(crate) fn check_compatibility(a: &BenchReport, b: &BenchReport) -> Vec<String> {
    let mut out = Vec::new();
    if a.schema_version != b.schema_version {
        out.push(format!(
            "schema_version differs: {} vs {}",
            a.schema_version, b.schema_version
        ));
    }
    if a.scenario_version != b.scenario_version {
        out.push(format!(
            "scenario_version differs: {} vs {}",
            a.scenario_version, b.scenario_version
        ));
    }
    if a.quick != b.quick {
        out.push(format!("quick mode differs: {} vs {}", a.quick, b.quick));
    }
    diff_json_fields(
        "setting",
        &a.settings,
        &b.settings,
        &["trials", "scenarios"],
        &mut out,
    );
    diff_json_fields("machine", &a.machine, &b.machine, &[], &mut out);
    out
}

fn diff_json_fields<T: serde::Serialize>(
    prefix: &str,
    a: &T,
    b: &T,
    ignore: &[&str],
    out: &mut Vec<String>,
) {
    let (Ok(serde_json::Value::Object(ma)), Ok(serde_json::Value::Object(mb))) =
        (serde_json::to_value(a), serde_json::to_value(b))
    else {
        return;
    };
    for (k, va) in &ma {
        if !ignore.contains(&k.as_str()) && mb.get(k) != Some(va) {
            out.push(format!(
                "{prefix} {k} differs: {va} vs {}",
                mb.get(k).map_or("null".into(), ToString::to_string)
            ));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Improved,
    Unchanged,
    Inconclusive,
    Regression,
    MissingInCandidate,
    MissingInBaseline,
    BothInvalid,
}

impl Verdict {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Improved => "IMPROVED",
            Self::Unchanged => "OK",
            Self::Inconclusive => "INCONCLUSIVE",
            Self::Regression => "REGRESSION",
            Self::MissingInCandidate => "MISSING",
            Self::MissingInBaseline => "NEW",
            Self::BothInvalid => "INVALID",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct MetricComparison {
    pub scenario: String,
    pub server_id: String,
    pub metric: String,
    pub baseline: Option<MetricSummary>,
    pub candidate: Option<MetricSummary>,
    pub worse_pct: Option<f64>,
    pub overlap: bool,
    pub verdict: Verdict,
    pub note: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct CompareReport {
    pub threshold_pct: f64,
    pub mismatches: Vec<String>,
    pub rows: Vec<MetricComparison>,
}

impl CompareReport {
    pub(crate) fn failure_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| matches!(r.verdict, Verdict::Regression | Verdict::MissingInCandidate))
            .count()
    }

    pub(crate) fn inconclusive_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.verdict == Verdict::Inconclusive)
            .count()
    }
}

fn note_row(
    scenario: &str,
    server_id: &str,
    metric: &str,
    verdict: Verdict,
    note: String,
) -> MetricComparison {
    MetricComparison {
        scenario: scenario.into(),
        server_id: server_id.into(),
        metric: metric.into(),
        baseline: None,
        candidate: None,
        worse_pct: None,
        overlap: false,
        verdict,
        note: Some(note),
    }
}

pub(crate) fn compare_metric(
    scenario: &str,
    server_id: &str,
    metric: &str,
    a: Option<&MetricSummary>,
    b: Option<&MetricSummary>,
    threshold_pct: f64,
) -> MetricComparison {
    let spec = metric_spec(metric);
    let make = |worse_pct, overlap, verdict, note| MetricComparison {
        scenario: scenario.into(),
        server_id: server_id.into(),
        metric: metric.into(),
        baseline: a.cloned(),
        candidate: b.cloned(),
        worse_pct,
        overlap,
        verdict,
        note,
    };

    match (
        a.filter(|s| s.valid_count > 0),
        b.filter(|s| s.valid_count > 0),
    ) {
        (None, None) => make(
            None,
            false,
            Verdict::BothInvalid,
            Some("no valid trials".into()),
        ),
        (Some(_), None) => make(
            None,
            false,
            if b.is_some() {
                Verdict::Regression
            } else {
                Verdict::MissingInCandidate
            },
            Some("missing or invalid in candidate".into()),
        ),
        (None, Some(_)) => make(
            None,
            false,
            if a.is_some() {
                Verdict::Improved
            } else {
                Verdict::MissingInBaseline
            },
            Some("not present or invalid in baseline".into()),
        ),
        (Some(a), Some(b)) => {
            let overlap = ranges_overlap(a.min, a.max, b.min, b.max);
            if spec.direction == MetricDirection::Informational {
                return make(None, overlap, Verdict::Unchanged, None);
            }
            let diff = b.median - a.median;
            if a.median < spec.ratio_floor && diff.abs() < spec.ratio_floor {
                return make(None, overlap, Verdict::Unchanged, None);
            }
            let worse_pct = diff / a.median.max(spec.ratio_floor) * 100.0;
            let (verdict, note) = if worse_pct > threshold_pct {
                if overlap {
                    (
                        Verdict::Inconclusive,
                        Some(
                            "median past threshold, ranges overlap; rerun with more --trials"
                                .into(),
                        ),
                    )
                } else {
                    (Verdict::Regression, None)
                }
            } else if worse_pct < -threshold_pct && !overlap {
                (Verdict::Improved, None)
            } else {
                (Verdict::Unchanged, None)
            };
            make(Some(worse_pct), overlap, verdict, note)
        }
    }
}

/// Returns true when candidate's invalid trial rate strictly exceeds baseline's.
pub(crate) fn failure_rate_regressed(
    inv_a: usize,
    total_a: usize,
    inv_b: usize,
    total_b: usize,
) -> bool {
    total_a > 0
        && total_b > 0
        && (inv_b as u128) * (total_a as u128) > (inv_a as u128) * (total_b as u128)
}

pub(crate) fn compare_reports(
    baseline: &BenchReport,
    candidate: &BenchReport,
    server_filter: Option<&str>,
    threshold_pct: f64,
    allow_mismatch: bool,
) -> Result<CompareReport> {
    if !threshold_pct.is_finite() || threshold_pct < 0.0 {
        return Err("--threshold must be a non-negative finite number".into());
    }
    let mismatches = check_compatibility(baseline, candidate);
    if !mismatches.is_empty() && !allow_mismatch {
        let details = mismatches
            .iter()
            .map(|m| format!("  - {m}"))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!(
            "refusing to compare incompatible benchmark files (pass --allow-mismatch to override):\n{details}"
        )
        .into());
    }

    fn index<'a>(
        r: &'a BenchReport,
        filter: Option<&str>,
    ) -> BTreeMap<(String, String), &'a ScenarioResult> {
        r.results
            .iter()
            .filter(|e| filter.is_none_or(|id| id == e.server_id))
            .map(|e| ((e.scenario.clone(), e.server_id.clone()), e))
            .collect()
    }
    let (map_a, map_b) = (
        index(baseline, server_filter),
        index(candidate, server_filter),
    );
    let keys: BTreeSet<(String, String)> = map_a.keys().chain(map_b.keys()).cloned().collect();
    if keys.is_empty() {
        return Err("no benchmark entries found for comparison".into());
    }

    let mut rows = Vec::new();
    for (scenario, server_id) in keys {
        match (
            map_a.get(&(scenario.clone(), server_id.clone())),
            map_b.get(&(scenario.clone(), server_id.clone())),
        ) {
            (Some(_), None) => rows.push(note_row(
                &scenario,
                &server_id,
                "(scenario)",
                Verdict::MissingInCandidate,
                "scenario missing in candidate".into(),
            )),
            (None, Some(_)) => rows.push(note_row(
                &scenario,
                &server_id,
                "(scenario)",
                Verdict::MissingInBaseline,
                "scenario not in baseline".into(),
            )),
            (Some(ra), Some(rb)) => {
                let (va, ta) = (
                    ra.trials.iter().filter(|t| t.valid).count(),
                    ra.trials.len(),
                );
                let (vb, tb) = (
                    rb.trials.iter().filter(|t| t.valid).count(),
                    rb.trials.len(),
                );
                if failure_rate_regressed(ta - va, ta, tb - vb, tb) {
                    rows.push(note_row(
                        &scenario,
                        &server_id,
                        "validity",
                        Verdict::Regression,
                        format!("higher invalid rate ({vb}/{tb} valid vs {va}/{ta})"),
                    ));
                }
                let metrics: BTreeSet<&String> =
                    ra.summary.keys().chain(rb.summary.keys()).collect();
                if metrics.is_empty() {
                    rows.push(compare_metric(
                        &scenario,
                        &server_id,
                        "validity",
                        None,
                        None,
                        threshold_pct,
                    ));
                    continue;
                }
                for m in metrics {
                    if metric_spec(m).direction != MetricDirection::Informational {
                        rows.push(compare_metric(
                            &scenario,
                            &server_id,
                            m,
                            ra.summary.get(m),
                            rb.summary.get(m),
                            threshold_pct,
                        ));
                    }
                }
            }
            (None, None) => {}
        }
    }

    Ok(CompareReport {
        threshold_pct,
        mismatches,
        rows,
    })
}
