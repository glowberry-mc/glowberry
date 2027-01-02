//! Finding where a player can stand after returning to a saved spawn point.

use glowberry_anvil::player::RespawnPoint;
use glowberry_data::{
    BlockState, block,
    property::{CHARGES, Direction, FACING, LIT, OPEN},
    tags,
};
use glowberry_protocol::packets::{block::BlockPos, play::GameMode};

use crate::{
    block::{DirectionExt, Support, bounding_box, relative, shape},
    entity::physics::{self, Terrain},
    rng::Rng,
    world::{Dimension, World, chunk::ChunkPos},
};

/// Start at a random column in the first 1,024 positions, counting east
/// from the north-west corner. The cap does not change the row width.
pub(super) struct Search {
    width: i64,
    cursor: i64,
    left: i64,
    border_centre: Option<[i32; 2]>,
    pub(super) spawn: glowberry_anvil::level::Spawn,
}

impl Search {
    fn columns(width: i64) -> i64 {
        (width * width).min(1024)
    }

    /// Adventure and Spectator world respawns ignore the radius.
    fn centre(world: &World, border_centre: Option<[i32; 2]>) -> Self {
        Self {
            width: 1,
            cursor: 0,
            left: 0,
            border_centre,
            spawn: world.spawn(),
        }
    }

    pub(super) fn new(world: &World, rng: &mut Rng) -> Self {
        Self::around(world, rng, None)
    }

    pub(super) fn respawn(world: &World, rng: &mut Rng) -> Self {
        let border = world.border_in(world.spawn_dimension());
        let [x, y, z] = world.spawn().pos;
        let centre = (!border.contains(BlockPos::new(x, y, z)))
            .then(|| border.packet.center.map(|v| v.floor() as i32));
        Self::around(world, rng, centre)
    }

    fn around(world: &World, rng: &mut Rng, border_centre: Option<[i32; 2]>) -> Self {
        if world.spawn_dimension().has_ceiling()
            || matches!(
                world.default_game_mode(),
                GameMode::Adventure | GameMode::Spectator
            )
        {
            return Self::centre(world, border_centre);
        }
        let [x, _, z] = world.spawn().pos;
        let [x, z] = border_centre.unwrap_or([x, z]);
        let border = world
            .border_in(world.spawn_dimension())
            .distance(f64::from(x), f64::from(z))
            .floor() as i64;
        // Within two blocks of the edge or outside, even a zero rule becomes one.
        let radius = if border < 2 {
            1
        } else {
            i64::from(world.game_rules().get_int("minecraft:respawn_radius", 10)).clamp(0, border)
        };
        let width = 2 * radius + 1;
        let cells = Self::columns(width);
        Self {
            width,
            cursor: (rng.next_u64() % cells as u64) as i64,
            left: cells,
            border_centre,
            spawn: world.spawn(),
        }
    }

    pub(super) fn next_position(
        &mut self,
        world: &mut World,
        held: &mut [ChunkPos; 2],
    ) -> Option<[f64; 3]> {
        let [cx, cy, cz] = self.spawn.pos;
        let [cx, cz] = self.border_centre.unwrap_or([cx, cz]);
        // Bound the work for a large radius over an ocean.
        for _ in 0..64 {
            let (x, z) = if self.left == 0 {
                (cx, cz)
            } else {
                (
                    cx + (self.cursor % self.width - self.width / 2) as i32,
                    cz + (self.cursor / self.width - self.width / 2) as i32,
                )
            };
            let chunk = ChunkPos {
                x: x >> 4,
                z: z >> 4,
            };
            *held = [chunk; 2];
            let column = world.chunk(chunk)?;
            let (local_x, local_z) = ((x & 15) as usize, (z & 15) as usize);
            let surface = column.height(2, local_x, local_z);
            if self.left == 0 {
                // Start inside the saved chamber. A roof above it need not be the floor.
                let cy = if self.border_centre.is_some() {
                    surface
                } else {
                    cy
                };
                let bottom = world.min_y() + 1;
                let mut pos = [
                    f64::from(cx) + 0.5,
                    f64::from(cy.clamp(bottom, world.max_y() + 1)),
                    f64::from(cz) + 0.5,
                ];
                // Waterlogged blocks and aquatic plants only stop us by collision.
                let clear = |pos: [f64; 3]| {
                    !physics::is_stuck(world, &bounding_box(pos, 1.8))
                        && [0, 1].into_iter().all(|dy| {
                            let kind = world
                                .block(BlockPos::new(cx, pos[1] as i32 + dy, cz))
                                .block();
                            kind != block::WATER.block() && kind != block::LAVA.block()
                        })
                };
                while pos[1] <= f64::from(world.max_y()) && !clear(pos) {
                    pos[1] += 1.;
                }
                while pos[1] > f64::from(bottom) {
                    let below = [pos[0], pos[1] - 1., pos[2]];
                    if !clear(below) {
                        break;
                    }
                    pos = below;
                }
                return Some(pos);
            }
            // Scaffolding can support a player above the motion heightmap.
            // A door can reach the heightmap but leave room to stand inside it.
            let top = surface.min(column.max_y() - 1);
            for y in (column.min_y()..=top).rev() {
                let data = column.block(local_x, y, local_z).data();
                if !data.fluid.is_empty() {
                    break;
                }
                if shape::face_supports(data.collision.boxes(), Direction::Up, Support::Full) {
                    let pos = [f64::from(x) + 0.5, f64::from(y + 1), f64::from(z) + 0.5];
                    if !physics::is_stuck(world, &bounding_box(pos, 1.8)) {
                        return Some(pos);
                    }
                    break;
                }
            }
            self.left -= 1;
            // At radius eight this deliberately stays on the same x coordinate.
            self.cursor = (self.cursor + 17) % Self::columns(self.width);
        }
        None
    }
}

pub(super) fn respawn_at(
    terrain: &dyn Terrain,
    dimension: Dimension,
    at: BlockPos,
    point: &RespawnPoint,
) -> Option<([f64; 3], [f32; 2])> {
    let state = terrain.block(at);
    let bed = |pos| tags::block::BEDS.contains(u32::from(terrain.block(pos).block().0));
    let bed_direction = state
        .get(FACING)
        .filter(|_| dimension.environment() == Dimension::Overworld && bed(at));
    let anchor = dimension.environment() == Dimension::Nether
        && state.block() == block::RESPAWN_ANCHOR.block()
        && (point.forced || state.get(CHARGES) != Some(0));
    let [x, y, z] = [at.x, at.y, at.z].map(f64::from);
    if let Some(forward) = bed_direction {
        return bed_exit(terrain, at, forward, point.yaw);
    } else if anchor {
        let around = [
            (0, -1),
            (-1, 0),
            (0, 1),
            (1, 0),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ];
        for safe in [true, false] {
            for dy in [0, -1, 1] {
                for (dx, dz) in around {
                    if let Some(pos) = stand_near(
                        terrain,
                        BlockPos::new(at.x + dx, at.y + dy, at.z + dz),
                        safe,
                    ) {
                        return Some(face_block(at, pos));
                    }
                }
            }
            if let Some(pos) = stand_near(terrain, relative(at, Direction::Up), safe) {
                return Some(face_block(at, pos));
            }
        }
    } else if point.forced
        && [at, relative(at, Direction::Up)].into_iter().all(|pos| {
            let state = terrain.block(pos);
            !state.data().is_solid()
                && ![block::LAVA.block(), block::WATER.block()].contains(&state.block())
        })
    {
        return Some(([x + 0.5, y + 0.1, z + 0.5], [point.yaw, point.pitch]));
    }
    None
}

fn face_block(at: BlockPos, pos: [f64; 3]) -> ([f64; 3], [f32; 2]) {
    let dx = f64::from(at.x) + 0.5 - pos[0];
    let dz = f64::from(at.z) + 0.5 - pos[2];
    let yaw = super::commands::wrap_degrees(dz.atan2(dx).to_degrees() as f32 - 90.0);
    (pos, [yaw, 0.0])
}

pub(super) fn bed_exit(
    terrain: &dyn Terrain,
    at: BlockPos,
    forward: Direction,
    yaw: f32,
) -> Option<([f64; 3], [f32; 2])> {
    let right = forward.clockwise();
    let look = f64::from(yaw).to_radians();
    let [rx, _, rz] = right.step().map(f64::from);
    let side = if -look.sin() * rx + look.cos() * rz > 0.0 {
        right.opposite()
    } else {
        right
    };
    let [fx, _, fz] = forward.step();
    let [sx, _, sz] = side.step();
    let surround = [
        (1, 0),
        (1, -1),
        (1, -2),
        (0, -2),
        (-1, -2),
        (-1, -1),
        (-1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ];
    let lower = relative(at, Direction::Down);
    let bunk = tags::block::BEDS.contains(terrain.block(lower).block().0)
        || terrain.block(lower).block() == block::STRAW_BED.block();
    for safe in [true, false] {
        for dy in [0, -1] {
            if dy == -1 && !bunk {
                break;
            }
            for (side, forward) in surround {
                let pos = BlockPos::new(
                    at.x + sx * side + fx * forward,
                    at.y + dy,
                    at.z + sz * side + fz * forward,
                );
                if let Some(pos) = stand_near(terrain, pos, safe) {
                    return Some(face_block(at, pos));
                }
            }
        }
        for pos in [at, relative(at, forward.opposite())] {
            if let Some(pos) = stand_near(terrain, pos, safe) {
                return Some(face_block(at, pos));
            }
        }
    }
    None
}

fn dangerous(state: BlockState) -> bool {
    let block = state.block();
    [
        block::LAVA.block(),
        block::MAGMA_BLOCK.block(),
        block::LAVA_CAULDRON.block(),
        block::WITHER_ROSE.block(),
        block::SWEET_BERRY_BUSH.block(),
        block::CACTUS.block(),
        block::POWDER_SNOW.block(),
    ]
    .contains(&block)
        || tags::block::FIRE.contains(u32::from(state.block().0))
        || (state.get(LIT) == Some(true)
            && tags::block::CAMPFIRES.contains(u32::from(state.block().0)))
}

fn floor_top(state: BlockState) -> Option<f64> {
    if tags::block::CLIMBABLE.contains(u32::from(state.block().0))
        || (state.get(OPEN) == Some(true)
            && tags::block::TRAPDOORS.contains(u32::from(state.block().0)))
    {
        return None;
    }
    state
        .data()
        .collision
        .boxes()
        .iter()
        .map(|bounds| bounds.max[1])
        .reduce(f64::max)
}

fn stand_near(terrain: &dyn Terrain, pos: BlockPos, safe: bool) -> Option<[f64; 3]> {
    landing(terrain, pos, safe, 1.8)
}

pub(super) fn landing(
    terrain: &dyn Terrain,
    pos: BlockPos,
    safe: bool,
    height: f32,
) -> Option<[f64; 3]> {
    let centre = [
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    ];
    landing_at(terrain, centre, safe, height)
}

/// Check clearance at the actual exit point, including neighbouring blocks.
pub(super) fn landing_at(
    terrain: &dyn Terrain,
    point: [f64; 3],
    safe: bool,
    height: f32,
) -> Option<[f64; 3]> {
    let pos = crate::entity::mob::block_at(point);
    let here = terrain.block(pos);
    let below = terrain.block(relative(pos, Direction::Down));
    let floor = floor_top(here).or_else(|| {
        floor_top(below)
            .filter(|&top| top >= 1.0)
            .map(|top| top - 1.0)
    })?;
    if floor >= 1.0 || (safe && (dangerous(here) || (floor <= 0.0 && dangerous(below)))) {
        return None;
    }
    let above = terrain.block(relative(pos, Direction::Up));
    if [here, above]
        .into_iter()
        .any(|state| tags::block::INVALID_SPAWN_INSIDE.contains(u32::from(state.block().0)))
    {
        return None;
    }
    let position = [point[0], f64::from(pos.y) + floor, point[2]];
    let body = bounding_box(position, height);
    let within_border = [0, 2]
        .into_iter()
        .zip(terrain.border_bounds())
        .all(|(axis, [lo, hi])| body.min[axis] < hi && body.max[axis] - 1e-5 > lo);
    (within_border && !physics::is_stuck(terrain, &body)).then_some(position)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::physics::tests::Grid;

    const AT: BlockPos = BlockPos::new(0, 2, 0);

    fn saved_point(dimension: Dimension, yaw: f32) -> RespawnPoint {
        RespawnPoint {
            pos: [AT.x, AT.y, AT.z],
            yaw,
            pitch: 35.0,
            dimension: dimension.id().into(),
            forced: false,
        }
    }

    #[test]
    fn world_spawn_uses_the_first_whole_top_with_room_for_the_player() {
        use crate::game::entity_chunks::tests::{load, open_game};

        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        let chunk = ChunkPos { x: 0, z: 0 };
        load(&mut game, chunk);
        let world = &mut game.world;
        let mut spawn = world.spawn();
        spawn.pos = [8, 190, 8];
        world.set_spawn(spawn);
        for x in 7..=9 {
            for z in 7..=9 {
                world.set_block(BlockPos::new(x, 160, z), block::WATER);
            }
        }
        world.set_block(BlockPos::new(9, 159, 8), block::STONE);
        let slab = block::OAK_SLAB;
        let raised = [9.5, 161., 8.5];
        let centre = [8.5, 161., 8.5];
        // The other eight columns are flooded. Refusal falls back to the centre.
        for (state, expected) in [
            (block::CACTUS, centre),
            (slab, centre),
            (slab.with_str("type", "top").unwrap(), raised),
            (block::OAK_STAIRS.with_str("half", "top").unwrap(), raised),
            (block::SCAFFOLDING, raised),
            (block::OAK_DOOR, [9.5, 160., 8.5]),
        ] {
            world.set_block(BlockPos::new(9, 160, 8), state);
            let mut search = Search {
                spawn,
                width: 3,
                cursor: 5,
                left: 9,
                border_centre: None,
            };
            assert_eq!(
                search.next_position(world, &mut [chunk; 2]),
                Some(expected),
                "{state:?}"
            );
        }
        game.shutdown();
    }

    #[test]
    fn bed_uses_the_side_away_from_the_saved_yaw() {
        let mut grid = Grid::floor(block::STONE, 1);
        grid.0.insert(
            (0, 2, 0),
            block::RED_BED.with(FACING, Direction::North).unwrap(),
        );
        for (yaw, expected) in [
            (90.0, ([1.5, 2.0, 0.5], [90.0, 0.0])),
            (-90.0, ([-0.5, 2.0, 0.5], [-90.0, 0.0])),
        ] {
            let point = saved_point(Dimension::Overworld, yaw);
            assert_eq!(
                respawn_at(&grid, Dimension::Overworld, AT, &point),
                Some(expected)
            );
        }
    }

    #[test]
    fn bunk_bed_tries_the_lower_sides_before_the_mattress() {
        let bed = block::RED_BED.with(FACING, Direction::North).unwrap();
        let grid = Grid(
            [
                ((0, 2, 0), bed),
                ((0, 1, 0), bed),
                ((1, 0, 0), block::STONE),
            ]
            .into(),
        );
        let point = saved_point(Dimension::Overworld, 90.0);
        assert_eq!(
            respawn_at(&grid, Dimension::Overworld, AT, &point),
            Some(([1.5, 1.0, 0.5], [90.0, 0.0])),
        );
    }

    #[test]
    fn nether_anchor_requires_a_charge_unless_forced() {
        let mut grid = Grid::floor(block::STONE, 1);
        let anchor = block::RESPAWN_ANCHOR.with_str("charges", "0").unwrap();
        grid.0.insert((0, 2, 0), anchor);
        let mut point = saved_point(Dimension::Nether, 0.0);
        assert_eq!(respawn_at(&grid, Dimension::Nether, AT, &point), None);
        point.forced = true;
        let north = Some(([0.5, 2.0, -0.5], [0.0, 0.0]));
        assert_eq!(respawn_at(&grid, Dimension::Nether, AT, &point), north);
        point.forced = false;
        grid.0
            .insert((0, 2, 0), anchor.with_str("charges", "1").unwrap());
        assert_eq!(respawn_at(&grid, Dimension::Nether, AT, &point), north);
        assert_eq!(respawn_at(&grid, Dimension::Overworld, AT, &point), None);
    }

    #[test]
    fn forced_point_requires_space_at_feet_and_head() {
        let mut grid = Grid::default();
        let mut point = saved_point(Dimension::Overworld, 90.0);
        point.forced = true;
        assert_eq!(
            respawn_at(&grid, Dimension::Overworld, AT, &point),
            Some(([0.5, 2.1, 0.5], [90.0, 35.0])),
        );
        for state in [block::STONE, block::WATER] {
            grid.0.insert((0, 3, 0), state);
            assert_eq!(respawn_at(&grid, Dimension::Overworld, AT, &point), None);
        }
    }

    #[test]
    fn only_a_full_height_floor_below_supports_a_dismount() {
        let slab = block::STONE_SLAB.with_str("type", "bottom").unwrap();
        let mut grid = Grid([((0, 1, 0), slab)].into());
        assert_eq!(stand_near(&grid, AT, true), None);
        grid.0
            .insert((0, 1, 0), slab.with_str("type", "top").unwrap());
        assert_eq!(stand_near(&grid, AT, true), Some([0.5, 2.0, 0.5]));
    }

    #[test]
    fn ladders_and_open_trapdoors_do_not_count_as_floor() {
        let mut grid = Grid::floor(block::STONE, 1);
        for state in [block::LADDER, block::OAK_TRAPDOOR.with(OPEN, true).unwrap()] {
            grid.0.insert((0, 2, 0), state);
            assert_eq!(stand_near(&grid, AT, true), Some([0.5, 2.0, 0.5]));
            grid.0.remove(&(0, 2, 0));
            grid.0.insert((0, 1, 0), state);
            assert_eq!(stand_near(&grid, AT, true), None);
            grid.0.insert((0, 1, 0), block::STONE);
        }
    }

    #[test]
    fn prefers_a_safe_surface_and_only_checks_hazards_underfoot() {
        let mut grid = Grid::floor(block::STONE, 1);
        let lit = block::CAMPFIRE.with(LIT, true).unwrap();
        for state in [
            block::MAGMA_BLOCK,
            block::LAVA_CAULDRON,
            block::WITHER_ROSE,
            block::POWDER_SNOW,
            block::LAVA,
            block::SOUL_FIRE,
            block::SWEET_BERRY_BUSH,
            block::CACTUS,
            lit,
        ] {
            grid.0.insert((0, 2, 0), state);
            assert_eq!(stand_near(&grid, AT, true), None, "{state:?}");
        }
        grid.0.insert((0, 2, 0), lit.with(LIT, false).unwrap());
        assert_eq!(stand_near(&grid, AT, true), Some([0.5, 2.4375, 0.5]));

        grid.0.remove(&(0, 2, 0));
        grid.0.insert((0, 1, 0), block::MAGMA_BLOCK);
        assert_eq!(stand_near(&grid, AT, true), None);
        assert_eq!(stand_near(&grid, AT, false), Some([0.5, 2.0, 0.5]));
        grid.0.insert(
            (0, 2, 0),
            block::STONE_SLAB.with_str("type", "bottom").unwrap(),
        );
        assert_eq!(stand_near(&grid, AT, true), Some([0.5, 2.5, 0.5]));
    }

    #[test]
    fn portals_and_gateways_are_unsafe_even_on_the_second_pass() {
        let mut grid = Grid::floor(block::STONE, 1);
        grid.0.insert((0, 3, 0), block::END_PORTAL);
        assert_eq!(stand_near(&grid, AT, false), None);
        grid.0.remove(&(0, 3, 0));
        grid.0.insert((0, 2, 0), block::END_GATEWAY);
        assert_eq!(stand_near(&grid, AT, false), None);
    }

    #[test]
    fn stand_up_position_must_touch_the_world_border_interior() {
        let edge = super::super::WORLD_BORDER as i32;
        let grid = Grid(
            [
                ((edge - 1, 1, 0), block::STONE),
                ((edge, 1, 0), block::STONE),
            ]
            .into(),
        );
        assert!(stand_near(&grid, BlockPos::new(edge - 1, 2, 0), true).is_some());
        assert!(stand_near(&grid, BlockPos::new(edge, 2, 0), true).is_none());
    }
}
