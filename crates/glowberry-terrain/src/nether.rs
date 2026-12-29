//! Vanilla 26.3 Nether terrain up to the surface: its five biomes, the
//! caverns its noise leaves, the lava sea and the material rules.
//!
//! Worked out clean room like the overworld, from the data pack and from
//! vanilla as a black box through `tools/worldgen-harness` in its `nether`
//! mode. The Nether is built from the same parts, read from its own noise
//! settings, with three differences the harness showed:
//!
//! - It keeps the legacy random source, so every noise and named random is
//!   seeded from Java's old generator ([`WorldRandom::Legacy`]).
//! - It has no aquifers: open space below the sea level is lava.
//! - Its climate has two dimensions and doesn't change with height, so a
//!   chunk's biomes are worked out from 16 columns.

use serde_json::Value;

use crate::{
    Estimate, StructureDensity, Worldgen,
    biome::{zoom, zoom_section, zoom_seed},
    climate::{self, BiomeSearch, ClimatePoint},
    column,
    density::{Builder, Graph, Lattices, Memo, Mode, NodeId},
    generator::{BlockBiomes, Chunk, RuleBlocks, Section, run_rules},
    material::{BiomeSet, Column, Rule, RuleBuilder, State, World},
    pillars::ColumnBlocks,
    random::{PositionSeeder, WorldRandom, Xoroshiro, XoroshiroSeeder},
};

/// The Nether's height: 256 blocks from y 0. Its noise fills the lower half.
pub const MIN_Y: i32 = 0;
pub const HEIGHT: i32 = 256;
const SECTIONS: usize = (HEIGHT / 16) as usize;
/// Quart cells up a chunk.
const QUARTS_Y: usize = (HEIGHT / 4) as usize;
const CELLS: usize = 16 * QUARTS_Y;

/// A chunk's parameter list entries, indexed `(qy * 4 + z) * 4 + x`.
type Cells = [u8; CELLS];

/// Generates vanilla Nether terrain for one seed. Immutable once built, so
/// threads can share it.
pub struct Nether {
    graph: Graph,
    /// Temperature and vegetation.
    climate: [NodeId; 2],
    final_density: NodeId,
    /// The heights the noise fills.
    noise_min_y: i32,
    noise_height: i32,
    sea_level: i32,
    default_block: State,
    default_fluid: State,
    /// The world's positional random.
    random: PositionSeeder,
    material: Rule,
    surface_noise: u32,
    zoom_seed: i64,
    biomes: &'static BiomeSearch,
    /// Biome registry ids by index into [`climate::nether::NAMES`].
    biome_ids: Box<[u16]>,
    /// Ore veins draw from this in the overworld; nothing here does.
    ore_random: XoroshiroSeeder,
}

impl Nether {
    pub fn new(seed: i64) -> Self {
        Self::with_worldgen(seed, &Worldgen::load())
    }

    /// Builds the seed's Nether from already parsed definitions.
    pub fn with_worldgen(seed: i64, worldgen: &Worldgen) -> Self {
        let blob = &worldgen.0;
        let settings = &blob["nether_noise_settings"];
        let world = if settings["legacy_random_source"] == true {
            WorldRandom::legacy(seed)
        } else {
            WorldRandom::xoroshiro(seed)
        };
        let mut builder = Builder::new(
            blob["density_function"].as_object().unwrap(),
            blob["noise"].as_object().unwrap(),
            world,
        );
        let router = &settings["noise_router"];
        let mut function = |name: &str| {
            builder
                .build(&router[name])
                .unwrap_or_else(|e| panic!("noise router {name}: {e}"))
        };
        let climate = ["temperature", "vegetation"].map(&mut function);
        let final_density = function("final_density");
        let int = |json: &Value| json.as_i64().expect("an integer") as i32;
        let (noise_min_y, noise_height) = (
            int(&settings["noise"]["min_y"]),
            int(&settings["noise"]["height"]),
        );
        let material = RuleBuilder {
            rules: blob["material_rule"].as_object().unwrap(),
            conditions: blob["material_condition"].as_object().unwrap(),
            density: &mut builder,
            random: world.position_seeder(),
            min_y: noise_min_y,
            height: noise_height,
        }
        .rule(&settings["material_rule"])
        .unwrap_or_else(|e| panic!("material rule: {e}"));
        let surface_noise = builder.noise("minecraft:surface").unwrap();
        let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome")
            .expect("the biome registry");
        let biome_ids = climate::nether::NAMES
            .iter()
            .map(|name| registry.id_of(name).expect("a known biome") as u16)
            .collect();
        let state = |name: &Value| {
            let name = name.as_str().expect("a block name");
            glowberry_data::BlockId::from_name(name)
                .unwrap_or_else(|| panic!("unknown block {name}"))
                .default_state()
                .id()
        };
        Self {
            graph: builder.finish(),
            climate,
            final_density,
            noise_min_y,
            noise_height,
            sea_level: int(&settings["sea_level"]),
            default_block: material.fallback(),
            default_fluid: state(&settings["default_fluid"]),
            random: world.position_seeder(),
            material,
            surface_noise,
            zoom_seed: zoom_seed(seed),
            biomes: BiomeSearch::nether(),
            biome_ids,
            ore_random: Xoroshiro::from_seed(seed).draw_position_seeder(),
        }
    }

    pub fn sea_level(&self) -> i32 {
        self.sea_level
    }

    /// The quart cell whose biome the block at `x`, `y`, `z` takes.
    pub fn biome_cell(&self, x: i32, y: i32, z: i32) -> [i32; 3] {
        zoom(self.zoom_seed, x, y, z)
    }

    /// The climate of the column of quart cells at `qx`, `qz`.
    fn climate(&self, qx: i32, qz: i32) -> ClimatePoint {
        let mut climate = [0; 6];
        for (value, function) in climate.iter_mut().zip(self.climate) {
            let v = self
                .graph
                .sample(function, [qx * 4, 0, qz * 4], Mode::Point);
            *value = climate::quantise(v);
        }
        climate
    }

    /// Every biome this can place, by registry id.
    pub fn possible_biomes(&self) -> &[u16] {
        &self.biome_ids
    }

    /// The biome registry id of a quart cell looked up on its own, as
    /// structures ask before any chunk exists.
    pub fn biome_at_quart(&self, qx: i32, qz: i32) -> u16 {
        let entry = self.biomes.nearest_entry(&self.climate(qx, qz), &mut None);
        self.biome_id(entry as u8)
    }

    /// Whether two biomes are equally near a cell's climate. Vanilla then
    /// keeps whichever its thread found last, so its answer depends on what
    /// was generated before; [`Self::biome_at_quart`] always gives the same.
    pub fn biome_tied(&self, qx: i32, qz: i32) -> bool {
        self.biomes.nearest_alone(&self.climate(qx, qz), 0).1
    }

    fn biome_id(&self, entry: u8) -> u16 {
        self.biome_ids[self.biomes.entry_biome(u16::from(entry))]
    }

    /// The biome of a quart cell of the chunk or one of its eight
    /// neighbours, whose entries `grids` holds in rows of three from the
    /// north west, each looked up on first use.
    fn grid_biome(
        &self,
        grids: &mut [Option<Box<Cells>>; 9],
        chunk: [i32; 2],
        [qx, qy, qz]: [i32; 3],
    ) -> u16 {
        let (cx, cz) = (qx >> 2, qz >> 2);
        let slot = ((cz - chunk[1] + 1) * 3 + cx - chunk[0] + 1) as usize;
        let cells = grids[slot].get_or_insert_with(|| self.cells(cx, cz));
        let qy = (qy - (MIN_Y >> 2)).clamp(0, QUARTS_Y as i32 - 1) as usize;
        self.biome_id(cells[(qy * 4 + (qz & 3) as usize) * 4 + (qx & 3) as usize])
    }

    fn cells(&self, chunk_x: i32, chunk_z: i32) -> Box<Cells> {
        let climates = std::array::from_fn(|i| {
            self.climate(chunk_x * 4 + (i & 3) as i32, chunk_z * 4 + (i >> 2) as i32)
        });
        Self::resolve_cells(self.biomes, &climates)
    }

    /// Look up entries in vanilla's order (sections from the bottom, then
    /// x, y and z) so that a tie goes to the answer before it.
    fn resolve_cells(biomes: &BiomeSearch, climates: &[ClimatePoint; 16]) -> Box<Cells> {
        let mut cells = Box::new([0; CELLS]);
        let mut last = None;
        let mut sections = cells.as_chunks_mut::<64>().0;
        while let Some((section, remaining)) = sections.split_first_mut() {
            let start = last;
            for x in 0..4 {
                for y in 0..4 {
                    for z in 0..4 {
                        let entry = biomes.nearest_entry(&climates[z * 4 + x], &mut last);
                        section[(y * 4 + z) * 4 + x] = entry as u8;
                    }
                }
            }
            // Every section asks the same questions. Only the previous
            // entry can change the answers at a tie.
            if last == start {
                remaining.fill(*section);
                break;
            }
            sections = remaining;
        }
        cells
    }

    pub fn generate(&self, chunk_x: i32, chunk_z: i32) -> Chunk {
        self.build(chunk_x, chunk_z, true, None)
    }

    /// As [`Self::generate`], with the density nearby structures add
    /// before the material rules run.
    pub fn generate_with_density(
        &self,
        chunk_x: i32,
        chunk_z: i32,
        density: Option<&StructureDensity>,
    ) -> Chunk {
        self.build(chunk_x, chunk_z, true, density)
    }

    /// The generator's estimate of the column at `x`, `z` from the bottom
    /// of the noise up, as structures see the ground before any chunk is
    /// made: netherrack, the lava sea and air, without material rules or
    /// carvers.
    pub fn base_column(&self, x: i32, z: i32) -> Box<[Estimate]> {
        let lattices = Lattices::spanning(
            &self.graph,
            &[self.final_density],
            x >> 4,
            z >> 4,
            self.noise_min_y,
            self.noise_height,
        );
        let memo = Memo::new(&self.graph);
        let pass = column::Column {
            graph: &self.graph,
            lattices: &lattices,
            memo: &memo,
            x,
            z,
        };
        let mut densities = vec![0.0; self.noise_height as usize];
        pass.eval_from(
            self.final_density,
            self.noise_min_y,
            &mut densities,
            &mut column::Buffers::default(),
        );
        densities
            .iter()
            .zip(self.noise_min_y..)
            .map(|(&density, y)| {
                if density > 0.0 {
                    Estimate::Solid
                } else if y < self.sea_level {
                    Estimate::Lava
                } else {
                    Estimate::Air
                }
            })
            .collect()
    }

    /// One above the highest block of [`Self::base_column`] that is solid,
    /// or with `fluid` that isn't air.
    pub fn base_height(&self, x: i32, z: i32, fluid: bool) -> i32 {
        self.base_column(x, z)
            .iter()
            .rposition(|&block| block == Estimate::Solid || fluid && block != Estimate::Air)
            .map_or(self.noise_min_y, |index| {
                self.noise_min_y + index as i32 + 1
            })
    }

    /// The bottom of [`Self::base_column`].
    pub fn noise_min_y(&self) -> i32 {
        self.noise_min_y
    }

    /// The highest block the noise fills, which is the top of
    /// [`Self::base_column`].
    pub fn noise_max_y(&self) -> i32 {
        self.noise_min_y + self.noise_height - 1
    }

    fn build(
        &self,
        chunk_x: i32,
        chunk_z: i32,
        surface: bool,
        density: Option<&StructureDensity>,
    ) -> Chunk {
        let cells = self.cells(chunk_x, chunk_z);
        let mut sections = vec![
            Section {
                blocks: [0; 4096],
                biomes: [0; 64],
                block_biomes: BlockBiomes::Uniform(0),
            };
            SECTIONS
        ];
        for (section, quarts) in sections.iter_mut().zip(cells.as_chunks::<64>().0) {
            for (biome, &entry) in section.biomes.iter_mut().zip(quarts) {
                *biome = self.biome_id(entry);
            }
        }
        let mut grids = [const { None }; 9];
        grids[4] = Some(cells);
        for (index, section) in sections.iter_mut().enumerate() {
            let origin = [chunk_x * 16, MIN_Y + index as i32 * 16, chunk_z * 16];
            section.block_biomes = zoom_section(self.zoom_seed, origin, |q| {
                self.grid_biome(&mut grids, [chunk_x, chunk_z], q)
            });
        }
        let memo = Memo::new(&self.graph);
        self.fill(&mut sections, [chunk_x, chunk_z], &memo, density);
        if surface {
            self.surface(&mut sections, [chunk_x, chunk_z], grids, &memo);
        }
        Chunk::from_bottom(MIN_Y, sections, Vec::new())
    }

    /// Fills the chunk with netherrack where the density is positive, and
    /// with lava below the sea level elsewhere.
    fn fill(
        &self,
        sections: &mut [Section],
        [chunk_x, chunk_z]: [i32; 2],
        memo: &Memo,
        structures: Option<&StructureDensity>,
    ) {
        let lattices = Lattices::spanning(
            &self.graph,
            &[self.final_density],
            chunk_x,
            chunk_z,
            self.noise_min_y,
            self.noise_height,
        );
        let mut densities = vec![0.0; self.noise_height as usize];
        let mut buffers = column::Buffers::default();
        for index in 0..256 {
            let (x, z) = (
                chunk_x * 16 + (index & 15) as i32,
                chunk_z * 16 + (index >> 4) as i32,
            );
            let pass = column::Column {
                graph: &self.graph,
                lattices: &lattices,
                memo,
                x,
                z,
            };
            pass.eval_from(
                self.final_density,
                self.noise_min_y,
                &mut densities,
                &mut buffers,
            );
            if let Some(structures) = structures {
                structures.add_column(x, z, self.noise_min_y, &mut densities);
            }
            let mut blocks = SectionColumn { sections, index };
            for (y, &density) in (self.noise_min_y..).zip(&densities) {
                if density > 0.0 {
                    blocks.set(y, self.default_block);
                } else if y < self.sea_level {
                    blocks.set(y, self.default_fluid);
                }
            }
        }
    }

    /// Runs the material rules down each column: bedrock at both ends, and
    /// each biome's floors and ceilings.
    fn surface(
        &self,
        sections: &mut [Section],
        [chunk_x, chunk_z]: [i32; 2],
        grids: [Option<Box<Cells>>; 9],
        memo: &Memo,
    ) {
        let cells = grids[4].as_ref().expect("the chunk's own cells");
        let mut chunk_biomes = BiomeSet::default();
        let first_biome = self.biome_id(cells[0]);
        let mut single_biome = Some(first_biome);
        for &entry in cells.iter() {
            let id = self.biome_id(entry);
            chunk_biomes.insert(id);
            if single_biome != Some(id) {
                single_biome = None;
            }
        }
        let mut world = Surface {
            nether: self,
            chunk: [chunk_x, chunk_z],
            chunk_biomes,
            single_biome,
            grids,
            memo,
            column: [i32::MIN; 2],
            column_interior: false,
            last_biome: (i32::MIN, 0),
            noises: Vec::new(),
        };
        let blocks = RuleBlocks {
            default_block: self.default_block,
            fluids: [self.default_fluid; 2],
        };
        let heights = self.noise_min_y..self.noise_min_y + self.noise_height;
        let surface = &self.graph.noises[self.surface_noise as usize];
        for index in 0..256 {
            let (x, z) = (
                chunk_x * 16 + (index & 15) as i32,
                chunk_z * 16 + (index >> 4) as i32,
            );
            let mut column = SectionColumn { sections, index };
            let Some(top) = heights.clone().rev().find(|&y| column.get(y) != 0) else {
                continue;
            };
            world.column = [x, z];
            world.column_interior =
                (2..14).contains(&(index & 15)) && (2..14).contains(&(index >> 4));
            world.last_biome = (i32::MIN, 0);
            world.noises.clear();
            let depth = f64::from(surface.sample(f64::from(x), 0.0, f64::from(z))) * 2.75
                + 3.0
                + self.random.double_at(x, 0, z) * 0.25;
            // Nothing in the Nether's rules asks about the rest.
            let info = Column {
                x,
                z,
                surface_depth: depth as i32,
                secondary: 0.0,
                min_surface: i32::MIN,
                steep: false,
            };
            run_rules(
                &self.material,
                &mut world,
                &mut column,
                &info,
                heights.start..top + 1,
                &blocks,
            );
        }
    }
}

/// One column of a chunk's sections.
struct SectionColumn<'a> {
    sections: &'a mut [Section],
    /// `z * 16 + x`.
    index: usize,
}

impl ColumnBlocks for SectionColumn<'_> {
    fn get(&self, y: i32) -> State {
        let i = (y - MIN_Y) as usize;
        self.sections[i >> 4].blocks[(i & 15) * 256 + self.index]
    }

    fn set(&mut self, y: i32, state: State) {
        let i = (y - MIN_Y) as usize;
        self.sections[i >> 4].blocks[(i & 15) * 256 + self.index] = state;
    }
}

/// The material rules' view of a chunk being generated.
struct Surface<'a> {
    nether: &'a Nether,
    chunk: [i32; 2],
    chunk_biomes: BiomeSet,
    /// When the chunk's own quart cells all share one biome, interior columns
    /// need not run the biome zoom.
    single_biome: Option<u16>,
    /// The entries of the chunk and of the neighbours a block's biome has
    /// been taken from, in rows of three from the north west.
    grids: [Option<Box<Cells>>; 9],
    memo: &'a Memo,
    /// The column the rules are working down, and its noise values so far.
    column: [i32; 2],
    column_interior: bool,
    last_biome: (i32, u16),
    noises: Vec<(u32, f32)>,
}

impl World for Surface<'_> {
    fn graph(&self) -> &Graph {
        &self.nether.graph
    }

    fn mode(&self) -> Mode<'_> {
        Mode::Volume
    }

    fn memo(&self) -> &Memo {
        self.memo
    }

    fn noise_2d(&mut self, id: u32, x: i32, z: i32) -> f32 {
        self.nether
            .graph
            .column_noise(id, [x, z], self.column, &mut self.noises)
    }

    fn column_value(&mut self, id: NodeId, y: i32) -> f32 {
        let [x, z] = self.column;
        self.nether
            .graph
            .sample_with(id, [x, y, z], Mode::Volume, self.memo)
    }

    fn may_have_any_biome(&self, ids: &[u16], x: i32, z: i32) -> bool {
        if self.column == [x, z] && self.column_interior {
            self.chunk_biomes.contains_any(ids)
        } else {
            true
        }
    }

    fn biome(&mut self, x: i32, y: i32, z: i32) -> u16 {
        if self.column == [x, z] {
            if self.column_interior
                && let Some(biome) = self.single_biome
            {
                return biome;
            }
            if self.last_biome.0 == y {
                return self.last_biome.1;
            }
        }
        let nether = self.nether;
        let cell = zoom(nether.zoom_seed, x, y, z);
        let biome = nether.grid_biome(&mut self.grids, self.chunk, cell);
        if self.column == [x, z] {
            self.last_biome = (y, biome);
        }
        biome
    }

    fn cold(&mut self, _: i32, _: i32, _: i32) -> bool {
        false
    }

    fn band(&mut self, _: i32, _: i32, _: i32) -> State {
        0
    }

    fn ore_random(&self) -> XoroshiroSeeder {
        self.nether.ore_random
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::ReferenceChunk;

    fn generators() -> impl FnMut(i64) -> std::rc::Rc<Nether> {
        let mut made: std::collections::HashMap<i64, std::rc::Rc<Nether>> = Default::default();
        move |seed| {
            made.entry(seed)
                .or_insert_with(|| Nether::new(seed).into())
                .clone()
        }
    }

    /// The router's functions at the single blocks `nether/density.txt` has.
    #[test]
    fn points_match_vanilla() {
        let Some(text) = crate::test_util::reference("nether/density.txt") else {
            return;
        };
        let mut nether = generators();
        let mut wrong = Vec::new();
        let mut checked = 0;
        for line in text.lines() {
            let (head, expected) = line.split_once(" : ").unwrap();
            let w: Vec<&str> = head.split(' ').collect();
            let nether = nether(w[1].parse().unwrap());
            let function = match w[2] {
                "router:final_density" => nether.final_density,
                "router:temperature" => nether.climate[0],
                "router:vegetation" => nether.climate[1],
                _ => continue,
            };
            let p = [3, 4, 5].map(|i| w[i].parse().unwrap());
            let value = nether.graph.sample(function, p, Mode::Point);
            if format!("{:x}", value.to_bits()) != expected {
                wrong.push(format!("{line} ours {:x} ({value})", value.to_bits()));
            }
            checked += 1;
        }
        assert!(checked > 300);
        assert!(
            wrong.is_empty(),
            "{} of {checked} wrong:\n{}",
            wrong.len(),
            wrong[..wrong.len().min(20)].join("\n")
        );
    }

    #[test]
    fn first_cell_tie_changes_after_the_first_section() {
        let biomes = BiomeSearch::pack(&[
            [0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0],
            [2, 3, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1],
        ]);
        let mut climates = [[0; 6]; 16];
        climates[0][0] = 1; // Equidistant, so the first lookup picks entry 0.
        climates[6][0] = 2;
        climates[15][0] = 2; // Each section ends on entry 1.

        let cells = Nether::resolve_cells(&biomes, &climates);
        for (i, section) in cells.as_chunks::<64>().0.iter().enumerate() {
            let mut expected = [0; 64];
            expected[0] = u8::from(i != 0);
            for layer in expected.as_chunks_mut::<16>().0 {
                layer[6] = 1;
                layer[15] = 1;
            }
            assert_eq!(section, &expected, "section {i}");
        }
    }

    #[test]
    fn biomes_match_vanilla() {
        let mut nether = generators();
        for reference in ReferenceChunk::nether() {
            let chunk = nether(reference.seed).build(reference.x, reference.z, false, None);
            let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
            for qy in 0..QUARTS_Y {
                for (qx, qz) in (0..16).map(|i| (i & 3, i >> 2)) {
                    let ours = chunk.sections[qy / 4].biomes[((qy % 4) * 4 + qz) * 4 + qx];
                    assert_eq!(
                        registry.entries[usize::from(ours)],
                        reference.biome(qx, qy, qz),
                        "seed {} chunk {} {} cell {qx} {qy} {qz}",
                        reference.seed,
                        reference.x,
                        reference.z
                    );
                }
            }
        }
    }

    /// Counts the blocks that differ from one of vanilla's two block dumps.
    fn compare(surface: bool) {
        let mut nether = generators();
        let mut total = 0;
        for reference in ReferenceChunk::nether() {
            let chunk = nether(reference.seed).build(reference.x, reference.z, surface, None);
            let mut wrong = 0;
            let mut first = None;
            for y in MIN_Y..MIN_Y + HEIGHT {
                for (x, z) in (0..256).map(|i| (i & 15, i >> 4)) {
                    let expected = if surface {
                        reference.surface(x, y, z)
                    } else {
                        reference.filled(x, y, z)
                    };
                    let ours = chunk.block(x as i32, y, z as i32);
                    if ours != expected {
                        wrong += 1;
                        first.get_or_insert((x, y, z, ours, expected));
                    }
                }
            }
            if wrong > 0 {
                eprintln!(
                    "seed {} chunk {} {} ({}): {wrong} wrong, first {first:?}",
                    reference.seed, reference.x, reference.z, reference.tag
                );
            }
            total += wrong;
        }
        assert_eq!(total, 0);
    }

    #[test]
    fn fill_matches_vanilla() {
        compare(false);
    }

    #[test]
    fn surface_matches_vanilla() {
        compare(true);
    }
}
