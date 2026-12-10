use std::time::{Duration, Instant};

use slabmc_data::{BlockState, block};

use super::*;
use crate::entity::{
    mob::test_type,
    physics::{ChangeLog, TerrainChange, TerrainChanges, tests::Grid},
};

const Y: i32 = 80;

#[derive(Default)]
struct Layout {
    grid: Grid,
    path_changes: ChangeLog,
    surface_changes: ChangeLog,
}

impl Layout {
    fn set(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        let pos = BlockPos::new(x, y, z);
        let old = self.grid.block(pos);
        self.grid.0.insert((x, y, z), state);
        if old != state {
            if old.data().collision != state.data().collision {
                self.path_changes.push(TerrainChange::Block(pos));
            }
            if surface_changed(old, state) {
                self.surface_changes.push(TerrainChange::Block(pos));
            }
        }
    }

    fn platform() -> Self {
        let mut layout = Self::default();
        for x in 0..16 {
            for z in 0..16 {
                layout.set(x, Y - 1, z, block::STONE);
            }
        }
        layout
    }
}

impl Terrain for Layout {
    fn block(&self, pos: BlockPos) -> BlockState {
        self.grid.block(pos)
    }

    fn path_revision(&self) -> u64 {
        self.path_changes.revision()
    }

    fn path_changes_since(&self, since: u64) -> TerrainChanges<'_> {
        self.path_changes.since(since)
    }

    fn surface_revision(&self) -> u64 {
        self.surface_changes.revision()
    }

    fn surface_changes_since(&self, since: u64) -> TerrainChanges<'_> {
        self.surface_changes.since(since)
    }
}

fn pig() -> Mob {
    let mut pig = Mob::new(test_type("pig"), 1, [2.5, f64::from(Y), 8.5]);
    pig.on_ground = true;
    pig
}

fn route(finder: &mut SearchScratch, map: &Layout, target: BlockPos, reach: u32) -> Vec<BlockPos> {
    route_for(&pig(), finder, map, target, reach)
}

fn route_for(
    pig: &Mob,
    finder: &mut SearchScratch,
    map: &Layout,
    target: BlockPos,
    reach: u32,
) -> Vec<BlockPos> {
    let mut view = finder.view(map);
    let start = pig.ty.navigation.start(&mut view, pig).unwrap();
    let (end, _) = finder.search(
        map,
        pig,
        start,
        &[target],
        16.0,
        (reach != 0).then_some(reach),
    );
    let mut route = Vec::new();
    if let Some(mut at) = end {
        loop {
            let node = &finder.nodes[at];
            route.push(node.pos);
            if node.parent == at {
                break;
            }
            at = node.parent;
        }
    }
    route.reverse();
    route
}

/// The fixtures also run through tools/path-probe against the 26.3 server.
#[test]
fn solid_wall_and_closed_door_require_a_detour_open_door_allows_passage() {
    let mut map = Layout::platform();
    let mut finder = SearchScratch::default();
    let target = BlockPos::new(11, Y, 8);
    for z in 6..=10 {
        for y in Y..=Y + 1 {
            map.set(7, y, z, block::STONE);
        }
    }
    let check_detour = |finder: &mut SearchScratch, map: &Layout| {
        let route = route(finder, map, target, 1);
        assert!(manhattan(*route.last().unwrap(), target) <= 1);
        let crossing = route.iter().find(|node| node.x == 7).unwrap();
        assert!(crossing.z < 6 || crossing.z > 10, "{route:?}");
    };
    check_detour(&mut finder, &map);
    for (y, half) in [(Y, "lower"), (Y + 1, "upper")] {
        let door = format!("oak_door[half={half},open=false]").parse().unwrap();
        map.set(7, y, 8, door);
    }
    check_detour(&mut finder, &map);
    for (y, half) in [(Y, "lower"), (Y + 1, "upper")] {
        let door = format!("oak_door[half={half},open=true]").parse().unwrap();
        map.set(7, y, 8, door);
    }
    assert_eq!(
        route(&mut finder, &map, target, 0),
        (2..=11).map(|x| BlockPos::new(x, Y, 8)).collect::<Vec<_>>()
    );
}

/// Vanilla's villagers path through doors they can open by hand, but not
/// iron ones.
#[test]
fn villagers_walk_through_wooden_doors_but_not_iron() {
    let mut map = Layout::platform();
    let mut finder = SearchScratch::default();
    let mut villager = Mob::new(test_type("villager"), 1, [2.5, f64::from(Y), 8.5]);
    villager.on_ground = true;
    let target = BlockPos::new(11, Y, 8);
    for z in 6..=10 {
        for y in Y..=Y + 1 {
            map.set(7, y, z, block::STONE);
        }
    }
    for (y, half) in [(Y, "lower"), (Y + 1, "upper")] {
        let door = format!("oak_door[half={half},open=false]").parse().unwrap();
        map.set(7, y, 8, door);
    }
    let straight: Vec<_> = (2..=11).map(|x| BlockPos::new(x, Y, 8)).collect();
    assert_eq!(route_for(&villager, &mut finder, &map, target, 0), straight);
    for (y, half) in [(Y, "lower"), (Y + 1, "upper")] {
        let door = format!("iron_door[half={half},open=false]")
            .parse()
            .unwrap();
        map.set(7, y, 8, door);
    }
    let route = route_for(&villager, &mut finder, &map, target, 1);
    let crossing = route.iter().find(|node| node.x == 7).unwrap();
    assert!(crossing.z < 6 || crossing.z > 10, "{route:?}");
}

#[test]
fn a_path_that_stops_at_a_wall_cannot_claim_a_bed() {
    let mut map = Layout::platform();
    let mut finder = SearchScratch::default();
    let mut villager = Mob::new(test_type("villager"), 1, [2.5, f64::from(Y), 8.5]);
    villager.on_ground = true;
    let bed = BlockPos::new(12, Y, 8);
    map.set(11, Y, 8, "red_bed[facing=east,part=foot]".parse().unwrap());
    map.set(12, Y, 8, "red_bed[facing=east,part=head]".parse().unwrap());
    for z in 0..16 {
        for y in Y..=Y + 1 {
            map.set(7, y, z, block::STONE);
        }
    }
    assert!(!finder.can_reach_place(&map, &villager, bed));
    map.set(7, Y, 8, block::AIR);
    map.set(7, Y + 1, 8, block::AIR);
    assert!(finder.can_reach_place(&map, &villager, bed));
}

#[test]
fn pigs_plan_for_steps_and_three_block_drops() {
    let mut finder = SearchScratch::default();
    let mut map = Layout::platform();
    map.set(4, Y, 8, block::STONE);
    assert_eq!(
        route(&mut finder, &map, BlockPos::new(4, Y + 1, 8), 0),
        [
            BlockPos::new(2, Y, 8),
            BlockPos::new(3, Y, 8),
            BlockPos::new(4, Y + 1, 8)
        ]
    );
    map.set(4, Y, 8, block::AIR);
    for drop in [3, 4] {
        for x in 6..16 {
            for z in 0..16 {
                map.set(x, Y - 1, z, block::AIR);
                map.set(x, Y - drop, z, block::AIR);
                map.set(x, Y - drop - 1, z, block::STONE);
            }
        }
        let target = BlockPos::new(8, Y - drop, 8);
        let route = route(&mut finder, &map, target, 0);
        if drop == 3 {
            assert_eq!(route.last().copied(), Some(target));
            assert!(route.iter().any(|p| p.y == Y - 3));
        } else {
            assert!(route.is_empty(), "{route:?}");
        }
    }
}

#[test]
fn movement_reaches_a_raised_platform() {
    let mut map = Layout::platform();
    for x in 4..9 {
        for z in 6..11 {
            map.set(x, Y, z, block::STONE);
        }
    }
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let target = Target {
        feet: [7.5, f64::from(Y + 1), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Breed),
    };
    for _ in 0..100 {
        let step = mob.navigate(&map, &mut finder, Some(&target), &mut rng);
        mob.tick(&map, Some(&target), step, &mut rng);
    }
    assert!(
        mob.pos[0] > 6.0 && (mob.pos[1] - f64::from(Y + 1)).abs() < 0.01,
        "{:?}",
        mob.pos
    );
}

#[test]
fn route_is_rechecked_when_the_floor_is_removed() {
    let mut map = Layout::platform();
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let target = Target {
        feet: [8.5, f64::from(Y), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Breed),
    };
    let step = mob
        .navigate(&map, &mut finder, Some(&target), &mut rng)
        .unwrap();
    assert_eq!(step.point, [3.5, f64::from(Y), 8.5]);
    for x in 3..8 {
        for z in 0..16 {
            map.set(x, Y - 1, z, block::AIR);
        }
    }
    for _ in 0..130 {
        let step = mob.navigate(&map, &mut finder, Some(&target), &mut rng);
        mob.tick(&map, Some(&target), step, &mut rng);
    }
    assert_eq!(mob.pos, [2.5, f64::from(Y), 8.5]);
}

#[test]
#[ignore = "release-mode timing for exhausted navigation searches"]
fn exhausted_ground_search_benchmark() {
    let mut layout = Layout::default();
    for x in -16..=17 {
        for z in -16..=32 {
            layout.set(x, Y - 1, z, block::STONE);
            if x == 7 {
                layout.set(x, Y, z, block::STONE);
                layout.set(x, Y + 1, z, block::STONE);
            }
        }
    }
    let mut finder = SearchScratch::default();
    let mut maximum = Duration::ZERO;
    let pig = pig();
    let mut rng = Rng::seeded(42);
    // The goal is a few blocks away across a wall longer than the search range.
    // Force a cold terrain cache each time, as after a block change.
    for _ in 0..300 {
        layout.surface_changes.invalidate_all();
        let start = Instant::now();
        finder.find(
            &layout,
            &pig,
            Intent::Tempt,
            Some(BlockPos::new(10, Y, 8)),
            &mut rng,
        );
        maximum = maximum.max(start.elapsed());
    }
    assert_eq!(finder.most_expanded, 255);
    eprintln!(
        "exhausted search: {} nodes, slowest {:?} with a cold cache",
        finder.most_expanded, maximum
    );
}

#[test]
fn path_layout_stays_compact() {
    assert_eq!(std::mem::size_of::<Path>(), 64);
}

#[test]
fn path_recompute_matches_vanilla_probe() {
    use crate::{
        config::{Config, LevelType},
        world::World,
    };

    // When SLABMC_PATH_TRACE points at a `tools/mob-probe/run.sh <dir> path`
    // dump, verify our first recompute tick and detour/chasm outcome against it.
    let expected: HashMap<String, (Option<usize>, bool, bool)> =
        std::env::var_os("SLABMC_PATH_TRACE")
            .map(|path| {
                let text = std::fs::read_to_string(path).unwrap();
                assert!(!text.is_empty(), "empty vanilla path trace");
                let mut map = HashMap::new();
                for line in text.lines() {
                    let Some(rest) = line.strip_prefix("result ") else {
                        continue;
                    };
                    let mut parts = rest.split_whitespace();
                    let name = parts.next().unwrap().to_owned();
                    let mut first_tick = None;
                    let mut detoured = false;
                    let mut fell = false;
                    for token in parts {
                        if let Some(ticks) = token.strip_prefix("ticks=[") {
                            let first = ticks.trim_end_matches(']').split(',').next().unwrap_or("");
                            first_tick = first.trim().parse::<usize>().ok();
                        } else if let Some(val) = token.strip_prefix("detoured=") {
                            detoured = val == "true";
                        } else if let Some(val) = token.strip_prefix("fell=") {
                            fell = val == "true";
                        }
                    }
                    map.insert(name, (first_tick, detoured, fell));
                }
                map
            })
            .unwrap_or_default();

    let dir = std::env::temp_dir().join(format!("slabmc-path-probe-{}", uuid::Uuid::new_v4()));
    let config = Config {
        world: dir.clone(),
        level_type: LevelType::Flat,
        seed: Some(42),
        online_mode: false,
        ..Config::default()
    };
    let mut world = World::open(&config).unwrap();
    for cx in -1..=3 {
        for cz in 0..=1 {
            let pos = ChunkPos { x: cx, z: cz };
            let deadline = Instant::now() + Duration::from_secs(5);
            while world.chunk(pos).is_none() {
                assert!(Instant::now() < deadline, "waiting for {pos:?}");
                std::thread::sleep(Duration::from_millis(1));
                world.tick();
            }
        }
    }

    let lower_closed: BlockState = "oak_door[half=lower,open=false]".parse().unwrap();
    let upper_closed: BlockState = "oak_door[half=upper,open=false]".parse().unwrap();
    let lower_open: BlockState = "oak_door[half=lower,open=true]".parse().unwrap();
    let upper_open: BlockState = "oak_door[half=upper,open=true]".parse().unwrap();
    let leaves1: BlockState = "oak_leaves[distance=1,persistent=true]".parse().unwrap();
    let leaves2: BlockState = "oak_leaves[distance=2,persistent=true]".parse().unwrap();

    for (scenario, want_tick, want_detour, want_fell) in [
        ("wall_late", Some(25), true, false),
        ("wall_early", Some(5), true, false),
        ("floor_removed", Some(25), false, false),
        ("door_closed", Some(25), true, false),
        ("door_opened", Some(25), false, false),
        ("shortcut_wall", Some(25), false, false),
        ("cosmetic_same_class", None, false, false),
        ("far_solid", None, false, false),
        ("near_fire", None, false, false),
        ("near_water", None, false, false),
        ("near_lava", None, false, false),
        ("near_cactus", Some(25), true, false),
    ] {
        for x in -2..=44 {
            for z in 0..=16 {
                for dy in -5..=2 {
                    world.set_block(
                        BlockPos::new(x, Y + dy, z),
                        if dy == -1 { block::STONE } else { block::AIR },
                    );
                }
            }
        }
        if matches!(scenario, "door_closed" | "door_opened" | "shortcut_wall") {
            let (z_min, z_max) = if scenario == "door_closed" {
                (6, 10)
            } else {
                (5, 11)
            };
            for z in z_min..=z_max {
                world.set_block(BlockPos::new(10, Y, z), block::STONE);
                world.set_block(BlockPos::new(10, Y + 1, z), block::STONE);
            }
            if scenario == "door_closed" {
                world.set_block(BlockPos::new(10, Y, 8), lower_open);
                world.set_block(BlockPos::new(10, Y + 1, 8), upper_open);
            } else if scenario == "door_opened" {
                world.set_block(BlockPos::new(10, Y, 8), lower_closed);
                world.set_block(BlockPos::new(10, Y + 1, 8), upper_closed);
            }
        }
        if scenario == "cosmetic_same_class" {
            world.set_block(BlockPos::new(8, Y, 7), leaves1);
        }

        let mut mob = pig();
        mob.ticks = 25;
        let mut finder = SearchScratch::default();
        let mut rng = Rng::seeded(42);
        let target = Target {
            feet: [14.5, f64::from(Y), 8.5],
            eyes: None,
            pursuit: Some(Pursuit::Breed),
        };
        let _ = mob.navigate(&world, &mut finder, Some(&target), &mut rng);
        let mut last_path = mob.path.as_ref().map(|p| (p.nodes.as_ptr(), p.nodes.len()));
        let mut recompute_ticks = Vec::new();
        let mut detoured = false;
        let mut fell = false;

        for t in 1..=160 {
            match scenario {
                "wall_late" if t == 25 => {
                    for z in 6..=10 {
                        world.set_block(BlockPos::new(10, Y, z), block::STONE);
                        world.set_block(BlockPos::new(10, Y + 1, z), block::STONE);
                    }
                }
                "wall_early" if t == 5 => {
                    for z in 6..=10 {
                        world.set_block(BlockPos::new(8, Y, z), block::STONE);
                        world.set_block(BlockPos::new(8, Y + 1, z), block::STONE);
                    }
                }
                "floor_removed" if t == 25 => {
                    for x in 9..=12 {
                        for z in 0..=16 {
                            world.set_block(BlockPos::new(x, Y - 1, z), block::AIR);
                        }
                    }
                }
                "door_closed" if t == 25 => {
                    world.set_block(BlockPos::new(10, Y, 8), lower_closed);
                    world.set_block(BlockPos::new(10, Y + 1, 8), upper_closed);
                }
                "door_opened" if t == 25 => {
                    world.set_block(BlockPos::new(10, Y, 8), lower_open);
                    world.set_block(BlockPos::new(10, Y + 1, 8), upper_open);
                }
                "shortcut_wall" if t == 25 => {
                    world.set_block(BlockPos::new(10, Y, 8), block::AIR);
                    world.set_block(BlockPos::new(10, Y + 1, 8), block::AIR);
                }
                "cosmetic_same_class" if (22..=45).contains(&t) => {
                    world.set_block(
                        BlockPos::new(9, Y - 1, 8),
                        if t % 2 == 0 {
                            block::COBBLESTONE
                        } else {
                            block::STONE
                        },
                    );
                    world.set_block(
                        BlockPos::new(10, Y - 1, 8),
                        if t % 2 == 0 {
                            block::DIRT
                        } else {
                            block::GRASS_BLOCK
                        },
                    );
                    world.set_block(
                        BlockPos::new(11, Y, 8),
                        if t % 2 == 0 {
                            block::SHORT_GRASS
                        } else {
                            block::AIR
                        },
                    );
                    world.set_block(
                        BlockPos::new(8, Y, 7),
                        if t % 2 == 0 { leaves2 } else { leaves1 },
                    );
                }
                "far_solid" if (22..=45).contains(&t) => {
                    world.set_block(
                        BlockPos::new(40, Y, 8),
                        if t % 2 == 0 { block::STONE } else { block::AIR },
                    );
                    world.set_block(
                        BlockPos::new(40, Y + 1, 8),
                        if t % 2 == 0 { block::STONE } else { block::AIR },
                    );
                }
                "near_fire" if t == 25 => {
                    world.set_block(BlockPos::new(10, Y, 8), block::FIRE);
                }
                "near_water" if t == 25 => {
                    world.set_block(BlockPos::new(10, Y, 8), block::WATER);
                }
                "near_lava" if t == 25 => {
                    world.set_block(BlockPos::new(10, Y, 8), block::LAVA);
                }
                "near_cactus" if t == 25 => {
                    world.set_block(BlockPos::new(10, Y - 1, 8), block::SAND);
                    world.set_block(BlockPos::new(10, Y, 8), block::CACTUS);
                }
                _ => {}
            }
            let step = mob.navigate(&world, &mut finder, Some(&target), &mut rng);
            let now_path = mob.path.as_ref().map(|p| (p.nodes.as_ptr(), p.nodes.len()));
            if now_path != last_path && now_path.is_some() {
                recompute_ticks.push(t);
                last_path = now_path;
            }
            mob.tick(&world, Some(&target), step, &mut rng);
            if (mob.pos[2] - 8.5).abs() > 1.5 {
                detoured = true;
            }
            if mob.pos[1] < f64::from(Y) - 0.5 {
                fell = true;
            }
        }
        let (want_tick, want_detour, want_fell) =
            expected
                .get(scenario)
                .copied()
                .unwrap_or((want_tick, want_detour, want_fell));
        assert_eq!(
            recompute_ticks.first().copied(),
            want_tick,
            "{scenario}: recompute ticks {recompute_ticks:?}"
        );
        assert_eq!(detoured, want_detour, "{scenario}: detoured");
        assert_eq!(fell, want_fell, "{scenario}: fell");
        if scenario == "cosmetic_same_class" {
            assert_eq!(finder.cells.full_clears, 0, "{scenario}: cache cleared");
        }
    }

    world.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn path_recompute_honours_twenty_tick_cooldown() {
    let mut map = Layout::platform();
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let target = Target {
        feet: [14.5, f64::from(Y), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Breed),
    };
    let _ = mob.navigate(&map, &mut finder, Some(&target), &mut rng);
    let mut last = mob.path.as_ref().map(|p| (p.nodes.as_ptr(), p.nodes.len()));
    let mut recomputes = Vec::new();
    for t in 1..=60 {
        if t == 10 {
            map.set(10, Y, 8, block::STONE);
            map.set(10, Y + 1, 8, block::STONE);
        }
        if t == 12 {
            map.set(10, Y, 7, block::STONE);
            map.set(10, Y + 1, 7, block::STONE);
            map.set(10, Y, 9, block::STONE);
            map.set(10, Y + 1, 9, block::STONE);
        }
        let step = mob.navigate(&map, &mut finder, Some(&target), &mut rng);
        let now = mob.path.as_ref().map(|p| (p.nodes.as_ptr(), p.nodes.len()));
        if now != last && now.is_some() {
            recomputes.push(t);
            last = now;
        }
        mob.tick(&map, Some(&target), step, &mut rng);
    }
    // First edit recomputes immediately at tick 10; the edit at tick 12 waits
    // until more than 20 ticks after tick 10 (tick 31).
    assert_eq!(recomputes, vec![10, 31]);
}

#[test]
fn chunk_boundaries_only_invalidate_nearby_paths_and_cells() {
    let mut map = Layout::platform();
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let target = Target {
        feet: [14.5, f64::from(Y), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Breed),
    };
    let _ = mob.navigate(&map, &mut finder, Some(&target), &mut rng);

    // Distant chunk load/unload must neither flag recompute nor wipe the cache.
    map.path_changes
        .push(TerrainChange::Chunk(ChunkPos { x: 8, z: 8 }));
    map.surface_changes
        .push(TerrainChange::Chunk(ChunkPos { x: 8, z: 8 }));
    mob.path.as_mut().unwrap().observe_changes(&map, mob.pos);
    assert!(!mob.path.as_ref().unwrap().recompute);
    let _ = finder.view(&map);
    assert_eq!(finder.cells.full_clears, 0);

    // Adjacent chunk touching the path area flags recompute without a full clear.
    map.path_changes
        .push(TerrainChange::Chunk(ChunkPos { x: 1, z: 0 }));
    map.surface_changes
        .push(TerrainChange::Chunk(ChunkPos { x: 1, z: 0 }));
    mob.path.as_mut().unwrap().observe_changes(&map, mob.pos);
    assert!(mob.path.as_ref().unwrap().recompute);
    let _ = finder.view(&map);
    assert_eq!(finder.cells.full_clears, 0);
}

#[test]
fn surface_cache_updates_incrementally_without_wiping_distant_entries() {
    let mut map = Layout::platform();
    for x in 16..32 {
        for z in 0..16 {
            map.set(x, Y - 1, z, block::STONE);
        }
    }
    let mut finder = SearchScratch::default();
    let near = BlockPos::new(5, Y, 8);
    let hazard = BlockPos::new(6, Y, 8);
    {
        let mut view = finder.view(&map);
        assert_eq!(view.surface(near), ground::Surface::Ground);
        assert_eq!(
            view.surface(BlockPos::new(24, Y, 8)),
            ground::Surface::Ground
        );
    }
    let before_path_rev = map.path_revision();
    // Fire changes the pathfinding surface (and adjacent ground hazard) but not
    // the collision shape, so paths ignore it while the surface cache updates.
    map.set(hazard.x, hazard.y, hazard.z, block::FIRE);
    assert_eq!(map.path_revision(), before_path_rev);
    {
        let mut view = finder.view(&map);
        assert_eq!(view.surface(hazard), ground::Surface::Burning);
        assert_eq!(view.surface(near), ground::Surface::FireEdge);
    }
    assert_eq!(finder.cells.full_clears, 0);

    // Same collision and same surface: neither revision advances.
    let path_rev = map.path_revision();
    let surface_rev = map.surface_revision();
    map.set(5, Y - 1, 8, block::COBBLESTONE);
    assert_eq!(map.path_revision(), path_rev);
    assert_eq!(map.surface_revision(), surface_rev);
}
