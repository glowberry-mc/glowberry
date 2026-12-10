use std::time::{Duration, Instant};

use patinamc_data::{BlockState, block};

use super::*;
use crate::entity::{mob::test_type, physics::tests::Grid};

const Y: i32 = 80;

#[derive(Default)]
struct Layout {
    grid: Grid,
    revision: u64,
}

impl Layout {
    fn set(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        self.grid.0.insert((x, y, z), state);
        self.revision += 1;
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

    fn navigation_revision(&self) -> u64 {
        self.revision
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
        layout.revision += 1;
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
