//! What currents do to each kind of entity, against the stream probe.
use std::{collections::BTreeMap, path::Path};

use glowberry_data::{Aabb, block as blocks};

use super::{surface::Mismatches, *};
use crate::{
    block::flags,
    block_entity::BlockEntityData,
    entity::{
        self, Slot,
        current::Immersion,
        mob::navigation::Step,
        physics::{Terrain, tests::Grid},
    },
    rng::Rng,
};

const FLOOR: i32 = 100;
/// Out of reach of anything the player could pick up, push or attract.
const AWAY: [f64; 3] = [16.0, 200.0, 40.0];

fn stream_game(dimension: Dimension) -> (TestWorld, Game, OutboundReceiver) {
    let (dir, mut game, packets) = joined_game();
    game.enter(dimension);
    for x in -1..=2 {
        for z in -1..=1 {
            game.world.add_test_chunk(ChunkPos { x, z }, 0);
        }
    }
    for player in &mut game.players {
        player.position = AWAY;
    }
    (dir, game, packets)
}

/// The box a recorded scene is built in.
fn stage() -> impl Iterator<Item = BlockPos> {
    (8..=25).flat_map(|x| {
        (FLOOR - 1..=FLOOR + 7).flat_map(move |y| (2..=14).map(move |z| BlockPos::new(x, y, z)))
    })
}

fn place(game: &mut Game, pos: BlockPos, state: BlockState) {
    blocks!(game).set_block(pos, state, flags::DEFAULT);
}

/// A channel along x from 10, one block deep, that thins out over eight blocks.
fn channel(game: &mut Game, fluid: BlockState) {
    for x in 9..=19 {
        let level = u8::try_from(x - 10).ok().filter(|level| *level < 8);
        let cell = match level {
            Some(level) => fluid.with(glowberry_data::property::LEVEL, level).unwrap(),
            None if x == 18 => blocks::AIR,
            None => blocks::STONE,
        };
        for (y, z, state) in [
            (FLOOR - 1, 8, blocks::STONE),
            (FLOOR, 7, blocks::STONE),
            (FLOOR, 9, blocks::STONE),
            (FLOOR, 8, cell),
        ] {
            game.world.set_block(BlockPos::new(x, y, z), state);
        }
    }
}

#[test]
fn a_stream_carries_an_item_into_a_hopper() {
    let (_dir, mut game, _packets) = stream_game(Dimension::Overworld);
    channel(&mut game, blocks::WATER);
    let hopper = BlockPos::new(18, FLOOR - 1, 8);
    place(&mut game, hopper, blocks::HOPPER);
    summon(&mut game, "item", [10.5, 100.0, 8.5], ITEM, 0).unwrap();
    for _ in 0..100 {
        game.world.tick();
        game.tick_dimension();
    }
    assert_eq!(held(&game, hopper), 1);
    game.shutdown();
}

#[test]
fn a_stream_carries_a_pig_but_not_a_cod() {
    let (_dir, mut game, _packets) = stream_game(Dimension::Overworld);
    channel(&mut game, blocks::WATER);
    let mut drift = |kind| {
        let start = [11.5, f64::from(FLOOR), 8.5];
        let slot = summon(&mut game, kind, start, "{}", 0).unwrap();
        for _ in 0..40 {
            step(&mut game, slot, Orders::default());
        }
        let x = game.entities.mob(slot).pos[0] - start[0];
        game.entities.remove_where(|_, _| true);
        x
    };
    assert!(drift("pig") > 1.5);
    assert_eq!(drift("cod"), 0.0);
    game.shutdown();
}

/// What vanilla leaves of a fall after one tick, from the stream probe.
#[test]
fn only_water_on_the_way_breaks_a_fall() {
    let (_dir, mut game, _packets) = stream_game(Dimension::Overworld);
    game.world
        .set_block(BlockPos::new(15, FLOOR + 4, 8), blocks::WATER);
    let mut fall = |kind, start, thrown: &str| {
        let nbt = format!("{{Motion:{thrown}}}");
        let slot = summon(&mut game, kind, start, &nbt, 0).unwrap();
        step(&mut game, slot, Orders::default());
        let fall = motion(&game, slot).3.unwrap();
        game.entities.remove_where(|_, _| true);
        fall
    };
    for kind in ["pig", "armor_stand"] {
        // It is below the water by the time it is underneath.
        assert_eq!(fall(kind, [12.5, 104.0, 8.5], "[3d,-3d,0d]"), 3.0, "{kind}");
        // In at the top and out at the bottom, dry at either end.
        assert_eq!(fall(kind, [15.5, 105.5, 8.5], "[0d,-4d,0d]"), 0.0, "{kind}");
        // Down beside it, then through it sideways.
        assert_eq!(fall(kind, [13.5, 105.0, 8.5], "[4d,-1d,0d]"), 0.0, "{kind}");
    }
    // Only what a cart stops in counts.
    assert!(fall("minecart", [15.5, 105.5, 8.5], "[0d,-4d,0d]") > 3.0);
    assert_eq!(fall("minecart", [15.5, 105.5, 8.5], "[0d,-1d,0d]"), 0.0);
    game.shutdown();
}

#[test]
fn open_water_hides_the_floor_but_a_waterlogged_block_does_not() {
    let (_dir, mut game, _packets) = stream_game(Dimension::Overworld);
    let feet = BlockPos::new(12, FLOOR, 8);
    let mut grip = |state| {
        game.world.set_block(feet, state);
        entity::physics::grip(&game.world, [12.5, f64::from(FLOOR), 8.5], || {
            blocks::SOUL_SAND
        })
    };
    let slab = blocks::OAK_SLAB
        .with(glowberry_data::property::WATERLOGGED, true)
        .unwrap();
    let slowed = grip(blocks::AIR);
    assert!(slowed < 1.0);
    assert_eq!(grip(slab), slowed);
    assert_eq!(grip(blocks::WATER), 1.0);
    assert_eq!(grip(crate::block::bubble::column(true)), 1.0);
    game.shutdown();
}

/// The client moves a player along. The server only has to believe it.
#[test]
fn a_bubble_column_catches_a_body_on_the_corner_it_turns() {
    let (_dir, mut game, _packets) = stream_game(Dimension::Overworld);
    let mut sinks = |x, z| {
        let column = BlockPos::new(x, FLOOR + 3, z);
        game.world
            .set_block(column, crate::block::bubble::column(true));
        let start = [12.5, f64::from(FLOOR) + 3.3, 8.5];
        let slot = summon(&mut game, "pig", start, "{Motion:[1.2d,0d,1.1d]}", 0).unwrap();
        step(&mut game, slot, Orders::default());
        let speed = motion(&game, slot).1[1];
        game.entities.remove_where(|_, _| true);
        game.world.set_block(column, blocks::AIR);
        speed
    };
    // It moves along x and then z, so it never passes the other corner.
    let free = sinks(20, 12);
    assert_eq!(sinks(12, 9), free);
    assert!(sinks(13, 8) < free);
    game.shutdown();
}

#[test]
fn slime_throws_mobs_back_but_one_without_ai_never_moves() {
    let (_dir, mut game, _packets) = stream_game(Dimension::Overworld);
    let mut land = |floor, ai: &str| {
        let under = BlockPos::new(12, FLOOR - 1, 8);
        game.world.set_block(under, floor);
        let start = [12.5, f64::from(FLOOR) + 0.5, 8.5];
        let nbt = format!("{{{ai}Motion:[0d,-1d,0d]}}");
        let slot = summon(&mut game, "pig", start, &nbt, 0).unwrap();
        step(&mut game, slot, Orders::default());
        let (pos, speed, ..) = motion(&game, slot);
        game.entities.remove_where(|_, _| true);
        (pos[1] - start[1], speed[1])
    };
    assert!(land(blocks::SLIME_BLOCK, "").1 > 0.5);
    assert!(land(blocks::STONE, "").1 <= 0.0);
    assert_eq!(land(blocks::SLIME_BLOCK, "NoAI:1b,"), (0.0, -1.0));
    game.shutdown();
}

/// Speeds from the `bounces` and `carts` parts of the stream probe.
#[test]
fn items_carts_and_boats_feel_what_they_touch() {
    let (_dir, mut game, _packets) = stream_game(Dimension::Overworld);
    let mut ride = |kind, blocks: [BlockState; 2], start, nbt: &str, ticks| {
        for pos in stage() {
            let state = match pos.y - FLOOR {
                -1 => blocks[0],
                0..=1 => blocks[1],
                _ => blocks::AIR,
            };
            game.world.set_block(pos, state);
        }
        let slot = summon(&mut game, kind, start, nbt, 0).unwrap();
        for _ in 0..ticks {
            step(&mut game, slot, Orders::default());
        }
        let (pos, velocity, ..) = motion(&game, slot);
        game.entities.remove_where(|_, _| true);
        (pos, velocity)
    };
    let (stone, slime, honey) = (blocks::STONE, blocks::SLIME_BLOCK, blocks::HONEY_BLOCK);
    let ground = [11.5, f64::from(FLOOR), 8.5];
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1.0e-6, "{a} is not {b}");

    let above = [11.5, f64::from(FLOOR) + 1.3, 8.5];
    let mut bounce = |floor| ride("item", [floor, blocks::AIR], above, ITEM, 8).1[1];
    near(bounce(slime), 0.253_647_148);
    near(bounce(blocks::RED_BED), -0.292_504_501);
    near(bounce(stone), 0.0);

    let slides = "{Motion:[0.2d,0d,0d]}";
    let mut slide = |kind, floor| ride(kind, [floor, blocks::AIR], ground, slides, 1).1[0];
    near(slide("minecart", stone), 0.2);
    near(slide("minecart", slime), 0.032);
    near(slide("oak_boat", slime), 0.025_600_002);

    // Down the side of honey, and through the air beside it.
    let mut fall = |wall: BlockState, x| {
        let start = [x, f64::from(FLOOR) + 1.0, 8.5];
        let nbt = "{Motion:[0d,-0.3d,0d]}";
        ride("minecart", [stone, wall], start, nbt, 1).1[1]
    };
    near(fall(blocks::AIR, 7.572_499), -0.323);
    near(fall(honey, 7.572_499), -0.121_030_001);

    let fast = "{Motion:[1d,0d,0d]}";
    // Both start dry. Only on the second move does water halve the cap
    // before the floor halves the remaining speed.
    let mut travel =
        |fluid, ticks| ride("minecart", [stone, fluid], ground, fast, ticks).0[0] - ground[0];
    near(travel(blocks::AIR, 1), 0.4);
    near(travel(blocks::WATER, 1), 0.4);
    near(travel(blocks::AIR, 2), 0.6);
    near(travel(blocks::WATER, 2), 0.5);
    game.shutdown();
}

#[test]
fn tnt_and_floating_items_report_every_change_of_speed() {
    let (_dir, mut game, mut packets) = stream_game(Dimension::Overworld);
    for pos in stage() {
        let state = if pos.y < FLOOR + 3 {
            blocks::WATER
        } else {
            blocks::AIR
        };
        game.world.set_block(pos, state);
    }
    game.players[0].position = [16.0, f64::from(FLOOR) + 9.0, 20.0];
    for kind in ["item", "tnt"] {
        let nbt = if kind == "item" { ITEM } else { "{fuse:80s}" };
        let slot = summon(&mut game, kind, [15.5, f64::from(FLOOR) + 1.0, 8.5], nbt, 1).unwrap();
        let id = game.entities.identity(slot).0;
        sent(&mut game, &mut packets, id);
        for tick in 1..=6 {
            step(&mut game, slot, Orders::default());
            let heard = sent(&mut game, &mut packets, id);
            assert!(heard.contains("motion"), "{kind} on tick {tick}: {heard:?}");
        }
        game.entities.remove_where(|_, _| true);
    }
    game.shutdown();
}

#[test]
fn a_player_carried_by_a_stream_is_not_corrected() {
    let (_dir, mut game, _packets) = stream_game(Dimension::Overworld);
    for (fluid, drag) in [(blocks::WATER, 0.8), (blocks::LAVA, 0.5)] {
        channel(&mut game, fluid);
        let mut pos = [10.8, f64::from(FLOOR) + 0.1, 8.5];
        let mut velocity = [0.0; 3];
        let player = &mut game.players[0];
        player.game_mode = GameMode::Survival;
        player.awaiting_teleport = None;
        player.position = pos;
        player.last_tick_position = pos;
        for tick in 0..150 {
            let player = &mut game.players[0];
            player.vitals = Default::default();
            Immersion::of(&game.world, player.hitbox()).carry(&mut velocity);
            pos[0] += velocity[0];
            velocity = velocity.map(|v| v * drag);
            game.move_player(
                0,
                play::MovePlayer {
                    position: Some(pos),
                    rotation: None,
                    on_ground: false,
                },
            );
            game.handle_packet(0, play::Serverbound::ClientTickEnd);
            let player = &mut game.players[0];
            assert!(player.awaiting_teleport.is_none(), "{fluid:?} at {tick}");
            assert_eq!(player.position, pos);
            assert!(!player.floating_too_long(false), "{fluid:?} at {tick}");
            if pos[0] > 17.0 {
                break;
            }
        }
        assert!(pos[0] > 11.2, "{fluid:?} carried the player to {pos:?}");
    }
    game.shutdown();
}

#[test]
fn a_current_pushes_a_bullet_before_it_steers_even_on_launch() {
    let (_dir, mut game, _packets) = stream_game(Dimension::Overworld);
    commands::console(&mut game, "difficulty normal");
    for x in 9..=23 {
        for z in 7..=9 {
            for y in 100..=104 {
                game.world
                    .set_block(BlockPos::new(x, y, z), water(((x + 1) % 8) as u8));
            }
        }
    }
    let start = [11.5, 100.5, 8.5];
    let pig = summon(&mut game, "pig", [21.5, 100.5, 8.5], "{NoAI:1b}", 0).unwrap();
    let target = game.entities.mob(pig).uuid.as_u128();
    let data = glowberry_nbt::Compound::new()
        .with("Target", entity::saved::uuid_words(target))
        .with("Steps", 20)
        .with("Dir", 5i8)
        .with("TXD", 0.15);
    let guided = game
        .summon(entity::fireball::BULLET_NAME, start, data)
        .unwrap();
    game.tick_entities();
    let ball = game.entities.fireball(guided);
    assert!(close(ball.velocity, [0.04195, 0., 0.], 1e-12));
    assert!(close(ball.pos, [11.54195, 100.5, 8.5], 1e-12));
    game.tick_entities();
    assert!(close(
        game.entities.fireball(guided).velocity,
        [0.07627875, 0., 0.],
        1e-12
    ));
    game.shutdown();
}

fn water(level: u8) -> BlockState {
    blocks::WATER
        .with(glowberry_data::property::LEVEL, level)
        .unwrap()
}

/// Position, velocity and, where it is kept, whether it stands on something and
/// how far it has fallen.
fn motion(game: &Game, slot: Slot) -> ([f64; 3], [f64; 3], Option<bool>, Option<f64>) {
    let all = &game.entities;
    let pos = all.identity(slot).2;
    let (velocity, ground, fall) = match slot.pool() {
        entity::ITEMS => (all.item(slot).vel, Some(all.item(slot).on_ground), None),
        entity::ORBS => (all.orb(slot).velocity, None, None),
        entity::ARROWS => (all.arrow(slot).velocity, None, None),
        entity::FALLING_BLOCKS => (all.falling_block(slot).velocity, None, None),
        entity::TNT => (all.tnt(slot).velocity, Some(all.tnt(slot).on_ground), None),
        entity::EYES => (all.eye(slot).velocity, None, None),
        entity::BOBBERS => (all.bobber(slot).velocity, None, None),
        entity::CARTS => {
            let cart = all.cart(slot);
            (cart.velocity, Some(cart.on_ground), Some(cart.fall))
        }
        entity::BOATS => {
            let boat = all.boat(slot);
            (boat.velocity, Some(boat.on_ground), Some(boat.fall))
        }
        entity::STANDS => {
            let stand = all.stand(slot);
            (stand.vel, Some(stand.grounded()), Some(stand.fall))
        }
        _ if slot.is_mob() => {
            let mob = all.mob(slot);
            (mob.vel, Some(mob.on_ground), Some(mob.fall))
        }
        entity::FIREBALLS | entity::LARGE_FIREBALLS | entity::ICE_BALLS..=entity::WIND_CHARGES => {
            (all.fireball(slot).velocity, None, None)
        }
        // Clouds, crystals and the like stay where they are.
        _ => ([f64::NAN; 3], None, None),
    };
    (pos, velocity, ground, fall)
}

/// Finds a seed whose next roll makes a mob paddle, or not.
fn paddling(paddles: bool) -> Rng {
    (0..)
        .map(Rng::seeded)
        .find(|rng| (rng.clone().below(5) != 0) == paddles)
        .unwrap()
}

/// Where a recorded mob was told to go.
#[derive(Clone, Copy, Default)]
struct Orders {
    goal: Option<[f64; 4]>,
    jump: bool,
    /// The tick it gets its AI back on.
    wakes: Option<usize>,
}

struct Around<'a> {
    world: &'a crate::world::World,
    cells: Grid,
}

impl Terrain for Around<'_> {
    fn block(&self, pos: BlockPos) -> BlockState {
        self.cells.block(pos)
    }
    fn dams_streams(&self, state: BlockState) -> bool {
        self.world.dams_streams(state)
    }
    fn guides_streams(&self, state: BlockState, face: glowberry_data::property::Direction) -> bool {
        self.world.guides_streams(state, face)
    }
}

impl Around<'_> {
    /// The direction the middle block carries a body that is already moving.
    fn flow(&self) -> [f64; 3] {
        let mut velocity = [1.0, 0.0, 1.0];
        Immersion::of(
            self,
            Aabb {
                min: [0.4, 0.01, 0.4],
                max: [0.6, 0.05, 0.6],
            },
        )
        .carry(&mut velocity);
        let push = [velocity[0] - 1.0, velocity[1], velocity[2] - 1.0];
        let length = push.iter().map(|v| v * v).sum::<f64>().sqrt().max(1.0e-9);
        push.map(|v| v / length)
    }
}

pub(super) fn numbers<const N: usize>(fields: &[&str]) -> [f64; N] {
    std::array::from_fn(|i| fields[i].parse().unwrap())
}

fn close(a: [f64; 3], b: [f64; 3], within: f64) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < within)
}

/// A recording, or every one of that name in a folder of them.
pub(in crate::game) fn files(path: &Path, name: &str) -> Vec<std::path::PathBuf> {
    if !path.is_dir() {
        return vec![path.into()];
    }
    let mut files: Vec<_> = std::fs::read_dir(path)
        .unwrap()
        .flat_map(|entry| {
            let at = entry.unwrap().path();
            [at.join(name), at]
        })
        .filter(|at| at.is_file() && at.file_name().is_some_and(|file| file == name))
        .collect();
    files.sort();
    files
}

/// Record with `tools/fluid-probe/StreamProbe.java`, one part or all of them.
#[test]
fn streams_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_STREAM_TRACE") else {
        return;
    };
    let files = files(Path::new(&path), "streams.txt");
    let results: Vec<_> = std::thread::scope(|scope| {
        let runs: Vec<_> = files
            .iter()
            .map(|file| scope.spawn(move || replay(&std::fs::read_to_string(file).unwrap())))
            .collect();
        runs.into_iter().map(|run| run.join().unwrap()).collect()
    });
    let checked: usize = results.iter().map(|(checked, _)| checked).sum();
    assert!(checked > 0, "an empty trace");
    let mut agreed = true;
    for (_, wrong) in &results {
        for (group, (count, first)) in &wrong.0 {
            agreed = false;
            eprintln!("{group}: {count}, first {first}");
        }
    }
    assert!(agreed);
}

fn replay(trace: &str) -> (usize, Mismatches) {
    let mut wrong = Mismatches::default();
    let mut checked = 0;
    let mut lines = trace.lines().peekable();
    let mut held: Option<(Dimension, (TestWorld, Game, OutboundReceiver))> = None;
    let mut scene = "";
    let mut laid = Vec::new();
    let mut unknown = std::collections::BTreeSet::new();
    let mut orders = Orders::default();
    let mut spare: Option<(TestWorld, Game, OutboundReceiver)> = None;
    while let Some(line) = lines.next() {
        let fields: Vec<_> = line.split(' ').collect();
        match fields[..] {
            ["flow" | "wall" | "dam", ..] => {
                let (_, game, _) = spare.get_or_insert_with(joined_game);
                let mut cells = Grid::default();
                let (states, flow) = fields[1..].split_at(fields.len() - 4);
                let state = |id: &str| BlockState::from_id(id.parse().unwrap()).unwrap();
                if fields[0] == "dam" {
                    cells.0.insert((0, 0, 0), water(2));
                    cells.0.insert((1, 0, 0), state(states[0]));
                    cells.0.insert((1, -1, 0), water(0));
                } else if fields[0] == "wall" {
                    cells.0.insert((0, 0, 0), water(8));
                    cells.0.insert((1, 0, 0), state(states[0]));
                } else {
                    for (i, id) in states.iter().enumerate() {
                        let i = i as i32;
                        cells
                            .0
                            .insert((i % 3 - 1, i / 9 - 1, i / 3 % 3 - 1), state(id));
                    }
                }
                let around = Around {
                    world: &game.world,
                    cells,
                };
                let actual = around.flow();
                checked += 1;
                wrong.check(
                    fields[0].into(),
                    close(actual, numbers(flow), 1.0e-6),
                    || format!("{line}: {actual:?}"),
                );
            }
            ["edge", kind, x, neighbour, ..] => {
                let (_, game, _) = spare.get_or_insert_with(joined_game);
                let chunk = ChunkPos { x: 40, z: 40 };
                if game.world.loaded(chunk).is_none() {
                    game.world.add_test_chunk(chunk, 0);
                    for (x, z) in (640..656).flat_map(|x| (640..656).map(move |z| (x, z))) {
                        game.world
                            .set_block(BlockPos::new(x, FLOOR - 1, z), blocks::STONE);
                        game.world
                            .set_block(BlockPos::new(x, FLOOR, z), water(1 + (x % 7) as u8));
                    }
                }
                // Vanilla loads the next chunk as soon as something gets close.
                if neighbour == "true" {
                    game.world.add_test_chunk(ChunkPos { x: 41, z: 40 }, 0);
                }
                let slot = summon(
                    game,
                    kind,
                    [x.parse().unwrap(), f64::from(FLOOR), 648.5],
                    if kind == "item" { ITEM } else { "{}" },
                    0,
                )
                .unwrap();
                step(game, slot, Orders::default());
                let actual = motion(game, slot);
                game.entities.remove_where(|_, _| true);
                checked += 1;
                wrong.check(
                    format!("edge {kind}"),
                    close(actual.0, numbers(&fields[4..]), 1.0e-6)
                        && close(actual.1, numbers(&fields[7..]), 1.0e-6),
                    || format!("{line}: {actual:?}"),
                );
            }
            ["scene", name, dimension] => {
                scene = name;
                let dimension = if dimension == "the_nether" {
                    Dimension::Nether
                } else {
                    Dimension::Overworld
                };
                if held.as_ref().is_none_or(|(open, _)| *open != dimension) {
                    held = Some((dimension, stream_game(dimension)));
                }
                let game = &mut held.as_mut().unwrap().1.1;
                game.entities.remove_where(|_, _| true);
                for pos in stage() {
                    game.world.set_block(pos, blocks::AIR);
                }
                laid.clear();
                while let Some(block) = lines.next_if(|line| line.starts_with("block ")) {
                    let (pos, state) = block_row(block);
                    laid.push((pos, state));
                    if state.block() == blocks::HOPPER.block() {
                        place(game, pos, state);
                    } else {
                        game.world.set_block(pos, state);
                    }
                }
                let places: Vec<_> =
                    std::iter::from_fn(|| lines.next_if(|line| line.starts_with("place ")))
                        .collect();
                for at in places {
                    let [x, y, z] = numbers::<3>(&at.split(' ').collect::<Vec<_>>()[1..]);
                    let pos = BlockPos::new(x as i32, y as i32, z as i32);
                    place(game, pos, blocks::WATER);
                }
                if let Some(settle) = lines.next_if(|line| line.starts_with("settle ")) {
                    checked += build(scene, settle, game, &mut lines, &mut wrong);
                }
            }
            ["walk", x, speed] => {
                orders.goal = Some([
                    x.parse().unwrap(),
                    f64::from(FLOOR),
                    8.5,
                    speed.parse().unwrap(),
                ]);
            }
            ["swim", x, speed, jump] => {
                orders.goal = Some([
                    x.parse().unwrap(),
                    f64::from(FLOOR),
                    8.5,
                    speed.parse().unwrap(),
                ]);
                orders.jump = jump == "true";
            }
            ["cross", kind, x, z] => {
                let game = &mut held.as_mut().unwrap().1.1;
                let ours = crossing(game, kind, checked as u64);
                let theirs: [f64; 2] = numbers(&[x, z]);
                checked += 1;
                // Each paddles in its own time.
                let apart = (ours[0] - theirs[0]).hypot(ours[1] - theirs[1]);
                wrong.check(format!("river {kind}"), apart < 0.75, || {
                    format!("{line}: {ours:?}")
                });
            }
            ["jump"] => orders.jump = true,
            ["wakes", tick] => orders.wakes = tick.parse().ok(),
            ["ride", kind, id, x, y, z, ..] => {
                let (_, game, packets) = &mut held.as_mut().unwrap().1;
                let nbt = line.splitn(7, ' ').nth(6).unwrap();
                let orders = std::mem::take(&mut orders);
                let rows: Vec<_> =
                    std::iter::from_fn(|| lines.next_if(|line| line.starts_with("tick ")))
                        .collect();
                if skip(scene, kind).is_some() {
                    continue;
                }
                game.entities.remove_where(|_, _| true);
                let Some(slot) = summon(game, kind, numbers(&[x, y, z]), nbt, id.parse().unwrap())
                else {
                    unknown.insert(kind);
                    continue;
                };
                let id = game.entities.identity(slot).0;
                let bounds = game.entities.bounds(slot);
                if !slot.is_mob()
                    && bounds.is_some_and(|bounds| entity::physics::is_stuck(&game.world, &bounds))
                {
                    // It works its way out in a random direction.
                    continue;
                }
                // StreamProbe advances its tracker once before the first physics tick.
                if scene.starts_with("resting_") {
                    sent(game, packets, id);
                }
                let mut from = numbers(&[x, y, z]);
                let group = format!("{} {kind}", scene.trim_end_matches(char::is_numeric));
                for (i, row) in rows.into_iter().enumerate() {
                    let fields: Vec<_> = row.split(' ').collect();
                    let Some(slot) = game.entities.by_id(id) else {
                        wrong.check(group.clone(), fields[10] == "true", || {
                            format!("{line}: gone at {row}")
                        });
                        break;
                    };
                    if orders.wakes == Some(i + 1) {
                        game.entities.mob_mut(slot).no_ai = false;
                    }
                    step(game, slot, orders);
                    if fields[10] == "true" {
                        break;
                    }
                    let Some(slot) = game.entities.by_id(id) else {
                        wrong.check(group.clone(), false, || format!("{line}: gone at {row}"));
                        break;
                    };
                    let actual = motion(game, slot);
                    checked += 1;
                    if scene.starts_with("resting_") {
                        let sent = sent(game, packets, id);
                        let told = told(fields.get(11).unwrap_or(&""));
                        wrong.check(format!("{group} packets"), sent == told, || {
                            format!("{line}\n    {row}\n    {sent}")
                        });
                    }
                    let near = 1.0e-5;
                    let expected = numbers::<3>(&fields[2..]);
                    if orders
                        .goal
                        .is_some_and(|goal| (goal[0] - expected[0]).abs() < 0.7)
                    {
                        break;
                    }
                    // Vanilla spawns a cart or a shot dry, wherever it is.
                    if i == 0
                        && !game.entities.is_guided(slot)
                        && (entity::ARROWS..entity::FIRST_MOB).contains(&slot.pool())
                        && ![
                            entity::FALLING_BLOCKS,
                            entity::TNT,
                            entity::BOATS,
                            entity::BOBBERS,
                            entity::STANDS,
                        ]
                        .contains(&slot.pool())
                    {
                        resume(game, slot, &fields);
                        continue;
                    }
                    // A squid stops at a random moment without a will to swim on.
                    if kind == "squid" && [actual.1, numbers(&fields[5..])].contains(&[0.0; 3]) {
                        break;
                    }
                    // Ours only hop at something in the way.
                    let hopped = orders.jump && expected[1] - from[1] > 0.4;
                    if settled(slot, &fields) || hopped {
                        break;
                    }
                    from = expected;
                    if scene.starts_with("types_") && SWIMMERS.contains(&kind) {
                        // They bob in their own way. Currents still pass them by.
                        let moved = (actual.0[0] - expected[0]).hypot(actual.0[2] - expected[2]);
                        wrong.check(group.clone(), moved < near, || format!("{line}\n    {row}"));
                        continue;
                    }
                    let agrees = close(actual.0, expected, near)
                        && (actual.1[0].is_nan() || close(actual.1, numbers(&fields[5..]), near))
                        && actual.2.is_none_or(|on| on.to_string() == fields[8])
                        && actual.3.is_none_or(|fall| {
                            (fall - fields[9].parse::<f64>().unwrap()).abs() < near
                        });
                    wrong.check(group.clone(), agrees, || {
                        format!("{line}\n    {row}\n    {actual:?}")
                    });
                    if !agrees {
                        break;
                    }
                }
                // The next ride removes the entity without a world tick.
                // Its solid shell must leave with it.
                game.world.set_solid(id, None);
                // A falling block may have landed in the scene.
                if kind == "falling_block" {
                    for pos in stage() {
                        game.world.set_block(pos, blocks::AIR);
                    }
                    for &(pos, state) in &laid {
                        game.world.set_block(pos, state);
                    }
                }
                if let Some(player) = game.players.first_mut() {
                    player.position = AWAY;
                }
            }
            _ => {}
        }
    }
    for (_, game, _) in held.map(|(_, held)| held).into_iter().chain(spare) {
        game.shutdown();
    }
    if !unknown.is_empty() {
        eprintln!("not in the server yet: {unknown:?}");
    }
    (checked, wrong)
}

/// Where a mob that sets out across the river is after 100 ticks.
fn crossing(game: &mut Game, kind: &str, seed: u64) -> [f64; 2] {
    game.entities.remove_where(|_, _| true);
    let start = [11.5, f64::from(FLOOR) + 1.0, 4.5];
    let slot = summon(game, kind, start, "{Invulnerable:1b}", 0).unwrap();
    let mut finder = entity::mob::navigation::SearchScratch::default();
    let mut rng = Rng::seeded(seed);
    let far = BlockPos::new(21, FLOOR + 1, 4);
    let mob = game.entities.mob_mut(slot);
    mob.on_ground = true;
    for _ in 0..100 {
        if !mob.has_path() {
            mob.plan(&game.world, &mut finder, far);
        }
        let step = mob.follow_path(&game.world, 1.0);
        mob.tick(&game.world, None, step, &mut rng);
    }
    [mob.pos[0], mob.pos[2]]
}

const SWIMMERS: [&str; 5] = ["frog", "glow_squid", "squid", "turtle", "zombie_nautilus"];
const ITEM: &str = "{Item:{id:'minecraft:netherite_ingot',count:1}}";

fn block_row(row: &str) -> (BlockPos, BlockState) {
    let [x, y, z, id] = numbers::<4>(&row.split(' ').collect::<Vec<_>>()[1..]);
    (
        BlockPos::new(x as i32, y as i32, z as i32),
        BlockState::from_id(id as u16).unwrap(),
    )
}

fn resume(game: &mut Game, slot: Slot, row: &[&str]) {
    let (pos, velocity) = (numbers(&row[2..]), numbers(&row[5..]));
    match slot.pool() {
        entity::CARTS => {
            let cart = game.entities.cart_mut(slot);
            (cart.pos, cart.velocity) = (pos, velocity);
            (cart.on_ground, cart.fall) = (row[8] == "true", row[9].parse().unwrap());
        }
        entity::EYES => {
            let eye = game.entities.eye_mut(slot);
            (eye.pos, eye.velocity) = (pos, velocity);
        }
        entity::ARROWS => {
            let arrow = game.entities.arrow_mut(slot);
            (arrow.pos, arrow.velocity) = (pos, velocity);
        }
        entity::FIREBALLS | entity::LARGE_FIREBALLS | entity::ICE_BALLS..=entity::WIND_CHARGES => {
            let shot = game.entities.fireball_mut(slot);
            (shot.pos, shot.velocity) = (pos, velocity);
        }
        _ => {}
    }
}

/// What the player hears of an entity's movement this tick.
fn sent(game: &mut Game, packets: &mut OutboundReceiver, id: i32) -> String {
    use glowberry_data::packets::play::clientbound;
    let player = &mut game.players[0];
    player.view.radius = 8;
    player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    game.sync_entities();
    let mut sent = Vec::new();
    while let Ok(body) = packets.try_recv() {
        let mut reader = glowberry_protocol::Reader::new(&body);
        let name = match reader.varint().unwrap() {
            clientbound::SET_ENTITY_MOTION => "motion",
            clientbound::MOVE_ENTITY_POS => "move:Pos",
            clientbound::ENTITY_POSITION_SYNC => "sync",
            _ => continue,
        };
        if reader.varint().is_ok_and(|about| about == id) {
            sent.push(name);
        }
    }
    sent.join("|")
}

/// The same of a recorded tick, without the figures.
fn told(field: &str) -> String {
    let kinds = field.split('|').map(|packet| match packet {
        "move:Pos" => packet,
        _ => packet.split(':').next().unwrap(),
    });
    kinds
        .filter(|kind| ["motion", "move:Pos", "sync"].contains(kind))
        .collect::<Vec<_>>()
        .join("|")
}

/// Whether the rest of a recorded ride is out of the current's hands.
fn settled(slot: Slot, row: &[&str]) -> bool {
    let still = row[5..8].iter().all(|v| v.parse() == Ok(0.0));
    match slot.pool() {
        // Lava throws an orb about at random.
        entity::ORBS => row[6].starts_with("0.196"),
        // Stuck in the floor, or caught by it.
        entity::ARROWS => still,
        // Buoyancy is random, and the floor stops a hook in its own way.
        entity::BOBBERS => still || row[1] != "1",
        // A ravager's own leap over what blocks it.
        _ => row[6].starts_with("0.4199"),
    }
}

/// What the replay leaves out, and why.
fn skip(scene: &str, kind: &str) -> Option<&'static str> {
    let own_rules = [
        "bat", "bee", "blaze", "drowned", "parrot", "phantom", "rabbit", "vex", "wither",
    ];
    if scene.starts_with("paddle_") {
        Some("paddles at random")
    } else if scene.starts_with("types_") && own_rules.contains(&kind) {
        Some("has movement of its own, with a recording of its own")
    } else {
        None
    }
}

fn summon(game: &mut Game, kind: &str, pos: [f64; 3], nbt: &str, turn: i32) -> Option<Slot> {
    // An item at rest waits for a tick that depends on its id.
    game.next_entity_id += (turn - game.next_entity_id).rem_euclid(4);
    if kind == "fishing_bobber" {
        // The angler stays in the overworld.
        return (!game.players.is_empty()).then(|| cast(game, pos));
    }
    let data = commands::saved_compound(nbt).unwrap();
    let slot = game.summon(&format!("minecraft:{kind}"), pos, data).ok()?;
    if slot.is_mob() {
        let mob = game.entities.mob_mut(slot);
        if kind == "shulker" {
            // Match the probe's seeded relocation attempts, including the
            // first voice roll and the goal checks staggered by entity id.
            game.rng = Rng::seeded(1421);
        } else {
            // Past the first tick, which rolls for a voice.
            mob.ticks = 1;
            mob.sound_ticks = 255;
        }
    }
    Some(slot)
}

fn cast(game: &mut Game, pos: [f64; 3]) -> Slot {
    let id = game.next_entity_id;
    game.next_entity_id += 1;
    let player = &mut game.players[0];
    player.position = [16.0, f64::from(FLOOR) + 1.0, 3.0];
    player.bobber = std::num::NonZeroI32::new(id);
    player.inventory.set_slot(
        crate::inventory::HOTBAR.start,
        ItemStack::new(
            glowberry_data::ItemId::from_name("fishing_rod").unwrap(),
            1,
            None,
        ),
    );
    let mut hook = entity::bobber::Bobber::cast(id, player.entity_id, pos, 0.0, 0.0, &mut game.rng);
    hook.pos = pos;
    hook.velocity = [0.0; 3];
    game.entities.add_bobber(hook)
}

/// One tick of the entity alone. The recorded mobs had no goals, so only their
/// movement runs here, with whatever the probe told them to do.
fn step(game: &mut Game, slot: Slot, orders: Orders) {
    // The shell checks its support after movement, on the full entity turn.
    if !slot.is_mob()
        || game.entities.mob(slot).type_id.name() == entity::mob::vanilla::shulker::NAME
    {
        game.tick_entities();
        return;
    }
    let mut rng = paddling(orders.jump);
    let mob = game.entities.mob_mut(slot);
    let mut step = orders.goal.map(|[x, y, z, speed]| Step {
        point: [x, y, z],
        speed: speed * mob.speed(),
    });
    if orders.jump {
        mob.keep_paddling();
        // Ours paddles towards a point overhead.
        let [x, y, z] = mob.pos;
        let ahead = step
            .as_ref()
            .map_or(0.0, |step| (step.point[0] - x).signum() * 0.5);
        step = Some(Step {
            point: [x + ahead, y + 3.0, z],
            speed: step.map_or(0.0, |step| step.speed),
        });
    }
    let before = mob.pos;
    mob.tick(&game.world, None, step, &mut rng);
    game.entities.refile(slot, before);
}

/// How many items a hopper holds.
fn held(game: &Game, hopper: BlockPos) -> i32 {
    match game.world.block_entity(hopper).map(|entity| &entity.data) {
        Some(BlockEntityData::Storage(hopper)) => {
            hopper.items.iter().map(|item| item.count()).sum()
        }
        _ => 0,
    }
}

/// A build runs on the level's own clock, from the water being placed.
fn build<'a>(
    scene: &str,
    settle: &str,
    game: &mut Game,
    lines: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
    wrong: &mut Mismatches,
) -> usize {
    for _ in 0..settle.split(' ').nth(1).unwrap().parse().unwrap() {
        game.world.tick();
        game.tick_dimension();
    }
    while let Some(row) = lines.next_if(|line| line.starts_with("block ")) {
        let (pos, state) = block_row(row);
        let actual = game.world.block(pos);
        wrong.check(format!("{scene} blocks"), actual == state, || {
            format!("{pos:?}: {actual:?}, not {state:?}")
        });
    }
    let mut drops = Vec::new();
    while let Some(row) = lines.next_if(|line| line.starts_with("drop ")) {
        drops.push((row.splitn(7, ' ').collect::<Vec<_>>(), None));
    }
    let mut rows = BTreeMap::<usize, Vec<Vec<&str>>>::new();
    while let Some(row) =
        lines.next_if(|line| line.starts_with("live ") || line.starts_with("hopper "))
    {
        let fields: Vec<_> = row.split(' ').collect();
        rows.entry(fields[1].parse().unwrap())
            .or_default()
            .push(fields);
    }
    let mut checked = 0;
    let mut diverged = vec![false; drops.len()];
    for tick in 1..=rows.keys().next_back().copied().unwrap_or(0) {
        for (drop, id) in &mut drops {
            if drop[1].parse() == Ok(tick) {
                let slot = summon(game, drop[2], numbers(&drop[3..]), drop[6], 0).unwrap();
                *id = Some(game.entities.identity(slot).0);
            }
        }
        // The recorded herd had no goals.
        let herd: Vec<_> = game
            .entities
            .mob_slots()
            .map(|slot| (slot, game.entities.mob(slot).clone()))
            .collect();
        game.world.tick();
        game.tick_dimension();
        for (slot, mob) in herd {
            let strayed = std::mem::replace(game.entities.mob_mut(slot), mob).pos;
            game.entities.refile(slot, strayed);
            step(game, slot, Orders::default());
        }
        for row in rows.get(&tick).into_iter().flatten() {
            checked += 1;
            if row[0] == "hopper" {
                let [x, y, z] = [2, 3, 4].map(|i| row[i].parse().unwrap());
                let held = held(game, BlockPos::new(x, y, z));
                wrong.check(
                    format!("{scene} hopper"),
                    held.to_string() == row[5],
                    || format!("{row:?}: {held}"),
                );
                continue;
            }
            let index: usize = row[2].parse().unwrap();
            if diverged[index] {
                continue;
            }
            let slot = drops[index].1.and_then(|id| game.entities.by_id(id));
            let actual = slot.map(|slot| motion(game, slot).0);
            let agrees = actual.is_some_and(|pos| close(pos, numbers(&row[3..]), 1.0e-5));
            diverged[index] = !agrees;
            wrong.check(format!("{scene} {}", drops[index].0[2]), agrees, || {
                format!("{row:?}: {actual:?}")
            });
        }
    }
    checked
}

#[test]
fn a_shulker_in_a_current_finds_the_underside_of_the_floor() {
    let (_dir, mut game, _packets) = stream_game(Dimension::Overworld);
    commands::console(&mut game, "gamerule spawn_mobs false");
    commands::console(&mut game, "gamerule random_tick_speed 0");
    commands::console(&mut game, "difficulty normal");
    for x in 8..=24 {
        for z in 2..=14 {
            game.world.set_block(BlockPos::new(x, 99, z), blocks::STONE);
            if x > 8 && x < 24 {
                for y in 100..=104 {
                    game.world
                        .set_block(BlockPos::new(x, y, z), water(((x + 1) % 8) as u8));
                }
            }
        }
    }
    let slot = summon(
        &mut game,
        "shulker",
        [11.5, 100.5, 8.5],
        "{Invulnerable:1b}",
        3,
    )
    .unwrap();
    for turn in 1..=4 {
        game.tick();
        let expected = if turn == 4 {
            [19.5, 98., 2.5]
        } else {
            [11.5, 101., 8.5]
        };
        assert_eq!(game.entities.mob(slot).pos, expected, "turn {turn}");
    }
    game.shutdown();
}
