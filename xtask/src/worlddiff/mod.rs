//! Compare saved chunks of a world from vanilla and Glowberry.

mod compare;
mod generate;
mod map;
mod report;
mod structures;
mod sweep;

use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Instant,
};

use crate::{MC_VERSION, Result, workspace_root};

const MIN_Y: i32 = -64;
const MAX_Y: i32 = 319;
const MARGIN: i32 = 2;
const USAGE: &str = "usage: cargo xtask worlddiff [--seed 42,123 | --sweep N --sweep-seed U64] [--radius 8] \
                     [--center 0,0] [--slice -20,0,40] [--exact-order] [--twice] [--structures] \
                     [--dimension overworld|the_nether|the_end] \
                     [--level-type amplified] [--generator-settings JSON] \
                     [--out /tmp/new-directory]";

/// The dimension whose chunks are compared.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Dimension {
    #[default]
    Overworld,
    Nether,
    End,
}

impl Dimension {
    /// The id without its namespace, which is also its folder's name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Overworld => "overworld",
            Self::Nether => "the_nether",
            Self::End => "the_end",
        }
    }

    /// The saved world's folder for this dimension, under a run's directory.
    pub fn folder(self, run: &Path) -> PathBuf {
        run.join("world/dimensions/minecraft").join(self.name())
    }

    /// The block heights the dimension has.
    pub fn heights(self) -> std::ops::RangeInclusive<i32> {
        match self {
            Self::Overworld => MIN_Y..=MAX_Y,
            Self::Nether | Self::End => 0..=255,
        }
    }
}

#[derive(Clone, Copy)]
struct Square {
    x: i32,
    z: i32,
    radius: i32,
    dimension: Dimension,
}

impl Square {
    fn bounds(self) -> [i32; 4] {
        [
            self.x - self.radius,
            self.z - self.radius,
            self.x + self.radius,
            self.z + self.radius,
        ]
    }

    fn positions(self) -> impl Iterator<Item = (i32, i32)> {
        let [min_x, min_z, max_x, max_z] = self.bounds();
        (min_z..=max_z).flat_map(move |z| (min_x..=max_x).map(move |x| (x, z)))
    }

    fn with_margin(self) -> Self {
        Self {
            radius: self.radius + MARGIN,
            ..self
        }
    }
}

struct Options {
    seeds: Vec<i64>,
    square: Square,
    slices: Vec<i32>,
    exact_order: bool,
    twice: bool,
    /// Generate both worlds with structures and compare their records.
    structures: bool,
    /// Both as `server.properties` takes them.
    level_type: String,
    generator_settings: String,
    out: PathBuf,
    sweep: Option<sweep::Samples>,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let mut options = Self {
            seeds: Vec::new(),
            square: Square {
                x: 0,
                z: 0,
                radius: 8,
                dimension: Dimension::Overworld,
            },
            slices: Vec::new(),
            exact_order: false,
            twice: false,
            structures: false,
            level_type: "normal".to_owned(),
            generator_settings: "{}".to_owned(),
            out: temp_path("glowberry-worlddiff"),
            sweep: None,
        };
        let mut explicit_centre = false;
        let mut sweep_count = None;
        let mut sweep_seed = None;
        while let Some(arg) = args.next() {
            if arg == "--twice" {
                options.twice = true;
                continue;
            }
            if arg == "--exact-order" {
                options.exact_order = true;
                continue;
            }
            if arg == "--structures" {
                options.structures = true;
                continue;
            }
            let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
            match arg.as_str() {
                "--seed" => options.seeds = number_list(&value)?,
                "--radius" => options.square.radius = value.parse()?,
                "--center" => {
                    let (x, z) = value
                        .split_once(',')
                        .ok_or("--center needs x,z in chunks")?;
                    options.square.x = x.parse()?;
                    options.square.z = z.parse()?;
                    explicit_centre = true;
                }
                "--sweep" => sweep_count = Some(value.parse::<std::num::NonZeroUsize>()?),
                "--sweep-seed" => sweep_seed = Some(value.parse()?),
                "--slice" => options.slices = number_list(&value)?,
                "--dimension" => {
                    options.square.dimension =
                        [Dimension::Overworld, Dimension::Nether, Dimension::End]
                            .into_iter()
                            .find(|d| {
                                value.strip_prefix("minecraft:").unwrap_or(&value) == d.name()
                            })
                            .ok_or("--dimension must be overworld, the_nether or the_end")?;
                }
                "--level-type" => options.level_type = value,
                "--generator-settings" => options.generator_settings = value,
                "--out" => options.out = value.into(),
                _ => return Err(format!("unknown argument {arg}\n{USAGE}").into()),
            }
        }
        if let Some(count) = sweep_count {
            if !options.exact_order || !options.seeds.is_empty() || explicit_centre {
                return Err(
                    "--sweep needs --exact-order and chooses its own seeds and centres".into(),
                );
            }
            options.sweep = Some(sweep::Samples::new(count, sweep_seed));
        } else if sweep_seed.is_some() {
            return Err("--sweep-seed needs --sweep".into());
        } else if options.seeds.is_empty() {
            options.seeds.push(42);
        }
        if !(0..=32).contains(&options.square.radius) {
            return Err("--radius must be between 0 and 32 chunks".into());
        }
        if [options.square.x, options.square.z]
            .into_iter()
            .any(|c| !(-1_874_940..=1_874_939).contains(&c))
        {
            return Err("--center is too close to the world border".into());
        }
        let heights = options.square.dimension.heights();
        if options.slices.iter().any(|y| !heights.contains(y)) {
            return Err(format!(
                "--slice must be between {} and {}",
                heights.start(),
                heights.end()
            )
            .into());
        }
        let pixels = (2 * options.square.radius as usize + 1).pow(2) * 256;
        if pixels * (1 + options.slices.len()) * 9 > 256 * 1024 * 1024 {
            return Err(
                "the requested maps exceed 256 MiB; reduce the radius or slice count".into(),
            );
        }
        Ok(options)
    }
}

fn number_list<T: std::str::FromStr + Ord>(value: &str) -> Result<Vec<T>>
where
    T::Err: std::error::Error + 'static,
{
    let mut values = value
        .split(',')
        .map(str::parse)
        .collect::<std::result::Result<Vec<T>, _>>()?;
    values.sort_unstable();
    values.dedup();
    Ok(values)
}

fn temp_path(prefix: &str) -> PathBuf {
    Path::new("/tmp").join(format!("{prefix}-{}", uuid::Uuid::new_v4()))
}

pub fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let mut args = args.peekable();
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!("{USAGE}");
        return Ok(());
    }
    let options = Options::parse(args)?;
    let root = workspace_root();
    let jar = env::var_os("GLOWBERRY_SERVER_JAR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(format!("data/server-{MC_VERSION}.jar")));
    let jar = if options.exact_order {
        jar
    } else {
        jar.canonicalize().map_err(|error| {
            format!(
                "{}: {error}. Run cargo xtask datagen or set GLOWBERRY_SERVER_JAR",
                jar.display()
            )
        })?
    };
    generate::handle_interrupts()?;
    fs::create_dir(&options.out)?;
    let out = options.out.canonicalize()?;
    println!("Writing worlddiff output to {}", out.display());
    let server = if let Some(server) = env::var_os("GLOWBERRY_WORLDDIFF_SERVER") {
        PathBuf::from(server).canonicalize()?
    } else {
        generate::build_server(&root, &out)?
    };
    if let Some(samples) = &options.sweep {
        let mut summary = samples.summary(&out, options.square.radius)?;
        for (index, (seed, square)) in samples.at_radius(options.square.radius).enumerate() {
            let index = index + 1;
            println!(
                "Sample {index}/{}: seed {seed}, centre {},{}",
                samples.len(),
                square.x,
                square.z
            );
            let name = format!("sample-{index:03}-seed-{seed}");
            let results = run_sample(&options, seed, square, &out.join(&name), &jar, &server)?;
            sweep::record(&mut summary, &name, index, seed, square, &results)?;
        }
        println!("Sweep summary: {}", out.join("summary.md").display());
        return Ok(());
    }
    for &seed in &options.seeds {
        let seed_dir = out.join(format!("seed-{seed}"));
        run_sample(&options, seed, options.square, &seed_dir, &jar, &server)?;
    }
    Ok(())
}

fn run_sample(
    options: &Options,
    seed: i64,
    square: Square,
    out: &Path,
    jar: &Path,
    server: &Path,
) -> Result<compare::Report> {
    fs::create_dir(out)?;
    let work = temp_path("glowberry-worlddiff-worlds");
    fs::create_dir(&work)?;
    let report = run_seed(options, seed, square, out, &work, jar, server)
        .map_err(|e| format!("{e}; temporary worlds and logs are in {}", work.display()))?;
    fs::remove_dir_all(work)?;
    Ok(report)
}

fn run_seed(
    options: &Options,
    seed: i64,
    square: Square,
    out: &Path,
    work: &Path,
    jar: &Path,
    server: &Path,
) -> Result<compare::Report> {
    let started = Instant::now();
    let world = generate::World {
        seed,
        square: square.with_margin(),
        structures: options.structures,
        level_type: &options.level_type,
        generator_settings: &options.generator_settings,
    };
    let mut worlds = Vec::new();
    let mut generation_seconds = Vec::new();
    for trial in 0..=usize::from(options.twice) {
        let vanilla = work.join(format!("vanilla-{}", trial + 1));
        let glowberry = work.join(format!("glowberry-{}", trial + 1));
        println!("Seed {seed}, run {}: generating vanilla", trial + 1);
        let time = Instant::now();
        let order = if options.exact_order {
            let order = generate::vanilla_ordered(&vanilla, &world)?;
            if trial == 0 {
                fs::copy(&order, out.join("decoration-order.txt"))?;
            }
            Some(order)
        } else {
            generate::vanilla(&vanilla, jar, &world, trial > 0)?;
            None
        };
        let vanilla_seconds = time.elapsed().as_secs_f64();
        println!("Seed {seed}, run {}: generating Glowberry", trial + 1);
        let time = Instant::now();
        generate::glowberry(&glowberry, server, &world, trial > 0, order.as_deref())?;
        generation_seconds.push([vanilla_seconds, time.elapsed().as_secs_f64()]);
        worlds.push((vanilla, glowberry));
    }

    println!("Seed {seed}: comparing saved chunks");
    let (vanilla, glowberry) = &worlds[0];
    let primary = compare::worlds(vanilla, glowberry, square, Some((out, &options.slices)))?;
    let noise = if let Some((vanilla_again, glowberry_again)) = worlds.get(1) {
        Some([
            compare::worlds(vanilla, vanilla_again, square, None)?,
            compare::worlds(glowberry, glowberry_again, square, None)?,
        ])
    } else {
        None
    };
    let structures = options
        .structures
        .then(|| structures::worlds(vanilla, glowberry, square))
        .transpose()?;
    let elapsed = started.elapsed().as_secs_f64();
    report::write(
        out,
        seed,
        square,
        options,
        elapsed,
        generation_seconds,
        report::Results {
            primary: &primary,
            noise: noise.as_ref(),
            structures: structures.as_ref(),
        },
    )?;

    println!(
        "Seed {seed}: {:.4}% block-state match in {:.1}s ({})",
        primary.blocks.percent(),
        elapsed,
        out.join("summary.md").display()
    );
    if !primary.complete() || noise.iter().flatten().any(|report| !report.complete()) {
        return Err(format!(
            "seed {seed}: some requested chunks were missing or incomplete; see the report"
        )
        .into());
    }
    if options.exact_order
        && noise
            .iter()
            .flatten()
            .any(|report| report.blocks.mismatches != 0)
    {
        return Err(
            format!("seed {seed}: ordered generation was not repeatable; see the report").into(),
        );
    }
    Ok(primary)
}
