//! Startup latency benchmark (`cargo xtask startup`) comparing Glowberry and vanilla 26.4.

use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    os::unix::fs::symlink,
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

type Outcome = std::result::Result<Sample, String>;

#[derive(Clone, Copy)]
struct Sample {
    play_ms: f64,
    chunk_ms: f64,
}

enum Server {
    Glowberry {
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
    fn name(&self) -> String {
        match self {
            Self::Glowberry { .. } => "Glowberry".into(),
            Self::Vanilla { .. } => format!("Vanilla {MC_VERSION}"),
        }
    }

    fn prepare(&self, dir: &Path, port: u16) -> Result<()> {
        let props = format!(
            "server-ip=127.0.0.1\nserver-port={port}\nonline-mode=false\nwhite-list=false\n\
             enforce-whitelist=false\ngamemode=creative\ndifficulty=peaceful\nallow-flight=true\n\
             view-distance={VIEW_DISTANCE}\nsimulation-distance={VIEW_DISTANCE}\nmax-players=32\n\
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
    fn command(&self) -> Command {
        let mut cmd = Command::new("setsid");
        cmd.args(["nice", "-n", "15", "sh", "-c"])
            .arg("IFS= read -r _ || exit 1; exec \"$@\" 2>&1")
            .arg("_");
        match self {
            Self::Glowberry {
                binary,
                content,
                data,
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

pub fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut runs = 3usize;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => runs = args.next().ok_or("--runs needs a count")?.parse()?,
            "-h" | "--help" => {
                println!("usage: cargo xtask startup [--runs N]");
                return Ok(());
            }
            other => return Err(format!("unknown option {other}").into()),
        }
    }
    if runs == 0 {
        return Err("--runs must be at least 1".into());
    }

    ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed))?;
    let root = workspace_root();
    let (target, bot_target) = target_dirs(&root)?;

    let data = generated_data_dir()?;
    build_cargo(&root, &target, &["-p", "glowberry-server"])?;
    let binary = target.join("release/glowberry");
    let content = target.join("glowberry-content");
    let mut bake = Command::new(&binary);
    scrub_env(&mut bake, false);
    let bake_status = bake
        .arg("bake")
        .env("GLOWBERRY_CACHE", &content)
        .env("GLOWBERRY_DATA_DIR", &data)
        .env("GLOWBERRY_EULA", "true")
        .status()?;
    if !bake_status.success() {
        return Err(format!("baking content exited with {bake_status}").into());
    }

    let jar = vanilla_jar(&root)?;
    let java = env::var_os("JAVA_HOME")
        .map(|h| PathBuf::from(h).join("bin/java"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("java"));
    let unpacked = target.join(format!("vanilla-unpacked-{}", &file_sha1(&jar)?[..12]));
    pre_extract_vanilla(&java, &jar, &unpacked)?;

    build_cargo(&root.join("tools/azbot"), &bot_target, &[])?;
    let bot_bin = bot_target.join("release/azbot");

    let servers = [
        Server::Glowberry {
            binary,
            content,
            data,
        },
        Server::Vanilla {
            jar,
            java,
            unpacked,
        },
    ];
    let mut new_runs: [Vec<Outcome>; 2] = [Vec::new(), Vec::new()];
    let mut existing_runs: [Vec<Outcome>; 2] = [Vec::new(), Vec::new()];

    for run_idx in 0..runs {
        for srv_idx in order_for_run(run_idx) {
            check_interrupt()?;
            let server = &servers[srv_idx];
            eprintln!("[startup] run {}/{runs} {}", run_idx + 1, server.name());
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

    let failed = print_table(&servers, &new_runs, &existing_runs);
    if failed > 0 {
        return Err(format!("{failed} startup run(s) failed").into());
    }
    Ok(())
}

fn run_one(bot_bin: &Path, server: &Server, dir: &Path, save: bool) -> Result<(Outcome, bool)> {
    let phase = if save { "new" } else { "existing" };
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    server.prepare(dir, port)?;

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

    let mut srv = Process::piped(server.command(), dir)?;
    let mut srv_in = srv.0.stdin.take();
    let srv_rx = spawn_lines(srv.0.stdout.take().ok_or("missing server stdout")?);

    // Start the clock before releasing the wrapper's stdin gate and the armed bot.
    let start = Instant::now();
    if let Some(pipe) = srv_in.as_mut() {
        let _ = writeln!(pipe, "go");
        let _ = pipe.flush();
    }
    if let Some(mut pipe) = bot_in.take() {
        writeln!(pipe, "go")?;
        pipe.flush()?;
    }

    let (mut play_ms, mut chunk_ms) = (None, None);
    let (mut bot_ok, mut bot_err, mut srv_err) = (false, None, None);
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
                "OK" => bot_ok = true,
                other => {
                    if let Some(err) = other.strip_prefix("ERR ") {
                        bot_err = Some(err.to_owned());
                    }
                }
            }
            Ok(bot_ok || bot_err.is_some())
        },
        || {
            if let Some(status) = srv.0.try_wait()? {
                srv_err = Some(format!("server exited early ({status})"));
                return Ok(true);
            }
            Ok(false)
        },
    )?;
    drop(bot);

    let saved = save
        && srv_err.is_none()
        && srv.0.try_wait()?.is_none()
        && srv.stop_gracefully(&mut srv_in)?;
    drop((srv_in, srv));
    if srv_err.is_none() {
        srv_err = srv_rx
            .into_iter()
            .find_map(|(line, _)| scan_fatal_log(&line));
    }

    let outcome = if let Some(err) = srv_err.or(bot_err) {
        Err(err)
    } else if let (true, Some(play_ms), Some(chunk_ms)) = (bot_ok, play_ms, chunk_ms) {
        Ok(Sample { play_ms, chunk_ms })
    } else {
        Err("client did not receive position and first chunk".into())
    };
    if let Ok(s) = &outcome {
        eprintln!(
            "  [{phase}] play={:.1} ms first_chunk={:.1} ms",
            s.play_ms, s.chunk_ms
        );
    }
    Ok((outcome, saved))
}

fn print_table(
    servers: &[Server; 2],
    new_runs: &[Vec<Outcome>; 2],
    existing_runs: &[Vec<Outcome>; 2],
) -> usize {
    println!(
        "\n| World | Metric | {} med [min..max] | {} med [min..max] |",
        servers[0].name(),
        servers[1].name()
    );
    println!("| --- | --- | ---: | ---: |");
    let mut failures = Vec::new();
    for (world, runs) in [("new", new_runs), ("existing", existing_runs)] {
        for (metric, pick) in [
            ("play (ms)", (|s: Sample| s.play_ms) as fn(Sample) -> f64),
            ("first chunk (ms)", |s: Sample| s.chunk_ms),
        ] {
            println!(
                "| {world} | {metric} | {} | {} |",
                format_cell(&runs[0], pick),
                format_cell(&runs[1], pick)
            );
        }
        for (srv_idx, list) in runs.iter().enumerate() {
            for (i, item) in list.iter().enumerate() {
                if let Err(reason) = item {
                    failures.push(format!(
                        "  {world} {} run {}: {reason}",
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

fn format_cell(runs: &[Outcome], pick: fn(Sample) -> f64) -> String {
    let mut vals: Vec<f64> = runs
        .iter()
        .filter_map(|r| r.as_ref().ok().map(|&s| pick(s)))
        .collect();
    if vals.is_empty() {
        return format!("FAILED (0/{})", runs.len());
    }
    vals.sort_by(f64::total_cmp);
    let mid = vals.len() / 2;
    let med = if vals.len().is_multiple_of(2) {
        (vals[mid - 1] + vals[mid]) * 0.5
    } else {
        vals[mid]
    };
    format!(
        "{med:.1} [{:.1}..{:.1}] ({}/{})",
        vals[0],
        vals[vals.len() - 1],
        vals.len(),
        runs.len()
    )
}

fn order_for_run(run_idx: usize) -> [usize; 2] {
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

fn scan_fatal_log(log: &str) -> Option<String> {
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

fn spawn_lines(stdout: ChildStdout) -> Receiver<(String, Instant)> {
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

fn recv_until(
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

fn check_interrupt() -> Result<()> {
    if INTERRUPTED.load(Ordering::Relaxed) {
        return Err("benchmark interrupted".into());
    }
    Ok(())
}

/// Child process started with `setsid`; kills its process group on drop.
struct Process(Child);

impl Process {
    fn piped(mut cmd: Command, dir: &Path) -> Result<Self> {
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
            }),
            Err("disconnected".into()),
            Ok(Sample {
                play_ms: 200.0,
                chunk_ms: 250.0,
            }),
        ];
        assert_eq!(
            format_cell(&runs, |s| s.play_ms),
            "190.0 [180.0..200.0] (2/3)"
        );
        assert_eq!(
            format_cell(&[Err("boom".into())], |s| s.play_ms),
            "FAILED (0/1)"
        );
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
