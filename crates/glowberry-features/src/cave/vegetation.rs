use glowberry_data::block::{LAVA, WATER};
use serde_json::Value;

use crate::{
    block::{Blocks, Direction, is_water, supports_on},
    decoration::{FeatureWorld, Heightmap},
    feature::{InBiome, Placed, Registries},
    predicate::{BlockPredicate, survives},
    provider::StateProvider,
    random::FeatureRandom,
    value::IntProvider,
};

use super::{add, column_order::order_columns, get, in_world, integer, number, set};

#[derive(Debug)]
pub struct Patch {
    replaceable: Blocks,
    ground: StateProvider,
    plant: Placed,
    surface: Direction,
    depth: IntProvider,
    radius: IntProvider,
    vertical_range: i32,
    extra_depth: f32,
    extra_edge: f32,
    plant_chance: f32,
    waterlogged: bool,
}

impl Patch {
    pub fn parse(json: &Value, registries: &Registries<'_>, waterlogged: bool) -> Self {
        Self {
            replaceable: Blocks::parse(&json["replaceable"]),
            ground: registries.provider(&json["ground_state"]),
            plant: Placed::parse(&json["vegetation_feature"], registries),
            surface: match json["surface"].as_str().unwrap() {
                "floor" => Direction::Down,
                "ceiling" => Direction::Up,
                surface => panic!("unknown patch surface {surface}"),
            },
            depth: IntProvider::parse(&json["depth"]),
            radius: IntProvider::parse(&json["xz_radius"]),
            vertical_range: integer(json, "vertical_range"),
            extra_depth: number(json, "extra_bottom_block_chance"),
            extra_edge: number(json, "extra_edge_column_chance"),
            plant_chance: number(json, "vegetation_chance"),
            waterlogged,
        }
    }

    pub fn place<L: FeatureWorld>(
        &self,
        level: &mut L,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
        in_biome: InBiome<'_, L>,
    ) -> bool {
        let rx = self.radius.sample(random) + 1;
        let rz = self.radius.sample(random) + 1;
        let capacity = ((2 * rx + 1) * (2 * rz + 1)) as usize;
        let mut inline = [([0; 3], 0); 19 * 19];
        let mut overflow;
        let columns = if capacity <= inline.len() {
            &mut inline[..capacity]
        } else {
            overflow = vec![([0; 3], 0); capacity];
            &mut overflow[..]
        };
        let mut len = 0;
        let into_ground = self.surface.offset();
        let into_air = self.surface.opposite().offset();

        for dx in -rx..=rx {
            for dz in -rz..=rz {
                let x_edge = dx.abs() == rx;
                let z_edge = dz.abs() == rz;
                if (x_edge && z_edge)
                    || ((x_edge || z_edge)
                        && (self.extra_edge == 0.0 || random.next_f32() >= self.extra_edge))
                {
                    continue;
                }
                let mut air = [x + dx, y, z + dz];
                for _ in 0..self.vertical_range {
                    if !get(level, air).data().is_air() {
                        break;
                    }
                    air = add(air, into_ground);
                }
                for _ in 0..self.vertical_range {
                    if get(level, air).data().is_air() {
                        break;
                    }
                    air = add(air, into_air);
                }
                let ground = add(air, into_ground);
                if !get(level, air).data().is_air()
                    || !supports_on(get(level, ground), self.surface.opposite())
                {
                    continue;
                }
                let depth = self.depth.sample(random)
                    + i32::from(self.extra_depth > 0.0 && random.next_f32() < self.extra_depth);
                if self.replace_column(level, random, ground, depth) {
                    columns[len] = (ground, len);
                    len += 1;
                }
            }
        }

        let columns = &mut columns[..len];
        order_columns(columns);
        if self.waterlogged {
            len = 0;
            for index in 0..columns.len() {
                let column = columns[index];
                if enclosed(level, column.0) {
                    columns[len] = (column.0, len);
                    len += 1;
                }
            }
            order_columns(&mut columns[..len]);
            for &(pos, _) in &columns[..len] {
                set(level, pos, WATER);
            }
        }
        for &(ground, _) in &columns[..len] {
            if self.plant_chance > 0.0 && random.next_f32() < self.plant_chance {
                let pos = if self.waterlogged {
                    ground
                } else {
                    add(ground, into_air)
                };
                if self.plant.place(level, random, pos, in_biome) && self.waterlogged {
                    let state = get(level, pos);
                    if state.get_str("waterlogged") == Some("false")
                        && let Some(waterlogged) = state.with_str("waterlogged", "true")
                    {
                        set(level, pos, waterlogged);
                    }
                }
            }
        }
        len != 0
    }

    fn replace_column(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        mut pos: [i32; 3],
        depth: i32,
    ) -> bool {
        for offset in 0..depth {
            let Some(state) = self.ground.pick(level, random, pos) else {
                return offset != 0;
            };
            let existing = get(level, pos);
            // Existing ground of the same type spends this depth without
            // advancing the column into the rock behind it.
            if state.block() == existing.block() {
                continue;
            }
            if !self.replaceable.contains(existing) {
                return offset != 0;
            }
            set(level, pos, state);
            pos = add(pos, self.surface.offset());
        }
        true
    }
}

fn enclosed(level: &impl FeatureWorld, pos: [i32; 3]) -> bool {
    [
        Direction::North,
        Direction::East,
        Direction::South,
        Direction::West,
        Direction::Down,
    ]
    .into_iter()
    .all(|side| supports_on(get(level, add(pos, side.offset())), side.opposite()))
}

#[derive(Debug)]
pub struct Roots {
    plant: Placed,
    allowed_tree: BlockPredicate,
    replaceable: Blocks,
    root: StateProvider,
    hanging: StateProvider,
    required_space: i32,
    max_column: i32,
    water: i32,
    root_attempts: i32,
    root_radius: i32,
    hanging_attempts: i32,
    hanging_radius: i32,
    hanging_span: i32,
    level_distance: i32,
    level_deviation: i32,
}

impl Roots {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        Self {
            plant: Placed::parse(&json["feature"], registries),
            allowed_tree: BlockPredicate::parse(&json["allowed_tree_position"]),
            replaceable: Blocks::parse(&json["root_replaceable"]),
            root: registries.provider(&json["root_state_provider"]),
            hanging: registries.provider(&json["hanging_root_state_provider"]),
            required_space: integer(json, "required_vertical_space_for_tree"),
            max_column: integer(json, "root_column_max_height"),
            water: integer(json, "allowed_vertical_water_for_tree"),
            root_attempts: integer(json, "root_placement_attempts"),
            root_radius: integer(json, "root_radius"),
            hanging_attempts: integer(json, "hanging_root_placement_attempts"),
            hanging_radius: integer(json, "hanging_root_radius"),
            hanging_span: integer(json, "hanging_roots_vertical_span"),
            level_distance: json["level_test_distance"].as_i64().unwrap_or(0) as i32,
            level_deviation: json["max_level_deviation"].as_i64().unwrap_or(0) as i32,
        }
    }

    pub fn place<L: FeatureWorld>(
        &self,
        level: &mut L,
        random: &mut FeatureRandom,
        origin @ [x, y, z]: [i32; 3],
        in_biome: InBiome<'_, L>,
    ) -> bool {
        if !get(level, origin).data().is_air() {
            return false;
        }
        let top = level
            .height(Heightmap::WorldSurface, x, z)
            .min(y + self.max_column);
        for tree_y in y + 1..=top {
            let pos = [x, tree_y, z];
            if !in_world(level, pos[1] + self.required_space) {
                break;
            }
            if !self.allowed_tree.test(level, pos) {
                continue;
            }
            if !(1..=self.required_space).all(|height| {
                let state = get(level, [x, pos[1] + height, z]);
                state.data().is_air() || height <= self.water && is_water(state)
            }) {
                continue;
            }
            if self.level_distance > 0 && !self.level_enough(level, pos) {
                continue;
            }
            let below = get(level, [x, pos[1] - 1, z]);
            if below.block() == LAVA.block() || !crate::block::is_solid(below) {
                return false;
            }
            if !self.plant.place(level, random, pos, in_biome) {
                continue;
            }
            for root_y in y..pos[1] - 1 {
                for _ in 0..self.root_attempts {
                    let dx = scatter(random, self.root_radius);
                    let dz = scatter(random, self.root_radius);
                    let at = [x + dx, root_y, z + dz];
                    if self.replaceable.contains(get(level, at))
                        && let Some(state) = self.root.pick(level, random, at)
                    {
                        set(level, at, state);
                    }
                }
            }
            for _ in 0..self.hanging_attempts {
                let dx = scatter(random, self.hanging_radius);
                let dy = scatter(random, self.hanging_span);
                let dz = scatter(random, self.hanging_radius);
                let at = [x + dx, y + dy, z + dz];
                if get(level, at).data().is_air()
                    && let Some(state) = self.hanging.pick(level, random, at)
                    && survives(state, level, at)
                    && supports_on(get(level, add(at, [0, 1, 0])), Direction::Down)
                {
                    set(level, at, state);
                }
            }
            return true;
        }
        true
    }

    fn level_enough(&self, level: &impl FeatureWorld, pos: [i32; 3]) -> bool {
        Direction::HORIZONTAL.into_iter().all(|direction| {
            let [x, y, z] = add(
                pos,
                direction.offset().map(|axis| axis * self.level_distance),
            );
            crate::block::is_solid(get(level, [x, y - self.level_deviation, z]))
                && get(level, [x, y + self.level_deviation, z]).data().is_air()
        })
    }
}

fn scatter(random: &mut FeatureRandom, bound: i32) -> i32 {
    random.below(bound) - random.below(bound)
}
