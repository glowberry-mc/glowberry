//! Compares a fast path with a simple version of it on random input.
//!
//! A case is a list of steps, all of it drawn from one seed, so the same seed
//! always gives the same result. A case that fails is cut down for as long as
//! it still fails, then the test panics with the seed and the steps left.
//!
//! `GLOWBERRY_CHECK_SEEDS` runs other seeds than a test's own: `17` for one or
//! `0..100000` for a range.

use std::{fmt::Debug, ops::Range, panic::AssertUnwindSafe, path::Path};

use crate::rng::Rng;

/// Marks a recording as incomplete so `tools/replays.sh` treats the failure as
/// a crash rather than a known failure, without exposing paths in public logs.
#[track_caller]
pub(crate) fn incomplete_recording(what: &str) -> ! {
    eprintln!("GLOWBERRY_INCOMPLETE_RECORDING");
    panic!("incomplete recording: {what}");
}

/// Reads a recording file, marking a missing or empty file as incomplete.
#[track_caller]
pub(crate) fn read_recording(path: &Path) -> String {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|err| incomplete_recording(&format!("missing {}: {err}", path.display())));
    if text.trim().is_empty() {
        incomplete_recording(&format!("empty {}", path.display()));
    }
    text
}

/// What differs, for a case that fails.
pub type Checked = Result<(), String>;

/// Cases tried while cutting one down. It gets there in far fewer.
const TRIES: usize = 5_000;

/// Runs the case of each seed. `simpler` gives what to try in place of a step,
/// each closer to nothing than the step itself. `run` starts afresh each time
/// and says where the two versions differ. A panic in it counts as well.
#[track_caller]
pub fn compare<S: Clone + Debug>(
    seeds: Range<u64>,
    draw: impl Fn(&mut Rng) -> Vec<S>,
    simpler: impl Fn(&S) -> Vec<S>,
    mut run: impl FnMut(&[S]) -> Checked,
) {
    let mut fails = |steps: &[S]| {
        std::panic::catch_unwind(AssertUnwindSafe(|| run(steps)))
            .unwrap_or_else(|panic| {
                let text = (panic.downcast_ref::<String>().map(String::as_str))
                    .or_else(|| panic.downcast_ref::<&str>().copied());
                Err(format!("it panicked: {}", text.unwrap_or("no message")))
            })
            .err()
    };
    for seed in chosen().unwrap_or(seeds) {
        let mut steps = draw(&mut Rng::seeded(seed));
        let Some(mut fault) = fails(&steps) else {
            continue;
        };
        let drawn = steps.len();
        cut_down(&mut steps, simpler, |fewer| {
            let found = fails(fewer);
            let still = found.is_some();
            fault = found.unwrap_or_else(|| std::mem::take(&mut fault));
            still
        });
        let left: String = steps
            .iter()
            .map(|step| format!("    {step:?},\n"))
            .collect();
        panic!(
            "{fault}\nGLOWBERRY_CHECK_SEEDS={seed} fails, cut down from {drawn} steps to:\n{left}"
        );
    }
}

fn chosen() -> Option<Range<u64>> {
    let text = std::env::var("GLOWBERRY_CHECK_SEEDS").ok()?;
    let number = |text: &str| text.trim().parse::<u64>().ok();
    let range = match text.split_once("..") {
        Some((from, to)) => number(from).zip(number(to)),
        None => number(&text).map(|seed| (seed, seed.saturating_add(1))),
    };
    let (from, to) = range.unwrap_or_else(|| panic!("no seeds in {text:?}"));
    Some(from..to)
}

/// Drops runs of steps, long ones first, then tries simpler ones in place of
/// those left, until neither gets any further.
fn cut_down<S: Clone>(
    steps: &mut Vec<S>,
    simpler: impl Fn(&S) -> Vec<S>,
    mut fails: impl FnMut(&[S]) -> bool,
) {
    let mut tries = 0;
    let mut still_fails = |steps: &[S]| {
        tries += 1;
        tries <= TRIES && fails(steps)
    };
    loop {
        let mut shorter = false;
        let mut run = steps.len().div_ceil(2);
        while run > 0 {
            let mut at = 0;
            while at < steps.len() {
                let mut fewer = steps.clone();
                fewer.drain(at..(at + run).min(steps.len()));
                if still_fails(&fewer) {
                    *steps = fewer;
                    shorter = true;
                } else {
                    at += run;
                }
            }
            run /= 2;
        }
        let mut plainer = false;
        for at in 0..steps.len() {
            while let Some(step) = simpler(&steps[at]).into_iter().find(|step| {
                let mut other = steps.clone();
                other[at] = step.clone();
                still_fails(&other)
            }) {
                steps[at] = step;
                plainer = true;
            }
        }
        if !shorter && !plainer {
            return;
        }
    }
}

/// Numbers to try in place of `n`, all nearer to nought.
pub fn smaller(n: f64) -> impl Iterator<Item = f64> {
    [0.0, (n / 2.0).trunc(), n.trunc()]
        .into_iter()
        .filter(move |other| other.abs() < n.abs())
}

#[test]
fn a_failure_is_cut_down_the_same_way_each_time() {
    // Wrong once three numbers of ten or more have gone in.
    let run = |steps: &[f64]| match steps.iter().filter(|&&n| n >= 10.0).count() {
        ..3 => Ok(()),
        many => Err(format!("{many} are too many")),
    };
    let fault = || {
        let draw = |rng: &mut Rng| (0..40).map(|_| rng.between_f64(0.0, 99.0)).collect();
        let failed = std::panic::catch_unwind(|| {
            compare(0..9, draw, |&n| smaller(n).collect(), run);
        });
        *failed.unwrap_err().downcast::<String>().unwrap()
    };
    let first = fault();
    assert!(
        first.starts_with("3 are too many\nGLOWBERRY_CHECK_SEEDS="),
        "{first}"
    );
    let left: Vec<f64> = (first.lines().skip(2))
        .map(|line| line.trim().trim_end_matches(',').parse().unwrap())
        .collect();
    assert_eq!(left.len(), 3);
    assert!(left.iter().all(|n| (10.0..20.0).contains(n)), "{first}");
    assert_eq!(first, fault());
}
