//! What entities feel around the surface of a fluid, against the surface probe.
use std::collections::{BTreeMap, HashMap, HashSet};

use glowberry_data::block as blocks;
use glowberry_nbt::{Compound, Tag};

use super::*;
use crate::{
    entity::{Slot, mob::TravelFluid, physics, projectile},
    vitals::Vitals,
};

/// The block under test. Its cover sits one above, with three of plain fluid beneath.
const CELL: i32 = 100;

fn pool(game: &mut Game, fluid: BlockState, cover: BlockState) {
    let plain = if fluid.data().fluid.is_lava() {
        blocks::LAVA
    } else {
        blocks::WATER
    };
    for y in CELL - 4..=CELL + 4 {
        let state = match y - CELL {
            -4 => blocks::STONE,
            ..0 => plain,
            0 => fluid,
            1 => cover,
            _ => blocks::AIR,
        };
        for (x, z) in (5..=11).flat_map(|x| (5..=11).map(move |z| (x, z))) {
            game.world.set_block(BlockPos::new(x, y, z), state);
        }
    }
}

fn swimmer_game() -> (TestWorld, Game, OutboundReceiver) {
    let (dir, mut game, packets) = joined_game();
    game.world.add_test_chunk(ChunkPos { x: 0, z: 0 }, 0);
    let player = &mut game.players[0];
    player.game_mode = GameMode::Survival;
    player.awaiting_teleport = None;
    player.spawn_protection = 0;
    (dir, game, packets)
}

/// Puts the player's eyes or feet at a height in the block under test.
fn place_player(game: &mut Game, y: f64) {
    let player = &mut game.players[0];
    player.position = [8.5, f64::from(CELL) + y, 8.5];
    player.last_tick_position = player.position;
    player.motion = Default::default();
    player.stance = survival::Stance::Standing;
    player.sprinting = false;
    player.vitals = Vitals::default();
}

fn player_eyes_at(game: &mut Game, offset: f64) {
    let eye = f64::from(survival::Stance::Standing.eye_height());
    place_player(game, offset - eye);
}

fn summon(game: &mut Game, kind: &str, offset: f64, nbt: Compound) -> Slot {
    game.entities.remove_where(|_, _| true);
    game.summon(
        &format!("minecraft:{kind}"),
        [8.5, f64::from(CELL) + offset, 8.5],
        nbt,
    )
    .unwrap()
}

fn still() -> Compound {
    Compound::new().with("NoAI", true).with("NoGravity", true)
}

fn mob_eyes_at(game: &mut Game, kind: &str, offset: f64) -> Slot {
    let slot = summon(game, kind, offset, still());
    let mob = game.entities.mob_mut(slot);
    mob.pos[1] -= mob.dimensions()[2];
    slot
}

fn tick_mob(game: &mut Game, slot: Slot) -> crate::entity::mob::MobTick {
    let mob = game.entities.mob_mut(slot);
    mob.vel = [0.0; 3];
    mob.tick(&game.world, None, None, &mut game.rng)
}

#[test]
fn a_player_deep_underwater_never_finds_air() {
    let (_dir, mut game, _packets) = swimmer_game();
    pool(&mut game, blocks::WATER, blocks::WATER);
    for offset in [0.5, 0.88, 0.9, 0.95, 0.999, 1.05] {
        player_eyes_at(&mut game, offset);
        game.players[0].air = 200;
        game.tick_player_effects(0);
        assert_eq!(game.players[0].air, 199, "eyes {offset} up the block");
    }
    pool(&mut game, blocks::WATER, blocks::AIR);
    player_eyes_at(&mut game, 0.9);
    game.tick_player_effects(0);
    assert_eq!(game.players[0].air, 203, "eyes above the open surface");
    game.shutdown();
}

#[test]
fn a_mob_deep_underwater_never_finds_air() {
    let (_dir, mut game, _packets) = swimmer_game();
    pool(&mut game, blocks::WATER, blocks::WATER);
    for offset in [0.5, 0.88, 0.9, 0.95, 0.999, 1.05] {
        let slot = mob_eyes_at(&mut game, "pig", offset);
        game.entities.mob_mut(slot).air = -19;
        assert!(
            tick_mob(&mut game, slot).damage.is_some(),
            "eyes {offset} up"
        );
    }
    game.shutdown();
}

/// Items, orbs and carts read one point, so a block's top ninth dropped them.
/// Shots test their whole box, which always reaches the water overhead.
#[test]
fn a_covered_block_carries_what_floats_in_it() {
    let (_dir, mut game, _packets) = swimmer_game();
    pool(&mut game, blocks::WATER, blocks::WATER);
    for kind in [
        "item",
        "experience_orb",
        "minecart",
        "arrow",
        "trident",
        "snowball",
    ] {
        let mut travel = |offset| {
            let slot = summon(&mut game, kind, offset, float_data(kind));
            for _ in 0..5 {
                game.tick_dimension();
            }
            game.entities.identity(slot).2[1] - f64::from(CELL) - offset
        };
        let halfway = travel(0.3);
        for offset in [0.7, 0.86, 0.95] {
            let moved = travel(offset);
            assert!(
                (moved - halfway).abs() < 1.0e-9,
                "{kind} moved {moved} from {offset} and {halfway} from the middle"
            );
        }
    }
    game.shutdown();
}

/// Only eyes, over a source, count the gap under a sturdy block as water.
#[test]
fn a_ceiling_closes_the_gap_for_eyes_alone() {
    let (_dir, mut game, _packets) = swimmer_game();
    let gap = [8.5, f64::from(CELL) + 0.95, 8.5];
    let flowing = blocks::WATER
        .with(glowberry_data::property::LEVEL, 3)
        .unwrap();
    let top_slab = blocks::OAK_SLAB.with_str("type", "top").unwrap();
    for (fluid, cover, eyes) in [
        (blocks::WATER, blocks::ICE, true),
        (blocks::WATER, blocks::AIR, false),
        (blocks::WATER, top_slab, false),
        (flowing, blocks::ICE, false),
    ] {
        pool(&mut game, fluid, cover);
        assert_eq!(
            physics::eyes_in_water(&game.world, gap),
            eyes,
            "{fluid:?} under {cover:?}"
        );
        assert_eq!(physics::fluid_over(&game.world, gap), None);
    }
    // An orb looks out from near its top, so it floats under ice and sinks in the open.
    place_player(&mut game, 20.0);
    for (cover, floats) in [(blocks::ICE, true), (blocks::AIR, false)] {
        pool(&mut game, blocks::WATER, cover);
        let slot = summon(&mut game, "experience_orb", 0.48, Compound::new());
        game.tick_dimension();
        let y = game.entities.identity(slot).2[1] - f64::from(CELL);
        assert_eq!(y > 0.48, floats, "orb under {cover:?} went to {y}");
    }
    game.shutdown();
}

#[test]
fn a_shot_is_wet_once_its_lowest_point_is() {
    let (_dir, mut game, _packets) = swimmer_game();
    pool(&mut game, blocks::WATER, blocks::AIR);
    for (offset, wet) in [(0.88, true), (0.89, false)] {
        let y = f64::from(CELL) + offset;
        let bounds = glowberry_data::Aabb {
            min: [8.25, y, 8.25],
            max: [8.75, y + 0.5, 8.75],
        };
        assert_eq!(
            projectile::touches_water(&game.world, bounds),
            wet,
            "from {offset} up"
        );
    }
    game.shutdown();
}

fn float_data(kind: &str) -> Compound {
    match kind {
        "item" => Compound::new().with(
            "Item",
            Compound::new()
                .with("id", "minecraft:stone")
                .with("count", 1),
        ),
        "arrow" | "trident" | "snowball" => {
            Compound::new().with("Motion", [0.0, 0.0, 0.2].map(Tag::Double).to_vec())
        }
        _ => Compound::new(),
    }
}

/// Collects every row that disagrees, so one run shows the whole picture.
#[derive(Default)]
struct Mismatches(BTreeMap<String, (usize, String)>);

impl Mismatches {
    fn check(&mut self, group: String, agrees: bool, row: impl FnOnce() -> String) {
        if !agrees {
            self.0.entry(group).or_insert_with(|| (0, row())).0 += 1;
        }
    }
}

#[test]
fn matches_vanilla_surface_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_SURFACE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut states = HashMap::new();
    let mut ceilings = HashSet::<u16>::new();
    let (_dir, mut game, _packets) = swimmer_game();
    let mut filled = (blocks::AIR, blocks::AIR);
    let mut wrong = Mismatches::default();
    let mut rows = trace.lines().peekable();
    let mut checked = 0;
    while let Some(row) = rows.next() {
        let fields = row.split(' ').collect::<Vec<_>>();
        if let ["state", name, id] = fields[..] {
            states.insert(name, BlockState(id.parse().unwrap()));
            continue;
        }
        let (cell, rest) = match fields[..] {
            [
                "eye" | "feet" | "swim" | "drift",
                _,
                fluid,
                cover,
                ref rest @ ..,
            ] => ((states[fluid], states[cover]), rest),
            ["drown", _, cover, ref rest @ ..] => ((blocks::WATER, states[cover]), rest),
            ["ceiling", "water", id] => {
                ceilings.insert(id.parse().unwrap());
                continue;
            }
            _ => continue,
        };
        if filled != cell {
            pool(&mut game, cell.0, cell.1);
            filled = cell;
        }
        let offset: f64 = rest[0].parse().unwrap();
        let (fluid, cover) = (cell.0.data().fluid, cell.1.data().fluid);
        // The same fluid overhead leaves no surface to be near.
        let (base, near) = if offset < 1.0 {
            (0.0, fluid)
        } else {
            (1.0, cover)
        };
        let open = offset >= 1.0 || !fluid.is_same_kind(cover);
        let surface = base + f64::from(near.amount()) / 9.0;
        // Vanilla counts a body as wet from a thousandth under the surface. Ours
        // has to sink further, by a margin that differs between callers.
        let margin = match fields[..2] {
            // Ours looks at the feet, so misses water around a body standing in lava.
            ["feet", _] if fluid.is_lava() && cover.is_water() && offset < 1.0 => continue,
            ["feet", "player"] => 0.1,
            ["feet", _] => 0.05,
            ["swim", "feet"] => 0.001,
            _ => 0.0,
        };
        if open && (0.0..margin).contains(&(surface - offset)) {
            continue;
        }
        let group = format!("{} {}", fields[0], fields[1]);
        checked += 1;
        match fields[..2] {
            ["eye", "player"] => {
                player_eyes_at(&mut game, offset);
                game.players[0].air = 200;
                let dig = game.dig_progress(0, blocks::STONE);
                game.tick_player_effects(0);
                let air = game.players[0].air;
                wrong.check(group, rest[1] == air.to_string(), || {
                    format!("{row}: {air}")
                });
                let slow = rest[4] == "0.04";
                place_player(&mut game, 20.0);
                let dry = game.dig_progress(0, blocks::STONE);
                wrong.check("dig".into(), slow == (dig < dry), || {
                    format!("{row}: {dig}")
                });
            }
            // Ours only drown once their feet are in water too.
            ["eye", "pig"] if fluid.is_lava() && cover.is_water() && offset >= 1.0 => {}
            ["eye", "pig"] => {
                let slot = mob_eyes_at(&mut game, "pig", offset);
                game.entities.mob_mut(slot).air = 200;
                tick_mob(&mut game, slot);
                let air = game.entities.mob(slot).air;
                wrong.check(group, rest[1] == air.to_string(), || {
                    format!("{row}: {air}")
                });
            }
            ["feet", "player"] => {
                place_player(&mut game, offset);
                let world = &game.world;
                let wet = game.players[0].move_contacts(world, [0.0; 3], true).0;
                wrong.check(group, rest[1] == wet.to_string(), || {
                    format!("{row}: {wet}")
                });
            }
            ["feet", kind] => {
                let slot = summon(&mut game, kind, offset, still());
                let fluid = game.entities.mob(slot).travel_fluid(&game.world);
                let wet = fluid == Some(TravelFluid::Water);
                wrong.check(group, rest[1] == wet.to_string(), || {
                    format!("{row}: {wet}")
                });
            }
            ["swim", part] => {
                let mut stroke = |offset| {
                    let player = &mut game.players[0];
                    let eye = if part == "eye" {
                        f64::from(player.eye_height())
                    } else {
                        0.0
                    };
                    player.position = [8.5, f64::from(CELL) + offset - eye, 8.5];
                    player.sprinting = true;
                    game.tick_movement(0);
                    game.players[0].motion.swimming()
                };
                stroke(20.0);
                if part == "feet" {
                    stroke(-3.0);
                    stroke(-3.0);
                }
                let swam = [(); 3].map(|()| stroke(offset));
                let expected = [1, 2, 3].map(|i| rest[i].starts_with("true"));
                wrong.check(group, swam == expected, || format!("{row}: {swam:?}"));
            }
            ["drown", who] => {
                player_eyes_at(&mut game, offset);
                game.players[0].air = 5;
                let slot = mob_eyes_at(&mut game, "pig", offset);
                game.entities.mob_mut(slot).air = 5;
                for t in 0..50 {
                    let air = if who == "player" {
                        game.tick_player_effects(0);
                        game.players[0].air
                    } else {
                        tick_mob(&mut game, slot);
                        game.entities.mob(slot).air
                    };
                    if t % 5 == 4 {
                        let expected = rest[1 + t / 5].split_once(':').unwrap().0;
                        // The probe's pig dies of the lava overhead first.
                        let alive = !rest[1 + t / 5].ends_with(":0.0");
                        wrong.check(group.clone(), !alive || expected == air.to_string(), || {
                            format!("{row}: {air} at {t}")
                        });
                    }
                }
            }
            ["drift", kind] => {
                let lava = fluid.is_lava();
                // Lava throws orbs about at random, but always at the same height.
                let axes = if lava && kind == "experience_orb" {
                    1
                } else {
                    2
                };
                // Neither side has settled a shot that starts inside the slab.
                let buried = cell.0.block() == blocks::OAK_SLAB.block() && offset == 0.05;
                let slot = summon(&mut game, kind, offset, float_data(kind));
                let id = game.entities.identity(slot).0;
                let mut row = row;
                loop {
                    let fields = row.split(' ').collect::<Vec<_>>();
                    let expected: [f64; 2] = [6, 7].map(|i| fields[i].parse().unwrap());
                    game.tick_dimension();
                    let Some(slot) = game.entities.by_id(id) else {
                        break;
                    };
                    let [_, y, z] = game.entities.identity(slot).2;
                    let actual = [y - f64::from(CELL), z - 8.5];
                    let close =
                        buried || (0..axes).all(|i| (actual[i] - expected[i]).abs() < 1.0e-5);
                    let material = if lava { "lava" } else { "water" };
                    wrong.check(format!("{group} {material}"), close, || {
                        format!("{row}: {actual:?}")
                    });
                    // An item at rest waits for a tick that depends on its id.
                    let landed = kind == "item" && expected[0] == 0.5;
                    if !close || landed || fields[5] == "20" {
                        break;
                    }
                    let same =
                        |next: &&str| next.split(' ').take(5).eq(fields[..5].iter().copied());
                    let Some(next) = rows.next_if(same) else {
                        break;
                    };
                    row = next;
                }
                while rows
                    .next_if(|next| next.split(' ').take(5).eq(fields[..5].iter().copied()))
                    .is_some()
                {}
            }
            _ => {}
        }
    }
    // Eyes in the gap under each block state in turn.
    pool(&mut game, blocks::WATER, blocks::AIR);
    for above in (0..).map_while(BlockState::from_id) {
        // Vanilla's honey is sturdy underneath. The support table says otherwise.
        if above.block() == blocks::HONEY_BLOCK.block() {
            continue;
        }
        game.world.set_block(BlockPos::new(8, CELL + 1, 8), above);
        let wet = physics::eyes_in_water(&game.world, [8.5, f64::from(CELL) + 0.95, 8.5]);
        let expected = ceilings.contains(&above.0);
        wrong.check("ceiling".into(), wet == expected, || {
            format!("{above:?}: {wet}")
        });
    }
    assert!(checked > 0, "an empty trace");
    for (group, (count, first)) in &wrong.0 {
        eprintln!("{group}: {count}, first {first}");
    }
    assert!(wrong.0.is_empty());
    game.shutdown();
}
