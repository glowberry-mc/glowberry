//! Times heavy redstone on Glowberry and on vanilla, tick by tick.
//!
//! Both sides build the circuits in `tools/redstone-probe/bench.txt` in a
//! world with no players and time each tick, with the changes made just
//! before it. Vanilla runs through the redstone probe, as a black box.

use std::{collections::BTreeMap, env, fs, path::Path, process::Command};

use crate::{Result, workspace_root};

/// Ticks left out at the start of each circuit, while Java warms up.
const WARM_UP: u32 = 200;

pub fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut glowberry_only = false;
    let mut layouts = workspace_root().join("tools/redstone-probe/bench.txt");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--glowberry-only" => glowberry_only = true,
            "--layouts" => layouts = args.next().ok_or("--layouts needs a file")?.into(),
            other => return Err(format!("unknown option {other}").into()),
        }
    }
    let work = env::temp_dir().join(format!("glowberry-redstone-bench-{}", std::process::id()));
    fs::create_dir_all(&work)?;
    let ours = work.join("glowberry-bench.txt");
    let status = Command::new("cargo")
        .current_dir(workspace_root())
        .args([
            "test",
            "--release",
            "-p",
            "glowberry-server",
            "redstone_bench",
        ])
        .args(["--", "--ignored", "--exact"])
        .arg("game::redstone::tests::redstone_bench")
        .env("GLOWBERRY_REDSTONE_BENCH", &layouts)
        .env("GLOWBERRY_REDSTONE_BENCH_OUT", &ours)
        .status()?;
    if !status.success() {
        return Err("the Glowberry run failed".into());
    }
    let ours = timings(&ours)?;
    let theirs = if glowberry_only {
        BTreeMap::new()
    } else {
        let status = Command::new(workspace_root().join("tools/redstone-probe/run.sh"))
            .arg("bench")
            .arg(&work)
            .arg(&layouts)
            .status()?;
        if !status.success() {
            return Err("the vanilla run failed".into());
        }
        timings(&work.join("vanilla-bench.txt"))?
    };
    println!(
        "{:<18} {:>14} {:>14} {:>14} {:>14} {:>8}",
        "circuit", "Glowberry mean", "Glowberry p95", "vanilla mean", "vanilla p95", "speed-up"
    );
    for (name, ours) in &ours {
        let (mean, p95) = summary(ours);
        match theirs.get(name).map(|times| summary(times)) {
            Some((their_mean, their_p95)) => println!(
                "{name:<18} {mean:>11.3} ms {p95:>11.3} ms {their_mean:>11.3} ms {their_p95:>11.3} ms {:>7.1}x",
                their_mean / mean
            ),
            None => println!("{name:<18} {mean:>11.3} ms {p95:>11.3} ms"),
        }
    }
    fs::remove_dir_all(&work)?;
    Ok(())
}

/// Each circuit's tick times in milliseconds, past the warm-up.
fn timings(path: &Path) -> Result<BTreeMap<String, Vec<f64>>> {
    let mut times: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for line in fs::read_to_string(path)?.lines() {
        let mut fields = line.split(' ');
        let (Some(name), Some(tick), Some(nanos)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if tick.parse::<u32>()? > WARM_UP {
            times
                .entry(name.to_owned())
                .or_default()
                .push(nanos.parse::<f64>()? / 1e6);
        }
    }
    Ok(times)
}

fn summary(times: &[f64]) -> (f64, f64) {
    let mut sorted = times.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
    let p95 = sorted[(sorted.len() * 95).div_ceil(100).saturating_sub(1)];
    (mean, p95)
}
