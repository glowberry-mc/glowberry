//! Startup latency benchmark (`cargo xtask startup`) comparing Glowberry and vanilla 26.4.

use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    MC_VERSION, Result, TrialDir, file_sha1, generated_data_dir, target_dirs, vanilla_jar,
    workspace_root,
};

const SEED: i64 = 42;
const VIEW_DISTANCE: u8 = 10;
const MIN_COMPARE_RUNS: usize = 3;
const MIN_DIFF_PCT: f64 = 2.0;
const USAGE: &str = "usage: cargo xtask startup [--runs N] [--compare BASE CANDIDATE]";
const JVM_ENV_VARS: &[&str] = &[
    "JAVA_TOOL_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "_JAVA_OPTIONS",
    "JAVA_OPTS",
    "IBM_JAVA_OPTIONS",
    "OPENJ9_JAVA_OPTIONS",
    "CLASSPATH",
    "_JAVA_AWT_WM_NONREPARENTING",
];

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

pub(crate) type Outcome<T> = std::result::Result<T, String>;
pub(crate) type Metric<T> = (&'static str, fn(T) -> f64);

#[derive(Clone, Copy)]
struct Sample {
    play_ms: f64,
    chunk_ms: f64,
    view_ms: f64,
}

pub(crate) enum Server {
    Glowberry {
        name: &'static str,
        binary: PathBuf,
        content: PathBuf,
        data: PathBuf,
    },
    Vanilla {
        jar: PathBuf,
        java: PathBuf,
        unpacked: PathBuf,
    },
}

impl Server {
    fn glowberry(
        name: &'static str,
        binary: PathBuf,
        content: PathBuf,
        data: PathBuf,
    ) -> Result<Self> {
        let mut bake = Command::new("setsid");
        scrub_env(&mut bake, false);
        bake.arg(&binary)
            .arg("bake")
            .env("GLOWBERRY_CACHE", &content)
            .env("GLOWBERRY_DATA_DIR", &data)
            .env("GLOWBERRY_EULA", "true");
        let status = run_interruptible(&mut bake)?;
        if !status.success() {
            return Err(format!(
                "baking content for {} exited with {status}",
                binary.display()
            )
            .into());
        }
        Ok(Self::Glowberry {
            name,
            binary,
            content,
            data,
        })
    }

    pub(crate) fn name(&self) -> String {
        match self {
            Self::Glowberry { name, .. } => (*name).into(),
            Self::Vanilla { .. } => format!("Vanilla {MC_VERSION}"),
        }
    }

    pub(crate) fn prepare(&self, dir: &Path, port: u16, view_distance: u8) -> Result<()> {
        let props = format!(
            "server-ip=127.0.0.1\nserver-port={port}\nonline-mode=false\nwhite-list=false\n\
             enforce-whitelist=false\ngamemode=creative\ndifficulty=peaceful\nallow-flight=true\n\
             view-distance={view_distance}\nsimulation-distance={VIEW_DISTANCE}\nmax-players=32\n\
             pause-when-empty-seconds=120\nlevel-seed={SEED}\ngenerate-structures=true\n\
             level-type=minecraft:normal\n"
        );
        fs::write(dir.join("eula.txt"), "eula=true\n")?;
        fs::write(dir.join("server.properties"), props)?;
        if let Self::Vanilla { unpacked, .. } = self {
            for name in ["versions", "libraries"] {
                if !dir.join(name).exists() {
                    symlink(unpacked.join(name), dir.join(name))?;
                }
            }
        }
        Ok(())
    }

    /// Starts the server under `setsid nice -n 15`, waiting for one line on
    /// stdin before `exec` so the parent controls the exact start instant.
    pub(crate) fn command(&self) -> Command {
        let mut cmd = Command::new("setsid");
        cmd.args(["nice", "-n", "15", "sh", "-c"])
            .arg("IFS= read -r _ || exit 1; exec \"$@\" 2>&1")
            .arg("_");
        match self {
            Self::Glowberry {
                binary,
                content,
                data,
                ..
            } => {
                scrub_env(&mut cmd, false);
                cmd.arg(binary)
                    .env("GLOWBERRY_CACHE", content)
                    .env("GLOWBERRY_DATA_DIR", data)
                    .env("GLOWBERRY_EULA", "true")
                    .env("GLOWBERRY_WORLD", "world")
                    .env("RUST_LOG", "info")
                    .env("NO_COLOR", "1");
            }
            Self::Vanilla { jar, java, .. } => {
                scrub_env(&mut cmd, true);
                cmd.arg(java).arg("-jar").arg(jar).arg("nogui");
            }
        }
        cmd
    }
}

pub(crate) struct Options {
    pub runs: usize,
    pub compare: Option<(PathBuf, PathBuf)>,
}

pub(crate) fn parse_args(
    mut args: impl Iterator<Item = String>,
    usage: &str,
) -> Result<Option<Options>> {
    let mut runs = None;
    let mut compare = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => runs = Some(args.next().ok_or("--runs needs a count")?.parse()?),
            "--compare" => {
                if compare.is_some() {
                    return Err("--compare may only be given once".into());
                }
                let base = args
                    .next()
                    .ok_or("--compare needs two binary paths: BASE CANDIDATE")?;
                let cand = args
                    .next()
                    .ok_or("--compare needs two binary paths: BASE CANDIDATE")?;
                compare = Some((resolve_binary(&base)?, resolve_binary(&cand)?));
            }
            "-h" | "--help" => {
                println!("{usage}");
                return Ok(None);
            }
            other => return Err(format!("unknown option {other}\n{usage}").into()),
        }
    }
    let runs = runs.unwrap_or(if compare.is_some() { 6 } else { 3 });
    if runs == 0 {
        return Err("--runs must be at least 1".into());
    }
    Ok(Some(Options { runs, compare }))
}

fn resolve_binary(raw: &str) -> Result<PathBuf> {
    let path = Path::new(raw)
        .canonicalize()
        .map_err(|e| format!("{raw}: {e}"))?;
    let meta = fs::metadata(&path)?;
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
        return Err(format!("{raw}: not an executable file").into());
    }
    Ok(path)
}

pub(crate) fn prepare_servers(
    compare: Option<(PathBuf, PathBuf)>,
) -> Result<([Server; 2], PathBuf)> {
    ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed))?;
    let root = workspace_root();
    let (target, bot_target) = target_dirs(&root)?;
    let data = generated_data_dir()?;

    let servers = match compare {
        Some((base_bin, cand_bin)) => [
            Server::glowberry(
                "Base",
                base_bin,
                target.join("glowberry-content-base"),
                data.clone(),
            )?,
            Server::glowberry(
                "Candidate",
                cand_bin,
                target.join("glowberry-content-candidate"),
                data,
            )?,
        ],
        None => {
            build_cargo(&root, &target, &["-p", "glowberry-server"])?;
            let glowberry = Server::glowberry(
                "Glowberry",
                target.join("release/glowberry"),
                target.join("glowberry-content"),
                data,
            )?;
            let jar = vanilla_jar(&root)?;
            let java = env::var_os("JAVA_HOME")
                .map(|h| PathBuf::from(h).join("bin/java"))
                .filter(|p| p.is_file())
                .unwrap_or_else(|| PathBuf::from("java"));
            let unpacked = target.join(format!("vanilla-unpacked-{}", &file_sha1(&jar)?[..12]));
            pre_extract_vanilla(&java, &jar, &unpacked)?;
            [
                glowberry,
                Server::Vanilla {
                    jar,
                    java,
                    unpacked,
                },
            ]
        }
    };

    build_cargo(&root.join("tools/azbot"), &bot_target, &[])?;
    Ok((servers, bot_target.join("release/azbot")))
}

pub fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let Some(opts) = parse_args(args, USAGE)? else {
        return Ok(());
    };
    let comparing = opts.compare.is_some();
    let (servers, bot_bin) = prepare_servers(opts.compare)?;
    let mut new_runs: [Vec<Outcome<Sample>>; 2] = [Vec::new(), Vec::new()];
    let mut existing_runs: [Vec<Outcome<Sample>>; 2] = [Vec::new(), Vec::new()];

    for run_idx in 0..opts.runs {
        for srv_idx in order_for_run(run_idx) {
            check_interrupt()?;
            let server = &servers[srv_idx];
            eprintln!(
                "[startup] run {}/{} {}",
                run_idx + 1,
                opts.runs,
                server.name()
            );
            let dir = TrialDir::new("glowberry-startup")?;
            let (first, saved) = run_one(&bot_bin, server, &dir.0, true)?;
            let second = if first.is_err() {
                Err("new-world run failed".into())
            } else if !saved {
                Err("server did not stop cleanly to save the world".into())
            } else if !dir.0.join("world/level.dat").is_file() {
                Err("world/level.dat missing after stop".into())
            } else {
                run_one(&bot_bin, server, &dir.0, false)?.0
            };
            new_runs[srv_idx].push(first);
            existing_runs[srv_idx].push(second);
        }
    }

    let failed = print_table(
        &servers,
        "World",
        &[("new", &new_runs), ("existing", &existing_runs)],
        &[
            ("play (ms)", |s: Sample| s.play_ms),
            ("first chunk (ms)", |s: Sample| s.chunk_ms),
            ("full view from play (ms)", |s: Sample| s.view_ms),
        ],
        comparing,
    );
    if failed > 0 {
        return Err(format!("{failed} startup run(s) failed").into());
    }
    Ok(())
}

fn run_one(
    bot_bin: &Path,
    server: &Server,
    dir: &Path,
    save: bool,
) -> Result<(Outcome<Sample>, bool)> {
    let phase = if save { "new" } else { "existing" };
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    server.prepare(dir, port, VIEW_DISTANCE)?;

    let addr = format!("127.0.0.1:{port}");
    let mut bot_cmd = Command::new("setsid");
    bot_cmd
        .arg(bot_bin)
        .args(["BenchStart", &addr, "--startup"]);
    let mut bot = Process::piped(bot_cmd, dir)?;
    let mut bot_in = bot.0.stdin.take();
    let bot_rx = spawn_lines(bot.0.stdout.take().ok_or("missing bot stdout")?);
    let armed = recv_until(
        &bot_rx,
        15,
        |l, _| Ok(l == "ARMED"),
        || Ok(bot.0.try_wait()?.is_some()),
    )?;
    if !armed {
        return Err("startup bot failed to arm".into());
    }

    let mut srv = RunningServer::spawn(server, dir)?;

    // Start the clock before releasing the wrapper's stdin gate and the armed bot.
    let start = Instant::now();
    srv.release();
    if let Some(mut pipe) = bot_in.take() {
        writeln!(pipe, "go")?;
        pipe.flush()?;
    }

    let (mut play_ms, mut chunk_ms) = (None, None);
    let (mut full_ms, mut bot_err, mut srv_err) = (None, None, None);
    let _ = recv_until(
        &bot_rx,
        135,
        |line, at| {
            match line {
                "PLAY" if play_ms.is_none() => {
                    play_ms = Some(at.saturating_duration_since(start).as_secs_f64() * 1000.0);
                }
                "FIRST_CHUNK" if chunk_ms.is_none() => {
                    chunk_ms = Some(at.saturating_duration_since(start).as_secs_f64() * 1000.0);
                }
                "OK" => full_ms = Some(at.saturating_duration_since(start).as_secs_f64() * 1000.0),
                other => {
                    if let Some(err) = other.strip_prefix("ERR ") {
                        bot_err = Some(err.to_owned());
                    }
                }
            }
            Ok(full_ms.is_some() || bot_err.is_some())
        },
        || {
            srv_err = srv.exited()?;
            Ok(srv_err.is_some())
        },
    )?;
    drop(bot);

    let (saved, srv_err) = srv.finish(save, srv_err)?;

    let outcome = if let Some(err) = srv_err.or(bot_err) {
        Err(err)
    } else if let (Some(play_ms), Some(chunk_ms), Some(full_ms)) = (play_ms, chunk_ms, full_ms) {
        Ok(Sample {
            play_ms,
            chunk_ms,
            view_ms: full_ms - play_ms,
        })
    } else {
        Err("client did not receive position and full view".into())
    };
    if let Ok(s) = &outcome {
        eprintln!(
            "  [{phase}] play={:.1} ms first_chunk={:.1} ms view_from_play={:.1} ms",
            s.play_ms, s.chunk_ms, s.view_ms
        );
    }
    Ok((outcome, saved))
}

pub(crate) fn median(vals: &mut [f64]) -> f64 {
    vals.sort_by(f64::total_cmp);
    let mid = vals.len() / 2;
    if vals.len().is_multiple_of(2) {
        (vals[mid - 1] + vals[mid]) * 0.5
    } else {
        vals[mid]
    }
}

fn format_cell<T: Copy>(runs: &[Outcome<T>], pick: fn(T) -> f64) -> String {
    let mut vals: Vec<f64> = runs
        .iter()
        .filter_map(|r| r.as_ref().ok().map(|&s| pick(s)))
        .collect();
    if vals.is_empty() {
        return format!("FAILED (0/{})", runs.len());
    }
    let med = median(&mut vals);
    format!(
        "{med:.1} [{:.1}..{:.1}] ({}/{})",
        vals[0],
        vals[vals.len() - 1],
        vals.len(),
        runs.len()
    )
}

/// Compares alternating pairs by their percentage difference and median absolute
/// deviation (MAD). Any lost run blocks a faster/slower verdict; a change counts
/// only with >= 3 pairs, directional agreement (>= 5/6 scaled), and a median
/// shift clearing both 2% and twice the MAD.
fn compare_pairs<T: Copy>(
    base: &[Outcome<T>],
    cand: &[Outcome<T>],
    pick: fn(T) -> f64,
) -> (&'static str, Option<(f64, f64)>) {
    let mut diffs = Vec::new();
    let mut incomplete = base.len() != cand.len();
    let (mut zero_base, mut all_zero) = (false, true);
    for (a, b) in base.iter().zip(cand) {
        match (a, b) {
            (Ok(a), Ok(b)) => {
                let (va, vb) = (pick(*a), pick(*b));
                if va != 0.0 || vb != 0.0 {
                    all_zero = false;
                }
                if va > 0.0 {
                    diffs.push((vb - va) / va * 100.0);
                } else {
                    zero_base = true;
                }
            }
            _ => incomplete = true,
        }
    }
    let stats = (!diffs.is_empty()).then(|| {
        let med = median(&mut diffs);
        let mut abs_devs: Vec<f64> = diffs.iter().map(|d| (d - med).abs()).collect();
        (med, median(&mut abs_devs))
    });
    if incomplete {
        return ("incomplete", stats);
    }
    if zero_base {
        let verdict = if base.len() < MIN_COMPARE_RUNS {
            "inconclusive"
        } else if all_zero {
            "both 0 ms"
        } else {
            "zero baseline"
        };
        return (verdict, None);
    }
    let Some((med, mad)) = stats else {
        return ("incomplete", None);
    };
    let n = diffs.len();
    let needed = (n * 5).div_ceil(6);
    let agree = diffs
        .iter()
        .filter(|&&d| (med > 0.0 && d > 0.0) || (med < 0.0 && d < 0.0))
        .count();
    let verdict = if n < MIN_COMPARE_RUNS {
        "inconclusive"
    } else if agree >= needed && med.abs() >= MIN_DIFF_PCT && med.abs() > 2.0 * mad {
        if med > 0.0 { "slower" } else { "faster" }
    } else if med.abs() + 2.0 * mad < MIN_DIFF_PCT {
        "no real difference"
    } else {
        "inconclusive"
    };
    (verdict, Some((med, mad)))
}

fn format_pct(pct: f64) -> String {
    if pct.abs() < 0.05 {
        "0.0%".into()
    } else {
        format!("{pct:+.1}%")
    }
}

pub(crate) fn print_table<T: Copy>(
    servers: &[Server; 2],
    group_hdr: &str,
    groups: &[(&str, &[Vec<Outcome<T>>; 2])],
    metrics: &[Metric<T>],
    comparing: bool,
) -> usize {
    let extra_hdr = if comparing {
        " Pair diff | Pair MAD | Verdict |"
    } else {
        ""
    };
    let extra_sep = if comparing {
        " ---: | ---: | --- |"
    } else {
        ""
    };
    println!(
        "\n| {group_hdr} | Metric | {} med [min..max] | {} med [min..max] |{extra_hdr}",
        servers[0].name(),
        servers[1].name()
    );
    println!("| --- | --- | ---: | ---: |{extra_sep}");
    let mut failures = Vec::new();
    for (group, runs) in groups {
        for &(metric, pick) in metrics {
            let cell_a = format_cell(&runs[0], pick);
            let cell_b = format_cell(&runs[1], pick);
            if comparing {
                let (verdict, stats) = compare_pairs(&runs[0], &runs[1], pick);
                let (diff, mad) = stats.map_or_else(
                    || ("n/a".into(), "n/a".into()),
                    |(m, d)| (format_pct(m), format!("{d:.1}%")),
                );
                println!(
                    "| {group} | {metric} | {cell_a} | {cell_b} | {diff} | {mad} | {verdict} |"
                );
            } else {
                println!("| {group} | {metric} | {cell_a} | {cell_b} |");
            }
        }
        for (srv_idx, list) in runs.iter().enumerate() {
            for (i, item) in list.iter().enumerate() {
                if let Err(reason) = item {
                    failures.push(format!(
                        "  {group} {} run {}: {reason}",
                        servers[srv_idx].name(),
                        i + 1
                    ));
                }
            }
        }
    }
    if !failures.is_empty() {
        println!("\nFailed runs:\n{}", failures.join("\n"));
    }
    failures.len()
}

pub(crate) fn order_for_run(run_idx: usize) -> [usize; 2] {
    if run_idx.is_multiple_of(2) {
        [0, 1]
    } else {
        [1, 0]
    }
}

fn scrub_env(cmd: &mut Command, include_jvm: bool) {
    for (key, _) in env::vars_os() {
        if key
            .to_str()
            .is_some_and(|k| k.starts_with("GLOWBERRY_") || k == "RUST_LOG")
        {
            cmd.env_remove(key);
        }
    }
    if include_jvm {
        for key in JVM_ENV_VARS {
            cmd.env_remove(key);
        }
    }
}

pub(crate) fn scan_fatal_log(log: &str) -> Option<String> {
    log.lines()
        .find(|l| {
            l.contains("OutOfMemoryError") || l.contains("ERROR") || l.contains("panicked at")
        })
        .map(|l| l.trim().to_owned())
}

fn build_cargo(dir: &Path, target: &Path, args: &[&str]) -> Result<()> {
    let mut cmd = Command::new("setsid");
    cmd.arg("cargo")
        .env_remove("RUSTUP_TOOLCHAIN")
        .current_dir(dir)
        .args(["build", "--release", "--locked", "--target-dir"])
        .arg(target)
        .args(args);
    let status = run_interruptible(&mut cmd)?;
    if !status.success() {
        return Err(format!("build in {} exited with {status}", dir.display()).into());
    }
    Ok(())
}

/// Unpacks vanilla's bundled libraries into a staging directory and renames it
/// into place only after a complete extraction so interrupted runs never leave
/// a partial cache behind.
fn pre_extract_vanilla(java: &Path, jar: &Path, dest: &Path) -> Result<()> {
    if dest.join(".complete").is_file()
        && dest.join("versions").is_dir()
        && dest.join("libraries").is_dir()
    {
        return Ok(());
    }
    let parent = dest.parent().ok_or("invalid unpack path")?;
    let mut staging = TrialDir::new_in(parent, "vanilla-unpack")?;
    let mut cmd = Command::new("setsid");
    cmd.arg(java)
        .arg("-jar")
        .arg(jar)
        .arg("--initSettings")
        .current_dir(&staging.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    scrub_env(&mut cmd, true);
    let status = run_interruptible(&mut cmd)?;
    if !status.success()
        || !staging.0.join("versions").is_dir()
        || !staging.0.join("libraries").is_dir()
    {
        return Err(format!("pre-extracting vanilla failed ({status})").into());
    }
    fs::write(staging.0.join(".complete"), "")?;
    if dest.exists() {
        fs::remove_dir_all(dest)?;
    }
    fs::rename(&staging.0, dest)?;
    staging.0.clear();
    Ok(())
}

fn run_interruptible(cmd: &mut Command) -> Result<ExitStatus> {
    let mut proc = Process(cmd.spawn()?);
    loop {
        if let Some(status) = proc.0.try_wait()? {
            return Ok(status);
        }
        check_interrupt()?;
        thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn spawn_lines(stdout: ChildStdout) -> Receiver<(String, Instant)> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout)
            .lines()
            .map_while(std::result::Result::ok)
        {
            if tx.send((line, Instant::now())).is_err() {
                break;
            }
        }
    });
    rx
}

pub(crate) fn recv_until(
    rx: &Receiver<(String, Instant)>,
    secs: u64,
    mut on_line: impl FnMut(&str, Instant) -> Result<bool>,
    mut abort: impl FnMut() -> Result<bool>,
) -> Result<bool> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        check_interrupt()?;
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((line, at)) if on_line(line.trim(), at)? => return Ok(true),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) if abort()? => return Ok(false),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(false),
        }
    }
    Ok(false)
}

pub(crate) fn check_interrupt() -> Result<()> {
    if INTERRUPTED.load(Ordering::Relaxed) {
        return Err("benchmark interrupted".into());
    }
    Ok(())
}

pub(crate) struct RunningServer {
    proc: Process,
    stdin: Option<ChildStdin>,
    rx: Receiver<(String, Instant)>,
}

impl RunningServer {
    pub(crate) fn spawn(server: &Server, dir: &Path) -> Result<Self> {
        let mut proc = Process::piped(server.command(), dir)?;
        let stdin = proc.0.stdin.take();
        let rx = spawn_lines(proc.0.stdout.take().ok_or("missing server stdout")?);
        Ok(Self { proc, stdin, rx })
    }

    pub(crate) fn release(&mut self) {
        if let Some(pipe) = self.stdin.as_mut() {
            let _ = writeln!(pipe, "go");
            let _ = pipe.flush();
        }
    }

    pub(crate) fn exited(&mut self) -> Result<Option<String>> {
        Ok(self
            .proc
            .0
            .try_wait()?
            .map(|status| format!("server exited early ({status})")))
    }

    pub(crate) fn finish(
        mut self,
        save: bool,
        mut err: Option<String>,
    ) -> Result<(bool, Option<String>)> {
        if err.is_none() {
            err = self.exited()?;
        }
        let saved = save && err.is_none() && self.proc.stop_gracefully(&mut self.stdin)?;
        drop((self.stdin, self.proc));
        if err.is_none() {
            err = self
                .rx
                .into_iter()
                .find_map(|(line, _)| scan_fatal_log(&line));
        }
        Ok((saved, err))
    }
}

/// Child process started with `setsid`; kills its process group on drop.
pub(crate) struct Process(pub(crate) Child);

impl Process {
    pub(crate) fn piped(mut cmd: Command, dir: &Path) -> Result<Self> {
        let child = cmd
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self(child))
    }

    fn stop_gracefully(&mut self, stdin: &mut Option<ChildStdin>) -> Result<bool> {
        if let Some(mut pipe) = stdin.take() {
            let _ = writeln!(pipe, "stop");
            let _ = pipe.flush();
        }
        let deadline = Instant::now() + Duration::from_secs(45);
        while Instant::now() < deadline {
            if let Some(status) = self.0.try_wait()? {
                return Ok(status.success());
            }
            check_interrupt()?;
            thread::sleep(Duration::from_millis(50));
        }
        Ok(false)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let pid = self.0.id();
        let killed = Command::new("kill")
            .args(["-9", "--", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !killed {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternates_order_and_excludes_failed_runs() {
        assert_eq!(
            (order_for_run(0), order_for_run(1), order_for_run(2)),
            ([0, 1], [1, 0], [0, 1])
        );
        let runs = vec![
            Ok(Sample {
                play_ms: 180.0,
                chunk_ms: 230.0,
                view_ms: 700.0,
            }),
            Err("disconnected".into()),
            Ok(Sample {
                play_ms: 200.0,
                chunk_ms: 250.0,
                view_ms: 800.0,
            }),
        ];
        assert_eq!(
            format_cell(&runs, |s| s.play_ms),
            "190.0 [180.0..200.0] (2/3)"
        );
        assert_eq!(
            format_cell(&[Err("boom".into())], |s: Sample| s.play_ms),
            "FAILED (0/1)"
        );
    }

    #[test]
    fn compares_paired_runs_with_mad_and_lost_run_guard() {
        let ok = |vals: &[f64]| -> Vec<Outcome<Sample>> {
            vals.iter()
                .map(|&play_ms| {
                    Ok(Sample {
                        play_ms,
                        chunk_ms: play_ms + 50.0,
                        view_ms: play_ms + 500.0,
                    })
                })
                .collect()
        };
        let pick = |s: Sample| s.play_ms;
        let judge = |a: &[f64], b: &[f64]| compare_pairs(&ok(a), &ok(b), pick).0;

        // One outlier must not hide a large slowdown.
        let (verdict, stats) = compare_pairs(
            &ok(&[180.0, 181.0, 182.0, 183.0, 184.0, 250.0]),
            &ok(&[230.0, 231.0, 232.0, 233.0, 234.0, 235.0]),
            pick,
        );
        assert_eq!(verdict, "slower");
        assert!(stats.unwrap().0 > 25.0);

        // Lost runs on one side must never be called faster or slower.
        let mut half_lost = ok(&[150.0; 3]);
        half_lost.extend(std::iter::repeat_with(|| Err("timed out".into())).take(3));
        assert_eq!(
            compare_pairs(&ok(&[200.0; 6]), &half_lost, pick).0,
            "incomplete"
        );
        assert_eq!(
            compare_pairs(&ok(&[200.0; 3]), &vec![Err("boom".into()); 3], pick),
            ("incomplete", None)
        );

        // Clear speedup and clear ~5% slowdown.
        assert_eq!(judge(&[200.0; 6], &[180.0; 6]), "faster");
        assert_eq!(
            judge(
                &[187.0, 188.0, 187.5, 186.5, 187.2, 188.2],
                &[197.0, 198.0, 197.2, 196.5, 197.4, 198.1],
            ),
            "slower"
        );

        // Tight runs around zero: no real difference.
        assert_eq!(
            judge(
                &[187.0, 186.0, 188.0, 187.5, 187.2, 187.8],
                &[187.5, 185.8, 188.4, 187.2, 187.8, 187.6],
            ),
            "no real difference"
        );

        // Noisy swings, split directions, or too few runs: inconclusive.
        assert_eq!(
            judge(&[200.0; 6], &[180.0, 225.0, 185.0, 220.0, 188.0, 215.0]),
            "inconclusive"
        );
        assert_eq!(
            judge(&[200.0; 6], &[210.0, 210.0, 210.0, 210.0, 195.0, 195.0]),
            "inconclusive"
        );
        assert_eq!(judge(&[200.0, 200.0], &[250.0, 250.0]), "inconclusive");

        // Zero baselines must never divide by zero or report misleading percentages.
        assert_eq!(
            compare_pairs(&ok(&[0.0; 3]), &ok(&[0.0; 3]), pick),
            ("both 0 ms", None)
        );
        assert_eq!(
            compare_pairs(&ok(&[0.0; 3]), &ok(&[10.0; 3]), pick),
            ("zero baseline", None)
        );
    }

    #[test]
    fn finish_without_save_reports_early_server_exit() {
        let mut cmd = Command::new("setsid");
        cmd.args(["sh", "-c", "exit 7"]);
        let mut proc = Process::piped(cmd, &env::temp_dir()).unwrap();
        let stdin = proc.0.stdin.take();
        let rx = spawn_lines(proc.0.stdout.take().unwrap());
        proc.0.wait().unwrap();
        let srv = RunningServer { proc, stdin, rx };
        let (saved, err) = srv.finish(false, None).unwrap();
        assert!(!saved);
        assert!(
            err.as_deref()
                .is_some_and(|m| m.contains("server exited early"))
        );
    }

    #[test]
    fn rejects_invalid_compare_arguments() {
        let missing = parse_args(["--compare".into(), "only-one".into()].into_iter(), USAGE);
        assert!(missing.is_err());
        let missing_file = parse_args(
            [
                "--compare".into(),
                "no-such-bin-a".into(),
                "no-such-bin-b".into(),
            ]
            .into_iter(),
            USAGE,
        );
        assert!(missing_file.is_err());
    }

    #[test]
    fn scrubs_jvm_env_and_detects_fatal_logs() {
        let mut cmd = Command::new("true");
        scrub_env(&mut cmd, true);
        let removed: Vec<_> = cmd
            .get_envs()
            .filter_map(|(k, v)| v.is_none().then_some(k.to_string_lossy().into_owned()))
            .collect();
        for key in ["JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS", "_JAVA_OPTIONS"] {
            assert!(removed.iter().any(|k| k == key));
        }
        assert!(scan_fatal_log("INFO ok\nERROR crash\n").is_some());
        assert!(scan_fatal_log("INFO ok\n").is_none());
    }
}
