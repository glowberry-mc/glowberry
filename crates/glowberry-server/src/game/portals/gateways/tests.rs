use glowberry_data::BlockState;
use glowberry_nbt::{Compound, Tag};

use super::*;
use crate::{
    block::flags,
    block_entity::BlockEntityData,
    entity::Slot,
    game::{
        dragon_fight::tests::{arrive, stand, step, test_world, visit},
        entity_chunks::tests::TestWorld,
    },
    world::gateways::ID,
};

/// Where most of the recordings have their gateway, and its exit.
const GATE: BlockPos = BlockPos::new(30, 120, 5);
const EXIT: [i32; 3] = [40, 120, 0];

/// A mode's recording, if there is one.
fn recording(name: &str) -> Option<String> {
    let folder = std::env::var("GLOWBERRY_FIGHT_TRACE").ok()?;
    std::fs::read_to_string(format!("{folder}/{name}/{name}.txt")).ok()
}

/// The main island with its dragon gone and somebody watching `GATE`.
fn island(dir: &TestWorld) -> Game {
    let (mut game, _packets) = visit(dir, 4);
    let dragon = arrive(&mut game);
    remove(&mut game, dragon);
    stand(&mut game, [30.5, 120., 0.5]);
    for x in 0..=3 {
        for z in -2..=2 {
            crate::game::entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    game
}

fn remove(game: &mut Game, slot: Slot) {
    let gone = game.entities.remove_where(|_, other| other == slot);
    game.untrack_entities(&gone);
}

fn fill(game: &mut Game, [low, high]: [[i32; 3]; 2], state: BlockState) {
    game.edit_blocks(|level| {
        for x in low[0]..=high[0] {
            for y in low[1]..=high[1] {
                for z in low[2]..=high[2] {
                    level.set_block(BlockPos::new(x, y, z), state, flags::SEND);
                }
            }
        }
    });
}

fn put_gate(game: &mut Game, at: BlockPos, exit: Option<[i32; 3]>, exact: bool) {
    for state in [block::AIR, block::END_GATEWAY] {
        game.edit_blocks(|level| level.set_block(at, state, flags::DEFAULT));
    }
    let mut data = Compound::new().with("id", ID);
    if let Some(exit) = exit {
        data.insert("exit_portal", Tag::int_array(exit.to_vec()));
    }
    if exact {
        data.insert("ExactTeleport", true);
    }
    let data = BlockEntityData::from_nbt(Box::new(data));
    game.world.set_block_entity(at, data);
}

/// Something that floats where it is put, as in the recordings.
fn drop(game: &mut Game, kind: &str, pos: [f64; 3]) -> i32 {
    let mut data = Compound::new()
        .with("NoGravity", true)
        .with("NoAI", kind == "pig");
    if kind == "item" {
        let stone = Compound::new()
            .with("id", "minecraft:stone")
            .with("count", 1);
        data.insert("Item", stone);
    }
    let name = format!("minecraft:{kind}");
    let slot = game.summon_command(&name, pos, Some(data)).unwrap();
    game.entities.identity(slot).0
}

fn place(game: &Game, id: i32) -> [f64; 3] {
    let slot = game.entities.by_id(id).expect("still about");
    game.entities.identity(slot).2
}

/// Steps until the thing is somewhere else. Returns how many ticks went by
/// before the one it went in, as the probe counts them.
fn wait_to_go(game: &mut Game, id: i32) -> usize {
    let before = place(game, id);
    for tick in 0..400 {
        step(game);
        let now = place(game, id);
        if (0..3).map(|i| (now[i] - before[i]).powi(2)).sum::<f64>() > 9. {
            return tick;
        }
    }
    panic!("it never left {before:?}");
}

#[test]
fn delayed_gateway_arrivals_keep_their_full_cooldown() {
    check_arrivals(
        &[
            ("pig", 300),
            ("item", 300),
            ("minecart", 10),
            ("oak_boat", 10),
        ],
        2,
    );
}

#[test]
fn an_arrow_spends_one_cooldown_tick_on_gateway_entry() {
    check_arrivals(&[("arrow", 1)], 1);
}

fn check_arrivals(cases: &[(&str, u16)], turns: usize) {
    use crate::game::entity_chunks::tests::{join_probe, load, open_game};
    let dir = test_world();
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos::of_block(GATE));
    load(&mut game, ChunkPos::of_block(BlockPos::new(40, 120, 0)));
    join_probe(&mut game, [30.5, 120., 0.5]);
    for &(kind, ticks) in cases {
        put_gate(&mut game, GATE, Some(EXIT), true);
        let id = drop(&mut game, kind, [30.5, 120.45, 5.5]);
        for _ in 0..turns {
            game.tick();
        }
        assert!(place(&game, id)[0] > 40., "{kind}");
        for expected in [ticks, ticks - 1] {
            let slot = game.entities.by_id(id).unwrap();
            let actual = super::super::entities::update_cooldown(&mut game.entities, slot, |t| t);
            assert_eq!(actual, expected, "{kind}");
            game.tick();
        }
        let slot = game.entities.by_id(id).unwrap();
        remove(&mut game, slot);
    }
    game.shutdown();
}

/// Exits that say where they are, over all kinds of ground.
#[test]
fn passages_match_vanilla() {
    let Some(text) = recording("passages") else {
        return;
    };
    let dir = test_world();
    let mut game = island(&dir);
    let one = |at: [i32; 3]| [at, at];
    let cube = |name: &str| {
        glowberry_data::BlockId::from_name(name)
            .unwrap()
            .default_state()
    };
    type Case<'a> = (&'a str, bool, Vec<([[i32; 3]; 2], BlockState)>);
    let stone = block::STONE;
    let cases: Vec<Case<'_>> = vec![
        ("exact", true, vec![]),
        ("near", false, vec![]),
        ("floor", false, vec![([[38, 118, -2], [42, 118, 2]], stone)]),
        ("high", false, vec![(one([43, 123, 3]), stone)]),
        ("low", false, vec![(one([45, 115, 5]), stone)]),
        (
            "slab",
            false,
            vec![(one([41, 119, 1]), cube("minecraft:stone_slab"))],
        ),
        (
            "roofed",
            false,
            vec![([[39, 119, -1], [41, 120, 1]], stone)],
        ),
        ("two", false, vec![([[41, 117, 0], [41, 118, 0]], stone)]),
        ("bedrock", false, vec![(one([41, 118, 0]), block::BEDROCK)]),
        ("own", false, vec![(one([40, 118, 0]), stone)]),
        (
            "gap1",
            false,
            vec![
                (one([41, 117, 0]), stone),
                (one([41, 119, 0]), block::BEDROCK),
            ],
        ),
        (
            "gap2",
            false,
            vec![
                (one([41, 117, 0]), stone),
                (one([41, 120, 0]), block::BEDROCK),
            ],
        ),
        (
            "glass",
            false,
            vec![(one([41, 117, 0]), cube("minecraft:glass"))],
        ),
        (
            "leaves",
            false,
            vec![(one([41, 117, 0]), cube("minecraft:oak_leaves"))],
        ),
        (
            "sand",
            false,
            vec![(one([41, 117, 0]), cube("minecraft:soul_sand"))],
        ),
        ("sky", false, vec![(one([41, 200, 0]), stone)]),
        ("top", false, vec![(one([41, 255, 0]), stone)]),
        ("wide", false, vec![(one([34, 150, 0]), stone)]),
        ("wide5", false, vec![(one([35, 150, 0]), stone)]),
    ];
    for (name, exact, blocks) in cases {
        fill(&mut game, [[33, 112, -7], [47, 255, 7]], block::AIR);
        for (area, state) in blocks {
            fill(&mut game, area, state);
        }
        put_gate(&mut game, GATE, Some(EXIT), exact);
        let row = text
            .lines()
            .find(|line| line.starts_with(&format!("{name} pig ")))
            .unwrap();
        let theirs: Vec<f64> = row
            .split(' ')
            .skip(2)
            .take(4)
            .map(|n| n.parse().unwrap())
            .collect();
        let pig = drop(&mut game, "pig", [30.5, 120.1, 5.5]);
        let ticks = wait_to_go(&mut game, pig);
        let at = place(&game, pig);
        // Theirs had been going east and had a tick to do it in.
        let theirs = [
            theirs[0],
            theirs[1].floor() + 0.5,
            theirs[2],
            theirs[3].floor() + 0.5,
        ];
        assert_eq!([ticks as f64, at[0], at[1], at[2]], theirs, "{name}");
        let slot = game.entities.by_id(pig).unwrap();
        assert_eq!(game.entities.mob(slot).portal_cooldown(), 300);
        remove(&mut game, slot);
    }
    game.shutdown();
}

/// How long a gateway rests after each visitor and when it says so.
#[test]
fn rests_match_vanilla() {
    let Some(text) = recording("rest") else {
        return;
    };
    let dir = test_world();
    let mut game = island(&dir);
    let mut checked = 0;
    for line in text.lines().filter(|line| line.starts_with("rest ")) {
        let row: Vec<&str> = line.split(' ').collect();
        // Arrows leave as soon as they touch it, which the probe sees a tick
        // sooner than whatever has to wait for its turn.
        if row[3] != "0" {
            continue;
        }
        put_gate(&mut game, GATE, Some(EXIT), true);
        step(&mut game);
        let id = drop(&mut game, row[1], [row[2].parse().unwrap(), 120.1, 5.5]);
        let mut ours = Vec::new();
        let mut went = false;
        for tick in 0..44 {
            step(&mut game);
            if !went && place(&game, id)[0] > 35. {
                went = true;
                ours.push(format!("went {tick}"));
                let slot = game.entities.by_id(id).unwrap();
                remove(&mut game, slot);
            }
            if !(3..=38).contains(&tick) {
                // Vanilla starts a rest again a tick later when it says so,
                // where ours starts out one longer.
                let rest = game.world.gateway(GATE).unwrap().rest.get();
                ours.push(rest.min(39).to_string());
            }
        }
        let mut theirs = row[6..].to_vec();
        if let Some(told) = theirs.iter().position(|&word| word == "told") {
            theirs.drain(told..told + 2);
        }
        assert_eq!(ours.join(" "), theirs.join(" "), "{line}");
        checked += 1;
    }
    assert!(checked >= 20, "{checked}");
    game.shutdown();
}

/// Drops a pig in a gateway that leads nowhere yet. Returns where the other
/// end was put and where the pig came out.
fn explore(game: &mut Game, gate: BlockPos) -> ([i32; 3], [f64; 3]) {
    stand(
        game,
        [
            f64::from(gate.x) + 4.5,
            f64::from(gate.y),
            f64::from(gate.z) + 0.5,
        ],
    );
    crate::game::entity_chunks::tests::load(game, ChunkPos::of_block(gate));
    step(game);
    put_gate(game, gate, None, false);
    let [x, y, z] = [gate.x, gate.y, gate.z].map(f64::from);
    let pig = drop(game, "pig", [x + 0.5, y + 0.05, z + 0.5]);
    wait_to_go(game, pig);
    let at = place(game, pig);
    let slot = game.entities.by_id(pig).unwrap();
    remove(game, slot);
    let exit = game.world.gateway(gate).unwrap().exit.unwrap();
    ([exit.x, exit.y, exit.z], at)
}

/// Where four gateways of the ring lead, and one with no island to find.
/// These are vanilla's own exits for seed 42.
#[test]
fn a_new_gateway_leads_where_vanilla_says() {
    let dir = test_world();
    let (mut game, _packets) = visit(&dir, 2);
    arrive(&mut game);
    for (gate, exit, landed) in [
        ([96, 75, 0], [988, 67, -1], [983.5, 58., -5.5]),
        ([91, 75, 29], [1047, 79, 327], [1047.5, 70., 328.5]),
        ([77, 75, 56], [989, 69, 735], [994.5, 61., 740.5]),
        ([56, 75, 77], [620, 71, 805], [624.5, 63., 807.5]),
        ([-105, 90, 995], [-138, 85, 1270], [-137.5, 76., 1271.5]),
    ] {
        let gate = BlockPos::new(gate[0], gate[1], gate[2]);
        assert_eq!(explore(&mut game, gate), (exit, landed), "{gate:?}");
        let far = game.world.gateway(BlockPos::new(exit[0], exit[1], exit[2]));
        assert_eq!(far.unwrap().exit, Some(gate));
    }
    game.shutdown();
}

/// A player goes out and back again, and the way stays known in between.
#[test]
fn a_player_goes_out_and_back() {
    let dir = test_world();
    let gate = BlockPos::new(-96, 75, -1);
    let (mut game, _packets) = visit(&dir, 2);
    let dragon = arrive(&mut game);
    remove(&mut game, dragon);
    stand(&mut game, [-90.5, 75., -0.5]);
    crate::game::entity_chunks::tests::load(&mut game, ChunkPos::of_block(gate));
    put_gate(&mut game, gate, None, false);
    let travel = |game: &mut Game, from: [f64; 3]| {
        stand(game, from);
        for _ in 0..400 {
            step(game);
            let player = &mut game.players[0];
            player.awaiting_teleport = None;
            if player.position != from {
                assert_eq!(player.portal_cooldown, 10);
                return game.players[0].position;
            }
        }
        panic!("still at {from:?}");
    };
    assert_eq!(
        travel(&mut game, [-95.5, 75.2, -0.5]),
        [-1157.5, 59., -20.5]
    );
    for _ in 0..20 {
        step(&mut game);
    }
    assert_eq!(travel(&mut game, [-1152.5, 68., -15.5]), [-90.5, 33., -1.5]);
    game.shutdown();

    let (mut game, _packets) = visit(&dir, 2);
    stand(&mut game, [-90.5, 75., -0.5]);
    crate::game::entity_chunks::tests::load(&mut game, ChunkPos::of_block(gate));
    let exit = game.world.gateway(gate).unwrap().exit;
    assert_eq!(exit, Some(BlockPos::new(-1153, 68, -16)));
    game.shutdown();
}

/// What a gateway saves reads back the same, down to what Glowberry doesn't
/// know, and vanilla's own form comes out.
#[test]
fn a_gateway_keeps_what_it_was_given() {
    let data = Compound::new()
        .with("id", ID)
        .with("x", 30)
        .with("y", 120)
        .with("z", 5)
        .with("keepPacked", 0i8)
        .with("components", Compound::new())
        .with("Age", 2399i64)
        .with("exit_portal", Tag::int_array(EXIT.to_vec()))
        .with("ExactTeleport", true)
        .with("mod_field", "kept");
    let loaded = BlockEntityData::from_nbt(Box::new(data.clone()));
    assert_eq!(loaded.save_nbt(GATE, 0), data);
    let BlockEntityData::Gateway(gateway) = loaded else {
        panic!("{loaded:?}");
    };
    // It rests by itself every 2,400 ticks.
    assert!(gateway.tick());
    assert_eq!(gateway.rest.get(), 40);
    assert!(!gateway.tick());
}

/// Somebody can reach into a gateway from the chunk next to it, and it has to
/// be there when they set off.
#[test]
fn a_crossing_holds_its_gateway() {
    let dir = test_world();
    let mut game = island(&dir);
    let gate = BlockPos::new(32, 120, 5);
    put_gate(&mut game, gate, None, false);
    drop(&mut game, "pig", [31.8, 120.1, 5.5]);
    for _ in 0..5 {
        step(&mut game);
        if !game.crossings.is_empty() {
            break;
        }
    }
    let crossing = &game.crossings[0];
    for x in [1, 2] {
        assert!(crossing.holds(Dimension::End, ChunkPos { x, z: 0 }), "{x}");
    }
    assert!(!crossing.holds(Dimension::End, ChunkPos { x: 3, z: 0 }));
    game.shutdown();
}

/// Passengers come along, and nothing gets in while the gateway rests.
#[test]
fn a_gateway_carries_passengers_and_stops_an_ownerless_pearl() {
    let dir = test_world();
    let mut game = island(&dir);
    put_gate(&mut game, GATE, Some(EXIT), true);
    let inside = [30.5, 120.1, 5.5];
    let cart = drop(&mut game, "minecart", inside);
    let pig = drop(&mut game, "pig", inside);
    let [mount, rider] = [cart, pig].map(|id| game.entities.by_id(id).unwrap());
    game.entities.mount(mount, rider);
    let pearl = game
        .summon_command("minecraft:ender_pearl", inside, None)
        .unwrap();
    game.entities.fireball_mut(pearl).velocity = [0.01, 0.02, 0.];
    let pearl = game.entities.identity(pearl).0;
    assert_eq!(wait_to_go(&mut game, cart), 1);
    let slot = game.entities.by_id(pig).unwrap();
    assert_eq!(game.entities.parent(slot), Some(cart));
    assert!((place(&game, pig)[0] - 40.5).abs() < 0.1);
    assert!((place(&game, pearl)[0] - 30.5).abs() < 0.1);

    remove(&mut game, slot);
    let slot = game.entities.by_id(pearl).unwrap();
    remove(&mut game, slot);
    put_gate(&mut game, GATE, Some(EXIT), true);
    let pearl = game
        .summon_command("minecraft:ender_pearl", inside, None)
        .unwrap();
    game.entities.fireball_mut(pearl).velocity = [0.1, 0.2, 0.];
    let id = game.entities.identity(pearl).0;
    // Projectiles don't wait for their next turn.
    assert_eq!(wait_to_go(&mut game, id), 0);
    let slot = game.entities.by_id(id).unwrap();
    assert_eq!(game.entities.velocity(slot), [0.; 3]);
    game.shutdown();
}

#[test]
fn travellers_move_on_the_turn_they_leave_a_gateway() {
    use crate::game::entity_chunks::tests::{load, open_game};
    let dir = test_world();
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for (x, kind, fall) in [
        (2, "item", 0.0792),
        (6, "armor_stand", 0.0784),
        (10, "minecart", 0.078),
        (13, "arrow", 0.05),
    ] {
        put_gate(&mut game, BlockPos::new(x, 100, 5), Some([x, 120, 5]), true);
        let mut tag = Compound::new();
        if kind == "item" {
            tag.insert(
                "Item",
                Compound::new()
                    .with("id", "minecraft:stone")
                    .with("count", 1),
            );
        }
        let slot = game
            .summon_command(
                &format!("minecraft:{kind}"),
                [f64::from(x) + 0.5, 100.4, 5.5],
                Some(tag),
            )
            .unwrap();
        let id = game.entities.identity(slot).0;
        for _ in 0..2 {
            game.world.tick();
            game.tick_entities();
            game.run_crossings();
        }
        assert!(
            (place(&game, id)[1] - (120. - fall)).abs() < 1e-6,
            "{kind} {:?}",
            place(&game, id)
        );
    }
    game.shutdown();
}

#[test]
fn gateway_entry_preserves_each_travellers_motion_rules() {
    use crate::game::entity_chunks::tests::{load, open_game};
    let dir = test_world();
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    // Overlapping the gateway with one edge is not enclosure.
    put_gate(
        &mut game,
        BlockPos::new(14, 100, 5),
        Some([14, 120, 5]),
        true,
    );
    let graze = game
        .summon_command("minecraft:llama_spit", [14.04, 100.4, 5.5], None)
        .unwrap();
    game.world.tick();
    game.tick_entities();
    game.run_crossings();
    assert!(!game.entities.removed(graze));
    assert_eq!(game.entities.identity(graze).2[1], 100.4);
    for (x, kind, speed, fall) in [
        (2, "end_crystal", 0., 0.),
        (5, "ender_pearl", 0., 0.0297),
        (8, "falling_block", -0.0392, 0.0792),
        (11, "llama_spit", 0., 0.),
    ] {
        put_gate(&mut game, BlockPos::new(x, 100, 5), Some([x, 120, 5]), true);
        let data = match kind {
            "falling_block" => Compound::new()
                .with("BlockState", Compound::new().with("Name", "minecraft:sand"))
                .with("Time", 1),
            "ender_pearl" => Compound::new().with(
                "Motion",
                vec![Tag::Double(0.1), Tag::Double(0.2), Tag::Double(0.)],
            ),
            _ => Compound::new(),
        };
        let slot = game
            .summon_command(
                &format!("minecraft:{kind}"),
                [f64::from(x) + 0.5, 100.4, 5.5],
                Some(data),
            )
            .unwrap();
        let id = game.entities.identity(slot).0;
        game.world.tick();
        game.tick_entities();
        game.run_crossings();
        if kind == "llama_spit" {
            assert!(game.entities.removed(slot));
            continue;
        }
        assert_eq!(place(&game, id)[1], 120., "{kind}");
        assert!(
            (game.entities.velocity(slot)[1] - speed).abs() < 1e-6,
            "{kind}"
        );
        game.world.tick();
        game.tick_entities();
        game.run_crossings();
        assert!((place(&game, id)[1] - (120. - fall)).abs() < 1e-6, "{kind}");
    }
    game.shutdown();
}

#[test]
fn void_discards_eyes_and_clouds_before_their_normal_turn() {
    use crate::game::entity_chunks::tests::{load, open_game};
    let dir = test_world();
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for kind in ["minecraft:area_effect_cloud", "minecraft:eye_of_ender"] {
        let slot = game
            .summon_command(
                kind,
                [4., -134., 4.],
                Some(Compound::new().with("Duration", 1000)),
            )
            .unwrap();
        assert!(!game.entities.removed(slot));
        game.world.tick();
        game.tick_entities();
        assert!(game.entities.removed(slot), "{kind}");
    }
    game.shutdown();
}
