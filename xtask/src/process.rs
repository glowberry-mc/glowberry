//! Shared process management, cgroup/process-group cleanup, temporary
//! directories and Linux `/proc` sampling for `cargo xtask ram` and `bench`.

use std::{
    collections::{HashSet, VecDeque},
    env,
    fs::{self, File},
    io::{ErrorKind, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use md5::{Digest, Md5};
use serde_json::json;
use uuid::Uuid;

use crate::{MC_VERSION, Result};

/// Flat plains preset shared by `ram` and `bench`.
pub(crate) const FLAT_GENERATOR_SETTINGS: &str = r#"{"biome":"minecraft:plains","layers":[{"block":"minecraft:bedrock","height":1},{"block":"minecraft:dirt","height":2},{"block":"minecraft:grass_block","height":1}]}"#;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
static CTRLC_INSTALLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn install_ctrlc() -> Result<()> {
    if !CTRLC_INSTALLED.swap(true, Ordering::SeqCst) {
        ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed))?;
    }
    Ok(())
}

pub(crate) fn check_interrupt() -> Result<()> {
    if INTERRUPTED.load(Ordering::Relaxed) {
        return Err("benchmark interrupted".into());
    }
    Ok(())
}

pub(crate) fn pause() -> Result<()> {
    pause_ms(250)
}

pub(crate) fn pause_ms(millis: u64) -> Result<()> {
    check_interrupt()?;
    thread::sleep(Duration::from_millis(millis));
    Ok(())
}

pub(crate) fn load_average_values() -> Result<[f64; 3]> {
    let text = fs::read_to_string("/proc/loadavg")?;
    let mut parts = text.split_whitespace();
    Ok([
        parts.next().ok_or("missing 1m loadavg")?.parse()?,
        parts.next().ok_or("missing 5m loadavg")?.parse()?,
        parts.next().ok_or("missing 15m loadavg")?.parse()?,
    ])
}

pub(crate) fn load_average_string() -> Result<String> {
    let [a, b, c] = load_average_values()?;
    Ok(format!("{a:.2} {b:.2} {c:.2}"))
}

pub(crate) fn free_loopback_port() -> Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

pub(crate) fn write_ops_json(dir: &Path, names: &[String], level: u8) -> Result<()> {
    let ops: Vec<_> = names
        .iter()
        .map(|name| {
            let hash = Md5::digest(format!("OfflinePlayer:{name}"));
            let uuid = uuid::Builder::from_md5_bytes(hash.into()).into_uuid();
            json!({ "uuid": uuid.to_string(), "name": name, "level": level, "bypassesPlayerLimit": false })
        })
        .collect();
    fs::write(dir.join("ops.json"), serde_json::to_vec(&ops)?)?;
    Ok(())
}

pub(crate) fn find_java(explicit: Option<&Path>) -> PathBuf {
    explicit
        .map(Path::to_path_buf)
        .or_else(|| {
            let p = PathBuf::from(env::var_os("JAVA_HOME")?).join("bin/java");
            p.is_file().then_some(p)
        })
        .unwrap_or_else(|| PathBuf::from("java"))
}

pub(crate) fn find_vanilla_jar(root: &Path, explicit: Option<&Path>) -> Result<PathBuf> {
    let path = explicit
        .map(Path::to_path_buf)
        .or_else(|| env::var_os("GLOWBERRY_SERVER_JAR").map(PathBuf::from))
        .unwrap_or_else(|| root.join(format!("data/server-{MC_VERSION}.jar")));
    Ok(path.canonicalize().map_err(|e| {
        format!(
            "{}: {e}. Run cargo xtask datagen or set GLOWBERRY_SERVER_JAR",
            path.display()
        )
    })?)
}

pub(crate) fn build_cargo(
    dir: &Path,
    target: &Path,
    jobs: Option<usize>,
    args: &[&str],
) -> Result<()> {
    let mut cargo = Command::new("cargo");
    cargo
        .env_remove("RUSTUP_TOOLCHAIN")
        .current_dir(dir)
        .args(["build", "--release", "--locked", "--target-dir"])
        .arg(target)
        .args(args);
    if let Some(j) = jobs {
        cargo.env("CARGO_BUILD_JOBS", j.to_string());
    }
    let mut build = Process::spawn(cargo, false)?;
    loop {
        if let Some(status) = build.child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(format!("build in {} exited with {status}", dir.display()).into())
            };
        }
        pause()?;
    }
}

pub(crate) fn bake_glowberry(
    binary: &Path,
    content_dir: &Path,
    data_dir: Option<&Path>,
) -> Result<()> {
    let mut cmd = Command::new(binary);
    cmd.arg("bake")
        .env("GLOWBERRY_CACHE", content_dir)
        .env("GLOWBERRY_EULA", "true");
    match data_dir {
        Some(dir) => cmd.env("GLOWBERRY_DATA_DIR", dir),
        None => cmd.env_remove("GLOWBERRY_DATA_DIR"),
    };
    let status = cmd.status()?;
    if !status.success() {
        return Err(format!("baking content exited with {status}").into());
    }
    Ok(())
}

/// Resource limits applied identically to every server process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProcessLimits {
    pub memory_cap: Option<String>,
    pub cpu_quota_percent: Option<u32>,
    pub nice: Option<i32>,
}

impl ProcessLimits {
    pub(crate) fn uses_systemd_scope(&self) -> bool {
        self.memory_cap.is_some() || self.cpu_quota_percent.is_some()
    }

    pub(crate) fn verify(&self) -> Result<()> {
        if !self.uses_systemd_scope() {
            return Ok(());
        }
        let output = self.command("true", false).output()?;
        if !output.status.success() {
            return Err(format!(
                "systemd-run scope check failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )
            .into());
        }
        Ok(())
    }

    /// Builds a command under these limits. When `exec_signal` is true, emits
    /// `BENCH_EXEC` inside the scope right before `exec` so startup timing
    /// excludes `systemd-run` D-Bus setup. Without a scope, `setsid` isolates
    /// the process group.
    pub(crate) fn command(
        &self,
        program: impl AsRef<std::ffi::OsStr>,
        exec_signal: bool,
    ) -> Command {
        let mut cmd = if self.uses_systemd_scope() {
            let mut c = Command::new("systemd-run");
            c.args(["--user", "--scope", "--quiet"]);
            if let Some(cap) = &self.memory_cap {
                c.args(["-p", &format!("MemoryMax={cap}"), "-p", "MemorySwapMax=0"]);
            }
            if let Some(quota) = self.cpu_quota_percent {
                c.args(["-p", &format!("CPUQuota={quota}%")]);
            }
            c.arg("--");
            if let Some(nice) = self.nice {
                c.args(["nice", "-n", &nice.to_string()]);
            }
            c
        } else {
            let mut c = Command::new("setsid");
            if let Some(nice) = self.nice {
                c.args(["nice", "-n", &nice.to_string()]);
            }
            c
        };
        if exec_signal {
            cmd.args(["sh", "-c", "printf 'BENCH_EXEC\\n'; exec \"$@\"", "_"]);
        }
        cmd.arg(program);
        cmd
    }
}

/// A child process that kills its entire cgroup or process group on drop.
pub(crate) struct Process {
    pub(crate) child: Child,
    own_pgrp: bool,
    cgroup_dir: Option<PathBuf>,
}

impl Process {
    pub(crate) fn spawn(mut command: Command, own_pgrp: bool) -> Result<Self> {
        let child = command.spawn()?;
        let cgroup_dir = dedicated_cgroup_dir(child.id());
        Ok(Self {
            child,
            own_pgrp,
            cgroup_dir,
        })
    }

    pub(crate) fn logged(command: Command, dir: &Path, log: &Path) -> Result<Self> {
        Self::logged_with_pgrp(command, dir, log, false)
    }

    pub(crate) fn logged_with_pgrp(
        mut command: Command,
        dir: &Path,
        log: &Path,
        own_pgrp: bool,
    ) -> Result<Self> {
        let output = File::create(log)?;
        command
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(output.try_clone()?)
            .stderr(output);
        Self::spawn(command, own_pgrp)
    }

    pub(crate) fn piped(
        mut command: Command,
        dir: &Path,
        err_log: &Path,
        own_pgrp: bool,
    ) -> Result<Self> {
        let err = File::create(err_log)?;
        command
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(err);
        Self::spawn(command, own_pgrp)
    }

    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }

    pub(crate) fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.child.try_wait()
    }

    pub(crate) fn cgroup_dir(&mut self) -> Option<&Path> {
        if self.cgroup_dir.is_none() {
            self.cgroup_dir = dedicated_cgroup_dir(self.child.id());
        }
        self.cgroup_dir.as_deref()
    }

    pub(crate) fn stop_gracefully(
        &mut self,
        stdin: &mut Option<ChildStdin>,
        command: &str,
        timeout: Duration,
    ) -> Result<bool> {
        if let Some(mut pipe) = stdin.take() {
            let _ = writeln!(pipe, "{command}");
            let _ = pipe.flush();
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status.success());
            }
            thread::sleep(Duration::from_millis(50));
        }
        Ok(false)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let pid = self.child.id();
        if let Some(cg) = self.cgroup_dir().map(Path::to_path_buf)
            && fs::write(cg.join("cgroup.kill"), "1").is_ok()
        {
            let _ = self.child.wait();
            return;
        }
        if self.own_pgrp {
            let _ = Command::new("kill")
                .args(["-9", "--", &format!("-{pid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        } else {
            let descendants = descendant_pids(pid);
            let _ = self.child.kill();
            if !descendants.is_empty() {
                let _ = Command::new("kill")
                    .arg("-9")
                    .args(descendants.iter().map(u32::to_string))
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
        let _ = self.child.wait();
    }
}

fn dedicated_cgroup_dir(pid: u32) -> Option<PathBuf> {
    let rel = |p: u32| {
        fs::read_to_string(format!("/proc/{p}/cgroup"))
            .ok()?
            .lines()
            .find_map(|l| l.strip_prefix("0::"))
            .map(str::to_owned)
    };
    let child = rel(pid)?;
    if child == rel(std::process::id())? || !child.ends_with(".scope") {
        return None;
    }
    let dir = PathBuf::from(format!("/sys/fs/cgroup{child}"));
    dir.join("cgroup.procs").is_file().then_some(dir)
}

/// Temporary directory removed automatically on drop.
pub(crate) struct TrialDir(pub(crate) PathBuf);

impl TrialDir {
    pub(crate) fn new(prefix: &str) -> Result<Self> {
        Self::new_in(&env::temp_dir(), prefix)
    }

    pub(crate) fn new_in(base: &Path, prefix: &str) -> Result<Self> {
        fs::create_dir_all(base)?;
        loop {
            let path = base.join(format!("{prefix}-{}", Uuid::new_v4()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Drop for TrialDir {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("could not remove {}: {e}", self.0.display());
        }
    }
}

pub(crate) fn read_proc_status_rss(pid: u32) -> Result<(u64, u64)> {
    parse_proc_status_rss(&fs::read_to_string(format!("/proc/{pid}/status"))?, pid)
}

pub(crate) fn parse_proc_status_rss(status: &str, pid: u32) -> Result<(u64, u64)> {
    let kib = |key: &str| -> Result<u64> {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|l| l.split_whitespace().next())
            .ok_or_else(|| format!("missing {key} for PID {pid}"))?
            .parse()
            .map_err(Into::into)
    };
    Ok((kib("VmRSS:")?, kib("VmHWM:")?))
}

fn descendant_pids(root_pid: u32) -> Vec<u32> {
    let mut visited = HashSet::from([root_pid]);
    let mut queue = VecDeque::from([root_pid]);
    let mut out = Vec::new();
    while let Some(pid) = queue.pop_front() {
        let Ok(entries) = fs::read_dir(format!("/proc/{pid}/task")) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(text) = fs::read_to_string(entry.path().join("children")) else {
                continue;
            };
            for child in text
                .split_whitespace()
                .filter_map(|t| t.parse::<u32>().ok())
            {
                if visited.insert(child) {
                    out.push(child);
                    queue.push_back(child);
                }
            }
        }
    }
    out
}

fn tracked_pids(process: &mut Process) -> Vec<u32> {
    if let Some(cg) = process.cgroup_dir()
        && let Ok(text) = fs::read_to_string(cg.join("cgroup.procs"))
    {
        let pids: Vec<u32> = text
            .split_whitespace()
            .filter_map(|s| s.parse().ok())
            .collect();
        if !pids.is_empty() {
            return pids;
        }
    }
    let root = process.id();
    let mut pids = vec![root];
    pids.extend(descendant_pids(root));
    pids
}

/// Tracks process-tree RSS samples in KiB over a trial.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TreeMemoryTracker {
    pub peak_kib: u64,
    pub max_processes: usize,
}

impl TreeMemoryTracker {
    pub(crate) fn sample(&mut self, process: &mut Process) -> Result<u64> {
        let (_, root_hwm) = read_proc_status_rss(process.id())?;
        let (mut total_rss, mut count) = (0u64, 0usize);
        for pid in tracked_pids(process) {
            if let Ok((rss, _)) = read_proc_status_rss(pid) {
                total_rss = total_rss.saturating_add(rss);
                count += 1;
            }
        }
        self.peak_kib = self.peak_kib.max(total_rss).max(root_hwm);
        self.max_processes = self.max_processes.max(count);
        Ok(total_rss)
    }
}

pub(crate) fn clk_tck() -> u64 {
    Command::new("getconf")
        .arg("CLK_TCK")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(100)
}

pub(crate) fn parse_proc_stat_cpu_ticks(stat: &str) -> Result<(u64, u64, u64, u64)> {
    let fields: Vec<&str> = stat
        .rfind(')')
        .and_then(|i| stat.get(i + 2..))
        .ok_or("malformed /proc/stat line")?
        .split_whitespace()
        .collect();
    if fields.len() < 15 {
        return Err("truncated /proc/stat fields".into());
    }
    Ok((
        fields[11].parse()?,
        fields[12].parse()?,
        fields[13].parse()?,
        fields[14].parse()?,
    ))
}

/// Cumulative CPU time in ms across the server cgroup (`cpu.stat`) or `/proc` tree.
pub(crate) fn read_tree_cpu_ms(process: &mut Process, ticks_per_sec: u64) -> Result<f64> {
    if let Some(cg) = process.cgroup_dir()
        && let Ok(text) = fs::read_to_string(cg.join("cpu.stat"))
        && let Some(usec) = text
            .lines()
            .find_map(|l| l.strip_prefix("usage_usec "))
            .and_then(|v| v.trim().parse::<u64>().ok())
    {
        return Ok(usec as f64 / 1000.0);
    }
    let mut total = 0u64;
    for pid in tracked_pids(process) {
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Ok((u, s, cu, cs)) = parse_proc_stat_cpu_ticks(&stat)
        {
            total = total
                .saturating_add(u)
                .saturating_add(s)
                .saturating_add(cu)
                .saturating_add(cs);
        }
    }
    Ok(total as f64 * 1000.0 / ticks_per_sec as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_status_rss_and_stat_ticks() {
        let status = "Name:\tglowberry\nVmHWM:\t   32768 kB\nVmRSS:\t   28672 kB\n";
        assert_eq!(parse_proc_status_rss(status, 42).unwrap(), (28672, 32768));
        let stat = "1234 (java (main)) S 1 1234 1234 0 -1 0 0 0 0 0 150 25 10 5 20 0 1 0 100 0 0";
        assert_eq!(parse_proc_stat_cpu_ticks(stat).unwrap(), (150, 25, 10, 5));
    }
}
