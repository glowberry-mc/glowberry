use crate::{
    entity::{BOATS, CARTS, Slot, mob::BABY_AGE},
    game::{
        Game,
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        redstone::tests::state,
    },
    vitals::DamageKind,
    world::{chunk::ChunkPos, scoreboard::Team},
};
use glowberry_anvil::gamerules::{RuleValue, find_rule};
use glowberry_data::{block, packets::play::clientbound as ids};
use glowberry_nbt::Compound;
use glowberry_protocol::packets::{block::BlockPos, play::GameMode};
use std::time::Instant;
use uuid::Uuid;

fn fresh_game() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-push-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    for cx in -1..=1 {
        for cz in -1..=1 {
            load(&mut game, ChunkPos { x: cx, z: cz });
        }
    }
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    game.world
        .set_game_rule(find_rule("advance_time").unwrap(), RuleValue::Bool(false));
    game.world
        .set_game_rule(find_rule("random_tick_speed").unwrap(), RuleValue::Int(0));
    game.world.set_game_rule(
        find_rule("natural_health_regeneration").unwrap(),
        RuleValue::Bool(false),
    );
    game.world.set_game_rule(
        find_rule("max_entity_cramming").unwrap(),
        RuleValue::Int(24),
    );
    build_floor(&mut game, false);
    (dir, game)
}

fn build_floor(game: &mut Game, pit: bool) {
    for x in 0..=16 {
        for z in 0..=16 {
            game.world.set_block(BlockPos::new(x, 99, z), block::STONE);
            for y in 100..=106 {
                game.world.set_block(BlockPos::new(x, y, z), block::AIR);
            }
        }
    }
    if pit {
        for x in 7..=9 {
            for z in 7..=9 {
                if x == 8 && z == 8 {
                    continue;
                }
                for y in 100..=103 {
                    game.world.set_block(BlockPos::new(x, y, z), block::STONE);
                }
            }
        }
    }
}

fn clear_entities(game: &mut Game) {
    for player in &mut game.players {
        player.controls.vehicle = 0;
    }
    game.entities.remove_where(|_, _| true);
}

fn spawn_mob(
    game: &mut Game,
    name: &str,
    pos: [f64; 3],
    no_ai: bool,
    zero_speed: bool,
    baby: bool,
    no_gravity: bool,
) -> Slot {
    let mut nbt = Compound::new();
    if no_ai {
        nbt.insert("NoAI", true);
    }
    if no_gravity {
        nbt.insert("NoGravity", true);
    }
    if baby {
        nbt.insert("Age", BABY_AGE);
    }
    let full = if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    };
    let slot = game.summon(&full, pos, nbt).unwrap();
    let mob = game.entities.mob_mut(slot);
    if zero_speed && !no_ai {
        let id = mob.id;
        mob.effects.add(
            id,
            crate::effects::Effect::new(
                crate::effects::EffectId::named("minecraft:slowness").unwrap(),
                10_000,
                6,
                false,
            ),
        );
    }
    mob.on_ground = true;
    mob.vel = [0.0; 3];
    slot
}

fn parse_vec(s: &str) -> [f64; 3] {
    let mut it = s.split(',').map(|p| p.parse::<f64>().unwrap());
    [it.next().unwrap(), it.next().unwrap(), it.next().unwrap()]
}

fn assert_vec_close(actual: [f64; 3], expected: [f64; 3], tol: f64, label: &str) {
    for axis in 0..3 {
        assert!(
            (actual[axis] - expected[axis]).abs() <= tol,
            "{label} axis {axis}: actual={actual:?} expected={expected:?}"
        );
    }
}

fn assert_xz_close(actual: [f64; 3], expected: [f64; 3], tol: f64, label: &str) {
    for axis in [0, 2] {
        assert!(
            (actual[axis] - expected[axis]).abs() <= tol,
            "{label} axis {axis}: actual={actual:?} expected={expected:?}"
        );
    }
}

fn add_team(game: &mut Game, name: &str, rule: &str) -> usize {
    let board = game.world.board_mut();
    let id = board.teams.len();
    board.teams.push(Team {
        data: Compound::new()
            .with("Name", name)
            .with("CollisionRule", rule),
    });
    id
}

fn join_entity_team(game: &mut Game, slot: Slot, team_id: usize) {
    let uuid = Uuid::from_u128(game.entities.identity(slot).1).to_string();
    game.world
        .board_mut()
        .membership
        .insert(uuid.into_boxed_str(), team_id);
}

#[test]
fn replay_vanilla_push() {
    let Some(path) = std::env::var_os("GLOWBERRY_PUSH_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(&path).unwrap();
    let (_dir, mut game) = fresh_game();
    let mut checked = 0usize;

    // 1. Single-turn ordering (`turn`).
    {
        clear_entities(&mut game);
        let a = spawn_mob(
            &mut game,
            "pig",
            [8.0, 100.0, 8.0],
            false,
            true,
            false,
            false,
        );
        let b = spawn_mob(
            &mut game,
            "pig",
            [8.2, 100.0, 8.0],
            false,
            true,
            false,
            false,
        );
        for line in trace.lines().filter(|l| l.starts_with("turn ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            match f[1] {
                "start" => {}
                "afterA" | "afterA2" => game.tick_mob(a, 0),
                "afterB" | "afterB2" => game.tick_mob(b, 0),
                other => panic!("unexpected turn phase {other}"),
            }
            assert_vec_close(game.entities.mob(a).pos, parse_vec(f[3]), 1e-6, line);
            assert_vec_close(game.entities.mob(a).vel, parse_vec(f[4]), 1e-6, line);
            assert_vec_close(game.entities.mob(b).pos, parse_vec(f[6]), 1e-6, line);
            assert_vec_close(game.entities.mob(b).vel, parse_vec(f[7]), 1e-6, line);
            checked += 1;
        }
    }

    // 2. Pair cases (`pair`).
    {
        let mut current = String::new();
        let mut a = None;
        let mut b = None;
        for line in trace.lines().filter(|l| l.starts_with("pair ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let name = f[1];
            if name != current {
                current = name.to_owned();
                clear_entities(&mut game);
                let (dx, dy, dz, no_ai_a, no_ai_b, no_grav_b) = match name {
                    "exact" => (0.0, 0.0, 0.0, false, false, false),
                    "tiny_005" => (0.005, 0.0, 0.0, false, false, false),
                    "tiny_010" => (0.01, 0.0, 0.0, false, false, false),
                    "tiny_015" => (0.015, 0.0, 0.0, false, false, false),
                    "tiny_050" => (0.05, 0.0, 0.0, false, false, false),
                    "x_200" => (0.2, 0.0, 0.0, false, false, false),
                    "z_200" => (0.0, 0.0, 0.2, false, false, false),
                    "diag" => (0.2, 0.0, 0.1, false, false, false),
                    "edge_89" => (0.89, 0.0, 0.0, false, false, false),
                    "edge_90" => (0.90, 0.0, 0.0, false, false, false),
                    "edge_91" => (0.91, 0.0, 0.0, false, false, false),
                    "dy_89" => (0.2, 0.89, 0.0, false, false, true),
                    "dy_90" => (0.2, 0.90, 0.0, false, false, true),
                    "dy_91" => (0.2, 0.91, 0.0, false, false, true),
                    "noai_both" => (0.2, 0.0, 0.0, true, true, false),
                    "noai_first" => (0.2, 0.0, 0.0, true, false, false),
                    "noai_second" => (0.2, 0.0, 0.0, false, true, false),
                    other => panic!("unexpected pair case {other}"),
                };
                a = Some(spawn_mob(
                    &mut game,
                    "pig",
                    [8.0, 100.0, 8.0],
                    no_ai_a,
                    true,
                    false,
                    false,
                ));
                b = Some(spawn_mob(
                    &mut game,
                    "pig",
                    [8.0 + dx, 100.0 + dy, 8.0 + dz],
                    no_ai_b,
                    true,
                    false,
                    no_grav_b,
                ));
            }
            game.tick_entities();
            let (sa, sb) = (a.unwrap(), b.unwrap());
            match name {
                "noai_both" => {
                    assert_vec_close(game.entities.mob(sa).pos, parse_vec(f[4]), 1e-6, line);
                    assert_vec_close(game.entities.mob(sb).pos, parse_vec(f[7]), 1e-6, line);
                }
                "noai_first" => {
                    assert_vec_close(game.entities.mob(sa).pos, parse_vec(f[4]), 1e-6, line);
                    assert_vec_close(game.entities.mob(sb).pos, parse_vec(f[7]), 1e-6, line);
                    assert_vec_close(game.entities.mob(sb).vel, parse_vec(f[8]), 1e-6, line);
                }
                "noai_second" => {
                    assert_vec_close(game.entities.mob(sa).pos, parse_vec(f[4]), 1e-6, line);
                    assert_vec_close(game.entities.mob(sa).vel, parse_vec(f[5]), 1e-6, line);
                    assert_vec_close(game.entities.mob(sb).pos, parse_vec(f[7]), 1e-6, line);
                }
                _ => {
                    assert_vec_close(game.entities.mob(sa).pos, parse_vec(f[4]), 1e-6, line);
                    assert_vec_close(game.entities.mob(sa).vel, parse_vec(f[5]), 1e-6, line);
                    assert_vec_close(game.entities.mob(sb).pos, parse_vec(f[7]), 1e-6, line);
                    assert_vec_close(game.entities.mob(sb).vel, parse_vec(f[8]), 1e-6, line);
                }
            }
            checked += 1;
        }
    }

    // 3. Five-pig cluster (`cluster`).
    {
        clear_entities(&mut game);
        let coords = [
            [8.0, 100.0, 8.0],
            [8.1, 100.0, 8.0],
            [8.0, 100.0, 8.15],
            [8.15, 100.0, 8.1],
            [7.9, 100.0, 7.95],
        ];
        let pigs: Vec<_> = coords
            .into_iter()
            .map(|p| spawn_mob(&mut game, "pig", p, false, true, false, false))
            .collect();
        let mut last_tick = 0usize;
        for line in trace.lines().filter(|l| l.starts_with("cluster ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let tick: usize = f[1].parse().unwrap();
            let idx: usize = f[2].parse().unwrap();
            while last_tick < tick {
                game.tick_entities();
                last_tick += 1;
            }
            assert_vec_close(
                game.entities.mob(pigs[idx]).pos,
                parse_vec(f[3]),
                1e-6,
                line,
            );
            assert_vec_close(
                game.entities.mob(pigs[idx]).vel,
                parse_vec(f[4]),
                1e-6,
                line,
            );
            checked += 1;
        }
    }

    // 4. Babies and different sizes (`size`).
    {
        let mut current = String::new();
        let mut a = None;
        let mut b = None;
        for line in trace.lines().filter(|l| l.starts_with("size ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let name = f[1];
            if name != current {
                current = name.to_owned();
                clear_entities(&mut game);
                let (ta, ba, tb, bb, dx) = match name {
                    "baby_adult_pig" => ("pig", true, "pig", false, 0.2),
                    "baby_baby_pig" => ("pig", true, "pig", true, 0.2),
                    "baby_edge_in" => ("pig", true, "pig", false, 0.67),
                    "baby_edge_out" => ("pig", true, "pig", false, 0.68),
                    "chicken_cow" => ("chicken", false, "cow", false, 0.2),
                    "golem_golem_110" => ("iron_golem", false, "iron_golem", false, 1.1),
                    "golem_golem_120" => ("iron_golem", false, "iron_golem", false, 1.2),
                    other => panic!("unexpected size case {other}"),
                };
                a = Some(spawn_mob(
                    &mut game,
                    ta,
                    [8.0, 100.0, 8.0],
                    false,
                    true,
                    ba,
                    false,
                ));
                b = Some(spawn_mob(
                    &mut game,
                    tb,
                    [8.0 + dx, 100.0, 8.0],
                    false,
                    true,
                    bb,
                    false,
                ));
            }
            game.tick_entities();
            let (sa, sb) = (a.unwrap(), b.unwrap());
            assert_xz_close(game.entities.mob(sa).pos, parse_vec(f[4]), 1e-6, line);
            assert_xz_close(game.entities.mob(sa).vel, parse_vec(f[5]), 1e-6, line);
            assert_xz_close(game.entities.mob(sb).pos, parse_vec(f[7]), 1e-6, line);
            assert_xz_close(game.entities.mob(sb).vel, parse_vec(f[8]), 1e-6, line);
            checked += 1;
        }
    }

    // 5. All registered mob types (`type`).
    {
        for line in trace.lines().filter(|l| l.starts_with("type ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let name = f[1];
            let exp_pig1 = parse_vec(f[3].strip_prefix("pig=").unwrap());
            let exp_pig2 = parse_vec(f[6].strip_prefix("pig=").unwrap());
            clear_entities(&mut game);
            let pig = spawn_mob(
                &mut game,
                "pig",
                [8.0, 100.0, 8.0],
                false,
                true,
                false,
                true,
            );
            let other = spawn_mob(&mut game, name, [8.2, 100.0, 8.0], true, true, false, true);
            game.tick_mob(pig, 0);
            assert_xz_close(game.entities.mob(pig).vel, exp_pig1, 1e-6, line);

            game.entities.mob_mut(pig).pos = [8.0, 100.0, 8.0];
            game.entities.mob_mut(pig).vel = [0.0; 3];
            game.entities.mob_mut(other).pos = [8.2, 100.0, 8.0];
            game.entities.mob_mut(other).vel = [0.0; 3];
            game.tick_mob(other, 0);
            assert_xz_close(game.entities.mob(pig).vel, exp_pig2, 1e-6, line);
            checked += 1;
        }
    }

    // 6. Special states (`special` & `detail`).
    {
        // Sleeping villager is not pushable by a pig.
        clear_entities(&mut game);
        let villager = spawn_mob(
            &mut game,
            "villager",
            [8.5, 100.0, 8.5],
            true,
            true,
            false,
            true,
        );
        game.entities
            .mob_mut(villager)
            .villager_mut()
            .unwrap()
            .sleeping = Some(BlockPos::new(8, 100, 8));
        let pig = spawn_mob(&mut game, "pig", [8.3, 100.0, 8.5], true, true, false, true);
        game.tick_mob(pig, 0);
        assert_eq!(
            game.entities.mob(pig).vel[0],
            0.0,
            "sleeping villager must not be pushed"
        );
        assert_eq!(game.entities.mob(villager).vel[0], 0.0);

        // Climbing pig on ladder is not pushable, and on its own turn pushes off-ladder pig without moving itself.
        clear_entities(&mut game);
        game.world.set_block(BlockPos::new(8, 100, 7), block::STONE);
        game.world
            .set_block(BlockPos::new(8, 100, 8), state("ladder[facing=south]"));
        let off = spawn_mob(
            &mut game,
            "pig",
            [7.8, 100.0, 8.5],
            false,
            true,
            false,
            true,
        );
        let climber = spawn_mob(
            &mut game,
            "pig",
            [8.2, 100.0, 8.5],
            false,
            true,
            false,
            true,
        );
        game.tick_mob(off, 0);
        assert_eq!(game.entities.mob(off).vel[0], 0.0);
        assert_eq!(game.entities.mob(climber).vel[0], 0.0);
        game.tick_mob(climber, 0);
        assert!((game.entities.mob(off).vel[0] - (-0.031_622_777_073)).abs() < 1e-6);
        assert_eq!(game.entities.mob(climber).vel[0], 0.0);
        game.world.set_block(BlockPos::new(8, 100, 8), block::AIR);
        game.world.set_block(BlockPos::new(8, 100, 7), block::AIR);

        // Dying pig is not pushable, and pushes live pig without moving itself.
        clear_entities(&mut game);
        let live = spawn_mob(
            &mut game,
            "pig",
            [8.0, 100.0, 8.0],
            false,
            true,
            false,
            true,
        );
        let dead = spawn_mob(
            &mut game,
            "pig",
            [8.2, 100.0, 8.0],
            false,
            true,
            false,
            true,
        );
        game.entities.mob_mut(dead).health = 0.0;
        game.entities.mob_mut(dead).death_ticks = 5;
        game.tick_mob(live, 0);
        assert_eq!(game.entities.mob(live).vel[0], 0.0);
        assert_eq!(game.entities.mob(dead).vel[0], 0.0);
        game.tick_mob(dead, 0);
        assert!((game.entities.mob(live).vel[0] - (-0.022_360_680_108)).abs() < 1e-6);
        assert_eq!(game.entities.mob(dead).vel[0], 0.0);

        // Mounted horse is not pushable by bystander, and pushes bystander without moving itself.
        clear_entities(&mut game);
        let horse = spawn_mob(
            &mut game,
            "horse",
            [8.0, 100.0, 8.0],
            false,
            true,
            false,
            false,
        );
        let rider = spawn_mob(
            &mut game,
            "pig",
            [8.0, 100.0, 8.0],
            false,
            true,
            false,
            false,
        );
        game.entities.mount(horse, rider);
        let by = spawn_mob(
            &mut game,
            "pig",
            [8.3, 100.0, 8.0],
            false,
            true,
            false,
            false,
        );
        game.tick_mob(by, 0);
        assert_eq!(game.entities.mob(by).vel[0], 0.0);
        assert_eq!(game.entities.mob(horse).vel[0], 0.0);
        game.tick_mob(horse, 0);
        assert!((game.entities.mob(by).vel[0] - 0.027_386_128_283).abs() < 1e-6);
        assert_eq!(game.entities.mob(horse).vel[0], 0.0);

        // Non-living entities (item frame, item, xp orb, end crystal, primed TNT) do not push or get pushed.
        clear_entities(&mut game);
        game.world.set_block(BlockPos::new(8, 100, 7), block::STONE);
        let item = game
            .summon(
                "minecraft:item",
                [8.2, 100.0, 8.0],
                Compound::new().with(
                    "Item",
                    Compound::new()
                        .with("id", "minecraft:stone")
                        .with("count", 1_i32),
                ),
            )
            .unwrap();
        let crystal = game
            .summon("minecraft:end_crystal", [8.2, 100.0, 8.0], Compound::new())
            .unwrap();
        let tnt = game
            .summon(
                "minecraft:tnt",
                [8.2, 100.0, 8.0],
                Compound::new().with("fuse", 100_i16),
            )
            .unwrap();
        let pig = spawn_mob(&mut game, "pig", [8.0, 100.0, 8.0], true, true, false, true);
        game.tick_mob(pig, 0);
        assert_eq!(game.entities.mob(pig).vel[0], 0.0);
        assert_eq!(game.entities.item(item).vel[0], 0.0);
        assert_eq!(game.entities.crystal(crystal).velocity[0], 0.0);
        assert_eq!(game.entities.tnt(tnt).velocity[0], 0.0);
        game.world.set_block(BlockPos::new(8, 100, 7), block::AIR);
        checked += 5;
    }

    // 7. Player vs mob (`player` & `player_turn`).
    {
        clear_entities(&mut game);
        let mut out = join_probe(&mut game, [8.0, 100.0, 8.0]);
        while out.try_recv().is_ok() {}
        for mode in [
            GameMode::Survival,
            GameMode::Creative,
            GameMode::Adventure,
            GameMode::Spectator,
        ] {
            clear_entities(&mut game);
            game.players[0].game_mode = mode;
            game.players[0].position = [8.0, 100.0, 8.0];
            let pig = spawn_mob(
                &mut game,
                "pig",
                [8.2, 100.0, 8.0],
                false,
                true,
                false,
                false,
            );
            game.tick_entities();
            game.push_player_entities(0);
            let expected_push = mode != GameMode::Spectator;
            if expected_push {
                // Pig pushes away from player on mob turn AND player pushes pig on player turn.
                assert!(
                    (game.entities.mob(pig).vel[0] - 0.044_721_360_216).abs() < 1e-6,
                    "mode {mode:?} got {:?}",
                    game.entities.mob(pig).vel
                );
            } else {
                assert_eq!(
                    game.entities.mob(pig).vel[0],
                    0.0,
                    "spectator must not push"
                );
            }
            // Server must never send SetEntityMotion or PlayerPosition to rubber-band the client.
            while let Ok(pkt) = out.try_recv() {
                let mut r = glowberry_protocol::Reader::new(&pkt);
                let id = r.varint().unwrap();
                assert!(
                    !matches!(id, ids::SET_ENTITY_MOTION | ids::PLAYER_POSITION),
                    "unexpected rubber-band packet {id}"
                );
            }
            checked += 1;
        }
        game.players[0].position = [2.0, 100.0, 2.0];
        game.players[0].game_mode = GameMode::Survival;
    }

    // 8. Vehicles: boats and minecarts (`vehicle` & `detail` turns).
    {
        // Boat + empty golem turn-by-turn:
        clear_entities(&mut game);
        let boat = game
            .summon("minecraft:oak_boat", [8.0, 100.0, 8.0], Compound::new())
            .unwrap();
        let golem = spawn_mob(
            &mut game,
            "iron_golem",
            [8.6, 100.0, 8.0],
            false,
            true,
            false,
            false,
        );
        for line in trace
            .lines()
            .filter(|l| l.starts_with("vehicle boat_empty_golem "))
        {
            let f: Vec<_> = line.split_whitespace().collect();
            game.tick_entities();
            assert_xz_close(
                game.entities.boat(boat).pos,
                parse_vec(f[3].strip_prefix("vPos=").unwrap()),
                1e-6,
                line,
            );
            assert_xz_close(
                game.entities.boat(boat).velocity,
                parse_vec(f[4].strip_prefix("vVel=").unwrap()),
                1e-6,
                line,
            );
            assert_xz_close(
                game.entities.mob(golem).pos,
                parse_vec(f[5].strip_prefix("mPos=").unwrap()),
                1e-6,
                line,
            );
            assert_xz_close(
                game.entities.mob(golem).vel,
                parse_vec(f[6].strip_prefix("mVel=").unwrap()),
                1e-6,
                line,
            );
            checked += 1;
        }

        // Chest cart on rail + pig:
        clear_entities(&mut game);
        for x in 5..=11 {
            game.world
                .set_block(BlockPos::new(x, 100, 8), state("rail[shape=east_west]"));
        }
        let cart = game
            .summon(
                "minecraft:chest_minecart",
                [8.5, 100.0625, 8.5],
                Compound::new(),
            )
            .unwrap();
        let pig = spawn_mob(
            &mut game,
            "pig",
            [8.8, 100.0, 8.5],
            false,
            true,
            false,
            false,
        );
        for line in trace
            .lines()
            .filter(|l| l.starts_with("vehicle chest_cart_rail_pig "))
        {
            let f: Vec<_> = line.split_whitespace().collect();
            game.tick_entities();
            assert_xz_close(
                game.entities.cart(cart).pos,
                parse_vec(f[3].strip_prefix("vPos=").unwrap()),
                1e-6,
                line,
            );
            assert_xz_close(
                game.entities.cart(cart).velocity,
                parse_vec(f[4].strip_prefix("vVel=").unwrap()),
                1e-6,
                line,
            );
            assert_xz_close(
                game.entities.mob(pig).pos,
                parse_vec(f[5].strip_prefix("mPos=").unwrap()),
                1e-6,
                line,
            );
            assert_xz_close(
                game.entities.mob(pig).vel,
                parse_vec(f[6].strip_prefix("mVel=").unwrap()),
                1e-6,
                line,
            );
            checked += 1;
        }
        for x in 5..=11 {
            game.world.set_block(BlockPos::new(x, 100, 8), block::AIR);
        }

        // Cart off-rail + pig:
        clear_entities(&mut game);
        let cart = game
            .summon("minecraft:minecart", [8.5, 100.0, 8.5], Compound::new())
            .unwrap();
        let pig = spawn_mob(
            &mut game,
            "pig",
            [8.8, 100.0, 8.5],
            false,
            true,
            false,
            false,
        );
        for line in trace
            .lines()
            .filter(|l| l.starts_with("vehicle cart_offrail_pig "))
        {
            let f: Vec<_> = line.split_whitespace().collect();
            game.tick_entities();
            assert_xz_close(
                game.entities.cart(cart).pos,
                parse_vec(f[3].strip_prefix("vPos=").unwrap()),
                1e-6,
                line,
            );
            assert_xz_close(
                game.entities.cart(cart).velocity,
                parse_vec(f[4].strip_prefix("vVel=").unwrap()),
                1e-6,
                line,
            );
            assert_xz_close(
                game.entities.mob(pig).pos,
                parse_vec(f[5].strip_prefix("mPos=").unwrap()),
                1e-6,
                line,
            );
            assert_xz_close(
                game.entities.mob(pig).vel,
                parse_vec(f[6].strip_prefix("mVel=").unwrap()),
                1e-6,
                line,
            );
            checked += 1;
        }
    }

    // 9. Cramming (`cram` & `cram_edge`).
    {
        build_floor(&mut game, true);
        let cram_rule = find_rule("max_entity_cramming").unwrap();
        for (rule, count, should_hurt) in [
            (0, 30, false),
            (2, 2, false),
            (2, 3, true),
            (24, 24, false),
            (24, 25, true),
        ] {
            clear_entities(&mut game);
            game.world.set_game_rule(cram_rule, RuleValue::Int(rule));
            let mobs: Vec<_> = (0..count)
                .map(|_| {
                    spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    )
                })
                .collect();
            let mut damaged = false;
            for _ in 0..40 {
                game.tick_entities();
                for &m in &mobs {
                    if game.entities.mob(m).health < 10.0 {
                        damaged = true;
                        assert_eq!(game.entities.mob(m).health, 4.0);
                    }
                }
                if damaged {
                    break;
                }
            }
            assert_eq!(damaged, should_hurt, "cram rule={rule} count={count}");
            checked += 1;
        }

        // Cramming with bats, ladder, team never:
        game.world.set_game_rule(cram_rule, RuleValue::Int(2));
        // Bats never cram:
        clear_entities(&mut game);
        let p = spawn_mob(
            &mut game,
            "pig",
            [8.5, 100.0, 8.5],
            true,
            true,
            false,
            false,
        );
        let _b1 = spawn_mob(&mut game, "bat", [8.5, 100.0, 8.5], true, true, false, true);
        let _b2 = spawn_mob(&mut game, "bat", [8.5, 100.0, 8.5], true, true, false, true);
        for _ in 0..40 {
            game.tick_entities();
        }
        assert_eq!(game.entities.mob(p).health, 10.0, "bats must not cram pigs");

        // Ladder disables cramming among climbers:
        clear_entities(&mut game);
        game.world
            .set_block(BlockPos::new(8, 100, 8), state("ladder[facing=south]"));
        let ladder_pigs: Vec<_> = (0..3)
            .map(|_| {
                spawn_mob(
                    &mut game,
                    "pig",
                    [8.5, 100.0, 8.5],
                    false,
                    true,
                    false,
                    false,
                )
            })
            .collect();
        for _ in 0..40 {
            game.tick_entities();
        }
        assert!(
            ladder_pigs
                .iter()
                .all(|&m| game.entities.mob(m).health == 10.0)
        );
        game.world.set_block(BlockPos::new(8, 100, 8), block::AIR);

        // Team collisionRule=never disables cramming:
        clear_entities(&mut game);
        let t_never = add_team(&mut game, "cram_never", "never");
        let tp: Vec<_> = (0..3)
            .map(|_| {
                let s = spawn_mob(
                    &mut game,
                    "pig",
                    [8.5, 100.0, 8.5],
                    false,
                    true,
                    false,
                    false,
                );
                join_entity_team(&mut game, s, t_never);
                s
            })
            .collect();
        for _ in 0..40 {
            game.tick_entities();
        }
        assert!(tp.iter().all(|&m| game.entities.mob(m).health == 10.0));

        // Player cramming damage kind:
        clear_entities(&mut game);
        game.players[0].game_mode = GameMode::Survival;
        game.players[0].spawn_protection = 0;
        game.players[0].vitals.health = 20.0;
        game.players[0].vitals.last_damage = None;
        game.players[0].position = [8.5, 100.0, 8.5];
        let _m1 = spawn_mob(
            &mut game,
            "pig",
            [8.5, 100.0, 8.5],
            false,
            true,
            false,
            false,
        );
        let _m2 = spawn_mob(
            &mut game,
            "pig",
            [8.5, 100.0, 8.5],
            false,
            true,
            false,
            false,
        );
        for _ in 0..64 {
            game.push_player_entities(0);
        }
        assert_eq!(
            game.players[0].vitals.last_damage,
            Some(DamageKind::Cramming)
        );
        assert!(game.players[0].vitals.health <= 14.0);
        game.players[0].position = [2.0, 100.0, 2.0];
        game.players[0].vitals.health = 20.0;
        game.players[0].vitals.invulnerable_ticks = 0;

        game.world.set_game_rule(cram_rule, RuleValue::Int(24));
        build_floor(&mut game, false);
        checked += 4;
    }

    // 10. Team collision rules (`team`, `team_player`, `team_vehicle`).
    {
        game.world.board_mut().teams.clear();
        game.world.board_mut().membership.clear();
        let teams = [
            ("always1", add_team(&mut game, "t_always1", "always")),
            ("always2", add_team(&mut game, "t_always2", "always")),
            ("never1", add_team(&mut game, "t_never1", "never")),
            ("never2", add_team(&mut game, "t_never2", "never")),
            ("other1", add_team(&mut game, "t_other1", "pushOtherTeams")),
            ("other2", add_team(&mut game, "t_other2", "pushOtherTeams")),
            ("own1", add_team(&mut game, "t_own1", "pushOwnTeam")),
            ("own2", add_team(&mut game, "t_own2", "pushOwnTeam")),
        ];
        let find_team = |name: &str| teams.iter().find(|&&(n, _)| n == name).map(|&(_, id)| id);

        for line in trace.lines().filter(|l| l.starts_with("team ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            clear_entities(&mut game);
            game.world.board_mut().membership.clear();
            let a = spawn_mob(
                &mut game,
                "pig",
                [8.0, 100.0, 8.0],
                false,
                true,
                false,
                false,
            );
            let b = spawn_mob(
                &mut game,
                "pig",
                [8.2, 100.0, 8.0],
                false,
                true,
                false,
                false,
            );
            if let Some(id) = find_team(f[1]) {
                join_entity_team(&mut game, a, id);
            }
            if let Some(id) = find_team(f[2]) {
                join_entity_team(&mut game, b, id);
            }
            game.tick_entities();
            game.tick_entities();
            assert_vec_close(
                game.entities.mob(a).vel,
                parse_vec(f[3].strip_prefix("aVel=").unwrap()),
                1e-6,
                line,
            );
            assert_vec_close(
                game.entities.mob(b).vel,
                parse_vec(f[4].strip_prefix("bVel=").unwrap()),
                1e-6,
                line,
            );
            assert_vec_close(
                game.entities.mob(a).pos,
                parse_vec(f[5].strip_prefix("aPos=").unwrap()),
                1e-6,
                line,
            );
            assert_vec_close(
                game.entities.mob(b).pos,
                parse_vec(f[6].strip_prefix("bPos=").unwrap()),
                1e-6,
                line,
            );
            checked += 1;
        }

        // Team rules with player (`team_player`):
        for line in trace.lines().filter(|l| l.starts_with("team_player ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let same = f[1] == "same";
            let rule_team = find_team(f[2]).unwrap();
            let exp_m = parse_vec(f[4].strip_prefix("mVel=").unwrap());
            clear_entities(&mut game);
            game.world.board_mut().membership.clear();
            let pname = game.players[0].name.clone();
            game.world
                .board_mut()
                .membership
                .insert(pname.into_boxed_str(), rule_team);
            game.players[0].position = [8.0, 100.0, 8.0];
            game.players[0].game_mode = GameMode::Survival;
            let mob = spawn_mob(
                &mut game,
                "pig",
                [8.2, 100.0, 8.0],
                false,
                true,
                false,
                false,
            );
            if same {
                join_entity_team(&mut game, mob, rule_team);
            }
            game.tick_entities();
            game.push_player_entities(0);
            assert_eq!(
                game.entities.mob(mob).vel[0] != 0.0,
                exp_m[0] != 0.0,
                "{line}"
            );
            checked += 1;
        }
        game.players[0].position = [2.0, 100.0, 2.0];

        // Team rules with vehicles (`team_vehicle`):
        for line in trace.lines().filter(|l| l.starts_with("team_vehicle ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let kind = f[1];
            let exp_v = parse_vec(f[2].strip_prefix("vVel=").unwrap());
            let exp_m = parse_vec(f[3].strip_prefix("mVel=").unwrap());
            clear_entities(&mut game);
            game.world.board_mut().membership.clear();
            let team_id = match kind.split('_').nth(1).unwrap() {
                "never" => find_team("never1").unwrap(),
                "other" => find_team("other1").unwrap(),
                "own" => find_team("own1").unwrap(),
                other => panic!("unexpected team_vehicle {other}"),
            };
            if kind.starts_with("boat_") {
                let boat = game
                    .summon(
                        "minecraft:oak_chest_boat",
                        [8.0, 100.0, 8.0],
                        Compound::new(),
                    )
                    .unwrap();
                let rider = spawn_mob(
                    &mut game,
                    "pig",
                    [8.0, 100.0, 8.0],
                    false,
                    true,
                    false,
                    false,
                );
                game.entities.mount(boat, rider);
                let mob = spawn_mob(
                    &mut game,
                    "pig",
                    [8.6, 100.0, 8.0],
                    false,
                    true,
                    false,
                    false,
                );
                join_entity_team(&mut game, mob, team_id);
                game.tick_entities();
                game.tick_entities();
                assert_eq!(
                    game.entities.boat(boat).velocity[0] != 0.0,
                    exp_v[0] != 0.0,
                    "{line}"
                );
                assert_eq!(
                    game.entities.mob(mob).vel[0] != 0.0,
                    exp_m[0] != 0.0,
                    "{line}"
                );
                let _ = BOATS;
            } else {
                let cart = game
                    .summon(
                        "minecraft:chest_minecart",
                        [8.5, 100.0, 8.5],
                        Compound::new(),
                    )
                    .unwrap();
                let mob = spawn_mob(
                    &mut game,
                    "pig",
                    [8.8, 100.0, 8.5],
                    false,
                    true,
                    false,
                    false,
                );
                join_entity_team(&mut game, mob, team_id);
                game.tick_entities();
                game.tick_entities();
                assert_xz_close(game.entities.cart(cart).velocity, exp_v, 1e-6, line);
                assert_xz_close(game.entities.mob(mob).vel, exp_m, 1e-6, line);
                let _ = CARTS;
            }
            checked += 1;
        }
    }

    assert!(
        checked >= 250,
        "expected full push replay, checked {checked}"
    );
    game.world.shutdown();
}

#[test]
fn overlapping_mobs_push_apart_and_bats_do_not() {
    let (_dir, mut game) = fresh_game();
    let a = spawn_mob(
        &mut game,
        "pig",
        [8.0, 100.0, 8.0],
        false,
        true,
        false,
        false,
    );
    let b = spawn_mob(
        &mut game,
        "pig",
        [8.2, 100.0, 8.0],
        false,
        true,
        false,
        false,
    );
    game.tick_mob(a, 0);
    assert!((game.entities.mob(a).vel[0] + 0.022_360_680_108).abs() < 1e-9);
    assert!((game.entities.mob(b).vel[0] - 0.022_360_680_108).abs() < 1e-9);

    clear_entities(&mut game);
    let pig = spawn_mob(&mut game, "pig", [8.0, 100.0, 8.0], true, true, false, true);
    let bat = spawn_mob(&mut game, "bat", [8.2, 100.0, 8.0], true, true, false, true);
    game.tick_mob(pig, 0);
    game.tick_mob(bat, 0);
    assert_eq!(game.entities.mob(pig).vel[0], 0.0);
    assert_eq!(game.entities.mob(bat).vel[0], 0.0);

    // Vex is pushed by others, but does not push on its own turn.
    clear_entities(&mut game);
    let pig = spawn_mob(
        &mut game,
        "pig",
        [8.0, 100.0, 8.0],
        false,
        true,
        false,
        true,
    );
    let vex = spawn_mob(
        &mut game,
        "vex",
        [8.2, 100.0, 8.0],
        false,
        true,
        false,
        true,
    );
    game.tick_mob(vex, 0);
    assert_eq!(game.entities.mob(pig).vel[0], 0.0);
    assert_eq!(game.entities.mob(vex).vel[0], 0.0);
    game.tick_mob(pig, 0);
    assert!((game.entities.mob(pig).vel[0] + 0.022_360_680_108).abs() < 1e-9);
    assert!((game.entities.mob(vex).vel[0] - 0.022_360_680_108).abs() < 1e-9);
    game.world.shutdown();
}

#[test]
fn team_collision_rules_gate_pushing_and_cramming() {
    let (_dir, mut game) = fresh_game();
    let always = add_team(&mut game, "always", "always");
    let never = add_team(&mut game, "never", "never");
    let other1 = add_team(&mut game, "other1", "pushOtherTeams");
    let other2 = add_team(&mut game, "other2", "pushOtherTeams");
    let own1 = add_team(&mut game, "own1", "pushOwnTeam");
    let own2 = add_team(&mut game, "own2", "pushOwnTeam");
    let board = game.world.board();
    assert!(board.allows_push(None, None));
    assert!(board.allows_push(None, Some(always)));
    assert!(!board.allows_push(None, Some(never)));
    assert!(!board.allows_push(None, Some(other1)));
    assert!(board.allows_push(None, Some(own1)));
    assert!(board.allows_push(Some(other1), Some(other1)));
    assert!(!board.allows_push(Some(other1), Some(other2)));
    assert!(!board.allows_push(Some(own1), Some(own1)));
    assert!(board.allows_push(Some(own1), Some(own2)));
    assert!(!board.allows_push(Some(other1), Some(own1)));

    // Never team disables cramming even past the limit.
    build_floor(&mut game, true);
    game.world
        .set_game_rule(find_rule("max_entity_cramming").unwrap(), RuleValue::Int(2));
    let pigs: Vec<_> = (0..3)
        .map(|_| {
            let slot = spawn_mob(
                &mut game,
                "pig",
                [8.5, 100.0, 8.5],
                false,
                true,
                false,
                false,
            );
            join_entity_team(&mut game, slot, never);
            slot
        })
        .collect();
    for _ in 0..40 {
        game.tick_entities();
    }
    assert!(pigs.iter().all(|&s| game.entities.mob(s).health == 10.0));
    game.world.shutdown();
}

#[test]
#[ignore = "200-mob pen tick cost benchmark"]
fn bench_200_mob_pen() {
    let (_dir, mut game) = fresh_game();
    // Build an 8x8 walled stone pen (interior x in 4..12, z in 4..12).
    for x in 3..=12 {
        for z in 3..=12 {
            if x == 3 || x == 12 || z == 3 || z == 12 {
                for y in 100..=102 {
                    game.world.set_block(BlockPos::new(x, y, z), block::STONE);
                }
            }
        }
    }
    // Disable cramming damage so all 200 mobs stay alive for the full run.
    game.world
        .set_game_rule(find_rule("max_entity_cramming").unwrap(), RuleValue::Int(0));
    for i in 0..200 {
        let gx = (i % 14) as f64;
        let gz = (i / 14) as f64;
        let x = 4.5 + (gx / 14.0) * 7.0;
        let z = 4.5 + (gz / 15.0) * 7.0;
        spawn_mob(&mut game, "pig", [x, 100.0, z], false, false, false, false);
    }
    for _ in 0..20 {
        game.tick_entities();
    }
    let mut samples = Vec::with_capacity(200);
    for _ in 0..200 {
        let start = Instant::now();
        game.tick_entities();
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    let mean = samples.iter().sum::<f64>() / samples.len() as f64;
    let p95 = samples[(samples.len() * 95) / 100];
    let max = *samples.last().unwrap();
    eprintln!("200-mob 8x8 pen (200 ticks): mean={mean:.4} ms  p95={p95:.4} ms  max={max:.4} ms");
    game.world.shutdown();
}
