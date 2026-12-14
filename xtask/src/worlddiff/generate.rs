use std::{
    fs::{self, File},
    io::Write,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use glowberry_anvil::{ChunkData, Compression, RegionStorage, WorldGenSettings};

use super::{Dimension, Square};
use crate::{Result, generated_data_dir, workspace_root};

const TIMEOUT: Duration = Duration::from_secs(15 * 60);
const POLL: Duration = Duration::from_millis(250);
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

pub fn handle_interrupts() -> Result<()> {
    ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed))?;
    Ok(())
}

pub fn check_interrupt() -> Result<()> {
    if INTERRUPTED.load(Ordering::Relaxed) {
        return Err("worlddiff interrupted".into());
    }
    Ok(())
}

pub fn build_server(root: &Path, out: &Path) -> Result<PathBuf> {
    let target = root.join("target");
    let mut build = Command::new("nice");
    build
        .args(["-n", "15", "cargo", "build", "--release", "--locked"])
        .args(["-p", "glowberry-server", "--target-dir"])
        .arg(&target)
        .env_remove("RUSTUP_TOOLCHAIN")
        .env("CARGO_BUILD_JOBS", "2")
        .current_dir(root);
    ChildRun::start(build, out.join("build.log"))?.finish()?;
    Ok(target.join("release/glowberry"))
}

pub fn glowberry(
    dir: &Path,
    server: &Path,
    seed: i64,
    square: Square,
    structures: bool,
    reverse: bool,
    order: Option<&Path>,
) -> Result<()> {
    fs::create_dir(dir)?;
    let mut command = Command::new("nice");
    command
        .args(["-n", "15"])
        .arg(server)
        .arg("pregen")
        .args(square.bounds().map(|coord| coord.to_string()))
        .current_dir(dir)
        // One set of content images for every run, rather than a bake each.
        .env(
            "GLOWBERRY_CACHE",
            workspace_root().join("target/glowberry-content"),
        )
        .env("GLOWBERRY_DATA_DIR", generated_data_dir()?)
        .env("GLOWBERRY_EULA", "true")
        .env("GLOWBERRY_WORLD", "world")
        .env("GLOWBERRY_LEVEL_TYPE", "normal")
        .env("GLOWBERRY_SEED", seed.to_string())
        .env("GLOWBERRY_GENERATE_STRUCTURES", structures.to_string())
        .env("GLOWBERRY_ONLINE_MODE", "false")
        .env("GLOWBERRY_WORLDGEN_THREADS", "2");
    if square.dimension == Dimension::End {
        command.env("GLOWBERRY_EXPERIMENTAL_END", "true");
    }
    if square.dimension != Dimension::Overworld {
        let id = format!("minecraft:{}", square.dimension.name());
        command.args(["--dimension", &id]);
    }
    if let Some(order) = order {
        command.args(["--decoration-order"]).arg(order);
    } else if reverse {
        command.arg("--reverse");
    }
    ChildRun::start(command, dir.join("server.log"))?.finish()?;
    verify_seed(dir, seed)
}

pub fn vanilla_ordered(dir: &Path, seed: i64, square: Square, structures: bool) -> Result<PathBuf> {
    fs::create_dir(dir)?;
    fs::write(dir.join("eula.txt"), "eula=true\n")?;
    fs::write(
        dir.join("server.properties"),
        format!(
            "level-seed={seed}\ngenerate-structures={structures}\n\
             view-distance=2\nsimulation-distance=2\nsync-chunk-writes=false\n"
        ),
    )?;
    let tools = workspace_root().join("tools");
    let mut command = Command::new(tools.join("run-java.sh"));
    command
        .arg(tools.join("worlddiff-probe/WorldDiffProbe.java"))
        .arg(dir)
        .args(square.bounds().map(|coord| coord.to_string()))
        .arg(square.dimension.name())
        .env_remove("JDK_JAVA_OPTIONS")
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS");
    ChildRun::start(command, dir.join("server.log"))?.finish()?;
    verify_seed(dir, seed)?;
    Ok(dir.join("decoration-order.txt"))
}

pub fn vanilla(
    dir: &Path,
    jar: &Path,
    seed: i64,
    square: Square,
    structures: bool,
    reverse: bool,
) -> Result<()> {
    let port = (25771..=25779)
        .find(|&port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok())
        .ok_or("no free loopback port in 25771 to 25779")?;

    // A structure's hostile mobs only appear off peaceful, so a structure
    // run takes the difficulty a new Glowberry world has.
    let difficulty = if structures { "easy" } else { "peaceful" };
    fs::create_dir(dir)?;
    fs::write(dir.join("eula.txt"), "eula=true\n")?;
    fs::write(
        dir.join("server.properties"),
        format!(
            "server-ip=127.0.0.1\nserver-port={port}\nonline-mode=false\n\
             level-type=minecraft:normal\nlevel-seed={seed}\nview-distance=2\n\
             simulation-distance=2\ngenerate-structures={structures}\ndifficulty={difficulty}\n\
             pause-when-empty-seconds=-1\nmax-tick-time=-1\nsync-chunk-writes=false\n"
        ),
    )?;
    let mut command = Command::new("nice");
    command
        .args([
            "-n",
            "15",
            "java",
            "-Xmx2G",
            "-XX:ActiveProcessorCount=4",
            "-jar",
        ])
        .arg(jar)
        .arg("nogui")
        .env_remove("JDK_JAVA_OPTIONS")
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .current_dir(dir)
        .stdin(Stdio::piped());
    let mut run = ChildRun::start(command, dir.join("server.log"))?;
    run.wait_for(0, "For help, type")?;

    // Keep ordinary world ticks from changing terrain while the sample generates.
    run.send("tick freeze")?;
    let [min_x, min_z, max_x, max_z] = square.bounds();
    // A forceload command can mark at most 256 chunks.
    let tile = ((2 * square.radius as usize + 1).div_ceil(2)).min(8);
    let mut tiles: Vec<_> = (min_z..=max_z)
        .step_by(tile)
        .flat_map(|z| (min_x..=max_x).step_by(tile).map(move |x| (x, z)))
        .collect();
    if reverse {
        tiles.reverse();
    }
    for (x, z) in tiles {
        let end_x = (x + tile as i32 - 1).min(max_x);
        let end_z = (z + tile as i32 - 1).min(max_z);
        run.command(
            &format!(
                "execute in minecraft:{} run forceload add {} {} {} {}",
                square.dimension.name(),
                x * 16,
                z * 16,
                end_x * 16,
                end_z * 16
            ),
            " to be force loaded",
        )?;
    }

    // The command acknowledgement only confirms the ticket. Check the actual
    // saved statuses after flushing before we stop the server.
    let mut pending: Vec<_> = square.positions().collect();
    while !pending.is_empty() {
        run.command("save-all flush", "Saved the game")?;
        let mut regions = regions(dir, square.dimension);
        let mut remaining = Vec::new();
        for (x, z) in pending {
            check_interrupt()?;
            if !read_chunk(&mut regions, x, z)?.is_some_and(|chunk| is_full(&chunk)) {
                remaining.push((x, z));
            }
        }
        pending = remaining;
        if !pending.is_empty() {
            thread::sleep(Duration::from_secs(2));
        }
    }

    run.send("stop")?;
    run.finish()?;
    verify_seed(dir, seed)
}

fn verify_seed(dir: &Path, seed: i64) -> Result<()> {
    let saved = WorldGenSettings::read(&dir.join("world"))?.and_then(|settings| settings.seed());
    if saved != Some(seed) {
        return Err(format!("{} saved seed {saved:?}, expected {seed}", dir.display()).into());
    }
    Ok(())
}

pub fn regions(run: &Path, dimension: Dimension) -> RegionStorage {
    RegionStorage::new(
        dimension.folder(run).join("region"),
        Compression::default(),
        16,
    )
}

pub fn read_chunk(regions: &mut RegionStorage, x: i32, z: i32) -> Result<Option<ChunkData>> {
    let Some(bytes) = regions.read(x, z)? else {
        return Ok(None);
    };
    let chunk = ChunkData::from_bytes(&bytes).map_err(|e| format!("chunk {x},{z}: {e}"))?;
    if (chunk.x, chunk.z) != (x, z) {
        return Err(format!("chunk {x},{z} contains chunk {},{}", chunk.x, chunk.z).into());
    }
    Ok(Some(chunk))
}

pub fn is_full(chunk: &ChunkData) -> bool {
    matches!(&*chunk.status, "minecraft:full" | "full")
}

struct ChildRun {
    child: Child,
    log: PathBuf,
    deadline: Instant,
}

impl ChildRun {
    fn start(mut command: Command, log: PathBuf) -> Result<Self> {
        let file = File::create(&log)?;
        let child = command.stdout(file.try_clone()?).stderr(file).spawn()?;
        Ok(Self {
            child,
            log,
            deadline: Instant::now() + TIMEOUT,
        })
    }

    fn poll(&mut self) -> Result<Option<std::process::ExitStatus>> {
        check_interrupt()?;
        if Instant::now() >= self.deadline {
            return Err(format!("timed out; see {}", self.log.display()).into());
        }
        Ok(self.child.try_wait()?)
    }

    fn finish(mut self) -> Result<()> {
        loop {
            if let Some(status) = self.poll()? {
                if status.success() {
                    return Ok(());
                }
                return Err(
                    format!("process exited with {status}; see {}", self.log.display()).into(),
                );
            }
            thread::sleep(POLL);
        }
    }

    fn send(&mut self, command: &str) -> Result<()> {
        writeln!(
            self.child.stdin.as_mut().expect("piped console"),
            "{command}"
        )?;
        Ok(())
    }

    fn command(&mut self, command: &str, response: &str) -> Result<()> {
        let offset = self.log.metadata()?.len() as usize;
        self.send(command)?;
        self.wait_for(offset, response)
    }

    fn wait_for(&mut self, offset: usize, response: &str) -> Result<()> {
        loop {
            if let Some(status) = self.poll()? {
                return Err(
                    format!("process exited with {status}; see {}", self.log.display()).into(),
                );
            }
            let log = fs::read(&self.log)?;
            if String::from_utf8_lossy(&log[offset.min(log.len())..]).contains(response) {
                return Ok(());
            }
            thread::sleep(POLL);
        }
    }
}

impl Drop for ChildRun {
    fn drop(&mut self) {
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
