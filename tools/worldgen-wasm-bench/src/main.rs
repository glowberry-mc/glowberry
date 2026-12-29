//! Repeatable WASI benchmark for Glowberry's Overworld generation pipeline.
//!
//! Runs terrain, carvers, structure starts, decoration (structures + features)
//! and lighting for a centre-out square of chunks (default seed 42, radius 7 =
//! 225 chunks, first 25 = 5x5). The flat arrays omit server promotion, shape
//! updates, entity population, scheduled ticks and structure entities. The
//! digest covers only block states and light, not a full embedded server join.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    env,
    path::Path,
    time::Instant,
};

use glowberry_data::{BlockId, BlockState, FluidId};
use glowberry_features::{
    block_entity::{default_data, with_metadata},
    carving::{Carvable, Carvers},
    decoration::{FeatureWorld, Features, Heightmap},
    random::FeatureRandom,
    value::{Bounds as Heights, OVERWORLD},
};
use glowberry_light::{Channel, ChunkLight, Height, LightWorld, LitChunk, Relighter};
use glowberry_nbt::Compound;
use glowberry_structures::{Bounds, LevelRandoms, Start, Structures, Terrain as StructureTerrain};
use glowberry_terrain::{Carving, Estimate, Generator, Scratch};
use sha2::{Digest, Sha256};

const MIN_Y: i32 = -64;
const HEIGHT: i32 = 384;
const SECTIONS: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ChunkPos {
    x: i32,
    z: i32,
}

fn from_centre(radius: i32) -> Vec<ChunkPos> {
    let side = (2 * radius + 1) as usize;
    let mut out = Vec::with_capacity(side * side);
    for r in 0..=radius {
        for z in -r..=r {
            for x in -r..=r {
                if x.abs().max(z.abs()) == r {
                    out.push(ChunkPos { x, z });
                }
            }
        }
    }
    out
}

fn around(pos: ChunkPos, radius: i32) -> impl Iterator<Item = ChunkPos> {
    (-radius..=radius).flat_map(move |dz| {
        (-radius..=radius).map(move |dx| ChunkPos {
            x: pos.x + dx,
            z: pos.z + dz,
        })
    })
}

struct Chunk {
    blocks: Box<[[u16; 4096]; SECTIONS]>,
    biomes: Box<[glowberry_terrain::BlockBiomes; SECTIONS]>,
    non_air: [u16; SECTIONS],
    heightmaps: [[u16; 256]; 4],
    wg_heightmaps: [[u16; 256]; 2],
    light: ChunkLight,
    starts: HashMap<String, Compound>,
    block_entities: BTreeMap<(usize, i32, usize), Compound>,
}

impl Chunk {
    fn from_terrain(generated: &glowberry_terrain::Chunk) -> Self {
        let mut blocks = Box::new([[0u16; 4096]; SECTIONS]);
        let mut non_air = [0u16; SECTIONS];
        let mut biomes_vec = Vec::with_capacity(SECTIONS);
        for (s, sec) in generated.sections.iter().enumerate() {
            blocks[s] = sec.blocks;
            let mut count = 0u16;
            for &id in &sec.blocks {
                if !BlockState(id).data().is_air() {
                    count += 1;
                }
            }
            non_air[s] = count;
            biomes_vec.push(sec.block_biomes.clone());
        }
        let biomes: Box<[glowberry_terrain::BlockBiomes; SECTIONS]> =
            biomes_vec.into_boxed_slice().try_into().ok().unwrap();
        let mut chunk = Self {
            blocks,
            biomes,
            non_air,
            heightmaps: [[0; 256]; 4],
            wg_heightmaps: [[0; 256]; 2],
            light: ChunkLight::new(Height::OVERWORLD),
            starts: HashMap::new(),
            block_entities: BTreeMap::new(),
        };
        chunk.prime_heightmaps();
        chunk.wg_heightmaps = [chunk.heightmaps[0], chunk.heightmaps[1]];
        chunk
    }

    fn prime_heightmaps(&mut self) {
        for z in 0..16 {
            for x in 0..16 {
                let col = z * 16 + x;
                let mut found = [false; 4];
                let mut remaining = 4;
                for s in (0..SECTIONS).rev() {
                    if self.non_air[s] == 0 {
                        continue;
                    }
                    let base_y = MIN_Y + s as i32 * 16;
                    for ly in (0..16).rev() {
                        let state = BlockState(self.blocks[s][(ly * 16 + z) * 16 + x]);
                        let data = state.data();
                        let h = (base_y + ly as i32 + 1 - MIN_Y) as u16;
                        let flags = [
                            data.is_world_surface(),
                            data.is_ocean_floor(),
                            data.is_motion_blocking(),
                            data.is_motion_blocking_no_leaves(),
                        ];
                        for k in 0..4 {
                            if !found[k] && flags[k] {
                                self.heightmaps[k][col] = h;
                                found[k] = true;
                                remaining -= 1;
                            }
                        }
                        if remaining == 0 {
                            break;
                        }
                    }
                    if remaining == 0 {
                        break;
                    }
                }
            }
        }
    }

    #[inline]
    fn block(&self, x: usize, y: i32, z: usize) -> BlockState {
        let ly = (y - MIN_Y) as usize;
        BlockState(self.blocks[ly >> 4][((ly & 15) * 16 + z) * 16 + x])
    }

    fn set_block(&mut self, x: usize, y: i32, z: usize, state: BlockState) -> BlockState {
        let ly = (y - MIN_Y) as usize;
        let s = ly >> 4;
        let idx = ((ly & 15) * 16 + z) * 16 + x;
        let old = BlockState(self.blocks[s][idx]);
        if old == state {
            return old;
        }
        self.blocks[s][idx] = state.0;
        if !old.data().is_air() {
            self.non_air[s] -= 1;
        }
        if !state.data().is_air() {
            self.non_air[s] += 1;
        }
        let col = z * 16 + x;
        let h = (y + 1 - MIN_Y) as u16;
        let data = state.data();
        let flags = [
            data.is_world_surface(),
            data.is_ocean_floor(),
            data.is_motion_blocking(),
            data.is_motion_blocking_no_leaves(),
        ];
        for k in 0..4 {
            if flags[k] {
                if h > self.heightmaps[k][col] {
                    self.heightmaps[k][col] = h;
                }
            } else if h == self.heightmaps[k][col] {
                let mut next = 0u16;
                for by in (MIN_Y..y).rev() {
                    let bd = self.block(x, by, z).data();
                    let matches = match k {
                        0 => bd.is_world_surface(),
                        1 => bd.is_ocean_floor(),
                        2 => bd.is_motion_blocking(),
                        _ => bd.is_motion_blocking_no_leaves(),
                    };
                    if matches {
                        next = (by + 1 - MIN_Y) as u16;
                        break;
                    }
                }
                self.heightmaps[k][col] = next;
            }
        }
        old
    }

    #[inline]
    fn biome(&self, x: usize, y: i32, z: usize) -> u16 {
        let ly = (y - MIN_Y).clamp(0, HEIGHT - 1) as usize;
        match &self.biomes[ly >> 4] {
            glowberry_terrain::BlockBiomes::Uniform(b) => *b,
            glowberry_terrain::BlockBiomes::Mixed(arr) => arr[((ly & 15) * 16 + z) * 16 + x],
        }
    }
}

impl LitChunk for Chunk {
    fn block(&self, x: usize, y: i32, z: usize) -> BlockState {
        Chunk::block(self, x, y, z)
    }

    fn is_section_empty(&self, section: usize) -> bool {
        self.non_air[section] == 0
    }

    fn may_emit_light(&self, section: usize) -> bool {
        self.non_air[section] != 0
    }

    fn light(&self) -> &ChunkLight {
        &self.light
    }

    fn light_mut(&mut self) -> &mut ChunkLight {
        &mut self.light
    }
}

struct LoadedChunks<'a>(&'a mut HashMap<ChunkPos, Box<Chunk>>);

impl LightWorld for LoadedChunks<'_> {
    type Chunk = Chunk;

    fn chunk(&self, x: i32, z: i32) -> Option<&Self::Chunk> {
        self.0.get(&ChunkPos { x, z }).map(Box::as_ref)
    }

    fn chunk_mut(&mut self, x: i32, z: i32) -> Option<&mut Self::Chunk> {
        self.0.get_mut(&ChunkPos { x, z }).map(Box::as_mut)
    }
}

struct Estimated<'a>(&'a Generator);

impl StructureTerrain for Estimated<'_> {
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        self.0
            .base_height(x, z, heightmap == Heightmap::WorldSurfaceWg)
    }

    fn biome(&self, [x, y, z]: [i32; 3]) -> u16 {
        self.0.biome_at_quart(x, y, z)
    }

    fn biome_with_previous(&self, cell: [i32; 3], last: &mut Option<u16>) -> u16 {
        self.0.biome_at_quart_with_previous(cell, last)
    }

    fn sea_level(&self) -> i32 {
        self.0.sea_level()
    }

    fn column(&self, x: i32, z: i32) -> Box<[Estimate]> {
        self.0.base_column(x, z)
    }

    fn is_cold(&self, biome: u16, block: [i32; 3]) -> bool {
        self.0.is_cold(biome, block)
    }
}

struct CarvedTerrain<'a, 'b> {
    chunk: &'a mut glowberry_terrain::Chunk,
    carving: &'a mut Carving<'b>,
}

impl Carvable for CarvedTerrain<'_, '_> {
    fn block(&self, x: i32, y: i32, z: i32) -> u16 {
        self.carving.block(self.chunk, x, y, z)
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u16) {
        self.carving.set_block(self.chunk, x, y, z, state);
    }

    fn opened(&mut self, x: i32, y: i32, z: i32) -> Option<u16> {
        let (state, update) = self.carving.opened(x, y, z);
        if update {
            self.chunk.mark_fluid_update(x, y, z);
        }
        state
    }

    fn floor_material(
        &mut self,
        position: [i32; 3],
        water: Option<i32>,
        stone_below: i32,
    ) -> Option<u16> {
        self.carving.floor_material(position, water, stone_below)
    }
}

struct Region<'a> {
    centre: ChunkPos,
    chunks: &'a mut [Option<Box<Chunk>>; 9],
    spawners: &'a RefCell<HashSet<[i32; 3]>>,
    generator: &'a Generator,
    seed: i64,
    random: glowberry_terrain::random::Xoroshiro,
}

impl Region<'_> {
    fn locate(&self, x: i32, z: i32) -> Option<(usize, usize, usize)> {
        let dx = (x >> 4) - self.centre.x;
        let dz = (z >> 4) - self.centre.z;
        ((-1..=1).contains(&dx) && (-1..=1).contains(&dz)).then(|| {
            (
                ((dz + 1) * 3 + dx + 1) as usize,
                (x & 15) as usize,
                (z & 15) as usize,
            )
        })
    }

    fn slot((x, z): (i32, i32), centre: ChunkPos) -> Option<usize> {
        let (dx, dz) = (x - centre.x, z - centre.z);
        ((-1..=1).contains(&dx) && (-1..=1).contains(&dz)).then(|| ((dz + 1) * 3 + dx + 1) as usize)
    }

    fn place(&mut self, start: &Start, random: &mut FeatureRandom, clip: &Bounds) {
        let slot = Self::slot(start.chunk, self.centre).filter(|&s| self.chunks[s].is_some());
        let saved = slot
            .and_then(|s| self.chunks[s].as_deref())
            .and_then(|c| c.starts.get(start.id()))
            .and_then(|tag| Start::from_nbt(start.id(), tag));
        let before = saved.unwrap_or_else(|| start.clone());
        let mut placed = before.clone();
        placed.place(self, random, clip);
        if placed != before
            && let Some(s) = slot
            && let Some(c) = &mut self.chunks[s]
        {
            c.starts.insert(placed.id().to_owned(), placed.nbt());
        }
    }

    fn find_spawner(&self, spots: impl Iterator<Item = [i32; 3]>, claim: Option<[i32; 3]>) -> bool {
        let mut set = self.spawners.borrow_mut();
        for at in spots {
            if set.contains(&at) {
                return true;
            }
        }
        if let Some(at) = claim {
            set.insert(at);
        }
        false
    }
}

impl glowberry_structures::World for Region<'_> {
    fn random(&mut self) -> &mut glowberry_terrain::random::Xoroshiro {
        &mut self.random
    }

    fn peaceful(&self) -> bool {
        false
    }

    fn has_cave_spider_spawner(&self, spots: impl Iterator<Item = [i32; 3]>) -> bool {
        self.find_spawner(spots, None)
    }

    fn claim_cave_spider_spawner(
        &self,
        at: [i32; 3],
        spots: impl Iterator<Item = [i32; 3]>,
    ) -> bool {
        !self.find_spawner(spots, Some(at))
    }

    fn add_entity(&mut self, _: Compound) {}
}

impl FeatureWorld for Region<'_> {
    fn with_level_random<T>(
        &mut self,
        draw: impl FnOnce(&mut dyn glowberry_terrain::random::Rng) -> T,
    ) -> T {
        draw(&mut self.random)
    }

    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        if !OVERWORLD.contains(y) {
            return BlockState::AIR;
        }
        self.locate(x, z)
            .and_then(|(slot, lx, lz)| Some(self.chunks[slot].as_ref()?.block(lx, y, lz)))
            .unwrap_or(BlockState::AIR)
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        if !OVERWORLD.contains(y) {
            return;
        }
        if let Some((slot, lx, lz)) = self.locate(x, z)
            && let Some(chunk) = &mut self.chunks[slot]
        {
            let old = chunk.set_block(lx, y, lz, state);
            if old.block() != state.block() {
                if let Some((id, data)) = default_data(state) {
                    let nbt = with_metadata([x, y, z], id, data).with("keepPacked", 0i8);
                    chunk.block_entities.insert((lx, y, lz), nbt);
                } else {
                    chunk.block_entities.remove(&(lx, y, lz));
                }
            }
        }
    }

    fn set_block_entity(&mut self, [x, y, z]: [i32; 3], id: &str, data: Compound) {
        if let Some((slot, lx, lz)) = self.locate(x, z)
            && let Some(chunk) = &mut self.chunks[slot]
        {
            let nbt = with_metadata([x, y, z], id, data).with("keepPacked", 0i8);
            if nbt.str("id") == Some("minecraft:mob_spawner")
                && nbt
                    .compound("SpawnData")
                    .and_then(|d| d.compound("entity"))
                    .and_then(|e| e.str("id"))
                    == Some("minecraft:cave_spider")
            {
                self.spawners.borrow_mut().insert([x, y, z]);
            }
            chunk.block_entities.insert((lx, y, lz), nbt);
        }
    }

    fn schedule_block_tick(&mut self, _: i32, _: i32, _: i32, _: BlockId) {}
    fn schedule_fluid_tick(&mut self, _: i32, _: i32, _: i32, _: FluidId) {}
    fn mark_post_processing(&mut self, _: i32, _: i32, _: i32) {}

    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        let Some((slot, lx, lz)) = self.locate(x, z) else {
            return MIN_Y;
        };
        let Some(chunk) = &self.chunks[slot] else {
            return MIN_Y;
        };
        let col = lz * 16 + lx;
        let offset = match heightmap {
            Heightmap::WorldSurfaceWg => chunk.wg_heightmaps[0][col],
            Heightmap::OceanFloorWg => chunk.wg_heightmaps[1][col],
            Heightmap::WorldSurface => chunk.heightmaps[0][col],
            Heightmap::OceanFloor => chunk.heightmaps[1][col],
            Heightmap::MotionBlocking => chunk.heightmaps[2][col],
            Heightmap::MotionBlockingNoLeaves => chunk.heightmaps[3][col],
        };
        MIN_Y + i32::from(offset)
    }

    fn light_level(&self, _: [i32; 3]) -> u8 {
        15
    }

    fn biome(&self, x: i32, y: i32, z: i32) -> u16 {
        self.locate(x, z)
            .and_then(|(slot, lx, lz)| Some(self.chunks[slot].as_ref()?.biome(lx, y, lz)))
            .unwrap_or(0)
    }

    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool {
        self.generator.is_cold(biome, pos)
    }

    fn sea_level(&self) -> i32 {
        self.generator.sea_level()
    }

    fn seed(&self) -> i64 {
        self.seed
    }

    fn bounds(&self) -> Heights {
        OVERWORLD
    }

    fn generation(&self) -> Heights {
        OVERWORLD
    }

    fn biomes_near(&self, _: (i32, i32)) -> Vec<u16> {
        let mut biomes = Vec::new();
        for chunk in self.chunks.iter().flatten() {
            for b in chunk.biomes.iter() {
                match b {
                    glowberry_terrain::BlockBiomes::Uniform(id) => biomes.push(*id),
                    glowberry_terrain::BlockBiomes::Mixed(arr) => {
                        for &id in arr.iter() {
                            if !biomes.contains(&id) {
                                biomes.push(id);
                            }
                        }
                    }
                }
            }
        }
        biomes
    }
}

fn wasm_memory_bytes() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        core::arch::wasm32::memory_size(0) * 65536
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        0
    }
}

struct WasiDirSource(std::path::PathBuf);

impl glowberry_bake::Source for WasiDirSource {
    fn id(&self) -> [u8; 20] {
        // WASI cannot canonicalise the host path. Identify the mounted
        // directory and let check() replay every input against its contents.
        Sha256::digest(self.0.as_os_str().as_encoded_bytes())[..20]
            .try_into()
            .unwrap()
    }

    fn describe(&self) -> String {
        self.0.display().to_string()
    }

    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        std::fs::read(self.0.join(path))
    }

    fn list(&self, dir: &str) -> std::io::Result<Vec<String>> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> std::io::Result<()> {
            for entry in std::fs::read_dir(dir)? {
                let entry = entry?;
                let name = entry.file_name();
                let name = name
                    .to_str()
                    .ok_or_else(|| std::io::Error::other("non-UTF-8 file name"))?;
                if entry.file_type()?.is_dir() {
                    walk(&entry.path(), &format!("{prefix}{name}/"), out)?;
                } else {
                    out.push(format!("{prefix}{name}"));
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        walk(&self.0.join(dir), "", &mut out)?;
        out.sort_unstable();
        Ok(out)
    }

    fn namespaces(&self) -> std::io::Result<Vec<String>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(self.0.join("data"))? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| std::io::Error::other("non-UTF-8 namespace"))?;
                out.push(name);
            }
        }
        out.sort_unstable();
        Ok(out)
    }
}

fn main() {
    let mut seed: i64 = 42;
    let mut radius: i32 = 7;
    let mut cache_dir = String::from("/cache");
    let mut data_dir = String::from("/data");
    let mut bake_only = false;
    let mut compute_hash = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--seed" => seed = args.next().unwrap().parse().unwrap(),
            "--radius" => radius = args.next().unwrap().parse().unwrap(),
            "--cache" => cache_dir = args.next().unwrap(),
            "--data" => data_dir = args.next().unwrap(),
            "--bake" => bake_only = true,
            "--hash" => compute_hash = true,
            other => panic!("unknown arg: {other}"),
        }
    }
    let specs = [
        glowberry_data::IMAGE,
        glowberry_terrain::IMAGE,
        glowberry_features::IMAGE,
        glowberry_structures::IMAGE,
    ];
    let images = Path::new(&cache_dir)
        .join(glowberry_data::VERSION_NAME)
        .join(glowberry_bake::build_key(&specs));
    glowberry_bake::check(&images, &specs, &WasiDirSource(data_dir.into()))
        .expect("checking wasm content against generated data");
    if bake_only {
        return;
    }

    let init_started = Instant::now();
    let generator = Generator::new(seed);
    let carvers = Carvers::overworld();
    let features = Features::overworld(seed);
    let structures = Structures::overworld(seed);
    let level_randoms = LevelRandoms::new(seed);
    let mut relighter = Relighter::new(Height::OVERWORLD);
    let init_ms = init_started.elapsed().as_secs_f64() * 1e3;

    let order = from_centre(radius);
    let first_radius = radius.min(2);
    let first_count = ((2 * first_radius + 1) * (2 * first_radius + 1)) as usize;

    let mut loaded: HashMap<ChunkPos, Box<Chunk>> = HashMap::new();
    let mut partials: HashMap<ChunkPos, Box<Chunk>> = HashMap::new();
    let mut decorated: HashSet<ChunkPos> = HashSet::new();
    let spawners: RefCell<HashSet<[i32; 3]>> = RefCell::new(HashSet::new());
    let mut scratch = Scratch::default();

    let mut terrain_ns = 0u64;
    let mut begin_ns = 0u64;
    let mut decorate_ns = 0u64;
    let mut light_ns = 0u64;

    let started = Instant::now();
    let mut first_ms = 0.0;

    for (index, &at) in order.iter().enumerate() {
        for centre in around(at, 1) {
            if loaded.contains_key(&centre) || !decorated.insert(centre) {
                continue;
            }
            let mut neighbours = around(centre, 1);
            let mut region = std::array::from_fn(|_| {
                let pos = neighbours.next().unwrap();
                if loaded.contains_key(&pos) {
                    return None;
                }
                Some(partials.remove(&pos).unwrap_or_else(|| {
                    let t0 = Instant::now();
                    let est = Estimated(&generator);
                    let density = structures.density(&est, (pos.x, pos.z));
                    let generated = generator.generate_carved_with_density(
                        &mut scratch,
                        pos.x,
                        pos.z,
                        density.as_ref(),
                        |chunk, carving| {
                            let mut terrain = CarvedTerrain { chunk, carving };
                            carvers.carve(seed, (pos.x, pos.z), OVERWORLD, &mut terrain);
                        },
                    );
                    let mut chunk = Chunk::from_terrain(&generated);
                    scratch.recycle(generated);
                    terrain_ns += t0.elapsed().as_nanos() as u64;

                    let t1 = Instant::now();
                    for start in structures.starts_in(&est, (pos.x, pos.z)) {
                        chunk.starts.insert(start.id().to_owned(), start.nbt());
                    }
                    begin_ns += t1.elapsed().as_nanos() as u64;
                    Box::new(chunk)
                }))
            });

            let t2 = Instant::now();
            let est = Estimated(&generator);
            let touching = structures.touching(&est, (centre.x, centre.z));
            let clip = Bounds::of_chunk((centre.x, centre.z));
            let mut level = Region {
                centre,
                chunks: &mut region,
                spawners: &spawners,
                generator: &generator,
                seed,
                random: level_randoms.of_chunk((centre.x, centre.z)),
            };
            features.decorate_with((centre.x, centre.z), &mut level, |step, level, dec| {
                for start in touching.iter().filter(|s| s.step() == step) {
                    let mut random = FeatureRandom::default();
                    random.feature_seed(dec, start.order(), step);
                    level.place(start, &mut random, &clip);
                }
            });
            decorate_ns += t2.elapsed().as_nanos() as u64;

            for (pos, chunk) in around(centre, 1).zip(region) {
                if let Some(chunk) = chunk {
                    partials.insert(pos, chunk);
                }
            }
        }
        decorated.remove(&at);
        let chunk = partials.remove(&at).expect("requested chunk generated");
        loaded.insert(at, chunk);

        let t3 = Instant::now();
        relighter.chunk_loaded(at.x, at.z);
        relighter.drain(&mut LoadedChunks(&mut loaded));
        light_ns += t3.elapsed().as_nanos() as u64;

        if index + 1 == first_count {
            first_ms = started.elapsed().as_secs_f64() * 1e3;
        }
    }
    let all_ms = started.elapsed().as_secs_f64() * 1e3;
    let mem_bytes = wasm_memory_bytes();

    let hash_hex = if compute_hash {
        let mut h = Sha256::new();
        for cz in -radius..=radius {
            for cx in -radius..=radius {
                let chunk = &loaded[&ChunkPos { x: cx, z: cz }];
                for y in MIN_Y..MIN_Y + HEIGHT {
                    for z in 0..16 {
                        for x in 0..16 {
                            h.update(chunk.block(x, y, z).0.to_le_bytes());
                            let sky = chunk.light.level(Channel::Sky, x, y, z);
                            let blk = chunk.light.level(Channel::Block, x, y, z);
                            h.update([(sky << 4) | (blk & 0x0F)]);
                        }
                    }
                }
            }
        }
        let digest = h.finalize();
        let mut s = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    } else {
        String::new()
    };

    println!(
        "{{\"mode\":\"wasm\",\"level_type\":\"minecraft:normal\",\"structures\":true,\"hash_scope\":\"blocks_and_light\",\"seed\":{seed},\"radius\":{radius},\"chunks\":{},\"first_chunks\":{first_count},\"init_ms\":{init_ms:.3},\"first_ms\":{first_ms:.3},\"all_ms\":{all_ms:.3},\"wasm_memory_bytes\":{mem_bytes},\"stages\":{{\"terrain_ms\":{:.3},\"begin_structures_ms\":{:.3},\"decorate_ms\":{:.3},\"light_ms\":{:.3}}},\"hash\":\"{hash_hex}\"}}",
        order.len(),
        terrain_ns as f64 / 1e6,
        begin_ns as f64 / 1e6,
        decorate_ns as f64 / 1e6,
        light_ns as f64 / 1e6,
    );
}
