//! Linux process memory under a fixed offline workload, on flat or normal terrain.

use std::{
    env,
    fs::{self, File},
    io::ErrorKind,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use md5::{Digest, Md5};
use serde_json::json;
use uuid::Uuid;

use crate::{MC_VERSION, Result, generated_data_dir, workspace_root};

const GLOWBERRY_ADDRESS: &str = "127.0.0.1:25731";
const VANILLA_ADDRESS: &str = "127.0.0.1:25732";
const HEAP_STEP_MIB: u32 = 32;
const QUIET: Duration = Duration::from_secs(10);
const TIMEOUT: Duration = Duration::from_secs(120);
const STATUS_TIMEOUT: Duration = Duration::from_secs(90);
/// How long Glowberry gets after the workload settles before its settled
/// reading. Keep this window comparable with earlier runs. Each worker
/// drops scratch before waiting and trims after ten seconds idle.
const SETTLE: Duration = Duration::from_secs(45);
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

pub fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut runs = 3;
    let mut scenarios = vec![0, 1, 5];
    let mut glowberry_only = false;
    let mut fabric = None;
    let mut smoke = false;
    let mut structures = false;
    let mut level = Level::Flat;
    let mut seed = 1;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => {
                runs = args.next().ok_or("--runs needs a count")?.parse()?;
                if runs < 3 {
                    return Err("--runs must be at least 3".into());
                }
            }
            "--bots" => {
                scenarios = args
                    .next()
                    .ok_or("--bots needs a comma-separated list of counts")?
                    .split(',')
                    .map(str::parse::<usize>)
                    .collect::<std::result::Result<_, _>>()?;
                if scenarios.iter().any(|&count| count > 20) {
                    return Err("--bots counts must be 0 to 20".into());
                }
                scenarios.sort_unstable();
                scenarios.dedup();
            }
            "--glowberry-only" => glowberry_only = true,
            "--smoke" => smoke = true,
            "--fabric" => {
                let server = PathBuf::from(args.next().ok_or("--fabric needs SERVER MODS")?);
                let mods = PathBuf::from(args.next().ok_or("--fabric needs SERVER MODS")?);
                fabric = Some(Pack::new(&server, &mods)?);
            }
            "--structures" => structures = true,
            "--level" => {
                level = match args.next().as_deref() {
                    Some("flat") => Level::Flat,
                    Some("normal") => Level::Normal,
                    _ => return Err("--level needs flat or normal".into()),
                };
            }
            "--seed" => seed = args.next().ok_or("--seed needs a number")?.parse()?,
            "-h" | "--help" => {
                println!(
                    "usage: cargo xtask ram [--runs N] [--bots 0,1,5] [--glowberry-only [--structures] | --fabric SERVER MODS] [--smoke] [--level flat|normal] [--seed N]"
                );
                return Ok(());
            }
            _ => return Err(format!("unknown option {arg}").into()),
        }
    }

    if structures && !glowberry_only {
        return Err("--structures needs --glowberry-only".into());
    }

    if fabric.is_some() && glowberry_only {
        return Err("--fabric needs the Java comparison".into());
    }

    ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed))?;
    let root = workspace_root();
    let jar = if glowberry_only {
        None
    } else {
        let path = env::var_os("GLOWBERRY_SERVER_JAR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join(format!("data/server-{MC_VERSION}.jar")));
        Some(path.canonicalize().map_err(|error| {
            format!(
                "{}: {error}. Run cargo xtask datagen or set GLOWBERRY_SERVER_JAR",
                path.display()
            )
        })?)
    };

    let target = env::var_os("CARGO_TARGET_DIR")
        .map(std::path::absolute)
        .transpose()?
        .unwrap_or_else(|| root.join("target"));
    build(&root, &target, &["-p", "glowberry-server"])?;
    let bot_target = if env::var_os("CARGO_TARGET_DIR").is_some() {
        target.join("azbot")
    } else {
        root.join("tools/azbot/target")
    };
    if scenarios.iter().any(|&count| count != 0) {
        build(&root.join("tools/azbot"), &bot_target, &[])?;
    }
    // Content images are baked once here, so no trial counts a bake in its
    // peak RSS.
    let content = target.join("glowberry-content");
    let data = generated_data_dir()?;
    let status = Command::new(target.join("release/glowberry"))
        .arg("bake")
        .env("GLOWBERRY_CACHE", &content)
        .env("GLOWBERRY_DATA_DIR", &data)
        .env("GLOWBERRY_EULA", "true")
        .status()?;
    if !status.success() {
        return Err(format!("baking content exited with {status}").into());
    }
    let bench = Benchmark {
        glowberry: target.join("release/glowberry"),
        content,
        data,
        bot: bot_target.join("release/azbot"),
        runs: if smoke { 1 } else { runs },
        smoke,
        fabric,
        level,
        seed,
        structures,
    };
    println!("Linux load average before: {}", load_average()?);
    let result = bench.run(&scenarios, jar.as_deref());
    println!("Linux load average after: {}", load_average()?);
    result
}

fn load_average() -> Result<String> {
    Ok(fs::read_to_string("/proc/loadavg")?
        .split_whitespace()
        .take(3)
        .collect::<Vec<_>>()
        .join(" "))
}

fn build(dir: &Path, target: &Path, args: &[&str]) -> Result<()> {
    let mut cargo = Command::new("cargo");
    // Use the toolchain selected in this directory, especially Azalea's nightly.
    cargo
        .env_remove("RUSTUP_TOOLCHAIN")
        .env("CARGO_BUILD_JOBS", "2")
        .current_dir(dir)
        .args(["build", "--release", "--locked", "--target-dir"])
        .arg(target)
        .args(args);
    let mut build = Process(cargo.spawn()?);
    loop {
        if let Some(status) = build.0.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(format!("build in {} exited with {status}", dir.display()).into())
            };
        }
        pause()?;
    }
}

struct Benchmark {
    glowberry: PathBuf,
    /// Where Glowberry's content images are, already baked.
    content: PathBuf,
    data: PathBuf,
    bot: PathBuf,
    runs: usize,
    smoke: bool,
    fabric: Option<Pack>,
    level: Level,
    seed: i64,
    /// Whether Glowberry generates structures.
    structures: bool,
}

#[derive(Clone, Copy)]
enum Level {
    /// Bedrock, two dirt and grass on plains, matched in both servers.
    Flat,
    /// Vanilla's overworld, from `--seed`.
    Normal,
}

struct Pack {
    launcher: PathBuf,
    mods: Vec<PathBuf>,
    api: PathBuf,
}

impl Pack {
    fn new(server: &Path, mods: &Path) -> Result<Self> {
        let launcher = server.join("fabric-server-launch.jar").canonicalize()?;
        let [api] = jars(&server.join("mods"))?
            .try_into()
            .map_err(|_: Vec<PathBuf>| "expected only Fabric API in SERVER/mods")?;
        let mods = jars(mods)?;
        if mods.is_empty() {
            return Err("no mod jars in MODS".into());
        }
        Ok(Self {
            launcher,
            mods,
            api,
        })
    }

    fn stage(&self, dir: &Path, stock: bool) -> Result<()> {
        let dest = dir.join("mods");
        fs::create_dir(&dest)?;
        for jar in self.mods.iter().chain(stock.then_some(&self.api)) {
            let path = dest.join(jar.file_name().unwrap());
            if path.exists() {
                return Err(format!("duplicate mod {}", path.display()).into());
            }
            fs::copy(jar, path)?;
        }
        Ok(())
    }
}

fn jars(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut jars = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "jar") && path.is_file() {
            jars.push(path);
        }
    }
    jars.sort();
    Ok(jars)
}

#[derive(Clone, Copy)]
enum Server<'a> {
    Glowberry(Option<&'a Pack>),
    Java {
        jar: &'a Path,
        fabric: Option<&'a Pack>,
        heap_mib: Option<u32>,
    },
}

impl Server<'_> {
    fn address(self) -> &'static str {
        match self {
            Self::Glowberry(_) => GLOWBERRY_ADDRESS,
            Self::Java { .. } => VANILLA_ADDRESS,
        }
    }

    fn label(self) -> String {
        match self {
            Self::Glowberry(None) => "Glowberry".into(),
            Self::Glowberry(Some(_)) => "Glowberry guest".into(),
            Self::Java {
                fabric, heap_mib, ..
            } => {
                let name = if fabric.is_some() {
                    "Fabric"
                } else {
                    "Vanilla"
                };
                match heap_mib {
                    None => format!("{name} defaults"),
                    Some(heap) => format!("{name} `-Xmx{heap}m`"),
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Reading {
    rss_kib: u64,
    /// RSS once idle worldgen memory has been returned. Also sampled on Java in the paired comparison.
    settled_kib: Option<u64>,
    peak_kib: u64,
    chunks: Option<u64>,
}

impl Reading {
    fn read(pid: u32) -> Result<Self> {
        let status = fs::read_to_string(format!("/proc/{pid}/status"))?;
        let kib = |key: &str| -> Result<u64> {
            let field = status
                .lines()
                .find_map(|line| line.strip_prefix(key))
                .and_then(|line| line.split_whitespace().next())
                .ok_or_else(|| format!("missing {key} for PID {pid}"))?;
            Ok(field.parse()?)
        };
        Ok(Self {
            rss_kib: kib("VmRSS:")?,
            settled_kib: None,
            peak_kib: kib("VmHWM:")?,
            chunks: None,
        })
    }
}

impl Benchmark {
    fn run(&self, scenarios: &[usize], jar: Option<&Path>) -> Result<()> {
        println!(
            "\nMedian of {} runs on {}. RSS per chunk uses the increase from idle. Settled RSS is read {} seconds later, once idle worldgen memory has gone back to the OS, and its per-chunk figure compares settled with settled. Java uses JVM defaults except for the listed heap caps.\n",
            self.runs,
            match self.level {
                Level::Flat => "flat terrain".to_owned(),
                Level::Normal => format!("normal terrain, seed {}", self.seed),
            },
            SETTLE.as_secs(),
        );
        println!(
            "| Bots | Server | RSS (MiB) | Settled RSS (MiB) | Peak RSS (MiB) | Loaded chunks | Extra RSS per chunk (KiB) | Settled per chunk (KiB) | RSS / Glowberry |"
        );
        println!("| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |");

        let mut idle = [None; 2];
        for &bots in scenarios {
            for (index, fabric) in std::iter::once(None)
                .chain(self.fabric.as_ref().map(Some))
                .enumerate()
            {
                let server = Server::Glowberry(fabric);
                let glowberry = self.measure(server, bots)?;
                let baseline = &mut idle[index];
                if bots == 0 {
                    *baseline = Some(glowberry);
                }
                print_row(bots, server, &glowberry, glowberry.rss_kib, *baseline);
                if let Some(jar) = jar {
                    let defaults = Server::Java {
                        jar,
                        fabric,
                        heap_mib: None,
                    };
                    let reading = self.measure(defaults, bots)?;
                    print_row(bots, defaults, &reading, glowberry.rss_kib, None);
                    if !self.smoke {
                        let (heap, reading) = self.smallest_heap(jar, fabric, bots)?;
                        let capped = Server::Java {
                            jar,
                            fabric,
                            heap_mib: Some(heap),
                        };
                        print_row(bots, capped, &reading, glowberry.rss_kib, None);
                    }
                }
            }
        }
        Ok(())
    }

    fn smallest_heap(
        &self,
        jar: &Path,
        fabric: Option<&Pack>,
        bots: usize,
    ) -> Result<(u32, Reading)> {
        // Search at 32 MiB resolution. Probes use the same fresh-world workload
        // as the timed runs. Confirm the floor across all requested repetitions.
        let server_at = |steps| Server::Java {
            jar,
            fabric,
            heap_mib: Some(steps * HEAP_STEP_MIB),
        };
        let mut low = 0;
        let mut high = 16;
        while self.heap_attempt(server_at(high), bots)?.is_none() {
            low = high;
            high *= 2;
            if high > 128 {
                return Err("Java server failed even with -Xmx4096m".into());
            }
        }
        while high - low > 1 {
            let middle = (high + low) / 2;
            if self.heap_attempt(server_at(middle), bots)?.is_some() {
                high = middle;
            } else {
                low = middle;
            }
        }
        for steps in high..=128 {
            let mut readings = Vec::new();
            for _ in 0..self.runs {
                let Some(reading) = self.heap_attempt(server_at(steps), bots)? else {
                    break;
                };
                readings.push(reading);
            }
            if readings.len() == self.runs {
                return Ok((
                    steps * HEAP_STEP_MIB,
                    self.summary(server_at(steps), bots, &readings),
                ));
            }
        }
        Err("Java server failed repeated trials even with -Xmx4096m".into())
    }

    fn heap_attempt(&self, server: Server<'_>, bots: usize) -> Result<Option<Reading>> {
        match self.trial(server, bots)? {
            Ok(reading) => Ok(Some(reading)),
            Err(error) => {
                eprintln!("  {}", error);
                Ok(None)
            }
        }
    }

    fn measure(&self, server: Server<'_>, bots: usize) -> Result<Reading> {
        let mut readings = Vec::with_capacity(self.runs);
        for _ in 0..self.runs {
            readings.push(self.trial(server, bots)??);
        }
        Ok(self.summary(server, bots, &readings))
    }

    fn summary(&self, server: Server<'_>, bots: usize, readings: &[Reading]) -> Reading {
        if self.fabric.is_some() && !self.smoke {
            let range = |field: fn(&Reading) -> u64| {
                let values = readings.iter().map(field);
                let mean = values.clone().sum::<u64>() as f64 / readings.len() as f64;
                let min = values.clone().min().unwrap();
                let max = values.max().unwrap();
                format!(
                    "{:.2} ({:.2} to {:.2})",
                    mean / 1024.,
                    min as f64 / 1024.,
                    max as f64 / 1024.
                )
            };
            eprintln!(
                "mean (range) MiB | {bots} | {} | {} | {} |",
                server.label(),
                range(|r| r.settled_kib.expect("paired runs always settle")),
                range(|r| r.peak_kib)
            );
        }
        median(readings)
    }

    // A workload failure can rule out a heap size. Infrastructure failures and
    // cancellation abort the benchmark instead.
    fn trial(
        &self,
        server: Server<'_>,
        count: usize,
    ) -> Result<std::result::Result<Reading, String>> {
        check_interrupt()?;
        eprintln!("{} with {count} bots", server.label());
        // Avoid connecting bots to an unrelated process already on this port.
        TcpListener::bind(server.address())?;
        let trial = TrialDir::new()?;
        let dir = &trial.0;
        let mut operators = Vec::new();
        let mut bots = Vec::new();
        for index in 0..count {
            let name = format!("RamBot{index}");
            let hash = Md5::digest(format!("OfflinePlayer:{name}"));
            let uuid = uuid::Builder::from_md5_bytes(hash.into()).into_uuid();
            operators.push(json!({"uuid": uuid.to_string(), "name": name, "level": 2, "bypassesPlayerLimit": false}));
        }
        fs::write(dir.join("ops.json"), serde_json::to_vec(&operators)?)?;

        // Even on flat terrain the destination chunk can arrive after the
        // teleport. Start high enough for it to load and land without damage.
        // The default 60-second pause can suppress the first idle status line.
        let settings = "gamemode=creative\ndifficulty=peaceful\nview-distance=10\nsimulation-distance=10\npause-when-empty-seconds=120\n";
        let mut command = Command::new("nice");
        command.args(["-n", "15"]);
        let ready = match server {
            Server::Glowberry(pack) => {
                if let Some(pack) = pack {
                    pack.stage(dir, false)?;
                }
                command
                    .env_remove("GLOWBERRY_GUEST_LIB")
                    .env_remove("GLOWBERRY_GUEST_CONFIG");
                fs::write(dir.join("server.properties"), settings)?;
                command
                    .arg(&self.glowberry)
                    .env("GLOWBERRY_CACHE", &self.content)
                    .env("GLOWBERRY_DATA_DIR", &self.data)
                    .env("GLOWBERRY_EULA", "true")
                    .env("GLOWBERRY_BIND", GLOWBERRY_ADDRESS)
                    .env("GLOWBERRY_ONLINE_MODE", "false")
                    .env_remove("GLOWBERRY_VIEW_DISTANCE")
                    .env("GLOWBERRY_WORLD", "world")
                    .env_remove("GLOWBERRY_GAMEMODE")
                    .env(
                        "GLOWBERRY_LEVEL_TYPE",
                        match self.level {
                            Level::Flat => "flat",
                            Level::Normal => "normal",
                        },
                    )
                    .env("GLOWBERRY_SEED", self.seed.to_string())
                    // Vanilla runs without structures, so Glowberry does too
                    // unless it is measured on its own.
                    .env("GLOWBERRY_GENERATE_STRUCTURES", self.structures.to_string())
                    .env("RUST_LOG", "info")
                    .env("NO_COLOR", "1");
                "listening on 127.0.0.1:25731"
            }
            Server::Java {
                jar,
                fabric,
                heap_mib,
            } => {
                fs::write(dir.join("eula.txt"), "eula=true\n")?;
                let level = match self.level {
                    Level::Flat => concat!(
                        "level-type=minecraft:flat\ngenerator-settings=",
                        r#"{"biome":"minecraft:plains","layers":[{"block":"minecraft:bedrock","height":1},"#,
                        r#"{"block":"minecraft:dirt","height":2},{"block":"minecraft:grass_block","height":1}]}"#,
                    ),
                    Level::Normal => "level-type=minecraft:normal",
                };
                fs::write(
                    dir.join("server.properties"),
                    format!(
                        "server-ip=127.0.0.1\nserver-port=25732\nonline-mode=false\n\
                         {level}\nlevel-seed={}\ngenerate-structures=false\n{settings}",
                        self.seed
                    ),
                )?;
                command
                    .arg("java")
                    .env_remove("JDK_JAVA_OPTIONS")
                    .env_remove("JAVA_TOOL_OPTIONS")
                    .env_remove("_JAVA_OPTIONS");
                if let Some(heap) = heap_mib {
                    command.arg(format!("-Xmx{heap}m"));
                }
                let launcher = if let Some(pack) = fabric {
                    pack.stage(dir, true)?;
                    fs::copy(jar, dir.join("server.jar"))?;
                    &pack.launcher
                } else {
                    jar
                };
                command.arg("-jar").arg(launcher).arg("nogui");
                "For help, type"
            }
        };
        let stock_fabric = matches!(
            server,
            Server::Java {
                fabric: Some(_),
                ..
            }
        );
        let server_log = dir.join("server.log");
        let mut process = Process::logged(command, dir, &server_log)?;
        let started = Instant::now();
        loop {
            let log = fs::read_to_string(&server_log)?;
            if let Some(error) = workload_error(&mut process, &log)? {
                return Ok(Err(error));
            }
            if log.contains(ready) {
                if matches!(server, Server::Glowberry(Some(_)))
                    && !log.contains("Fabric Tier 1, Rust gameplay with one native guest")
                {
                    return Err("Glowberry did not start a Tier 1 guest".into());
                }
                if stock_fabric && !log.contains("with Fabric Loader") {
                    return Err("Fabric Loader did not start".into());
                }
                break;
            }
            // The first guest launch may need to compile the library.
            let timeout = if matches!(server, Server::Glowberry(Some(_))) {
                Duration::from_secs(600)
            } else {
                TIMEOUT
            };
            if started.elapsed() >= timeout {
                return Ok(Err(log_tail("server startup timed out", &log)));
            }
            pause()?;
        }

        // Fabric can print vanilla's ready line while mods are still starting.
        // A connection at that point can close before the login handshake.
        if stock_fabric && count > 0 {
            let ready = Instant::now();
            while ready.elapsed() < Duration::from_secs(3) {
                pause()?;
            }
        }

        for operator in &operators {
            let index = bots.len();
            let name = operator["name"].as_str().expect("set above");
            // Twelve chunks between neighbours leaves part of each view unique.
            let x = (index % 3) * 192;
            let z = (index / 3) * 192;
            let log = dir.join(format!("{name}.log"));
            let mut command = Command::new("nice");
            command.args(["-n", "15"]).arg(&self.bot).args([
                name,
                server.address(),
                "--ram",
                &format!("{x}.5"),
                &format!("{z}.5"),
                "320",
            ]);
            bots.push((Process::logged(command, dir, &log)?, log, 0));
        }

        let joining = Instant::now();
        let mut last_activity = joining;
        let mut reading = None;
        let mut chunks = None;
        let mut stale_statuses = 0;
        loop {
            let log = fs::read_to_string(&server_log)?;
            if let Some(error) = workload_error(&mut process, &log)? {
                return Ok(Err(error));
            }
            let mut positioned = true;
            for (index, (bot, path, last_chunks)) in bots.iter_mut().enumerate() {
                let log = fs::read_to_string(path)?;
                if let Some(error) = workload_error(bot, &log)? {
                    return Ok(Err(bot_failure(index, &log, &error)?));
                }
                positioned &= log.contains("ram ready") && log.contains("ram view ready");
                let received_chunks = log.lines().filter(|line| *line == "ram chunk").count();
                if received_chunks != *last_chunks {
                    last_activity = Instant::now();
                    *last_chunks = received_chunks;
                }
            }
            if !positioned {
                last_activity = Instant::now();
            }

            let statuses = log.lines().filter_map(glowberry_status);
            if last_activity.elapsed() >= QUIET {
                for (players, loaded) in statuses.skip(stale_statuses) {
                    if players != count {
                        return Ok(Err(format!(
                            "Glowberry reported {players} players, expected {count}"
                        )));
                    }
                    chunks.get_or_insert(loaded);
                }
                if reading.is_none() {
                    reading = Some((Instant::now(), Reading::read(process.0.id())?));
                }
                let (sampled_at, mut sample) = reading.expect("sampled above");
                let java = matches!(server, Server::Java { .. });
                if java && self.fabric.is_none() {
                    return Ok(Ok(sample));
                }
                if (java || chunks.is_some()) && sampled_at.elapsed() >= SETTLE {
                    sample.chunks = chunks;
                    let settled = Reading::read(process.0.id())?;
                    sample.settled_kib = Some(settled.rss_kib);
                    sample.peak_kib = settled.peak_kib;
                    eprintln!(
                        "  settled={} KiB peak={} KiB",
                        settled.rss_kib, settled.peak_kib
                    );
                    return Ok(Ok(sample));
                }
                if chunks.is_none() && sampled_at.elapsed() >= STATUS_TIMEOUT {
                    return Ok(Err(log_tail(
                        "Glowberry stopped reporting its chunk count",
                        &log,
                    )));
                }
            } else {
                reading = None;
                chunks = None;
                // A status logged during the chunk burst can still include the
                // old view. Use the first status after that burst.
                stale_statuses = statuses.count();
            }
            if reading.is_none() && joining.elapsed() >= TIMEOUT {
                return Ok(Err(log_tail(
                    "workload did not settle in 120 seconds",
                    &log,
                )));
            }
            pause()?;
        }
    }
}

fn pause() -> Result<()> {
    check_interrupt()?;
    thread::sleep(Duration::from_millis(250));
    Ok(())
}

fn check_interrupt() -> Result<()> {
    if INTERRUPTED.load(Ordering::Relaxed) {
        return Err("benchmark interrupted".into());
    }
    Ok(())
}

fn glowberry_status(line: &str) -> Option<(usize, u64)> {
    let fields = line.split_once("status players=")?.1;
    let (players, fields) = fields.split_once(" chunks=")?;
    Some((
        players.parse().ok()?,
        fields.split_whitespace().next()?.parse().ok()?,
    ))
}

// A lost connection invalidates the run but tells us nothing about the heap.
// Check the full log even when the process has already exited.
fn bot_failure(index: usize, log: &str, error: &str) -> Result<String> {
    let message = format!("RamBot{index}: {error}");
    if log.contains("benchmark bot failed: Disconnect(")
        || log.contains("benchmark bot failed: ConnectionFailed(")
    {
        return Err(message.into());
    }
    Ok(message)
}

#[test]
fn a_lost_connection_cannot_raise_the_heap_floor() {
    for event in [
        "Disconnect(None)",
        "Disconnect(Some(reason))",
        "ConnectionFailed(timeout)",
    ] {
        let log = format!("ram chunk\nbenchmark bot failed: {event}");
        assert!(bot_failure(1, &log, "process exited").is_err());
    }
    assert!(bot_failure(1, "benchmark bot failed: Death(None)", "died").is_ok());
}

fn workload_error(process: &mut Process, log: &str) -> Result<Option<String>> {
    if let Some(status) = process.0.try_wait()? {
        return Ok(Some(log_tail(
            &format!("process exited with {status}"),
            log,
        )));
    }
    if let Some(line) = log.lines().find(|line| {
        line.contains("ERROR")
            || line.contains("OutOfMemoryError")
            || line.contains("benchmark bot failed:")
    }) {
        return Ok(Some(line.into()));
    }
    Ok(None)
}

fn log_tail(message: &str, log: &str) -> String {
    let tail = log.lines().rev().take(8).collect::<Vec<_>>();
    let tail = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
    format!("{message}\n{tail}")
}

fn median(readings: &[Reading]) -> Reading {
    fn middle(mut values: Vec<u64>) -> u64 {
        values.sort_unstable();
        let upper = values.len() / 2;
        u64::midpoint(values[(values.len() - 1) / 2], values[upper])
    }

    Reading {
        rss_kib: middle(readings.iter().map(|reading| reading.rss_kib).collect()),
        settled_kib: readings
            .iter()
            .map(|reading| reading.settled_kib)
            .collect::<Option<Vec<_>>>()
            .map(middle),
        peak_kib: middle(readings.iter().map(|reading| reading.peak_kib).collect()),
        chunks: readings
            .first()
            .and_then(|reading| reading.chunks)
            .map(|_| {
                middle(
                    readings
                        .iter()
                        .filter_map(|reading| reading.chunks)
                        .collect(),
                )
            }),
    }
}

fn print_row(
    bots: usize,
    server: Server<'_>,
    reading: &Reading,
    glowberry_rss: u64,
    idle: Option<Reading>,
) {
    let mib = |kib: Option<u64>| {
        kib.map_or_else(|| "n/a".into(), |kib| format!("{:.1}", kib as f64 / 1024.0))
    };
    let per_chunk = |rss: Option<u64>, idle_rss: Option<u64>| match (
        reading.chunks,
        idle.and_then(|idle| idle.chunks),
        rss,
        idle_rss,
    ) {
        (Some(chunks), Some(idle_chunks), Some(rss), Some(idle_rss)) if chunks > idle_chunks => {
            format!(
                "{:.1}",
                (rss as f64 - idle_rss as f64) / (chunks - idle_chunks) as f64
            )
        }
        _ => "n/a".into(),
    };
    println!(
        "| {bots} | {} | {} | {} | {} | {} | {} | {} | {:.1}× |",
        server.label(),
        mib(Some(reading.rss_kib)),
        mib(reading.settled_kib),
        mib(Some(reading.peak_kib)),
        reading
            .chunks
            .map_or_else(|| "n/a".into(), |chunks| chunks.to_string()),
        per_chunk(Some(reading.rss_kib), idle.map(|idle| idle.rss_kib)),
        per_chunk(reading.settled_kib, idle.and_then(|idle| idle.settled_kib)),
        reading.rss_kib as f64 / glowberry_rss as f64
    );
}

struct Process(Child);

impl Process {
    fn logged(mut command: Command, dir: &Path, log: &Path) -> Result<Self> {
        let output = File::create(log)?;
        Ok(Self(
            command
                .current_dir(dir)
                .stdin(Stdio::null())
                .stdout(output.try_clone()?)
                .stderr(output)
                .spawn()?,
        ))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct TrialDir(PathBuf);

impl TrialDir {
    fn new() -> Result<Self> {
        let path = Path::new("/tmp").join(format!("glowberry-ram-{}", Uuid::new_v4()));
        match fs::create_dir(&path) {
            Ok(()) => Ok(Self(path)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Self::new(),
            Err(error) => Err(error.into()),
        }
    }
}

impl Drop for TrialDir {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("could not remove {}: {error}", self.0.display());
        }
    }
}
