use crate::world::wait::Wait;
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use glowberry_data::{BlockState, block};

use super::*;
use crate::entity::{
    mob::test_type,
    physics::{ChangeLog, TerrainChange, TerrainChanges, tests::Grid},
};

const Y: i32 = 80;

#[derive(Default)]
struct Layout {
    grid: Grid,
    unloaded: HashSet<ChunkPos>,
    path_changes: ChangeLog,
    surface_changes: ChangeLog,
    time: i64,
    night: bool,
}

impl Layout {
    fn set(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        let pos = BlockPos::new(x, y, z);
        let old = self.grid.block(pos);
        self.grid.0.insert((x, y, z), state);
        if old != state {
            if self.path_changes.is_watching() && old.data().collision != state.data().collision {
                self.path_changes.push(TerrainChange::Block(pos), self.time);
            }
            if self.surface_changes.is_watching() && surface_changed(old, state) {
                self.surface_changes
                    .push(TerrainChange::Block(pos), self.time);
            }
        }
    }

    fn platform() -> Self {
        let mut layout = Self {
            time: 25,
            ..Self::default()
        };
        for x in 0..16 {
            for z in 0..16 {
                layout.set(x, Y - 1, z, block::STONE);
            }
        }
        layout
    }
}

impl Terrain for Layout {
    fn bright_outside(&self) -> bool {
        !self.night
    }

    fn block(&self, pos: BlockPos) -> BlockState {
        self.grid.block(pos)
    }

    fn is_loaded(&self, pos: ChunkPos) -> bool {
        !self.unloaded.contains(&pos)
    }

    fn game_time(&self) -> i64 {
        self.time
    }

    fn path_revision(&self) -> u64 {
        self.path_changes.watch();
        self.path_changes.revision()
    }

    fn path_changes_since(&self, since: u64) -> TerrainChanges<'_> {
        self.path_changes.since(since)
    }

    fn surface_revision(&self) -> u64 {
        self.surface_changes.watch();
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
        (16.0, 256),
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
fn blocked_places_agree_with_a_full_search_even_when_stranded() {
    let mut map = Layout::platform();
    let place = BlockPos::new(4, Y, 8);
    map.set(4, Y, 8, block::FIRE);
    for (x, z) in [(3, 8), (5, 8), (4, 7), (4, 9)] {
        map.set(x, Y, z, block::LAVA);
    }

    let mut finder = SearchScratch::default();
    let mut check = |map: &Layout, x, y, expected| {
        let mut mob = Mob::new(test_type("villager"), 1, [x, f64::from(y), 8.5]);
        mob.on_ground = true;
        let mut reference = SearchScratch::default();
        let mut view = reference.view(map);
        let nav = mob.ty.navigation;
        let start = nav.start(&mut view, &mob).unwrap();
        let target = nav.project(&mut view, place).unwrap();
        let (end, _) = reference.search(map, &mob, start, &[target], (48.0, 768), Some(1));
        let reached = end.is_some_and(|i| manhattan(reference.nodes[i].pos, target) <= 1);
        assert_eq!(reached, expected);
        assert_eq!(finder.can_reach_place(map, &mob, place), reached);
    };

    check(&map, 2.5, Y, false);
    // A stranded villager can step into another lava cell or already be there.
    map.set(2, Y, 8, block::LAVA);
    check(&map, 2.5, Y, true);
    check(&map, 3.5, Y, true);
    // The same approach opens for an ordinary landing and a three-block drop.
    map.set(2, Y, 8, block::STONE);
    map.set(3, Y, 8, block::AIR);
    check(&map, 2.5, Y + 1, true);
    map.set(2, Y + 2, 8, block::STONE);
    check(&map, 2.5, Y + 3, true);
}

#[test]
fn swimming_routes_match_vanilla() {
    let Some(file) = std::env::var_os("GLOWBERRY_SWIMMING_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(file).unwrap();
    let mut pool = Layout::default();
    for x in -12..=12 {
        for z in -12..=12 {
            for y in 110..=130 {
                pool.set(x, y, z, block::WATER);
            }
        }
    }
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let centre = [0.5, 120., 0.5];
    let fish = Mob::new(test_type("cod"), 1, centre);
    let mut steps = [0; 2];
    let mut turns = [0; 2];
    let mut short = [0_i32; 2];
    let mut paths = 0;
    for row in trace
        .lines()
        .filter_map(|line| line.strip_prefix("idle cod "))
    {
        let [_, length, diagonal, gap, x, y, z] = row
            .split_whitespace()
            .map(|v| v.parse::<i32>().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let target = BlockPos::new(x, 120 + y, z);
        let path = finder.find(&pool, &fish, Intent::Stroll, Some(target), &mut rng);
        let mut last = block_at(centre);
        if let Some(path) = path {
            for &node in &path.nodes[1..] {
                let next = BlockPos::from_packed(node);
                steps[0] += 1;
                turns[0] += i32::from(next.x != last.x && next.z != last.z);
                last = next;
            }
        }
        steps[1] += length;
        turns[1] += diagonal;
        short[0] += i32::from(manhattan(last, target) > 1);
        short[1] += i32::from(gap > 1);
        paths += 1;
    }
    assert!(paths >= 200);
    assert_eq!(steps[0], steps[1]);
    assert_eq!(turns[0], turns[1]);
    assert_eq!(short[0], short[1]);
    assert!(finder.most_expanded < 256);
    for name in ["tadpole", "axolotl"] {
        let prefix = format!("idle {name} ");
        let mut recorded = vec![];
        let mut actual = vec![];
        for (id, row) in trace
            .lines()
            .filter_map(|line| line.strip_prefix(&prefix))
            .enumerate()
        {
            recorded.push(
                row.split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<u32>()
                    .unwrap(),
            );
            let mut mob = Mob::new(test_type(name), id as u128, centre);
            mob.id = id as i32;
            for t in 1..=400 {
                let step = mob.navigate(&pool, &mut finder, None, &mut rng);
                if mob.has_path() {
                    actual.push(t);
                    break;
                }
                mob.tick(&pool, None, step, &mut rng);
            }
        }
        assert_eq!(recorded.len(), 256);
        assert_eq!(actual.len(), recorded.len());
        recorded.sort_unstable();
        actual.sort_unstable();
        assert_eq!(actual[128], recorded[128], "{name}");
        let second_tick = |times: &[u32]| times.iter().filter(|&&t| t == 2).count();
        assert!(
            second_tick(&actual).abs_diff(second_tick(&recorded)) <= 16,
            "{name}"
        );
    }
}

#[test]
fn a_drowned_on_a_lily_pad_can_leave_its_stroll_to_attack() {
    let mut map = Layout::platform();
    map.night = true;
    map.set(2, Y - 1, 8, block::WATER);
    map.set(2, Y, 8, block::LILY_PAD);
    let mut mob = Mob::new(test_type("drowned"), 1, [2.5, f64::from(Y) + 0.09375, 8.5]);
    mob.on_ground = true;
    let mut rng = Rng::seeded(42);
    let mut finder = SearchScratch::default();
    let walk = BlockPos::new(8, Y, 8);
    mob.path = finder.find(&map, &mob, Intent::Stroll, Some(walk), &mut rng);
    assert_eq!(mob.path_target(), Some(walk));
    let target = Target {
        feet: [2.5, f64::from(Y), 4.5],
        eyes: None,
        pursuit: Some(Pursuit::Melee),
    };
    mob.navigate(&map, &mut finder, Some(&target), &mut rng);
    assert_eq!(mob.path_target(), Some(block_at(target.feet)));
}

#[test]
fn a_wide_mob_takes_the_first_step_that_helps() {
    let mut map = Layout::platform();
    map.set(1, Y, 0, block::STONE_SLAB);
    map.set(2, Y, 0, block::STONE);
    let mut horse = Mob::new(test_type("horse"), 1, [0.25, f64::from(Y), 0.5]);
    horse.on_ground = true;
    horse.vel = [1.5, -0.08, 0.];
    horse.tick(&map, None, None, &mut Rng::seeded(42));
    // The swimming probe drives the horse up to a slab and a full block.
    assert!((horse.pos[0] - 1.30176).abs() < 0.00001, "{:?}", horse.pos);
    assert_eq!(horse.pos[1], f64::from(Y) + 0.5);
}

#[test]
fn water_routes_turn_only_between_open_faces() {
    let mut pool = Layout::default();
    for x in 0..3 {
        for z in 0..3 {
            for y in Y - 1..=Y + 1 {
                pool.set(x, y, z, block::WATER);
            }
        }
    }
    let fish = Mob::new(test_type("cod"), 1, [1.5, f64::from(Y), 1.5]);
    let mut finder = SearchScratch::default();
    let start = BlockPos::new(1, Y, 1);
    let end = BlockPos::new(2, Y, 2);
    assert_eq!(route_for(&fish, &mut finder, &pool, end, 0), [start, end]);
    pool.set(1, Y, 2, block::STONE);
    assert_eq!(
        route_for(&fish, &mut finder, &pool, end, 0),
        [start, BlockPos::new(2, Y, 1), end]
    );
    let up = BlockPos::new(2, Y + 1, 1);
    assert_eq!(route_for(&fish, &mut finder, &pool, up, 0).len(), 3);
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
        map.time += 1;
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
fn shore_turns_at_the_cell_centre_even_when_aiming_beyond_it() {
    let Some(file) = std::env::var_os("GLOWBERRY_SHORE_TRACE") else {
        return;
    };
    let map = Layout::platform();
    let mut checked = 0;
    for line in std::fs::read_to_string(file)
        .unwrap()
        .lines()
        .filter(|line| line.starts_with("turn "))
    {
        let ["turn", kind, corner, offset, passed] = *line.split_whitespace().collect::<Vec<_>>()
        else {
            continue;
        };
        let x = 12.5 + offset.parse::<f64>().unwrap();
        let mut mob = Mob::new(test_type(kind), 1, [x, 80., 8.5]);
        mob.on_ground = true;
        let end = BlockPos::new(12, Y, if corner == "true" { 9 } else { 8 });
        let mut path = Path {
            nodes: (8..=end.z)
                .map(|z| BlockPos::new(12, Y, z).packed())
                .collect(),
            target: end,
            checkpoint: [0.; 3],
            revision: 0,
            cursor: 0,
            node_ticks: 0,
            node_timeout: 0,
            progress_ticks: 0,
            goal: Intent::Visit,
        };
        path.follow(&map, &mob, 1.);
        assert_eq!(path.cursor > 0, passed == "true", "{line}");
        checked += 1;
    }
    assert_eq!(checked, 144);
}

const _: () = {
    assert!(size_of::<Path>() <= 56);
    #[cfg(target_pointer_width = "64")]
    assert!(size_of::<Mob>() <= 280);
};

#[test]
fn crossing_lava_in_one_step_still_burns() {
    let mut map = Layout::platform();
    map.set(8, Y, 8, block::LAVA);
    let mut mob = pig();
    mob.pos[0] = 7.5;
    mob.vel[0] = 3.5;
    let turn = mob.tick(&map, None, None, &mut Rng::seeded(42));
    assert_eq!(mob.pos[0], 11.);
    assert_eq!(mob.fire, 300);
    assert!(matches!(
        turn.damage,
        Some((super::super::Hazard::Lava, 4.))
    ));
}

#[derive(Debug)]
struct ProbeResult {
    burns: Vec<(usize, f64, f32)>,
    pos: [f64; 3],
    ticks: Vec<usize>,
    detoured: bool,
    fell: bool,
    done: bool,
}

fn parse_path_trace(path: &std::ffi::OsStr) -> HashMap<String, ProbeResult> {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.is_empty(), "empty vanilla path trace");
    let mut map = HashMap::new();
    let mut burns = Vec::new();
    for line in text.lines() {
        if let Some(burn) = line.trim_start().strip_prefix("burn ") {
            let mut fields = burn.split_whitespace();
            burns.push((
                fields.next().unwrap().parse().unwrap(),
                fields.next().unwrap().parse().unwrap(),
                fields.next().unwrap().parse().unwrap(),
            ));
        }
        let Some(rest) = line.strip_prefix("result ") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let name = parts.next().unwrap().to_owned();
        let mut pos = [0.0; 3];
        let mut ticks = Vec::new();
        let mut detoured = false;
        let mut fell = false;
        let mut done = false;
        // Reassemble tokens because `ticks=[25, 45]` contains a space after commas.
        let rest_after_name = rest.strip_prefix(&name).unwrap().trim();
        if let Some(after_ticks) = rest_after_name.split("ticks=[").nth(1) {
            let list = after_ticks.split(']').next().unwrap_or("");
            for item in list.split(',') {
                if let Ok(tick) = item.trim().parse::<usize>() {
                    ticks.push(tick);
                }
            }
        }
        for token in parts {
            if let Some(coords) = token.strip_prefix("pos=") {
                let nums: Vec<f64> = coords
                    .split(',')
                    .map(|n| n.parse::<f64>().unwrap())
                    .collect();
                assert_eq!(nums.len(), 3, "malformed pos token {token}");
                pos = [nums[0], nums[1], nums[2]];
            } else if let Some(val) = token.strip_prefix("detoured=") {
                detoured = val == "true";
            } else if let Some(val) = token.strip_prefix("fell=") {
                fell = val == "true";
            } else if let Some(val) = token.strip_prefix("done=") {
                done = val == "true";
            }
        }
        map.insert(
            name,
            ProbeResult {
                burns: std::mem::take(&mut burns),
                pos,
                ticks,
                detoured,
                fell,
                done,
            },
        );
    }
    map
}

fn tick_world(world: &mut crate::world::World) {
    world.tick();
}

#[test]
fn path_recompute_matches_vanilla_probe() {
    use crate::{
        block::{BlockWorld, Changes, Rules, flags},
        config::{Config, LevelType},
        world::World,
    };

    // When GLOWBERRY_PATH_TRACE points at a `tools/mob-probe/run.sh <dir> path`
    // dump, compare the full edit-triggered replan sequence and signed final
    // outcomes directly against vanilla.
    let expected = std::env::var_os("GLOWBERRY_PATH_TRACE")
        .map(|path| parse_path_trace(&path))
        .unwrap_or_default();

    let dir = std::env::temp_dir().join(format!("glowberry-path-probe-{}", uuid::Uuid::new_v4()));
    let config = Config {
        world: dir.clone(),
        level_type: LevelType::Flat,
        seed: Some(42),
        online_mode: false,
        inline_io: true,
        ..Config::default()
    };
    let mut world = World::open(&config).unwrap();
    let rules = Rules::vanilla();
    let mut changes = Changes::default();
    for cx in -1..=3 {
        for cz in -1..=2 {
            let pos = ChunkPos { x: cx, z: cz };
            let mut wait = Wait::new("the plot");
            while world.chunk(pos).is_none() {
                wait.on_world(&world);
                world.tick();
            }
        }
    }
    for _ in 0..5 {
        tick_world(&mut world);
    }

    let lower_closed: BlockState = "oak_door[half=lower,open=false]".parse().unwrap();
    let upper_closed: BlockState = "oak_door[half=upper,open=false]".parse().unwrap();
    let lower_open: BlockState = "oak_door[half=lower,open=true]".parse().unwrap();
    let upper_open: BlockState = "oak_door[half=upper,open=true]".parse().unwrap();
    let leaves1: BlockState = "oak_leaves[distance=1,persistent=true]".parse().unwrap();
    let leaves2: BlockState = "oak_leaves[distance=2,persistent=true]".parse().unwrap();

    for (scenario, want_ticks, want_pos, want_detour, want_fell, want_done) in [
        (
            "wall_late",
            &[25usize, 45][..],
            [14.18, 80.00, 8.82],
            true,
            false,
            true,
        ),
        (
            "wall_early",
            &[5, 25][..],
            [13.22, 80.00, 8.75],
            true,
            false,
            true,
        ),
        (
            "floor_removed",
            &[25, 45][..],
            [8.46, 80.00, 8.50],
            false,
            false,
            true,
        ),
        (
            "door_closed",
            &[25, 45][..],
            [14.18, 80.00, 8.82],
            true,
            false,
            true,
        ),
        (
            "door_opened",
            &[25, 45][..],
            [9.55, 80.00, 8.50],
            false,
            false,
            true,
        ),
        (
            "shortcut_wall",
            &[25, 45][..],
            [13.28, 80.00, 8.50],
            false,
            false,
            true,
        ),
        (
            "cosmetic_same_class",
            &[][..],
            [13.28, 80.00, 8.50],
            false,
            false,
            true,
        ),
        (
            "far_solid",
            &[][..],
            [13.28, 80.00, 8.50],
            false,
            false,
            true,
        ),
        (
            "near_fire",
            &[][..],
            [13.28, 80.00, 8.50],
            false,
            false,
            true,
        ),
        (
            "near_water",
            &[][..],
            [13.30, 80.00, 8.50],
            false,
            false,
            true,
        ),
        (
            "near_lava",
            &[][..],
            [10.02, 80.00, 8.50],
            false,
            false,
            false,
        ),
        (
            "near_cactus",
            &[25][..],
            [13.20, 80.00, 8.78],
            true,
            false,
            true,
        ),
    ] {
        // Reset the arena with raw writes so it queues no updates.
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

        // Advance game time 25 ticks so each scenario starts cleanly past the
        // 20-tick cooldown, matching MobProbe.java.
        for _ in 0..25 {
            tick_world(&mut world);
        }

        let mut mob = pig();
        mob.ty = &super::super::vanilla::PATH_PIG;
        let mut finder = SearchScratch::default();
        let mut rng = Rng::seeded(42);
        // Like the probe, issue a single route with reach 1 and no goal to renew it.
        mob.path = finder.find(
            &world,
            &mob,
            Intent::Breed,
            Some(BlockPos::new(14, Y, 8)),
            &mut rng,
        );
        assert!(mob.path.is_some(), "{scenario}: initial route failed");
        let mut recompute_ticks = Vec::new();
        let mut detoured = false;
        let mut fell = false;
        let mut burns = Vec::new();

        let apply_edit =
            |world: &mut World, changes: &mut Changes, pos: BlockPos, state: BlockState| {
                let mut level = BlockWorld::new(world, &rules, changes);
                level.set_block(pos, state, flags::DEFAULT);
            };

        for t in 1..=160 {
            match scenario {
                "wall_late" if t == 25 => {
                    for z in 6..=10 {
                        apply_edit(
                            &mut world,
                            &mut changes,
                            BlockPos::new(10, Y, z),
                            block::STONE,
                        );
                        apply_edit(
                            &mut world,
                            &mut changes,
                            BlockPos::new(10, Y + 1, z),
                            block::STONE,
                        );
                    }
                }
                "wall_early" if t == 5 => {
                    for z in 6..=10 {
                        apply_edit(
                            &mut world,
                            &mut changes,
                            BlockPos::new(8, Y, z),
                            block::STONE,
                        );
                        apply_edit(
                            &mut world,
                            &mut changes,
                            BlockPos::new(8, Y + 1, z),
                            block::STONE,
                        );
                    }
                }
                "floor_removed" if t == 25 => {
                    for x in 9..=12 {
                        for z in 0..=16 {
                            apply_edit(
                                &mut world,
                                &mut changes,
                                BlockPos::new(x, Y - 1, z),
                                block::AIR,
                            );
                        }
                    }
                }
                "door_closed" if t == 25 => {
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y, 8),
                        lower_closed,
                    );
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y + 1, 8),
                        upper_closed,
                    );
                }
                "door_opened" if t == 25 => {
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y, 8),
                        lower_open,
                    );
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y + 1, 8),
                        upper_open,
                    );
                }
                "shortcut_wall" if t == 25 => {
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y, 8),
                        block::AIR,
                    );
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y + 1, 8),
                        block::AIR,
                    );
                }
                "cosmetic_same_class" if (22..=45).contains(&t) => {
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(9, Y - 1, 8),
                        if t % 2 == 0 {
                            block::COBBLESTONE
                        } else {
                            block::STONE
                        },
                    );
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y - 1, 8),
                        if t % 2 == 0 {
                            block::DIRT
                        } else {
                            block::GRASS_BLOCK
                        },
                    );
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(11, Y, 8),
                        if t % 2 == 0 {
                            block::SHORT_GRASS
                        } else {
                            block::AIR
                        },
                    );
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(8, Y, 7),
                        if t % 2 == 0 { leaves2 } else { leaves1 },
                    );
                }
                "far_solid" if (22..=45).contains(&t) => {
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(40, Y, 8),
                        if t % 2 == 0 { block::STONE } else { block::AIR },
                    );
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(40, Y + 1, 8),
                        if t % 2 == 0 { block::STONE } else { block::AIR },
                    );
                }
                "near_fire" if t == 25 => {
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y, 8),
                        block::FIRE,
                    );
                }
                "near_water" if t == 25 => {
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y, 8),
                        block::WATER,
                    );
                }
                "near_lava" if t == 25 => {
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y, 8),
                        block::LAVA,
                    );
                }
                "near_cactus" if t == 25 => {
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y - 1, 8),
                        block::SAND,
                    );
                    apply_edit(
                        &mut world,
                        &mut changes,
                        BlockPos::new(10, Y, 8),
                        block::CACTUS,
                    );
                }
                _ => {}
            }
            tick_world(&mut world);
            let mut step = None;
            if mob.health > 0. {
                if mob.advance_path(&world, &mut finder, &mut rng) {
                    recompute_ticks.push(t);
                }
                step = mob.follow_path(&world, 1.0);
            }
            let result = mob.tick(&world, None, step, &mut rng);
            if let Some((_, amount)) = result.damage
                && mob.hurt(amount, false).is_some()
                && scenario == "near_lava"
            {
                burns.push((t, mob.pos[0], mob.health));
            }
            if (mob.pos[2] - 8.5).abs() > 1.5 {
                detoured = true;
            }
            if mob.pos[1] < f64::from(Y) - 0.5 {
                fell = true;
            }
        }
        let done = mob.path.is_none();
        if scenario == "near_lava" {
            let recorded = [(54, 9.673077, 6.), (64, 9.913270, 2.), (74, 10.013407, 0.)];
            let wanted = expected
                .get(scenario)
                .map(|trace| trace.burns.as_slice())
                .unwrap_or(&recorded);
            assert_eq!(burns.len(), wanted.len(), "lava damage: {burns:?}");
            for (&(tick, x, health), &(time, pos, hp)) in burns.iter().zip(wanted) {
                assert_eq!((tick, health), (time, hp));
                assert!(
                    (x - pos).abs() <= 0.02,
                    "burn {tick}: x {x} vs vanilla {pos}"
                );
            }
        }
        if let Some(vanilla) = expected.get(scenario) {
            assert_eq!(
                recompute_ticks, vanilla.ticks,
                "{scenario}: recompute sequence vs vanilla"
            );
            assert_eq!(detoured, vanilla.detoured, "{scenario}: detoured");
            assert_eq!(fell, vanilla.fell, "{scenario}: fell");
            assert!(
                (mob.pos[1] - vanilla.pos[1]).abs() <= 0.01,
                "{scenario}: y {:.2} vs vanilla {:.2}",
                mob.pos[1],
                vanilla.pos[1]
            );
            assert_eq!(done, vanilla.done, "{scenario}: done");
            assert!(
                (mob.pos[0] - vanilla.pos[0]).abs() <= 0.02,
                "{scenario}: x {:.2} vs vanilla {:.2}",
                mob.pos[0],
                vanilla.pos[0]
            );
            // Glowberry observes the
            // settled wall/closed door at tick 25 (from x=5.54, where the
            // heap breaks south to z=8.82) rather than vanilla's mid-batch
            // hook on block 1 of the edit (which routes straight until
            // tick 45 at x=8.42, where the heap breaks north to z=8.18).
            if matches!(scenario, "wall_late" | "door_closed") {
                assert!(
                    (mob.pos[2] - want_pos[2]).abs() <= 0.02,
                    "{scenario}: signed z {:.2} vs expected {:.2} (vanilla {:.2})",
                    mob.pos[2],
                    want_pos[2],
                    vanilla.pos[2]
                );
            } else {
                assert!(
                    (mob.pos[2] - vanilla.pos[2]).abs() <= 0.02,
                    "{scenario}: z {:.2} vs vanilla {:.2}",
                    mob.pos[2],
                    vanilla.pos[2]
                );
            }
        } else {
            assert_eq!(
                recompute_ticks.as_slice(),
                want_ticks,
                "{scenario}: recompute ticks"
            );
            assert_eq!(detoured, want_detour, "{scenario}: detoured");
            assert_eq!(fell, want_fell, "{scenario}: fell");
            assert_eq!(done, want_done, "{scenario}: done");
            for (axis, name) in [(0, "x"), (1, "y"), (2, "z")] {
                assert!(
                    (mob.pos[axis] - want_pos[axis]).abs() <= 0.02,
                    "{scenario}: {name} {:.2} vs expected {:.2}",
                    mob.pos[axis],
                    want_pos[axis]
                );
            }
        }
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
    map.time = 0;
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let target = Target {
        feet: [14.5, f64::from(Y), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Breed),
    };
    let _ = mob.navigate(&map, &mut finder, Some(&target), &mut rng);

    // In the first 20 ticks of a new world (game_time <= 20), an edit queues a
    // delayed replan until game_time exceeds 20 (tick 21), matching vanilla.
    map.time = 5;
    map.set(10, Y, 8, block::STONE);
    map.set(10, Y + 1, 8, block::STONE);
    let mut recomputes = Vec::new();
    for t in 5..=25 {
        map.time = t;
        if mob.advance_path(&map, &mut finder, &mut rng) {
            recomputes.push(t);
        }
        let step = mob.follow_path(&map, 1.0);
        mob.tick(&map, Some(&target), step, &mut rng);
    }
    assert_eq!(recomputes, vec![21]);

    // A second edit within 20 game ticks waits until > 20 ticks after tick 21,
    // even when the mob itself skips ticks while level game time advances.
    map.time = 27;
    map.set(10, Y, 7, block::STONE);
    map.set(10, Y + 1, 7, block::STONE);
    assert!(!mob.advance_path(&map, &mut finder, &mut rng));
    // Skip 14 ticks without ticking the mob: game_time = 41 (41 - 21 == 20).
    map.time = 41;
    assert!(!mob.advance_path(&map, &mut finder, &mut rng));
    // One tick later: game_time = 42 (42 - 21 == 21 > 20).
    map.time = 42;
    assert!(mob.advance_path(&map, &mut finder, &mut rng));
}

#[test]
fn same_tick_multiple_relevant_edits_queue_delayed_replan() {
    let mut map = Layout::platform();
    map.time = 100;
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let destination = BlockPos::new(14, Y, 8);
    mob.path = finder.find(&map, &mob, Intent::Breed, Some(destination), &mut rng);

    // One relevant edit plus a distant irrelevant edit in the same tick:
    // replans once immediately and does not queue a delayed replan.
    map.set(10, Y, 8, block::STONE);
    map.set(40, Y, 8, block::STONE);
    map.time = 101;
    assert!(mob.advance_path(&map, &mut finder, &mut rng));
    assert_eq!(mob.nav_replan_at, 100);
    assert_eq!(mob.pending_replan(), None);
    map.time = 121;
    assert!(!mob.advance_path(&map, &mut finder, &mut rng));

    // Two relevant edits in the same tick (with a distant edit between them):
    // replans immediately, stamps the edit tick, carries stuck progress, and
    // queues a delayed replan that fires once > 20 ticks have elapsed.
    mob.path.as_mut().unwrap().progress_ticks = 37;
    map.time = 130;
    map.set(9, Y, 8, block::STONE);
    map.set(40, Y, 8, block::AIR);
    map.set(9, Y + 1, 8, block::STONE);
    map.time = 131;
    assert!(mob.advance_path(&map, &mut finder, &mut rng));
    assert_eq!(mob.nav_replan_at, 130);
    assert_eq!(mob.pending_replan(), Some((destination, Intent::Breed)));
    assert_eq!(mob.path.as_ref().unwrap().progress_ticks, 37);

    // At time 150 (150 - 130 == 20), cooldown has not yet elapsed.
    map.time = 150;
    assert!(!mob.advance_path(&map, &mut finder, &mut rng));
    // At time 151 (151 - 130 == 21 > 20), the delayed replan fires.
    map.time = 151;
    assert!(mob.advance_path(&map, &mut finder, &mut rng));
    assert_eq!(mob.nav_replan_at, 151);
    assert_eq!(mob.pending_replan(), None);
    assert_eq!(mob.path.as_ref().unwrap().progress_ticks, 37);

    // Stepping out of the new route's first cell doesn't start the clock again.
    mob.follow_path(&map, 1.0);
    let path = mob.path.as_ref().unwrap();
    assert_eq!((path.cursor, path.progress_ticks), (1, 38));
}

#[test]
fn delayed_replan_survives_route_ending_before_cooldown() {
    let mut map = Layout::platform();
    map.time = 100;
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let destination = BlockPos::new(14, Y, 8);
    // Block x=5 across the platform so the first replan produces a short
    // partial path that ends before the 20-tick cooldown elapses.
    mob.path = finder.find(&map, &mob, Intent::Breed, Some(destination), &mut rng);
    for z in 0..16 {
        map.set(5, Y, z, block::STONE);
        map.set(5, Y + 1, z, block::STONE);
    }
    // Immediate replan at time 100 yields a short partial route to x=4.
    assert!(mob.advance_path(&map, &mut finder, &mut rng));
    assert!(mob.path.is_some());

    // At time 105, open the wall at z=8: within cooldown, so queued as pending.
    map.time = 105;
    map.set(5, Y, 8, block::AIR);
    map.set(5, Y + 1, 8, block::AIR);
    assert!(!mob.advance_path(&map, &mut finder, &mut rng));
    assert!(mob.pending_replan().is_some());

    // Walk until the partial route finishes before time 121.
    let mut route_ended_at = None;
    for t in 106..=120 {
        map.time = t;
        assert!(!mob.advance_path(&map, &mut finder, &mut rng));
        let step = mob.follow_path(&map, 1.0);
        if mob.path.is_none() && route_ended_at.is_none() {
            route_ended_at = Some(t);
        }
        mob.tick(&map, None, step, &mut rng);
    }
    assert!(
        route_ended_at.is_some(),
        "partial route should finish before cooldown expires"
    );
    assert!(mob.path.is_none());
    assert_eq!(mob.pending_replan(), Some((destination, Intent::Breed)));

    // At time 121 (121 - 100 > 20), the pending replan fires to the saved
    // destination even though the partial route already ended.
    map.time = 121;
    assert!(mob.advance_path(&map, &mut finder, &mut rng));
    let route = mob.path.as_ref().expect("delayed replan produced route");
    assert_eq!(route.target, destination);
    let end = BlockPos::from_packed(*route.nodes.last().unwrap());
    assert!(manhattan(end, destination) <= 1, "end={end:?}");
}

#[test]
fn navigate_keeps_delayed_replan_across_same_goal_replacement_route() {
    let mut map = Layout::platform();
    map.time = 99;
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let destination = BlockPos::new(14, Y, 8);
    let breed = Target {
        feet: [14.5, f64::from(Y), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Breed),
    };
    // Run two initial ticks so living physics settles `on_ground` before edits.
    for t in 99..=100 {
        map.time = t;
        let step = mob.navigate(&map, &mut finder, Some(&breed), &mut rng);
        assert!(mob.path.is_some());
        mob.tick(&map, Some(&breed), step, &mut rng);
    }

    // Put a near wall at x=5 and a second wall at x=8 across the platform.
    // Tick 101 triggers an immediate replan to a short partial route ending at
    // x=4 and starts the 20-tick level-time cooldown.
    map.time = 101;
    for z in 0..16 {
        map.set(5, Y, z, block::STONE);
        map.set(5, Y + 1, z, block::STONE);
        map.set(8, Y, z, block::STONE);
        map.set(8, Y + 1, z, block::STONE);
    }
    let step = mob.navigate(&map, &mut finder, Some(&breed), &mut rng);
    assert_eq!(mob.nav_replan_at, 101);
    let partial_end = BlockPos::from_packed(*mob.path.as_ref().unwrap().nodes.last().unwrap());
    assert_eq!(partial_end.x, 4);
    mob.tick(&map, Some(&breed), step, &mut rng);

    // At tick 102 (within cooldown), open x=5 at z=8 and place a nearby block
    // beside the route so navigate queues a delayed replan for tick 122 while
    // x=8 remains closed.
    map.time = 102;
    map.set(5, Y, 8, block::AIR);
    map.set(5, Y + 1, 8, block::AIR);
    map.set(4, Y, 7, block::STONE);
    let step = mob.navigate(&map, &mut finder, Some(&breed), &mut rng);
    assert_eq!(mob.nav_replan_at, 101);
    assert_eq!(mob.pending_replan(), Some((destination, Intent::Breed)));
    mob.tick(&map, Some(&breed), step, &mut rng);

    // Walk strictly through `navigate` until the short partial route runs out
    // and the persistent Breed goal finds a fresh replacement route (reaching
    // x=7) to the same destination before tick 122.
    let mut replaced_at = None;
    let mut lava_placed = false;
    for t in 103..=121 {
        map.time = t;
        let step = mob.navigate(&map, &mut finder, Some(&breed), &mut rng);
        assert_eq!(
            mob.nav_replan_at, 101,
            "edit replan must not fire before cooldown expires at tick {t}"
        );
        if replaced_at.is_none()
            && let Some(route) = &mob.path
            && BlockPos::from_packed(*route.nodes.last().unwrap()).x == 7
        {
            replaced_at = Some(t);
            assert_eq!(route.target, destination);
            // The regular goal search to the same intent and destination must
            // preserve the delayed edit-triggered replan.
            assert_eq!(mob.pending_replan(), Some((destination, Intent::Breed)));
        }
        // Once the replacement route is active, place non-collision lava on its
        // end cell so path_revision stays unchanged; only the preserved
        // delayed replan can make tick 122 route away from the lava.
        if replaced_at.is_some() && !lava_placed {
            let rev_before = map.path_revision();
            map.set(7, Y, 8, block::LAVA);
            assert_eq!(map.path_revision(), rev_before);
            lava_placed = true;
        }
        mob.tick(&map, Some(&breed), step, &mut rng);
    }
    assert!(
        replaced_at.is_some(),
        "persistent Breed goal should build a replacement route before tick 122"
    );
    assert_eq!(mob.pending_replan(), Some((destination, Intent::Breed)));

    // At time 122 (122 - 101 > 20), `navigate` fires the delayed replan and
    // routes away from the lava cell without any new collision edit.
    map.time = 122;
    let _ = mob.navigate(&map, &mut finder, Some(&breed), &mut rng);
    assert_eq!(mob.nav_replan_at, 122);
    assert_eq!(mob.pending_replan(), None);
    let replanned = mob.path.as_ref().expect("delayed replan produced route");
    assert!(
        replanned
            .nodes
            .iter()
            .all(|&packed| BlockPos::from_packed(packed) != BlockPos::new(7, Y, 8)),
        "delayed replan should avoid the lava placed on the replacement route"
    );

    // Goal changes and explicit stops still clear a queued delayed replan.
    map.time = 125;
    let near = BlockPos::from_packed(*mob.path.as_ref().unwrap().nodes.last().unwrap());
    map.set(near.x, Y, near.z, block::STONE);
    map.set(near.x, Y + 1, near.z, block::STONE);
    let _ = mob.navigate(&map, &mut finder, Some(&breed), &mut rng);
    assert_eq!(mob.pending_replan(), Some((destination, Intent::Breed)));
    let tempt = Target {
        feet: [14.5, f64::from(Y), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Tempt),
    };
    let _ = mob.navigate(&map, &mut finder, Some(&tempt), &mut rng);
    assert_eq!(mob.pending_replan(), None);

    // Re-queue on Tempt and confirm an explicit Hold stop clears it too.
    map.time = 126;
    map.set(8, Y, 8, block::AIR);
    map.set(8, Y + 1, 8, block::AIR);
    let _ = mob.navigate(&map, &mut finder, Some(&tempt), &mut rng);
    if mob.path.is_none() {
        mob.nav_delay = 0;
        mob.ticks = 0;
        let _ = mob.navigate(&map, &mut finder, Some(&tempt), &mut rng);
    }
    let tempt_end = BlockPos::from_packed(*mob.path.as_ref().unwrap().nodes.last().unwrap());
    map.set(tempt_end.x, Y, tempt_end.z, block::STONE);
    map.set(tempt_end.x, Y + 1, tempt_end.z, block::STONE);
    let _ = mob.navigate(&map, &mut finder, Some(&tempt), &mut rng);
    assert_eq!(mob.pending_replan(), Some((destination, Intent::Tempt)));
    let hold = Target {
        feet: mob.pos,
        eyes: None,
        pursuit: Some(Pursuit::Hold),
    };
    let _ = mob.navigate(&map, &mut finder, Some(&hold), &mut rng);
    assert_eq!(mob.pending_replan(), None);
}

#[test]
fn equal_score_ties_match_vanilla_heap_side() {
    let destination = BlockPos::new(14, Y, 8);
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);

    // Wall at x=10, z=6..=10: vanilla's heap breaks south from x=5 (10 nodes)
    // and north from x=8 (9 nodes, matching vanilla's tick-45 wall_late detour).
    let mut wall10 = Layout::platform();
    for z in 6..=10 {
        wall10.set(10, Y, z, block::STONE);
        wall10.set(10, Y + 1, z, block::STONE);
    }
    let mut mob = pig();
    mob.pos = [5.5, f64::from(Y), 8.5];
    let from_5 = finder
        .find(&wall10, &mob, Intent::Breed, Some(destination), &mut rng)
        .unwrap();
    assert_eq!(from_5.nodes.len(), 10);
    assert!(
        from_5
            .nodes
            .iter()
            .any(|&p| BlockPos::from_packed(p) == BlockPos::new(10, Y, 11))
    );

    mob.pos = [8.5, f64::from(Y), 8.5];
    let from_8 = finder
        .find(&wall10, &mob, Intent::Breed, Some(destination), &mut rng)
        .unwrap();
    assert_eq!(from_8.nodes.len(), 9);
    assert!(
        from_8
            .nodes
            .iter()
            .any(|&p| BlockPos::from_packed(p) == BlockPos::new(10, Y, 5))
    );

    // Cactus at (10, Y, 8): vanilla's heap breaks south from x=5 (9 nodes).
    let mut cactus = Layout::platform();
    cactus.set(10, Y - 1, 8, block::SAND);
    cactus.set(10, Y, 8, block::CACTUS);
    let mut cactus_finder = SearchScratch::default();
    mob.pos = [5.5, f64::from(Y), 8.5];
    let around_cactus = cactus_finder
        .find(&cactus, &mob, Intent::Breed, Some(destination), &mut rng)
        .unwrap();
    assert_eq!(around_cactus.nodes.len(), 9);
    assert!(
        around_cactus
            .nodes
            .iter()
            .any(|&p| BlockPos::from_packed(p) == BlockPos::new(10, Y, 10))
    );
}

#[test]
fn failed_replan_stamps_cooldown_for_next_goal_path() {
    let mut map = Layout::platform();
    map.time = 100;
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let target = Target {
        feet: [14.5, f64::from(Y), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Breed),
    };
    let _ = mob.navigate(&map, &mut finder, Some(&target), &mut rng);
    assert!(mob.path.is_some());

    // Box the mob completely in at time 100 so the edit-triggered replan finds
    // no path (end == start -> None) and drops the route.
    for (x, z) in [(1, 8), (3, 8), (2, 7), (2, 9)] {
        map.set(x, Y, z, block::STONE);
        map.set(x, Y + 1, z, block::STONE);
    }
    assert!(mob.advance_path(&map, &mut finder, &mut rng));
    assert!(mob.path.is_none());

    // Reopen the box at time 108 and let the regular goal create a fresh path.
    map.time = 108;
    for (x, z) in [(1, 8), (3, 8), (2, 7), (2, 9)] {
        map.set(x, Y, z, block::AIR);
        map.set(x, Y + 1, z, block::AIR);
    }
    mob.nav_delay = 0;
    mob.ticks = 0;
    let _ = mob.navigate(&map, &mut finder, Some(&target), &mut rng);
    assert!(mob.path.is_some());

    // An edit at time 112 must still respect the failed replan stamped at 100.
    map.time = 112;
    map.set(10, Y, 8, block::STONE);
    map.set(10, Y + 1, 8, block::STONE);
    assert!(!mob.advance_path(&map, &mut finder, &mut rng));
    map.time = 120;
    assert!(!mob.advance_path(&map, &mut finder, &mut rng));
    map.time = 121;
    assert!(mob.advance_path(&map, &mut finder, &mut rng));
    assert!(mob.path.is_some());
}

#[test]
fn edit_triggered_replan_uses_saved_path_destination_not_new_target() {
    let mut map = Layout::platform();
    map.time = 100;
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let target_a = Target {
        feet: [12.5, f64::from(Y), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Breed),
    };
    let _ = mob.navigate(&map, &mut finder, Some(&target_a), &mut rng);
    let dest_a = BlockPos::new(12, Y, 8);
    assert_eq!(mob.path.as_ref().unwrap().target, dest_a);

    // Move the target into an unloaded chunk B while the goal's search delay
    // has ticks remaining.
    map.unloaded.insert(ChunkPos { x: 2, z: 0 });
    let target_b = Target {
        feet: [35.5, f64::from(Y), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Breed),
    };
    mob.nav_delay = 10;

    // A nearby edit triggers a replan immediately, which must replan to the
    // accepted destination A instead of dropping the route on unloaded B.
    map.time = 101;
    map.set(8, Y, 8, block::STONE);
    map.set(8, Y + 1, 8, block::STONE);
    let step = mob.navigate(&map, &mut finder, Some(&target_b), &mut rng);
    assert!(step.is_some(), "route to A should survive unloaded B");
    let route = mob.path.as_ref().expect("active route preserved");
    assert_eq!(route.target, dest_a);
    let end = BlockPos::from_packed(*route.nodes.last().unwrap());
    assert!(manhattan(end, dest_a) <= 1, "end={end:?}");
}

#[test]
fn change_rings_stay_unallocated_until_dimension_navigates() {
    use glowberry_anvil::{ChunkData, Compression, RegionStorage};

    use crate::{
        config::{Config, LevelType},
        world::{Dimension, World},
    };

    let dir = std::env::temp_dir().join(format!("glowberry-ring-alloc-{}", uuid::Uuid::new_v4()));
    let config = Config {
        world: dir.clone(),
        level_type: LevelType::Flat,
        generate_structures: false,
        seed: Some(42),
        online_mode: false,
        ..Config::default()
    };
    let mut overworld = World::open(&config).unwrap();
    let origin = ChunkPos { x: 0, z: 0 };
    let load_chunks = |world: &mut World, positions: &[ChunkPos]| {
        for &pos in positions {
            world.chunk(pos);
        }
        // Structure-free flat and saved chunks reply directly on the IO thread before it
        // acknowledges the flush. The next tick installs those replies.
        world.flush_save().recv().unwrap();
        world.tick();
        for &pos in positions {
            assert!(world.has_entity_chunk(pos), "chunk {pos:?} did not load");
        }
    };
    load_chunks(&mut overworld, &[origin, ChunkPos { x: 1, z: 0 }]);
    overworld.set_block(BlockPos::new(4, Y, 4), block::STONE);
    overworld.set_block(BlockPos::new(5, Y, 4), block::FIRE);
    assert!(
        !overworld.path_log_allocated(),
        "chunk loading and edits without navigation must not allocate path ring"
    );
    assert!(
        !overworld.surface_log_allocated(),
        "chunk loading and edits without navigation must not allocate surface ring"
    );

    // Running navigation in the overworld initialises the global surface table
    // and activates both rings for the overworld only.
    let mut finder = SearchScratch::default();
    let mut mob = pig();
    let mut rng = Rng::seeded(42);
    for x in 0..16 {
        for z in 0..16 {
            overworld.set_block(BlockPos::new(x, Y - 1, z), block::STONE);
        }
    }
    let route = finder.find(
        &overworld,
        &mob,
        Intent::Breed,
        Some(BlockPos::new(10, Y, 8)),
        &mut rng,
    );
    assert!(route.is_some());
    overworld.set_block(BlockPos::new(6, Y, 8), block::STONE);
    overworld.set_block(BlockPos::new(7, Y, 8), block::FIRE);
    assert!(overworld.path_log_allocated());
    assert!(overworld.surface_log_allocated());
    mob.reset_navigation();

    // Opening another dimension after the global surface table is warm must
    // still leave that dimension's rings unallocated through chunk loads and
    // block edits until a mob navigates there.
    // A saved chunk exercises arrival without generating Nether terrain.
    let chunk = ChunkData {
        data_version: glowberry_data::WORLD_VERSION,
        x: origin.x,
        y: 0,
        z: origin.z,
        status: "minecraft:full".into(),
        retrogen: None,
        last_update: 0,
        inhabited_time: 0,
        light_on: false,
        heightmaps: Vec::new(),
        sections: Vec::new(),
        extra: Default::default(),
    };
    RegionStorage::new(
        Dimension::Nether.folder(&dir).join("region"),
        Compression::default(),
        1,
    )
    .write(origin.x, origin.z, &chunk.to_bytes().unwrap())
    .unwrap();
    let mut nether = overworld.open_dimension(Dimension::Nether);
    overworld.hand_over(&mut nether);
    load_chunks(&mut nether, &[origin]);
    nether.set_block(BlockPos::new(4, 64, 4), block::STONE);
    nether.set_block(BlockPos::new(5, 64, 4), block::FIRE);
    assert!(
        !nether.path_log_allocated(),
        "nether path ring allocated without a nether navigation consumer"
    );
    assert!(
        !nether.surface_log_allocated(),
        "global surface table must not enable surface logging in another dimension"
    );

    nether.hand_over(&mut overworld);
    nether.shutdown();
    overworld.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn chunk_boundaries_only_invalidate_nearby_paths_and_cells() {
    let mut map = Layout::platform();
    for x in 16..32 {
        for z in 0..16 {
            map.set(x, Y - 1, z, block::STONE);
        }
    }
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let target = Target {
        feet: [14.5, f64::from(Y), 8.5],
        eyes: None,
        pursuit: Some(Pursuit::Breed),
    };
    let _ = mob.navigate(&map, &mut finder, Some(&target), &mut rng);

    // Warm a cell beside the x=15|16 chunk boundary and a distant canary cell
    // in chunk (0, 0) that chunk (1, 0) must not evict.
    let boundary = BlockPos::new(15, Y, 8);
    let distant = BlockPos::new(3, Y, 8);
    {
        let mut view = finder.view(&map);
        assert_eq!(view.surface(boundary), ground::Surface::Ground);
        assert_eq!(view.surface(distant), ground::Surface::Ground);
    }

    // Mutate raw terrain directly next to `distant` without logging a change,
    // so `distant` reads Ground iff its cached entry stays warm.
    map.grid.0.insert((4, Y, 8), block::FIRE);

    // Distant chunk load/unload must neither flag recompute nor wipe the cache.
    map.path_changes
        .push(TerrainChange::Chunk(ChunkPos { x: 8, z: 8 }), map.time);
    map.surface_changes
        .push(TerrainChange::Chunk(ChunkPos { x: 8, z: 8 }), map.time);
    let mut hit = false;
    mob.path
        .as_mut()
        .unwrap()
        .observe_changes(&map, mob.pos, map.time, |_| {
            hit = true;
            false
        });
    assert!(!hit);
    {
        let mut view = finder.view(&map);
        assert_eq!(view.surface(boundary), ground::Surface::Ground);
        assert_eq!(view.surface(distant), ground::Surface::Ground);
    }
    assert_eq!(finder.cells.full_clears, 0);

    // Neighbouring chunk (1, 0) loads with fire at x=16: the boundary cell at
    // x=15 must see FireEdge and the path must flag recompute, while the
    // distant cached cell stays warm and no full clear happens.
    map.grid.0.insert((16, Y, 8), block::FIRE);
    map.path_changes
        .push(TerrainChange::Chunk(ChunkPos { x: 1, z: 0 }), map.time);
    map.surface_changes
        .push(TerrainChange::Chunk(ChunkPos { x: 1, z: 0 }), map.time);
    let mut hit = false;
    mob.path
        .as_mut()
        .unwrap()
        .observe_changes(&map, mob.pos, map.time, |_| {
            hit = true;
            false
        });
    assert!(hit);
    {
        let mut view = finder.view(&map);
        assert_eq!(view.surface(boundary), ground::Surface::FireEdge);
        assert_eq!(view.surface(distant), ground::Surface::Ground);
    }
    assert_eq!(finder.cells.full_clears, 0);

    // Unloading chunk (1, 0) clears the hazard across the boundary again.
    map.grid.0.insert((16, Y, 8), block::AIR);
    map.surface_changes
        .push(TerrainChange::Chunk(ChunkPos { x: 1, z: 0 }), map.time);
    {
        let mut view = finder.view(&map);
        assert_eq!(view.surface(boundary), ground::Surface::Ground);
        assert_eq!(view.surface(distant), ground::Surface::Ground);
    }
    assert_eq!(finder.cells.full_clears, 0);
}

#[test]
fn change_ring_wrap_and_overflow_update_paths_and_cache() {
    let mut map = Layout::platform();
    map.time = 100;
    let mut mob = pig();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    let destination = BlockPos::new(14, Y, 8);

    // Activate both rings and warm the surface table, then advance them close
    // to the 128-slot wrap point using real far-away edits.
    let _ = map.path_revision();
    let _ = finder.view(&map);
    for i in 0..120 {
        let state = if i % 2 == 0 { block::STONE } else { block::AIR };
        map.set(100, Y, 100, state);
    }
    assert_eq!(map.path_revision(), 120);
    assert_eq!(map.surface_revision(), 120);

    // Start a path and warm the surface cache right before the physical wrap.
    mob.path = finder.find(&map, &mob, Intent::Breed, Some(destination), &mut rng);
    let probe_cell = BlockPos::new(6, Y, 8);
    {
        let mut view = finder.view(&map);
        assert_eq!(view.surface(probe_cell), ground::Surface::Ground);
    }
    let clears_before_wrap = finder.cells.full_clears;
    let before_wrap_rev = map.path_revision();

    // Push 16 real edits spanning physical slots 120..128 and 0..8, with a
    // real hazard/obstacle in the wrapped tail (slot > 128).
    for i in 0..14 {
        let state = if i % 2 == 0 { block::STONE } else { block::AIR };
        map.set(101, Y, 100, state);
    }
    map.set(7, Y, 8, block::STONE);
    map.set(7, Y + 1, 8, block::STONE);

    match map.path_changes_since(before_wrap_rev) {
        TerrainChanges::Exact(head, tail) => {
            assert_eq!(head.len(), 8);
            assert_eq!(tail.len(), 8);
            assert_eq!(
                tail[6].change(),
                TerrainChange::Block(BlockPos::new(7, Y, 8))
            );
            assert_eq!(
                tail[7].change(),
                TerrainChange::Block(BlockPos::new(7, Y + 1, 8))
            );
        }
        _ => panic!("expected wrapped exact slice"),
    }
    assert!(mob.advance_path(&map, &mut finder, &mut rng));
    assert_eq!(finder.cells.full_clears, clears_before_wrap);
    {
        let mut view = finder.view(&map);
        assert_eq!(view.surface(BlockPos::new(7, Y, 8)), ground::Surface::Solid);
    }

    // Now overflow the 128-entry ring with 135 real edits while the mob is
    // delayed, placing a real wall across the route and fire beside probe_cell.
    let before_overflow_rev = map.path_revision();
    for i in 0..130 {
        let state = if i % 2 == 0 { block::STONE } else { block::AIR };
        map.set(102, Y, 100, state);
    }
    for z in 6..=10 {
        map.set(10, Y, z, block::STONE);
        map.set(10, Y + 1, z, block::STONE);
    }
    map.set(6, Y, 7, block::FIRE);
    assert!(matches!(
        map.path_changes_since(before_overflow_rev),
        TerrainChanges::Overflow
    ));

    // Cooldown hasn't elapsed yet: observer records overflow as pending.
    map.time = 110;
    assert!(!mob.advance_path(&map, &mut finder, &mut rng));
    assert!(mob.pending_replan().is_some());

    // Once cooldown elapses, the delayed observer replans around the new wall,
    // and the surface cache clears cleanly and observes the current fire hazard.
    map.time = 121;
    assert!(mob.advance_path(&map, &mut finder, &mut rng));
    assert_eq!(finder.cells.full_clears, clears_before_wrap + 1);
    let route = mob.path.as_ref().expect("replanned around wall");
    let crossing = route
        .nodes
        .iter()
        .map(|&packed| BlockPos::from_packed(packed))
        .find(|node| node.x == 10)
        .expect("route crosses x=10");
    assert!(crossing.z < 6 || crossing.z > 10, "crossing={crossing:?}");
    {
        let mut view = finder.view(&map);
        assert_eq!(view.surface(probe_cell), ground::Surface::FireEdge);
    }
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

#[test]
fn amphibious_mobs_plan_from_mid_air_over_land_and_water() {
    let land = Layout::platform();
    let mut pool = Layout::platform();
    for x in 0..16 {
        for z in 0..16 {
            pool.set(x, Y - 5, z, block::STONE);
            for y in (Y - 4)..Y {
                pool.set(x, y, z, block::WATER);
            }
        }
    }
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);

    for kind in ["nautilus", "zombie_nautilus"] {
        let airborne = Mob::new(test_type(kind), 1, [4.5, f64::from(Y + 4), 8.5]);
        assert!(!airborne.ty.navigation.can_plan(&land, &airborne), "{kind}");
        assert!(!airborne.ty.navigation.can_plan(&pool, &airborne), "{kind}");
    }

    for kind in ["drowned", "axolotl"] {
        let airborne = Mob::new(test_type(kind), 1, [4.5, f64::from(Y + 4), 8.5]);
        assert!(airborne.ty.navigation.can_plan(&land, &airborne), "{kind}");
        let route = finder
            .find(
                &land,
                &airborne,
                Intent::Melee,
                Some(BlockPos::new(12, Y, 8)),
                &mut rng,
            )
            .unwrap_or_else(|| panic!("{kind} should plan from mid-air over land"));
        assert_eq!(
            BlockPos::from_packed(route.nodes[0]),
            BlockPos::new(4, Y, 8),
            "{kind} land start"
        );
        // Those that find plain ground dear give up the search early.
        let end = BlockPos::from_packed(*route.nodes.last().unwrap());
        assert!(
            end.x == 12 || kind != "drowned" && end.x >= 10,
            "{kind} ends at {end:?}"
        );

        // They set off from the bed of a pool below, as vanilla's do.
        let over_water = Mob::new(test_type(kind), 2, [4.5, f64::from(Y + 4), 8.5]);
        let water_route = finder
            .find(
                &pool,
                &over_water,
                Intent::Melee,
                Some(BlockPos::new(12, Y - 3, 8)),
                &mut rng,
            )
            .unwrap_or_else(|| panic!("{kind} should plan from mid-air over water"));
        assert_eq!(
            BlockPos::from_packed(water_route.nodes[0]),
            BlockPos::new(4, Y - 4, 8),
            "{kind} water start"
        );
        assert_eq!(
            BlockPos::from_packed(*water_route.nodes.last().unwrap()),
            BlockPos::new(12, Y - 3, 8),
            "{kind} water end"
        );
    }

    // Air over the void still fails cleanly instead of panicking or looping.
    let void = Layout::default();
    let drowned = Mob::new(test_type("drowned"), 3, [4.5, f64::from(Y + 4), 8.5]);
    assert!(
        finder
            .find(
                &void,
                &drowned,
                Intent::Melee,
                Some(BlockPos::new(12, Y, 8)),
                &mut rng,
            )
            .is_none()
    );
}

/// Vanilla's ghastling stops a block over the ground or water on a third of
/// its strolls and an allay hardly ever does. Neither picks a place in the
/// water, and one inside the ground becomes the one on top.
#[test]
fn strolls_in_the_air_end_where_vanillas_do() {
    let mut map = Layout::default();
    for (x, z) in (-10..28).flat_map(|x| (-10..28).map(move |z| (x, z))) {
        let top = if z < 8 { block::WATER } else { block::STONE };
        map.set(x, Y - 1, z, top);
        for y in Y - 9..Y - 1 {
            map.set(x, y, z, block::STONE);
        }
    }
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(42);
    // Recorded over 301 strolls of a ghastling and 171 of an allay.
    for (kind, recorded) in [("happy_ghast", 0.34), ("allay", 0.08)] {
        let mut mob = Mob::new(test_type(kind), 1, [8.5, f64::from(Y + 7), 8.5]);
        mob.set_age(-24_000);
        let mut view = finder.view(&map);
        let picks = (0..3_000)
            .filter_map(|_| {
                let ends = mob.ty.navigation.sample(&mut view, &mob, &mut rng, false);
                ends.first().copied()
            })
            .collect::<Vec<_>>();
        assert!(picks.iter().all(|at| at.y >= Y), "{kind}");
        let over = picks.iter().filter(|at| at.y == Y + 1).count();
        let share = over as f64 / picks.len() as f64;
        assert!((share - recorded).abs() < 0.03, "{kind}: {share}");
    }
}

/// The pig takes the same path through each column in OffsetProbe.
#[test]
fn column_offsets_do_not_move_path_nodes() {
    for (x, z) in [(0, 0), (7, 9), (-8, 3), (15, -2), (-1, -1)] {
        for state in [
            block::BAMBOO,
            block::BAMBOO_SAPLING,
            block::POINTED_DRIPSTONE,
            block::SULFUR_SPIKE,
            block::ICICLE,
        ] {
            let mut map = Layout::default();
            for dx in -2..=2 {
                map.set(x + dx, Y - 1, z, block::STONE);
            }
            map.set(x, Y, z, state);
            let mut walker = pig();
            walker.pos = [f64::from(x) - 1.5, f64::from(Y), f64::from(z) + 0.5];
            let expected = [-2, -1, 0, 1, 2].map(|dx| {
                BlockPos::new(x + dx, Y + i32::from(dx == 0 && state == block::BAMBOO), z)
            });
            let path = route_for(&walker, &mut SearchScratch::default(), &map, expected[4], 0);
            assert_eq!(path, expected, "{state:?} at {x} {z}");
        }
    }
}
