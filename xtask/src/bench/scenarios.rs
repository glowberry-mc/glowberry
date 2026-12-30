//! Benchmark scenarios (`startup`, `memory`, `explore`) with alternated server
//! order and explicit per-trial validity checks.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{ChildStdin, ChildStdout, Command},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;

use super::{
    schema::{BenchSettings, ScenarioResult, TrialRecord, ValidityCheck},
    servers::{LevelType, Server, WorldConfig},
    stats::{median_min_max, summarise_trials},
};
use crate::{
    Result,
    process::{
        Process, ProcessLimits, TreeMemoryTracker, TrialDir, check_interrupt, clk_tck,
        free_loopback_port, pause_ms, read_tree_cpu_ms,
    },
};

const STARTUP_TIMEOUT_SECS: u64 = 120;
const STOP_TIMEOUT_SECS: u64 = 45;
const MEMORY_TIMEOUT_SECS: u64 = 240;
const EXPLORE_TIMEOUT_SECS: u64 = 360;

pub(crate) struct RunContext<'a> {
    pub bot_binary: &'a Path,
    pub work_parent: Option<&'a Path>,
    pub settings: &'a BenchSettings,
    pub limits: &'a ProcessLimits,
    pub ticks_per_sec: u64,
}

impl<'a> RunContext<'a> {
    pub(crate) fn new(
        bot_binary: &'a Path,
        work_parent: Option<&'a Path>,
        settings: &'a BenchSettings,
        limits: &'a ProcessLimits,
    ) -> Self {
        Self {
            bot_binary,
            work_parent,
            settings,
            limits,
            ticks_per_sec: clk_tck(),
        }
    }

    fn trial_dir(&self, prefix: &str) -> Result<TrialDir> {
        match self.work_parent {
            Some(parent) => TrialDir::new_in(parent, prefix),
            None => TrialDir::new(prefix),
        }
    }

    fn world(&self, level_type: LevelType) -> WorldConfig {
        let (seed, generate_structures) = match level_type {
            LevelType::Flat => (self.settings.flat_seed, false),
            LevelType::Normal => (self.settings.explore_seed, self.settings.explore_structures),
        };
        WorldConfig {
            level_type,
            seed,
            generate_structures,
            view_distance: self.settings.view_distance,
            simulation_distance: self.settings.simulation_distance,
            max_players: self.settings.max_players,
            pause_when_empty_secs: 120,
        }
    }

    fn own_pgrp(&self) -> bool {
        !self.limits.uses_systemd_scope()
    }
}

pub(crate) fn alternated_order(server_count: usize, trial_idx: usize) -> Vec<usize> {
    if trial_idx.is_multiple_of(2) {
        (0..server_count).collect()
    } else {
        (0..server_count).rev().collect()
    }
}

/// Runs one scenario across `servers` with alternated order on every trial.
fn run_alternated(
    ctx: &RunContext<'_>,
    servers: &[Server],
    scenario: &str,
    mut run_trial: impl FnMut(&Server, usize, usize) -> Result<TrialRecord>,
) -> Result<Vec<ScenarioResult>> {
    let mut buckets: Vec<Vec<TrialRecord>> = vec![Vec::new(); servers.len()];
    for trial_idx in 0..ctx.settings.trials {
        for (order_idx, &srv_idx) in alternated_order(servers.len(), trial_idx)
            .iter()
            .enumerate()
        {
            check_interrupt()?;
            let server = &servers[srv_idx];
            eprintln!(
                "[{scenario}] trial {}/{} server={}",
                trial_idx + 1,
                ctx.settings.trials,
                server.id()
            );
            buckets[srv_idx].push(run_trial(server, trial_idx, order_idx)?);
        }
    }
    Ok(servers
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let trials = std::mem::take(&mut buckets[i]);
            let summary = summarise_trials(&trials);
            ScenarioResult {
                scenario: scenario.into(),
                server_id: s.id().into(),
                trials,
                summary,
            }
        })
        .collect())
}

pub(crate) fn run_startup(ctx: &RunContext<'_>, servers: &[Server]) -> Result<Vec<ScenarioResult>> {
    let world = ctx.world(LevelType::Normal);
    let mut cold: Vec<Vec<TrialRecord>> = vec![Vec::new(); servers.len()];
    let mut warm: Vec<Vec<TrialRecord>> = vec![Vec::new(); servers.len()];
    for trial_idx in 0..ctx.settings.trials {
        for (order_idx, &srv_idx) in alternated_order(servers.len(), trial_idx)
            .iter()
            .enumerate()
        {
            check_interrupt()?;
            let server = &servers[srv_idx];
            eprintln!(
                "[startup] trial {}/{} server={}",
                trial_idx + 1,
                ctx.settings.trials,
                server.id()
            );
            let (c, w) = run_startup_pair(ctx, server, &world, trial_idx, order_idx)?;
            cold[srv_idx].push(c);
            warm[srv_idx].push(w);
        }
    }
    let mut out = Vec::with_capacity(servers.len() * 2);
    for (name, mut buckets) in [("startup_cold", cold), ("startup_warm", warm)] {
        for (i, s) in servers.iter().enumerate() {
            let trials = std::mem::take(&mut buckets[i]);
            let summary = summarise_trials(&trials);
            out.push(ScenarioResult {
                scenario: name.into(),
                server_id: s.id().into(),
                trials,
                summary,
            });
        }
    }
    Ok(out)
}

fn run_startup_pair(
    ctx: &RunContext<'_>,
    server: &Server,
    world: &WorldConfig,
    trial_idx: usize,
    order_idx: usize,
) -> Result<(TrialRecord, TrialRecord)> {
    let trial_dir = ctx.trial_dir("glowberry-bench-startup")?;
    let dir = &trial_dir.0;
    let ops = vec!["BenchStart".to_owned()];

    let port = free_loopback_port()?;
    server.prepare_dir(dir, world, port, &ops)?;
    let (cold, saved) =
        run_one_startup(ctx, server, world, dir, port, trial_idx, order_idx, "cold")?;
    if !cold.valid || !saved || !dir.join("world/level.dat").is_file() {
        let reason = if !cold.valid {
            "cold world startup trial was invalid"
        } else if !saved {
            "cold world did not stop cleanly to persist world state"
        } else {
            "world/level.dat was not created by cold run"
        };
        return Ok((
            cold,
            invalid_trial(trial_idx, order_idx, "existing_world_ready", reason.into()),
        ));
    }

    let port_warm = free_loopback_port()?;
    server.prepare_dir(dir, world, port_warm, &ops)?;
    let (warm, _) = run_one_startup(
        ctx, server, world, dir, port_warm, trial_idx, order_idx, "warm",
    )?;
    Ok((cold, warm))
}

#[allow(clippy::too_many_arguments)]
fn run_one_startup(
    ctx: &RunContext<'_>,
    server: &Server,
    world: &WorldConfig,
    dir: &Path,
    port: u16,
    trial_idx: usize,
    order_idx: usize,
    phase: &str,
) -> Result<(TrialRecord, bool)> {
    let addr = format!("127.0.0.1:{port}");
    let mut bot = BotSession::spawn(
        ctx.bot_binary,
        dir,
        &dir.join(format!("bot-{phase}.err.log")),
        &[
            "BenchStart",
            &addr,
            "--bench-startup",
            "--timeout-secs",
            &STARTUP_TIMEOUT_SECS.to_string(),
        ],
    )?;

    let arm_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        check_interrupt()?;
        match bot.rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) if line.trim() == "ARMED" => break,
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(st) = bot.proc.try_wait()? {
                    return Err(format!("startup bot exited before arming ({st})").into());
                }
                if Instant::now() >= arm_deadline {
                    return Err("startup bot failed to arm within 15s".into());
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("startup bot closed stdout before arming".into());
            }
        }
    }

    let server_log = dir.join(format!("server-{phase}.log"));
    let server_err_log = dir.join(format!("server-{phase}.err.log"));
    let cmd = server.build_command(port, world, ctx.limits, true);
    let mut server_proc = Process::piped(cmd, dir, &server_err_log, ctx.own_pgrp())?;
    let mut server_stdin = server_proc.child.stdin.take();

    // Start clock on `BENCH_EXEC` emitted inside the cgroup right before `exec`.
    let mut reader = BufReader::new(
        server_proc
            .child
            .stdout
            .take()
            .ok_or("missing server stdout")?,
    );
    let mut exec_line = String::new();
    reader.read_line(&mut exec_line)?;
    let start_instant = Instant::now();
    bot.send("go")?;

    let log_copy = server_log.clone();
    thread::spawn(move || {
        if let Ok(mut out) = File::create(log_copy) {
            let _ = std::io::copy(&mut reader, &mut out);
        }
    });

    let (mut play_ms, mut first_chunk_ms, mut bench_json, mut server_err) =
        (None, None, None, None);
    let deadline = start_instant + Duration::from_secs(STARTUP_TIMEOUT_SECS + 15);
    while Instant::now() < deadline && bench_json.is_none() {
        check_interrupt()?;
        let wait = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(200));
        match bot.rx.recv_timeout(wait) {
            Ok(line) => match line.trim() {
                "PLAY" if play_ms.is_none() => {
                    play_ms = Some(start_instant.elapsed().as_secs_f64() * 1000.0)
                }
                "FIRST_CHUNK" if first_chunk_ms.is_none() => {
                    first_chunk_ms = Some(start_instant.elapsed().as_secs_f64() * 1000.0);
                }
                _ => {
                    if let Some(raw) = line.strip_prefix("BENCH_RESULT ") {
                        bench_json = Some(serde_json::from_str::<Value>(raw)?);
                    }
                }
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(st) = server_proc.try_wait()? {
                    let log = read_combined(&server_log, &server_err_log);
                    server_err = Some(log_tail(&format!("server exited early ({st})"), &log));
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(bot);

    if server_err.is_none() {
        server_err = scan_fatal_server_log(&read_combined(&server_log, &server_err_log));
    }
    let saved_cleanly = if phase == "cold" && server_proc.try_wait()?.is_none() {
        server_proc.stop_gracefully(
            &mut server_stdin,
            "stop",
            Duration::from_secs(STOP_TIMEOUT_SECS),
        )?
    } else {
        false
    };
    drop(server_stdin);
    drop(server_proc);

    let mut checks = vec![check(
        "server_healthy",
        server_err.is_none(),
        server_err.unwrap_or_else(|| "ok".into()),
    )];
    let mut metrics = BTreeMap::new();
    if let Some(val) = bench_json {
        let ok = val["ok"].as_bool().unwrap_or(false);
        let got_pos = val["got_position"].as_bool().unwrap_or(false);
        let chunks = val["chunks_received"].as_u64().unwrap_or(0);
        checks.push(check(
            "client_reached_play",
            ok && play_ms.is_some(),
            if ok {
                format!(
                    "play {:.1} ms (attempts={})",
                    play_ms.unwrap_or(0.0),
                    val["attempts"].as_u64().unwrap_or(0)
                )
            } else {
                val["error"]
                    .as_str()
                    .unwrap_or("client did not reach play")
                    .into()
            },
        ));
        checks.push(check(
            "initial_spawn_and_chunk",
            got_pos && chunks >= 1 && first_chunk_ms.is_some(),
            format!("got_position={got_pos}, chunks={chunks}"),
        ));
        if let Some(ms) = play_ms {
            metrics.insert("startup_play_ms".into(), ms);
        }
        if let Some(ms) = first_chunk_ms {
            metrics.insert("startup_first_chunk_ms".into(), ms);
        }
    } else {
        checks.push(check(
            "client_reached_play",
            false,
            "no result from startup client".into(),
        ));
    }

    let rec = finalize_trial(trial_idx, order_idx, checks, metrics, &["startup_play_ms"]);
    if rec.valid {
        eprintln!(
            "  [{phase}] play={:.1} ms first_chunk={:.1} ms",
            rec.metrics["startup_play_ms"], rec.metrics["startup_first_chunk_ms"]
        );
    } else {
        eprintln!(
            "  [{phase}] INVALID: {}",
            rec.invalid_reason.as_deref().unwrap_or("unknown")
        );
    }
    Ok((rec, saved_cleanly))
}

pub(crate) fn run_memory(ctx: &RunContext<'_>, servers: &[Server]) -> Result<Vec<ScenarioResult>> {
    let world = ctx.world(LevelType::Flat);
    let mut out = Vec::new();
    for &bot_count in &ctx.settings.memory_bots {
        let name = format!("memory_{bot_count}");
        out.extend(run_alternated(ctx, servers, &name, |server, t, o| {
            run_one_memory(ctx, server, &world, bot_count, t, o)
        })?);
    }
    Ok(out)
}

fn run_one_memory(
    ctx: &RunContext<'_>,
    server: &Server,
    world: &WorldConfig,
    bot_count: usize,
    trial_idx: usize,
    order_idx: usize,
) -> Result<TrialRecord> {
    let ops: Vec<String> = (0..bot_count).map(|i| format!("MemBot{i}")).collect();
    let Some((_dir, mut server_proc, server_log, addr, mut tracker)) =
        start_ready_server(ctx, server, world, "glowberry-bench-memory", &ops)?
    else {
        return Ok(invalid_trial(
            trial_idx,
            order_idx,
            "server_startup",
            "server failed to start".into(),
        ));
    };
    let dir = &_dir.0;
    let mut checks = Vec::new();
    let mut metrics = BTreeMap::new();
    let mut server_err = None;

    if bot_count == 0 {
        let wait =
            Duration::from_secs(ctx.settings.memory_quiet_secs + ctx.settings.memory_settle_secs);
        let start = Instant::now();
        while start.elapsed() < wait {
            check_interrupt()?;
            if let Some(err) = check_server_alive(&mut server_proc, &server_log)? {
                server_err = Some(err);
                break;
            }
            let _ = tracker.sample(&mut server_proc);
            pause_ms(100)?;
        }
        let settled = tracker.sample(&mut server_proc).ok();
        let ping = if server_err.is_none() {
            verify_status_ping(ctx.bot_binary, dir, &addr)?
        } else {
            Err("server not running".into())
        };
        checks.push(check(
            "server_healthy",
            server_err.is_none(),
            server_err.unwrap_or_else(|| "ok".into()),
        ));
        checks.push(check(
            "status_ping_responsive",
            ping.is_ok(),
            ping.unwrap_or_else(|e| e),
        ));
        if let Some(rss) = settled {
            metrics.insert("settled_memory_kib".into(), rss as f64);
            metrics.insert("peak_memory_kib".into(), tracker.peak_kib as f64);
        }
    } else {
        let mut bot = BotSession::spawn(
            ctx.bot_binary,
            dir,
            &dir.join("bot-memory.err.log"),
            &[
                "MemBot",
                &addr,
                "--bench-memory",
                "--bots",
                &bot_count.to_string(),
                "--view-distance",
                &ctx.settings.view_distance.to_string(),
                "--quiet-secs",
                &ctx.settings.memory_quiet_secs.to_string(),
                "--timeout-secs",
                &MEMORY_TIMEOUT_SECS.to_string(),
            ],
        )?;
        let (mut ready, mut bench_json) = (false, None);
        let deadline = Instant::now() + Duration::from_secs(MEMORY_TIMEOUT_SECS + 15);
        while Instant::now() < deadline && !ready && bench_json.is_none() {
            check_interrupt()?;
            if let Some(err) = check_server_alive(&mut server_proc, &server_log)? {
                server_err = Some(err);
                break;
            }
            let _ = tracker.sample(&mut server_proc);
            bot.drain(&mut bench_json, |line| {
                if line.trim() == "MEMORY_READY" {
                    ready = true;
                }
            })?;
            if bot.proc.try_wait()?.is_some() {
                thread::sleep(Duration::from_millis(50));
                bot.drain(&mut bench_json, |_| {})?;
                break;
            }
            pause_ms(100)?;
        }
        if ready && server_err.is_none() && bench_json.is_none() {
            let settle_start = Instant::now();
            let settle = Duration::from_secs(ctx.settings.memory_settle_secs);
            while settle_start.elapsed() < settle && bench_json.is_none() {
                check_interrupt()?;
                if let Some(err) = check_server_alive(&mut server_proc, &server_log)? {
                    server_err = Some(err);
                    break;
                }
                let _ = tracker.sample(&mut server_proc);
                bot.drain(&mut bench_json, |_| {})?;
                if bot.proc.try_wait()?.is_some() {
                    break;
                }
                pause_ms(100)?;
            }
        }
        let settled = tracker.sample(&mut server_proc).ok();
        bot.finish(&mut bench_json)?;

        checks.push(check(
            "server_healthy",
            server_err.is_none(),
            server_err.unwrap_or_else(|| "ok".into()),
        ));
        if let Some(val) = bench_json {
            let ok = val["ok"].as_bool().unwrap_or(false);
            let conn = val["bots_connected"].as_u64().unwrap_or(0) as usize;
            let pos = val["bots_positioned"].as_u64().unwrap_or(0) as usize;
            let views = val["bots_view_ready"].as_u64().unwrap_or(0) as usize;
            let min_c = val["min_chunks_per_bot"].as_u64().unwrap_or(0);
            checks.push(check(
                "bots_connected_at_settle",
                ok && conn == bot_count,
                if ok {
                    format!("{conn}/{bot_count} connected")
                } else {
                    val["error"].as_str().unwrap_or("bot error").into()
                },
            ));
            checks.push(check(
                "bots_positioned_and_views_loaded",
                pos == bot_count && views == bot_count && min_c >= 169,
                format!(
                    "positioned={pos}/{bot_count}, views={views}/{bot_count}, min_chunks={min_c}"
                ),
            ));
        } else {
            checks.push(check(
                "bots_connected_at_settle",
                false,
                "no result from memory bot".into(),
            ));
        }
        if let Some(rss) = settled {
            metrics.insert("settled_memory_kib".into(), rss as f64);
            metrics.insert("peak_memory_kib".into(), tracker.peak_kib as f64);
        }
    }
    drop(server_proc);

    let rec = finalize_trial(
        trial_idx,
        order_idx,
        checks,
        metrics,
        &["settled_memory_kib", "peak_memory_kib"],
    );
    if rec.valid {
        eprintln!(
            "  settled={:.2} MiB peak={:.2} MiB (max_procs={})",
            rec.metrics["settled_memory_kib"] / 1024.0,
            rec.metrics["peak_memory_kib"] / 1024.0,
            tracker.max_processes
        );
    } else {
        eprintln!(
            "  INVALID: {}",
            rec.invalid_reason.as_deref().unwrap_or("unknown")
        );
    }
    Ok(rec)
}

pub(crate) fn run_explore(ctx: &RunContext<'_>, servers: &[Server]) -> Result<Vec<ScenarioResult>> {
    let world = ctx.world(LevelType::Normal);
    run_alternated(ctx, servers, "explore", |server, t, o| {
        run_one_explore(ctx, server, &world, t, o)
    })
}

fn run_one_explore(
    ctx: &RunContext<'_>,
    server: &Server,
    world: &WorldConfig,
    trial_idx: usize,
    order_idx: usize,
) -> Result<TrialRecord> {
    let bot_count = ctx.settings.explore_bots;
    let ops: Vec<String> = (0..bot_count).map(|i| format!("ExpBot{i}")).collect();
    let Some((_dir, mut server_proc, server_log, addr, mut tracker)) =
        start_ready_server(ctx, server, world, "glowberry-bench-explore", &ops)?
    else {
        return Ok(invalid_trial(
            trial_idx,
            order_idx,
            "server_startup",
            "server failed to start".into(),
        ));
    };
    let dir = &_dir.0;
    let mut bot = BotSession::spawn(
        ctx.bot_binary,
        dir,
        &dir.join("bot-explore.err.log"),
        &[
            "ExpBot",
            &addr,
            "--bench-explore",
            "--bots",
            &bot_count.to_string(),
            "--view-distance",
            &ctx.settings.view_distance.to_string(),
            "--waypoints",
            &ctx.settings.explore_waypoints.to_string(),
            "--step-chunks",
            &ctx.settings.explore_step_chunks.to_string(),
            "--timeout-secs",
            &EXPLORE_TIMEOUT_SECS.to_string(),
        ],
    )?;

    let (mut server_err, mut bench_json) = (None, None);
    let (mut cpu_start, mut cpu_end, mut settled_mem) = (None, None, None);
    let mut done_seen = false;
    let deadline = Instant::now() + Duration::from_secs(EXPLORE_TIMEOUT_SECS + 30);

    while Instant::now() < deadline && bench_json.is_none() {
        check_interrupt()?;
        if let Some(err) = check_server_alive(&mut server_proc, &server_log)? {
            server_err = Some(err);
            break;
        }
        let _ = tracker.sample(&mut server_proc);

        while let Ok(line) = bot.rx.try_recv() {
            match line.trim() {
                "EXPLORE_START" => {
                    cpu_start = read_tree_cpu_ms(&mut server_proc, ctx.ticks_per_sec).ok();
                    bot.send("go")?;
                }
                "EXPLORE_GATES_DONE" => {
                    // Snapshot CPU and settled RSS as soon as the last bot clears
                    // its final gate, while all bots are still connected.
                    cpu_end = read_tree_cpu_ms(&mut server_proc, ctx.ticks_per_sec).ok();
                    settled_mem = tracker.sample(&mut server_proc).ok();
                }
                "EXPLORE_DONE" => {
                    // Fallback if EXPLORE_GATES_DONE arrived in the same burst.
                    if cpu_end.is_none() {
                        cpu_end = read_tree_cpu_ms(&mut server_proc, ctx.ticks_per_sec).ok();
                    }
                    if settled_mem.is_none() {
                        settled_mem = tracker.sample(&mut server_proc).ok();
                    }
                    done_seen = true;
                    bot.send_stop();
                }
                _ => {
                    if let Some(raw) = line.strip_prefix("BENCH_RESULT ") {
                        bench_json = Some(serde_json::from_str::<Value>(raw)?);
                    }
                }
            }
        }
        if bot.proc.try_wait()?.is_some() {
            thread::sleep(Duration::from_millis(50));
            bot.drain(&mut bench_json, |_| {})?;
            break;
        }
        pause_ms(100)?;
    }
    drop(bot);
    drop(server_proc);

    let mut checks = vec![check(
        "server_healthy",
        server_err.is_none(),
        server_err.unwrap_or_else(|| "ok".into()),
    )];
    let mut metrics = BTreeMap::new();

    if let Some(val) = bench_json {
        let ok = val["ok"].as_bool().unwrap_or(false);
        let conn = val["bots_connected"].as_u64().unwrap_or(0) as usize;
        let reached = val["bots_reached_end"].as_u64().unwrap_or(0) as usize;
        let unique_new = val["unique_new_chunks"].as_u64().unwrap_or(0) as usize;
        let corr_recv = val["corridor_chunks_received"].as_u64().unwrap_or(0) as usize;
        let corr_exp = val["corridor_chunks_expected"].as_u64().unwrap_or(0) as usize;
        let rubber_bands = val["rubber_bands"].as_u64().unwrap_or(0);
        let elapsed_ms = val["elapsed_ms"].as_f64().unwrap_or(0.0);
        let corridor_wait_ms = val["corridor_wait_ms"].as_f64();

        checks.push(check(
            "bots_connected_and_completed",
            ok && done_seen && conn == bot_count,
            if ok && done_seen {
                format!("{conn}/{bot_count} connected")
            } else {
                val["error"].as_str().unwrap_or("explore failed").into()
            },
        ));
        checks.push(check(
            "server_confirmed_end_positions",
            reached == bot_count,
            format!("confirmed={reached}/{bot_count}"),
        ));
        checks.push(check(
            "no_server_corrections",
            rubber_bands == 0,
            format!("rubber_bands={rubber_bands}"),
        ));
        checks.push(check(
            "corridor_chunks_received",
            corr_exp > 0 && corr_recv == corr_exp,
            format!("corridor={corr_recv}/{corr_exp}, delivered_new={unique_new}"),
        ));

        if elapsed_ms > 0.0 && corr_exp > 0 {
            metrics.insert("elapsed_ms".into(), elapsed_ms);
            if let Some(wait_ms) = corridor_wait_ms {
                metrics.insert("corridor_wait_ms".into(), wait_ms);
            }
            metrics.insert("corridor_chunks_required".into(), corr_exp as f64);
            metrics.insert("unique_new_chunks".into(), unique_new as f64);
        }
        if let (Some(c0), Some(c1)) = (cpu_start, cpu_end) {
            metrics.insert("cpu_time_ms".into(), (c1 - c0).max(0.0));
        }
        if let Some(rss) = settled_mem {
            metrics.insert("settled_memory_kib".into(), rss as f64);
            metrics.insert("peak_memory_kib".into(), tracker.peak_kib as f64);
        }
        if let Some(samples) = val["tick_samples"].as_array()
            && !samples.is_empty()
        {
            for (jk, mk) in [
                ("mean_ms", "tick_mspt_mean"),
                ("p50_ms", "tick_mspt_p50"),
                ("p95_ms", "tick_mspt_p95"),
                ("p99_ms", "tick_mspt_p99"),
            ] {
                let vals: Vec<f64> = samples.iter().filter_map(|s| s[jk].as_f64()).collect();
                if let Some((med, _, _)) = median_min_max(&vals) {
                    metrics.insert(mk.into(), med);
                }
            }
        }
    } else {
        checks.push(check(
            "bots_connected_and_completed",
            false,
            "no result from explore bot".into(),
        ));
    }

    let rec = finalize_trial(
        trial_idx,
        order_idx,
        checks,
        metrics,
        &["elapsed_ms", "settled_memory_kib"],
    );
    if rec.valid {
        let tick = rec
            .metrics
            .get("tick_mspt_mean")
            .map_or_else(|| "n/a".into(), |v| format!("{v:.2} ms"));
        eprintln!(
            "  elapsed={:.0} ms (wait={:.0} ms) corridor={} (delivered={}) cpu={:.0} ms peak={:.1} MiB tick_mean={tick}",
            rec.metrics["elapsed_ms"],
            rec.metrics["corridor_wait_ms"],
            rec.metrics["corridor_chunks_required"] as u64,
            rec.metrics["unique_new_chunks"] as u64,
            rec.metrics.get("cpu_time_ms").copied().unwrap_or(0.0),
            rec.metrics.get("peak_memory_kib").copied().unwrap_or(0.0) / 1024.0,
        );
    } else {
        eprintln!(
            "  INVALID: {}",
            rec.invalid_reason.as_deref().unwrap_or("unknown")
        );
    }
    Ok(rec)
}

type ReadyServer = (TrialDir, Process, PathBuf, String, TreeMemoryTracker);

fn start_ready_server(
    ctx: &RunContext<'_>,
    server: &Server,
    world: &WorldConfig,
    prefix: &str,
    ops: &[String],
) -> Result<Option<ReadyServer>> {
    let trial_dir = ctx.trial_dir(prefix)?;
    let port = free_loopback_port()?;
    let addr = format!("127.0.0.1:{port}");
    server.prepare_dir(&trial_dir.0, world, port, ops)?;
    let server_log = trial_dir.0.join("server.log");
    let cmd = server.build_command(port, world, ctx.limits, false);
    let mut proc = Process::logged_with_pgrp(cmd, &trial_dir.0, &server_log, ctx.own_pgrp())?;
    let mut tracker = TreeMemoryTracker::default();
    let ready = server.ready_marker(port);
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(STARTUP_TIMEOUT_SECS) {
        check_interrupt()?;
        if let Some(err) = check_server_alive(&mut proc, &server_log)? {
            eprintln!("  server startup failed: {err}");
            return Ok(None);
        }
        let _ = tracker.sample(&mut proc);
        if fs::read_to_string(&server_log)
            .unwrap_or_default()
            .contains(&ready)
        {
            return Ok(Some((trial_dir, proc, server_log, addr, tracker)));
        }
        pause_ms(100)?;
    }
    eprintln!("  server startup timed out");
    Ok(None)
}

struct BotSession {
    proc: Process,
    stdin: Option<ChildStdin>,
    rx: Receiver<String>,
}

impl BotSession {
    fn spawn(bin: &Path, dir: &Path, err_log: &Path, args: &[&str]) -> Result<Self> {
        let mut cmd = Command::new(bin);
        cmd.args(args);
        let mut proc = Process::piped(cmd, dir, err_log, false)?;
        let stdin = proc.child.stdin.take();
        let rx = spawn_line_reader(proc.child.stdout.take().ok_or("missing bot stdout")?);
        Ok(Self { proc, stdin, rx })
    }

    fn send(&mut self, line: &str) -> Result<()> {
        if let Some(pipe) = self.stdin.as_mut() {
            writeln!(pipe, "{line}")?;
            pipe.flush()?;
        }
        Ok(())
    }

    fn send_stop(&mut self) {
        if let Some(mut pipe) = self.stdin.take() {
            let _ = writeln!(pipe, "stop");
            let _ = pipe.flush();
        }
    }

    fn drain(&self, bench_json: &mut Option<Value>, mut on_other: impl FnMut(&str)) -> Result<()> {
        while let Ok(line) = self.rx.try_recv() {
            if let Some(raw) = line.strip_prefix("BENCH_RESULT ") {
                *bench_json = Some(serde_json::from_str(raw)?);
            } else {
                on_other(&line);
            }
        }
        Ok(())
    }

    fn finish(&mut self, bench_json: &mut Option<Value>) -> Result<()> {
        self.send_stop();
        let deadline = Instant::now() + Duration::from_secs(15);
        while bench_json.is_none() && Instant::now() < deadline {
            self.drain(bench_json, |_| {})?;
            if bench_json.is_some() || self.proc.try_wait()?.is_some() {
                thread::sleep(Duration::from_millis(50));
                self.drain(bench_json, |_| {})?;
                break;
            }
            pause_ms(50)?;
        }
        Ok(())
    }
}

fn spawn_line_reader(stdout: ChildStdout) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout)
            .lines()
            .map_while(std::result::Result::ok)
        {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn check_server_alive(process: &mut Process, server_log: &Path) -> Result<Option<String>> {
    if let Some(status) = process.try_wait()? {
        let log = fs::read_to_string(server_log).unwrap_or_default();
        return Ok(Some(log_tail(
            &format!("server exited with {status}"),
            &log,
        )));
    }
    Ok(scan_fatal_server_log(
        &fs::read_to_string(server_log).unwrap_or_default(),
    ))
}

pub(crate) fn scan_fatal_server_log(log: &str) -> Option<String> {
    log.lines()
        .find(|l| {
            l.contains("OutOfMemoryError") || l.contains("ERROR") || l.contains("panicked at")
        })
        .map(str::to_owned)
}

fn read_combined(a: &Path, b: &Path) -> String {
    let mut s = fs::read_to_string(a).unwrap_or_default();
    if let Ok(err) = fs::read_to_string(b) {
        s.push('\n');
        s.push_str(&err);
    }
    s
}

fn verify_status_ping(
    bot: &Path,
    dir: &Path,
    address: &str,
) -> Result<std::result::Result<String, String>> {
    let out = Command::new(bot)
        .current_dir(dir)
        .args(["BenchPing", address, "--bench-ping"])
        .output()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let Some(raw) = stdout.lines().find_map(|l| l.strip_prefix("BENCH_PING ")) else {
        return Ok(Err(format!(
            "status ping exited ({}) with no output",
            out.status
        )));
    };
    let val: Value = serde_json::from_str(raw)?;
    if val["ok"].as_bool().unwrap_or(false) {
        Ok(Ok(format!(
            "status ping ok (players={}/{})",
            val["online"].as_u64().unwrap_or(0),
            val["max"].as_u64().unwrap_or(0)
        )))
    } else {
        Ok(Err(val["error"]
            .as_str()
            .unwrap_or("status ping failed")
            .into()))
    }
}

fn check(name: &str, passed: bool, detail: String) -> ValidityCheck {
    ValidityCheck {
        name: name.into(),
        passed,
        detail,
    }
}

fn finalize_trial(
    trial: usize,
    run_order_index: usize,
    checks: Vec<ValidityCheck>,
    metrics: BTreeMap<String, f64>,
    required_metrics: &[&str],
) -> TrialRecord {
    let valid = checks.iter().all(|c| c.passed)
        && required_metrics.iter().all(|k| metrics.contains_key(*k));
    let invalid_reason = (!valid).then(|| {
        checks
            .iter()
            .find(|c| !c.passed)
            .map(|c| format!("{}: {}", c.name, c.detail))
            .unwrap_or_else(|| "missing expected metrics".into())
    });
    TrialRecord {
        trial,
        run_order_index,
        valid,
        checks,
        invalid_reason,
        metrics,
    }
}

fn invalid_trial(trial: usize, order: usize, name: &str, reason: String) -> TrialRecord {
    finalize_trial(
        trial,
        order,
        vec![check(name, false, reason)],
        BTreeMap::new(),
        &[],
    )
}

fn log_tail(message: &str, log: &str) -> String {
    let tail: Vec<&str> = log.lines().rev().take(8).collect();
    format!(
        "{message}\n{}",
        tail.into_iter().rev().collect::<Vec<_>>().join("\n")
    )
}

pub(crate) fn optional_data_dir(default: &Path) -> Result<Option<PathBuf>> {
    let configured = std::env::var_os("GLOWBERRY_DATA_DIR").map(PathBuf::from);
    let path = configured.as_deref().unwrap_or(default);
    if path.join("version.json").is_file() {
        return Ok(Some(path.canonicalize()?));
    }
    if configured.is_none() {
        return Ok(None);
    }
    Err(format!("GLOWBERRY_DATA_DIR {} lacks version.json", path.display()).into())
}
