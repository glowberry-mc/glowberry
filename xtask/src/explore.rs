//! Chunk-streaming exploration benchmark (`cargo xtask explore`) comparing
//! Glowberry against vanilla 26.4 or two Glowberry builds at normal elytra
//! (~34 blocks/s) and stress (~141 blocks/s) flight speeds.

use std::{fs, net::TcpListener, path::Path, process::Command};

use md5::{Digest, Md5};
use serde_json::json;

use crate::{
    Result, TrialDir,
    startup::{
        Outcome, Process, RunningServer, Server, check_interrupt, median, order_for_run,
        parse_args, prepare_servers, print_table, recv_until, spawn_lines,
    },
};

const USAGE: &str = "usage: cargo xtask explore [--runs N] [--compare BASE CANDIDATE]";
const BOT_NAME: &str = "BenchExplore";

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    mean_ms: f64,
    p50_ms: f64,
    p95_ms: f64,
    chunks: usize,
    early: usize,
}

pub fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let Some(opts) = parse_args(args, USAGE)? else {
        return Ok(());
    };
    let comparing = opts.compare.is_some();
    let (servers, bot_bin) = prepare_servers(opts.compare)?;
    let mut elytra: [Vec<Outcome<Sample>>; 2] = [Vec::new(), Vec::new()];
    let mut stress: [Vec<Outcome<Sample>>; 2] = [Vec::new(), Vec::new()];

    for run_idx in 0..opts.runs {
        for srv_idx in order_for_run(run_idx) {
            check_interrupt()?;
            let server = &servers[srv_idx];
            for (label, flag, dest) in [
                ("elytra", "--explore", &mut elytra),
                ("stress", "--explore-stress", &mut stress),
            ] {
                eprintln!(
                    "[explore/{label}] run {}/{} {}",
                    run_idx + 1,
                    opts.runs,
                    server.name()
                );
                let dir = TrialDir::new("glowberry-explore")?;
                dest[srv_idx].push(run_one(&bot_bin, server, &dir.0, flag)?);
            }
        }
    }

    let groups = [("elytra", &elytra), ("stress", &stress)];
    let failed = print_table(
        &servers,
        "Flight",
        &groups,
        &[
            ("chunk mean (ms)", |s: Sample| s.mean_ms),
            ("chunk p50 (ms)", |s: Sample| s.p50_ms),
            ("chunk p95 (ms)", |s: Sample| s.p95_ms),
        ],
        comparing,
    );
    print_early_note(&servers, &groups);
    if failed > 0 {
        return Err(format!("{failed} explore run(s) failed").into());
    }
    Ok(())
}

fn print_early_note(servers: &[Server; 2], groups: &[(&str, &[Vec<Outcome<Sample>>; 2])]) {
    let parts: Vec<String> = groups
        .iter()
        .map(|(label, runs)| {
            let shares: Vec<String> = servers
                .iter()
                .zip(*runs)
                .map(|(srv, list)| {
                    let mut pcts: Vec<f64> = list
                        .iter()
                        .filter_map(|r| {
                            r.as_ref()
                                .ok()
                                .map(|s| s.early as f64 / s.chunks as f64 * 100.0)
                        })
                        .collect();
                    if pcts.is_empty() {
                        format!("{} n/a", srv.name())
                    } else {
                        format!("{} {:.0}%", srv.name(), median(&mut pcts))
                    }
                })
                .collect();
            format!("{label} ({})", shares.join(", "))
        })
        .collect();
    println!(
        "\nEarly chunks (arrived before view, counted as 0 ms): {}.",
        parts.join("; ")
    );
}

fn run_one(bot_bin: &Path, server: &Server, dir: &Path, flag: &str) -> Result<Outcome<Sample>> {
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    server.prepare(dir, port, 16)?;
    let hash = Md5::digest(format!("OfflinePlayer:{BOT_NAME}"));
    let uuid = uuid::Builder::from_md5_bytes(hash.into()).into_uuid();
    let ops = json!([{
        "uuid": uuid.to_string(),
        "name": BOT_NAME,
        "level": 4,
        "bypassesPlayerLimit": false,
    }]);
    fs::write(dir.join("ops.json"), serde_json::to_vec(&ops)?)?;

    let mut srv = RunningServer::spawn(server, dir)?;
    srv.release();

    let addr = format!("127.0.0.1:{port}");
    let mut bot_cmd = Command::new("setsid");
    bot_cmd.arg(bot_bin).args([BOT_NAME, &addr, flag]);
    let mut bot = Process::piped(bot_cmd, dir)?;
    let bot_rx = spawn_lines(bot.0.stdout.take().ok_or("missing bot stdout")?);

    let (mut sample, mut bot_err, mut srv_err) = (None, None, None);
    let _ = recv_until(
        &bot_rx,
        180,
        |line, _| {
            if let Some(rest) = line.strip_prefix("OK ") {
                match parse_sample(rest) {
                    Some(s) => sample = Some(s),
                    None => bot_err = Some(format!("malformed explore result: {rest}")),
                }
            } else if let Some(err) = line.strip_prefix("ERR ") {
                bot_err = Some(err.to_owned());
            }
            Ok(sample.is_some() || bot_err.is_some())
        },
        || {
            srv_err = srv.exited()?;
            Ok(srv_err.is_some())
        },
    )?;
    drop(bot);
    let (_, srv_err) = srv.finish(false, srv_err)?;

    let outcome = if let Some(err) = srv_err.or(bot_err) {
        Err(err)
    } else if let Some(s) = sample {
        eprintln!(
            "  chunk_mean={:.1} ms chunk_p50={:.1} ms chunk_p95={:.1} ms chunks={} early={}",
            s.mean_ms, s.p50_ms, s.p95_ms, s.chunks, s.early
        );
        Ok(s)
    } else {
        Err("explore client did not finish".into())
    };
    Ok(outcome)
}

fn parse_sample(rest: &str) -> Option<Sample> {
    let mut parts = rest.split_whitespace();
    let mean_ms: f64 = parts.next()?.parse().ok()?;
    let p50_ms: f64 = parts.next()?.parse().ok()?;
    let p95_ms: f64 = parts.next()?.parse().ok()?;
    let chunks: usize = parts.next()?.parse().ok()?;
    let early: usize = parts.next()?.parse().ok()?;
    if parts.next().is_some()
        || !mean_ms.is_finite()
        || !p50_ms.is_finite()
        || !p95_ms.is_finite()
        || mean_ms < 0.0
        || p50_ms < 0.0
        || p95_ms < 0.0
        || chunks == 0
        || early > chunks
    {
        return None;
    }
    Some(Sample {
        mean_ms,
        p50_ms,
        p95_ms,
        chunks,
        early,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_and_rejects_bad_samples() {
        assert_eq!(
            parse_sample("48.0 42.5 88.2 921 0"),
            Some(Sample {
                mean_ms: 48.0,
                p50_ms: 42.5,
                p95_ms: 88.2,
                chunks: 921,
                early: 0,
            })
        );
        assert_eq!(
            parse_sample("0.0 0.0 0.0 921 921"),
            Some(Sample {
                mean_ms: 0.0,
                p50_ms: 0.0,
                p95_ms: 0.0,
                chunks: 921,
                early: 921,
            })
        );
        assert_eq!(parse_sample("48.0 42.5 88.2 921"), None);
        assert_eq!(parse_sample("48.0 -1.0 88.2 921 0"), None);
        assert_eq!(parse_sample("48.0 42.5 88.2 921 922"), None);
        assert_eq!(parse_sample("NaN 42.5 88.2 921 0"), None);
        assert_eq!(parse_sample("48.0 42.5 88.2 921 0 extra"), None);
    }
}
