use crate::{
    entity::{Slot, mob::BABY_AGE},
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

fn place_red_bed(game: &mut Game, occupied: bool) {
    let occ = if occupied { "true" } else { "false" };
    game.world.set_block(
        BlockPos::new(8, 100, 8),
        state(&format!("red_bed[facing=south,part=head,occupied={occ}]")),
    );
    game.world.set_block(
        BlockPos::new(8, 100, 7),
        state(&format!("red_bed[facing=south,part=foot,occupied={occ}]")),
    );
}

fn clear_red_bed(game: &mut Game) {
    game.world.set_block(BlockPos::new(8, 100, 8), block::AIR);
    game.world.set_block(BlockPos::new(8, 100, 7), block::AIR);
}

fn parse_vec(s: &str) -> [f64; 3] {
    let mut it = s.split(',').map(|p| p.parse::<f64>().unwrap());
    [it.next().unwrap(), it.next().unwrap(), it.next().unwrap()]
}

fn field_value<'a>(fields: &[&'a str], key: &str) -> &'a str {
    let prefix = format!("{key}=");
    fields
        .iter()
        .find_map(|f| f.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("missing field {key} in {fields:?}"))
}

fn parse_f32(fields: &[&str], key: &str) -> f32 {
    field_value(fields, key).parse::<f32>().unwrap()
}

fn parse_bool(fields: &[&str], key: &str) -> bool {
    field_value(fields, key).parse::<bool>().unwrap()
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

fn assert_no_rubberband(out: &mut crate::net::OutboundReceiver, label: &str) {
    while let Ok(pkt) = out.try_recv() {
        let mut r = glowberry_protocol::Reader::new(&pkt);
        let id = r.varint().unwrap();
        assert!(
            !matches!(id, ids::SET_ENTITY_MOTION | ids::PLAYER_POSITION),
            "{label}: unexpected rubber-band packet {id}"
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

fn parse_mode(name: &str) -> GameMode {
    match name {
        "survival" => GameMode::Survival,
        "creative" => GameMode::Creative,
        "adventure" => GameMode::Adventure,
        "spectator" => GameMode::Spectator,
        other => panic!("unexpected game mode {other}"),
    }
}

#[test]
fn replay_vanilla_push() {
    let Some(path) = std::env::var_os("GLOWBERRY_PUSH_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(&path).unwrap();
    let total_lines = trace.lines().filter(|l| !l.trim().is_empty()).count();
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
            assert_vec_close(game.entities.mob(sa).pos, parse_vec(f[4]), 1e-6, line);
            assert_vec_close(game.entities.mob(sa).vel, parse_vec(f[5]), 1e-6, line);
            assert_vec_close(game.entities.mob(sb).pos, parse_vec(f[7]), 1e-6, line);
            assert_vec_close(game.entities.mob(sb).vel, parse_vec(f[8]), 1e-6, line);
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

    // 6. Special states (`special`), every line replayed directly from the trace.
    {
        let mut special_case = String::new();
        let mut s_pig = None;
        let mut s_other = None;
        let mut s_rider = None;
        for line in trace.lines().filter(|l| l.starts_with("special ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let kind = f[1];
            if kind != special_case {
                // Clean up blocks left by a previous special case.
                clear_red_bed(&mut game);
                game.world.set_block(BlockPos::new(8, 101, 8), block::AIR);
                game.world.set_block(BlockPos::new(8, 100, 8), block::AIR);
                game.world.set_block(BlockPos::new(8, 100, 7), block::AIR);
                game.world.set_day_time(6_000);
                clear_entities(&mut game);
                special_case = kind.to_owned();
                s_pig = None;
                s_other = None;
                s_rider = None;
                match kind {
                    "bat_resting" => {
                        game.world.set_block(BlockPos::new(8, 101, 8), block::STONE);
                        s_pig = Some(spawn_mob(
                            &mut game,
                            "pig",
                            [8.0, 100.0, 8.0],
                            false,
                            true,
                            false,
                            true,
                        ));
                        let bat = spawn_mob(
                            &mut game,
                            "bat",
                            [8.2, 100.0, 8.0],
                            false,
                            true,
                            false,
                            true,
                        );
                        game.entities.mob_mut(bat).state[0] = 1;
                        s_other = Some(bat);
                    }
                    "villager_sleeping" => {
                        game.world.set_day_time(18_000);
                        place_red_bed(&mut game, true);
                        let villager = spawn_mob(
                            &mut game,
                            "villager",
                            [8.5, 100.0, 8.5],
                            false,
                            true,
                            false,
                            true,
                        );
                        game.entities
                            .mob_mut(villager)
                            .villager_mut()
                            .unwrap()
                            .sleeping = Some(BlockPos::new(8, 100, 8));
                        let pig = spawn_mob(
                            &mut game,
                            "pig",
                            [8.3, 100.0, 8.5],
                            false,
                            true,
                            false,
                            true,
                        );
                        s_pig = Some(pig);
                        s_other = Some(villager);
                    }
                    "pig_on_ladder" => {
                        game.world.set_block(BlockPos::new(8, 100, 7), block::STONE);
                        game.world
                            .set_block(BlockPos::new(8, 100, 8), state("ladder[facing=south]"));
                        s_pig = Some(spawn_mob(
                            &mut game,
                            "pig",
                            [8.5, 100.0, 8.5],
                            false,
                            true,
                            false,
                            true,
                        ));
                        s_other = Some(spawn_mob(
                            &mut game,
                            "pig",
                            [8.7, 100.0, 8.5],
                            false,
                            true,
                            false,
                            true,
                        ));
                    }
                    "off_vs_ladder" => {
                        game.world.set_block(BlockPos::new(8, 100, 7), block::STONE);
                        game.world
                            .set_block(BlockPos::new(8, 100, 8), state("ladder[facing=south]"));
                        s_pig = Some(spawn_mob(
                            &mut game,
                            "pig",
                            [7.8, 100.0, 8.5],
                            false,
                            true,
                            false,
                            true,
                        ));
                        s_other = Some(spawn_mob(
                            &mut game,
                            "pig",
                            [8.2, 100.0, 8.5],
                            false,
                            true,
                            false,
                            true,
                        ));
                    }
                    "dying_pig" => {
                        s_pig = Some(spawn_mob(
                            &mut game,
                            "pig",
                            [8.0, 100.0, 8.0],
                            false,
                            true,
                            false,
                            true,
                        ));
                        let dying = spawn_mob(
                            &mut game,
                            "pig",
                            [8.2, 100.0, 8.0],
                            false,
                            true,
                            false,
                            true,
                        );
                        game.entities.mob_mut(dying).health = 0.0;
                        s_other = Some(dying);
                    }
                    "sitting_wolf" => {
                        s_pig = Some(spawn_mob(
                            &mut game,
                            "pig",
                            [8.0, 100.0, 8.0],
                            false,
                            true,
                            false,
                            true,
                        ));
                        let wolf = spawn_mob(
                            &mut game,
                            "wolf",
                            [8.2, 100.0, 8.0],
                            false,
                            true,
                            false,
                            true,
                        );
                        game.entities.mob_mut(wolf).state[0] |= 1;
                        s_other = Some(wolf);
                    }
                    "mounted_horse" => {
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
                        s_pig = Some(by);
                        s_other = Some(horse);
                        s_rider = Some(rider);
                    }
                    "overlap_rider" => {
                        let horse = spawn_mob(
                            &mut game,
                            "horse",
                            [8.0, 100.0, 8.0],
                            false,
                            true,
                            false,
                            true,
                        );
                        let rider = spawn_mob(
                            &mut game,
                            "pig",
                            [8.0, 100.0, 8.0],
                            false,
                            true,
                            false,
                            true,
                        );
                        game.entities.mount(horse, rider);
                        let ry = game.entities.mob(rider).pos[1];
                        let by =
                            spawn_mob(&mut game, "pig", [8.2, ry, 8.0], false, true, false, true);
                        s_pig = Some(by);
                        s_other = Some(horse);
                        s_rider = Some(rider);
                    }
                    "non_living" => {}
                    other => panic!("unexpected special case {other}"),
                }
            }

            match kind {
                "bat_resting" | "dying_pig" | "sitting_wolf" => {
                    let (pig, other) = (s_pig.unwrap(), s_other.unwrap());
                    let exp_pig = parse_vec(field_value(&f, "pig"));
                    let exp_other = parse_vec(field_value(&f, "other"));
                    match f[2] {
                        "pigTick" => game.tick_mob(pig, 0),
                        "otherTick" => {
                            game.entities.mob_mut(pig).pos = [8.0, 100.0, 8.0];
                            game.entities.mob_mut(pig).vel = [0.0; 3];
                            game.entities.mob_mut(other).pos = [8.2, 100.0, 8.0];
                            game.entities.mob_mut(other).vel = [0.0; 3];
                            game.tick_mob(other, 0);
                        }
                        phase => panic!("unexpected special phase {phase}"),
                    }
                    assert_xz_close(game.entities.mob(pig).vel, exp_pig, 1e-6, line);
                    assert_xz_close(game.entities.mob(other).vel, exp_other, 1e-6, line);
                }
                "villager_sleeping" => {
                    let (pig, villager) = (s_pig.unwrap(), s_other.unwrap());
                    let exp_sleeping = parse_bool(&f, "sleeping");
                    let exp_pig = parse_vec(field_value(&f, "pig"));
                    let exp_other = parse_vec(field_value(&f, "other"));
                    match f[2] {
                        "pigTick" => game.tick_mob(pig, 0),
                        "otherTick" => {
                            game.entities.mob_mut(pig).pos = [8.3, 100.0, 8.5];
                            game.entities.mob_mut(pig).vel = [0.0; 3];
                            game.entities.mob_mut(villager).vel = [0.0; 3];
                            game.tick_mob(villager, 0);
                        }
                        phase => panic!("unexpected special phase {phase}"),
                    }
                    assert_eq!(
                        game.entities
                            .mob(villager)
                            .villager()
                            .unwrap()
                            .sleeping
                            .is_some(),
                        exp_sleeping,
                        "{line}"
                    );
                    assert_xz_close(game.entities.mob(pig).vel, exp_pig, 1e-6, line);
                    assert_xz_close(game.entities.mob(villager).vel, exp_other, 1e-6, line);
                }
                "pig_on_ladder" | "off_vs_ladder" => {
                    let (pig, climber) = (s_pig.unwrap(), s_other.unwrap());
                    let exp_pig_climb = parse_bool(&f, "pigClimb");
                    let exp_other_climb = parse_bool(&f, "otherClimb");
                    let exp_pig = parse_vec(field_value(&f, "pig"));
                    let exp_other = parse_vec(field_value(&f, "other"));
                    assert_eq!(
                        super::is_climbable(&game.world, game.entities.mob(pig).pos),
                        exp_pig_climb,
                        "{line}"
                    );
                    assert_eq!(
                        super::is_climbable(&game.world, game.entities.mob(climber).pos),
                        exp_other_climb,
                        "{line}"
                    );
                    match f[2] {
                        "pigTick" => game.tick_mob(pig, 0),
                        "otherTick" => {
                            let start = if kind == "off_vs_ladder" { 7.8 } else { 8.5 };
                            game.entities.mob_mut(pig).pos = [start, 100.0, 8.5];
                            game.entities.mob_mut(pig).vel = [0.0; 3];
                            game.entities.mob_mut(climber).pos = [8.2, 100.0, 8.5];
                            game.entities.mob_mut(climber).vel = [0.0; 3];
                            game.tick_mob(climber, 0);
                        }
                        phase => panic!("unexpected special phase {phase}"),
                    }
                    assert_xz_close(game.entities.mob(pig).vel, exp_pig, 1e-6, line);
                    assert_xz_close(game.entities.mob(climber).vel, exp_other, 1e-6, line);
                }
                "mounted_horse" => {
                    let (by, horse, rider) = (s_pig.unwrap(), s_other.unwrap(), s_rider.unwrap());
                    let exp_by = parse_vec(field_value(&f, "by"));
                    let exp_horse = parse_vec(field_value(&f, "horse"));
                    let exp_rider = parse_vec(field_value(&f, "rider"));
                    match f[2] {
                        "bystanderTick" => game.tick_mob(by, 0),
                        "horseTick" => {
                            game.entities.mob_mut(by).pos = [8.3, 100.0, 8.0];
                            game.entities.mob_mut(by).vel = [0.0; 3];
                            game.entities.mob_mut(horse).pos = [8.0, 100.0, 8.0];
                            game.entities.mob_mut(horse).vel = [0.0; 3];
                            game.entities.mob_mut(rider).vel = [0.0; 3];
                            game.tick_mob(horse, 0);
                        }
                        phase => panic!("unexpected special phase {phase}"),
                    }
                    assert_xz_close(game.entities.mob(by).vel, exp_by, 1e-6, line);
                    assert_xz_close(game.entities.mob(horse).vel, exp_horse, 1e-6, line);
                    assert_xz_close(game.entities.mob(rider).vel, exp_rider, 1e-6, line);
                }
                "overlap_rider" => {
                    let (by, horse, rider) = (s_pig.unwrap(), s_other.unwrap(), s_rider.unwrap());
                    let exp_by = parse_vec(field_value(&f, "by"));
                    let exp_horse = parse_vec(field_value(&f, "horse"));
                    let exp_rider = parse_vec(field_value(&f, "rider"));
                    game.tick_mob(by, 0);
                    assert_xz_close(game.entities.mob(by).vel, exp_by, 1e-6, line);
                    assert_xz_close(game.entities.mob(horse).vel, exp_horse, 1e-6, line);
                    assert_xz_close(game.entities.mob(rider).vel, exp_rider, 1e-6, line);
                }
                "non_living" => {
                    game.world.set_block(BlockPos::new(8, 100, 7), block::STONE);
                    let _frame = game
                        .summon(
                            "minecraft:item_frame",
                            [8.0, 100.0, 8.0],
                            Compound::new().with("Facing", 3_i8),
                        )
                        .unwrap();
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
                    game.entities.item_mut(item).vel = [0.0; 3];
                    game.add_experience_orb([8.2, 100.0, 8.0], 1);
                    let orb = game.entities.orb_slots().next().unwrap();
                    game.entities.orb_mut(orb).velocity = [0.0; 3];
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
                    game.entities.tnt_mut(tnt).velocity = [0.0; 3];
                    let pig = spawn_mob(
                        &mut game,
                        "pig",
                        [8.0, 100.0, 8.0],
                        false,
                        true,
                        false,
                        true,
                    );
                    game.tick_mob(pig, 0);
                    assert_xz_close(
                        game.entities.mob(pig).vel,
                        parse_vec(field_value(&f, "pig")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.item(item).vel,
                        parse_vec(field_value(&f, "item")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.orb(orb).velocity,
                        parse_vec(field_value(&f, "orb")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.crystal(crystal).velocity,
                        parse_vec(field_value(&f, "crystal")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.tnt(tnt).velocity,
                        parse_vec(field_value(&f, "tnt")),
                        1e-6,
                        line,
                    );
                }
                other => panic!("unexpected special case {other}"),
            }
            checked += 1;
        }
        clear_red_bed(&mut game);
        game.world.set_block(BlockPos::new(8, 101, 8), block::AIR);
        game.world.set_block(BlockPos::new(8, 100, 8), block::AIR);
        game.world.set_block(BlockPos::new(8, 100, 7), block::AIR);
        game.world.set_day_time(6_000);
    }

    // 7. Subtle detail lines (`detail`), every line replayed directly from the trace.
    {
        let cram_rule = find_rule("max_entity_cramming").unwrap();
        let mut detail_case = String::new();
        let mut d_a = None;
        let mut d_b = None;
        for line in trace.lines().filter(|l| l.starts_with("detail ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let kind = f[1];
            if kind != detail_case {
                build_floor(&mut game, false);
                game.world.set_game_rule(cram_rule, RuleValue::Int(24));
                clear_entities(&mut game);
                detail_case = kind.to_owned();
                d_a = None;
                d_b = None;
            }
            match kind {
                "dead_pig5" => {
                    let pig = spawn_mob(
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
                    game.tick_mob(pig, 0);
                    assert_xz_close(
                        game.entities.mob(pig).vel,
                        parse_vec(f[3].strip_prefix("pig=").unwrap()),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(dead).vel,
                        parse_vec(f[4].strip_prefix("other=").unwrap()),
                        1e-6,
                        line,
                    );
                    game.entities.mob_mut(pig).vel = [0.0; 3];
                    game.entities.mob_mut(dead).vel = [0.0; 3];
                    game.tick_mob(dead, 0);
                    assert_xz_close(
                        game.entities.mob(pig).vel,
                        parse_vec(f[6].strip_prefix("pig=").unwrap()),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(dead).vel,
                        parse_vec(f[7].strip_prefix("other=").unwrap()),
                        1e-6,
                        line,
                    );
                }
                "climb_solo_noai" => {
                    game.world.set_block(BlockPos::new(8, 100, 7), block::STONE);
                    game.world
                        .set_block(BlockPos::new(8, 100, 8), state("ladder[facing=south]"));
                    let climber =
                        spawn_mob(&mut game, "pig", [8.2, 100.0, 8.5], true, true, false, true);
                    game.entities.mob_mut(climber).vel = [0.2, 0.0, 0.0];
                    game.tick_mob(climber, 0);
                    // Glowberry runs travel on NoAI mobs; check climbing did not zero out horizontal velocity.
                    let exp = parse_vec(field_value(&f, "vel"));
                    assert_eq!(
                        game.entities.mob(climber).vel[0] > 0.0,
                        exp[0] > 0.0,
                        "{line}"
                    );
                }
                "climb_vs_off_noai" => {
                    game.world.set_block(BlockPos::new(8, 100, 7), block::STONE);
                    game.world
                        .set_block(BlockPos::new(8, 100, 8), state("ladder[facing=south]"));
                    let climber =
                        spawn_mob(&mut game, "pig", [8.2, 100.0, 8.5], true, true, false, true);
                    let off = spawn_mob(
                        &mut game,
                        "pig",
                        [7.8, 100.0, 8.5],
                        false,
                        true,
                        false,
                        true,
                    );
                    game.tick_mob(climber, 0);
                    assert_xz_close(
                        game.entities.mob(climber).vel,
                        parse_vec(field_value(&f, "climb")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(off).vel,
                        parse_vec(field_value(&f, "off")),
                        1e-6,
                        line,
                    );
                }
                "boat_turn" => {
                    let (boat, golem) = match (d_a, d_b) {
                        (Some(a), Some(b)) => (a, b),
                        _ => {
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
                                true,
                            );
                            d_a = Some(boat);
                            d_b = Some(golem);
                            (boat, golem)
                        }
                    };
                    match f[2] {
                        "afterBoat" => game.tick_boat(boat),
                        "afterGolem" => {
                            game.entities.boat_mut(boat).pos = [8.0, 100.0, 8.0];
                            game.entities.boat_mut(boat).velocity = [0.0; 3];
                            game.entities.mob_mut(golem).pos = [8.6, 100.0, 8.0];
                            game.entities.mob_mut(golem).vel = [0.0; 3];
                            game.tick_mob(golem, 0);
                        }
                        phase => panic!("unexpected boat_turn phase {phase}"),
                    }
                    assert_xz_close(
                        game.entities.boat(boat).velocity,
                        parse_vec(field_value(&f, "bVel")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(golem).vel,
                        parse_vec(field_value(&f, "gVel")),
                        1e-6,
                        line,
                    );
                }
                "cart_turn" | "cart_moving_turn" => {
                    for x in 5..=11 {
                        game.world
                            .set_block(BlockPos::new(x, 100, 8), state("rail[shape=east_west]"));
                    }
                    let (cart, pig) = match (d_a, d_b) {
                        (Some(a), Some(b)) => (a, b),
                        _ => {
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
                                true,
                            );
                            d_a = Some(cart);
                            d_b = Some(pig);
                            (cart, pig)
                        }
                    };
                    if kind == "cart_moving_turn" {
                        game.entities.cart_mut(cart).pos = [8.5, 100.0625, 8.5];
                        game.entities.cart_mut(cart).velocity = [0.2, 0.0, 0.0];
                        game.entities.mob_mut(pig).pos = [8.8, 100.0, 8.5];
                        game.entities.mob_mut(pig).vel = [0.0; 3];
                        game.tick_mob(pig, 0);
                    } else {
                        match f[2] {
                            "afterCart" => game.tick_cart(cart),
                            "afterPig" => {
                                game.entities.cart_mut(cart).pos = [8.5, 100.0625, 8.5];
                                game.entities.cart_mut(cart).velocity = [0.0; 3];
                                game.entities.mob_mut(pig).pos = [8.8, 100.0, 8.5];
                                game.entities.mob_mut(pig).vel = [0.0; 3];
                                game.tick_mob(pig, 0);
                            }
                            phase => panic!("unexpected cart_turn phase {phase}"),
                        }
                    }
                    assert_xz_close(
                        game.entities.cart(cart).velocity,
                        parse_vec(field_value(&f, "cVel")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(pig).vel,
                        parse_vec(field_value(&f, "pVel")),
                        1e-6,
                        line,
                    );
                }
                "boat_cart" => {
                    let (boat, cart) = match (d_a, d_b) {
                        (Some(a), Some(b)) => (a, b),
                        _ => {
                            let boat = game
                                .summon("minecraft:oak_boat", [8.0, 100.0, 8.0], Compound::new())
                                .unwrap();
                            let cart = game
                                .summon(
                                    "minecraft:chest_minecart",
                                    [8.6, 100.0, 8.0],
                                    Compound::new(),
                                )
                                .unwrap();
                            d_a = Some(boat);
                            d_b = Some(cart);
                            (boat, cart)
                        }
                    };
                    match f[2] {
                        "afterBoat" => game.tick_boat(boat),
                        "afterCart" => {
                            game.entities.boat_mut(boat).pos = [8.0, 100.0, 8.0];
                            game.entities.boat_mut(boat).velocity = [0.0; 3];
                            game.entities.cart_mut(cart).pos = [8.6, 100.0, 8.0];
                            game.entities.cart_mut(cart).velocity = [0.0; 3];
                            game.tick_cart(cart);
                        }
                        phase => panic!("unexpected boat_cart phase {phase}"),
                    }
                    assert_xz_close(
                        game.entities.boat(boat).velocity,
                        parse_vec(field_value(&f, "bVel")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.cart(cart).velocity,
                        parse_vec(field_value(&f, "cVel")),
                        1e-6,
                        line,
                    );
                }
                "cram_bats" => {
                    build_floor(&mut game, true);
                    game.world.set_game_rule(cram_rule, RuleValue::Int(2));
                    let p = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    let b1 =
                        spawn_mob(&mut game, "bat", [8.5, 100.0, 8.5], true, true, false, true);
                    let b2 =
                        spawn_mob(&mut game, "bat", [8.5, 100.0, 8.5], true, true, false, true);
                    for _ in 0..40 {
                        game.tick_entities();
                    }
                    assert_eq!(
                        game.entities.mob(p).health,
                        parse_f32(&f, "pigHp"),
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(b1).health,
                        parse_f32(&f, "bat1Hp"),
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(b2).health,
                        parse_f32(&f, "bat2Hp"),
                        "{line}"
                    );
                }
                "cram_horse_rider" => {
                    build_floor(&mut game, true);
                    game.world.set_game_rule(cram_rule, RuleValue::Int(2));
                    let horse = spawn_mob(
                        &mut game,
                        "horse",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    let horse_start = game.entities.mob(horse).health;
                    let rider = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    game.entities.link_rider(horse, rider);
                    let p1 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    let p2 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    for _ in 0..40 {
                        game.tick_entities();
                    }
                    let exp_horse_hurt = parse_f32(&f, "horseEnd") < parse_f32(&f, "horseStart");
                    let exp_p1_hurt = parse_f32(&f, "p1End") < 10.0;
                    let exp_p2_hurt = parse_f32(&f, "p2End") < 10.0;
                    assert_eq!(
                        game.entities.mob(horse).health < horse_start,
                        exp_horse_hurt,
                        "{line}"
                    );
                    // A rear can put the rider in the pit wall. The seat replay
                    // checks this random motion separately over 128 seeds, so
                    // `riderEnd` isn't compared.
                    assert_eq!(game.entities.mob(p1).health < 10.0, exp_p1_hurt, "{line}");
                    assert_eq!(game.entities.mob(p2).health < 10.0, exp_p2_hurt, "{line}");
                }
                "cram_boat_rider" => {
                    build_floor(&mut game, true);
                    game.world.set_game_rule(cram_rule, RuleValue::Int(2));
                    let boat = game
                        .summon(
                            "minecraft:oak_chest_boat",
                            [8.5, 100.0, 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    let rider = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    game.entities.link_rider(boat, rider);
                    let p1 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    let p2 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    // One pig dying before the other takes a hit ends the crowding.
                    game.rng = crate::rng::Rng::seeded(42);
                    for _ in 0..40 {
                        game.tick_entities();
                    }
                    assert_eq!(
                        game.entities.mob(rider).health < 10.0,
                        parse_f32(&f, "riderEnd") < 10.0,
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(p1).health < 10.0,
                        parse_f32(&f, "p1End") < 10.0,
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(p2).health < 10.0,
                        parse_f32(&f, "p2End") < 10.0,
                        "{line}"
                    );
                }
                "cram_prob" => {
                    build_floor(&mut game, true);
                    let (van_hurt, total) = field_value(&f, "hurt").split_once('/').unwrap();
                    let van_hurt: usize = van_hurt.parse().unwrap();
                    let total: usize = total.parse().unwrap();
                    assert!(van_hurt > 0 && van_hurt < total, "{line}");
                    game.world.set_game_rule(cram_rule, RuleValue::Int(1));
                    let pigs: Vec<_> = (0..total)
                        .map(|_| {
                            spawn_mob(
                                &mut game,
                                "pig",
                                [8.5, 100.0, 8.5],
                                true,
                                true,
                                false,
                                false,
                            )
                        })
                        .collect();
                    game.tick_entities();
                    let hurt = pigs
                        .iter()
                        .filter(|&&m| game.entities.mob(m).health < 10.0)
                        .count();
                    assert!(
                        (1..=24).contains(&hurt),
                        "{line}: expected 1-in-4 cramming rate in 1..=24 of {total}, got {hurt}"
                    );
                }
                "cram_vex" => {
                    game.world.set_game_rule(cram_rule, RuleValue::Int(2));
                    let v1 =
                        spawn_mob(&mut game, "vex", [8.5, 100.0, 8.5], true, true, false, true);
                    let v2 =
                        spawn_mob(&mut game, "vex", [8.5, 100.0, 8.5], true, true, false, true);
                    let v3 =
                        spawn_mob(&mut game, "vex", [8.5, 100.0, 8.5], true, true, false, true);
                    let pig = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    for _ in 0..40 {
                        game.tick_entities();
                    }
                    assert_eq!(
                        game.entities.mob(v1).health < 14.0,
                        parse_f32(&f, "v1") < 14.0,
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(v2).health < 14.0,
                        parse_f32(&f, "v2") < 14.0,
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(v3).health < 14.0,
                        parse_f32(&f, "v3") < 14.0,
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(pig).health < 10.0,
                        parse_f32(&f, "pig") < 10.0,
                        "{line}"
                    );
                }
                "cram_boat_passenger" => {
                    game.world.set_game_rule(cram_rule, RuleValue::Int(2));
                    let pig_a = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    let boat = game
                        .summon(
                            "minecraft:oak_chest_boat",
                            [8.5, 100.0, 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    let pig_b = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    game.entities.link_rider(boat, pig_b);
                    for _ in 0..40 {
                        game.tick_entities();
                    }
                    assert_eq!(
                        game.entities.mob(pig_a).health < 10.0,
                        parse_f32(&f, "aHp") < 10.0,
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(pig_b).health < 10.0,
                        parse_f32(&f, "bHp") < 10.0,
                        "{line}"
                    );
                }
                other => panic!("unexpected detail case {other}"),
            }
            checked += 1;
        }
        build_floor(&mut game, false);
        game.world.set_game_rule(cram_rule, RuleValue::Int(24));
    }

    // 8. Player vs mob (`player`, `player_turn`, `player_sleeping`, `player_ladder`, `player_pair`).
    let mut out = join_probe(&mut game, [8.0, 100.0, 8.0]);
    while out.try_recv().is_ok() {}
    {
        let mut current_mode = String::new();
        let mut pig = None;
        for line in trace.lines().filter(|l| l.starts_with("player ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let mode = f[1];
            if mode != current_mode {
                current_mode = mode.to_owned();
                clear_entities(&mut game);
                game.players[0].game_mode = parse_mode(mode);
                game.players[0].position = [8.0, 100.0, 8.0];
                game.players[0].sleep.bed = None;
                while out.try_recv().is_ok() {}
                pig = Some(spawn_mob(
                    &mut game,
                    "pig",
                    [8.2, 100.0, 8.0],
                    false,
                    true,
                    false,
                    false,
                ));
            }
            let p_pos = parse_vec(field_value(&f, "pPos"));
            let m_pos = parse_vec(field_value(&f, "mPos"));
            let m_vel = parse_vec(field_value(&f, "mVel"));
            game.tick_entities();
            // Client simulates its own push and reports its new position before the player tick.
            game.players[0].position = p_pos;
            game.push_player_entities(0);
            let slot = pig.unwrap();
            assert_vec_close(game.entities.mob(slot).pos, m_pos, 1e-6, line);
            assert_vec_close(game.entities.mob(slot).vel, m_vel, 1e-6, line);
            assert_no_rubberband(&mut out, line);
            checked += 1;
        }

        // `player_turn`
        clear_entities(&mut game);
        game.players[0].game_mode = GameMode::Survival;
        game.players[0].position = [8.0, 100.0, 8.0];
        let turn_pig = spawn_mob(
            &mut game,
            "pig",
            [8.2, 100.0, 8.0],
            false,
            true,
            false,
            false,
        );
        while out.try_recv().is_ok() {}
        for line in trace.lines().filter(|l| l.starts_with("player_turn ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            match f[1] {
                "afterPlayer" => game.push_player_entities(0),
                "afterPig" => {
                    game.entities.mob_mut(turn_pig).vel = [0.0; 3];
                    game.tick_mob(turn_pig, 0);
                }
                phase => panic!("unexpected player_turn phase {phase}"),
            }
            assert_vec_close(
                game.entities.mob(turn_pig).pos,
                parse_vec(field_value(&f, "mPos")),
                1e-6,
                line,
            );
            assert_vec_close(
                game.entities.mob(turn_pig).vel,
                parse_vec(field_value(&f, "mVel")),
                1e-6,
                line,
            );
            assert_no_rubberband(&mut out, line);
            checked += 1;
        }

        // `player_sleeping`
        for line in trace.lines().filter(|l| l.starts_with("player_sleeping ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            clear_entities(&mut game);
            game.world.set_day_time(18_000);
            place_red_bed(&mut game, true);
            game.players[0].game_mode = GameMode::Survival;
            game.players[0].position = [8.5, 100.6875, 8.5];
            game.players[0].sleep.bed = Some(BlockPos::new(8, 100, 8));
            let sleep_pig = spawn_mob(
                &mut game,
                "pig",
                [8.3, 100.0, 8.5],
                false,
                true,
                false,
                true,
            );
            game.tick_mob(sleep_pig, 0);
            assert_eq!(
                game.entities.mob(sleep_pig).vel[0],
                0.0,
                "{line}: sleeping player must not be pushable on pig turn"
            );
            game.push_player_entities(0);
            assert_eq!(
                game.players[0].sleep.bed.is_some(),
                parse_bool(&f, "sleeping"),
                "{line}"
            );
            assert_xz_close(
                game.entities.mob(sleep_pig).vel,
                parse_vec(field_value(&f, "mVel")),
                1e-6,
                line,
            );
            game.players[0].sleep.bed = None;
            clear_red_bed(&mut game);
            game.world.set_day_time(6_000);
            checked += 1;
        }

        // `player_ladder`
        for line in trace.lines().filter(|l| l.starts_with("player_ladder ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            clear_entities(&mut game);
            game.world.set_block(BlockPos::new(8, 100, 7), block::STONE);
            game.world
                .set_block(BlockPos::new(8, 100, 8), state("ladder[facing=south]"));
            game.players[0].game_mode = GameMode::Survival;
            game.players[0].position = [8.5, 100.0, 8.5];
            assert_eq!(
                super::is_climbable(&game.world, game.players[0].position),
                parse_bool(&f, "pClimb"),
                "{line}"
            );
            let ladder_pig = spawn_mob(
                &mut game,
                "pig",
                [8.7, 100.0, 8.5],
                false,
                true,
                false,
                true,
            );
            game.tick_mob(ladder_pig, 0);
            game.push_player_entities(0);
            assert_xz_close(
                game.entities.mob(ladder_pig).vel,
                parse_vec(field_value(&f, "mVel")),
                1e-6,
                line,
            );
            game.world.set_block(BlockPos::new(8, 100, 8), block::AIR);
            game.world.set_block(BlockPos::new(8, 100, 7), block::AIR);
            checked += 1;
        }

        // `player_pair`
        for line in trace.lines().filter(|l| l.starts_with("player_pair ")) {
            clear_entities(&mut game);
            let mut out2 = join_probe(&mut game, [8.2, 100.0, 8.0]);
            game.players[0].game_mode = GameMode::Survival;
            game.players[1].game_mode = GameMode::Survival;
            game.players[0].position = [8.0, 100.0, 8.0];
            game.players[1].position = [8.2, 100.0, 8.0];
            while out.try_recv().is_ok() {}
            while out2.try_recv().is_ok() {}
            game.push_player_entities(0);
            game.push_player_entities(1);
            assert_no_rubberband(&mut out, line);
            assert_no_rubberband(&mut out2, line);
            game.players.pop();
            checked += 1;
        }

        game.players[0].position = [2.0, 100.0, 2.0];
        game.players[0].game_mode = GameMode::Survival;
    }

    // 9. All eight vehicle cases (`vehicle`).
    {
        let mut current = String::new();
        let mut v_a = None;
        let mut v_b = None;
        for line in trace.lines().filter(|l| l.starts_with("vehicle ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let kind = f[1];
            if kind != current {
                build_floor(&mut game, false);
                clear_entities(&mut game);
                game.players[0].position = [2.0, 100.0, 2.0];
                game.players[0].game_mode = GameMode::Survival;
                current = kind.to_owned();
                v_b = None;
                match kind {
                    "boat_full_pig" => {
                        let boat = game
                            .summon(
                                "minecraft:oak_chest_boat",
                                [8.0, 100.0, 8.0],
                                Compound::new(),
                            )
                            .unwrap();
                        let passenger = spawn_mob(
                            &mut game,
                            "pig",
                            [8.0, 100.0, 8.0],
                            false,
                            true,
                            false,
                            false,
                        );
                        game.entities.link_rider(boat, passenger);
                        let pig = spawn_mob(
                            &mut game,
                            "pig",
                            [8.6, 100.0, 8.0],
                            false,
                            true,
                            false,
                            false,
                        );
                        v_a = Some(boat);
                        v_b = Some(pig);
                    }
                    "boat_empty_golem" => {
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
                        v_a = Some(boat);
                        v_b = Some(golem);
                    }
                    "boat_player" => {
                        let boat = game
                            .summon("minecraft:oak_boat", [8.0, 100.0, 8.0], Compound::new())
                            .unwrap();
                        game.players[0].position = [8.6, 100.0, 8.0];
                        v_a = Some(boat);
                    }
                    "boat_boat" => {
                        let b1 = game
                            .summon("minecraft:oak_boat", [8.0, 100.0, 8.0], Compound::new())
                            .unwrap();
                        let b2 = game
                            .summon("minecraft:oak_boat", [8.6, 100.0, 8.0], Compound::new())
                            .unwrap();
                        v_a = Some(b1);
                        v_b = Some(b2);
                    }
                    "cart_rail_pig" => {
                        for x in 5..=11 {
                            game.world.set_block(
                                BlockPos::new(x, 100, 8),
                                state("rail[shape=east_west]"),
                            );
                        }
                        let cart = game
                            .summon("minecraft:minecart", [8.5, 100.0625, 8.5], Compound::new())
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
                        v_a = Some(cart);
                        v_b = Some(pig);
                    }
                    "chest_cart_rail_pig" => {
                        for x in 5..=11 {
                            game.world.set_block(
                                BlockPos::new(x, 100, 8),
                                state("rail[shape=east_west]"),
                            );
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
                        v_a = Some(cart);
                        v_b = Some(pig);
                    }
                    "cart_rail_player" => {
                        for x in 5..=11 {
                            game.world.set_block(
                                BlockPos::new(x, 100, 8),
                                state("rail[shape=east_west]"),
                            );
                        }
                        let cart = game
                            .summon("minecraft:minecart", [8.5, 100.0625, 8.5], Compound::new())
                            .unwrap();
                        game.players[0].position = [8.8, 100.0, 8.5];
                        v_a = Some(cart);
                    }
                    "cart_offrail_pig" => {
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
                        v_a = Some(cart);
                        v_b = Some(pig);
                    }
                    other => panic!("unexpected vehicle case {other}"),
                }
            }

            match kind {
                "boat_full_pig" | "boat_empty_golem" => {
                    let (boat, mob) = (v_a.unwrap(), v_b.unwrap());
                    game.tick_entities();
                    assert_xz_close(
                        game.entities.boat(boat).pos,
                        parse_vec(field_value(&f, "vPos")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.boat(boat).velocity,
                        parse_vec(field_value(&f, "vVel")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(mob).pos,
                        parse_vec(field_value(&f, "mPos")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(mob).vel,
                        parse_vec(field_value(&f, "mVel")),
                        1e-6,
                        line,
                    );
                }
                "boat_player" => {
                    let boat = v_a.unwrap();
                    game.tick_entities();
                    game.players[0].position = parse_vec(field_value(&f, "pPos"));
                    game.push_player_entities(0);
                    assert_xz_close(
                        game.entities.boat(boat).pos,
                        parse_vec(field_value(&f, "vPos")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.boat(boat).velocity,
                        parse_vec(field_value(&f, "vVel")),
                        1e-6,
                        line,
                    );
                }
                "boat_boat" => {
                    let (b1, b2) = (v_a.unwrap(), v_b.unwrap());
                    game.tick_entities();
                    assert_xz_close(
                        game.entities.boat(b1).pos,
                        parse_vec(field_value(&f, "aPos")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.boat(b1).velocity,
                        parse_vec(field_value(&f, "aVel")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.boat(b2).pos,
                        parse_vec(field_value(&f, "bPos")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.boat(b2).velocity,
                        parse_vec(field_value(&f, "bVel")),
                        1e-6,
                        line,
                    );
                }
                "cart_rail_pig" => {
                    let (cart, pig) = (v_a.unwrap(), v_b.unwrap());
                    game.tick_entities();
                    assert_xz_close(
                        game.entities.cart(cart).pos,
                        parse_vec(field_value(&f, "vPos")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.cart(cart).velocity,
                        parse_vec(field_value(&f, "vVel")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(pig).pos,
                        parse_vec(field_value(&f, "mPos")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(pig).vel,
                        parse_vec(field_value(&f, "mVel")),
                        1e-6,
                        line,
                    );
                    assert_eq!(
                        game.has_passengers(game.entities.cart(cart).id),
                        parse_bool(&f, "ridden"),
                        "{line}"
                    );
                }
                "chest_cart_rail_pig" | "cart_offrail_pig" => {
                    let (cart, pig) = (v_a.unwrap(), v_b.unwrap());
                    game.tick_entities();
                    assert_xz_close(
                        game.entities.cart(cart).pos,
                        parse_vec(field_value(&f, "vPos")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.cart(cart).velocity,
                        parse_vec(field_value(&f, "vVel")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(pig).pos,
                        parse_vec(field_value(&f, "mPos")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.mob(pig).vel,
                        parse_vec(field_value(&f, "mVel")),
                        1e-6,
                        line,
                    );
                }
                "cart_rail_player" => {
                    let cart = v_a.unwrap();
                    game.tick_entities();
                    game.players[0].position = parse_vec(field_value(&f, "pPos"));
                    game.push_player_entities(0);
                    assert_xz_close(
                        game.entities.cart(cart).pos,
                        parse_vec(field_value(&f, "vPos")),
                        1e-6,
                        line,
                    );
                    assert_xz_close(
                        game.entities.cart(cart).velocity,
                        parse_vec(field_value(&f, "vVel")),
                        1e-6,
                        line,
                    );
                }
                other => panic!("unexpected vehicle case {other}"),
            }
            checked += 1;
        }
        build_floor(&mut game, false);
        game.players[0].position = [2.0, 100.0, 2.0];
    }

    // 10. Cramming (`cram`, `cram_tick`, `cram_edge`, `cram_sleepcount`), read directly from the trace.
    {
        build_floor(&mut game, true);
        let cram_rule = find_rule("max_entity_cramming").unwrap();
        let mut cram_ticks = Vec::<(i32, usize, f32, f32)>::new();
        for line in trace.lines().filter(|l| l.starts_with("cram_tick ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let tick: i32 = field_value(&f, "tick").parse().unwrap();
            let mob: usize = field_value(&f, "mob").parse().unwrap();
            let loss = parse_f32(&f, "loss");
            let hp = parse_f32(&f, "hp");
            cram_ticks.push((tick, mob, loss, hp));
            checked += 1;
        }
        assert!(
            !cram_ticks.is_empty(),
            "expected cram_tick entries in trace"
        );
        let trace_hit_loss = cram_ticks
            .iter()
            .map(|&(_, _, loss, _)| loss)
            .fold(0.0_f32, f32::max);
        let mut trace_last_hit = std::collections::HashMap::<usize, i32>::new();
        let mut trace_min_gap = i32::MAX;
        for &(tick, mob, loss, hp) in &cram_ticks {
            assert!(loss > 0.0, "cram_tick loss must be positive");
            if hp > 0.0 {
                assert!(
                    (loss - trace_hit_loss).abs() < 1e-4,
                    "non-fatal cram_tick loss {loss} != {trace_hit_loss}"
                );
            } else {
                assert!(
                    loss <= trace_hit_loss + 1e-4,
                    "fatal cram_tick loss {loss} > {trace_hit_loss}"
                );
            }
            if let Some(prev) = trace_last_hit.insert(mob, tick) {
                trace_min_gap = trace_min_gap.min(tick - prev);
            }
        }
        // Vanilla's hurt invulnerability keeps consecutive hits on the same mob
        // at least 10 ticks apart.
        let min_hit_gap = trace_min_gap.min(10);
        assert!(
            trace_min_gap >= 10,
            "trace cram_tick gap {trace_min_gap} < 10"
        );

        for line in trace.lines().filter(|l| l.starts_with("cram ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let rule: i32 = field_value(&f, "rule").parse().unwrap();
            let count: usize = field_value(&f, "count").parse().unwrap();
            let events: usize = field_value(&f, "events").parse().unwrap();
            let exp_loss = parse_f32(&f, "loss");
            let exp_type = field_value(&f, "type");
            let ticks = if rule == 2 { 40 } else { 20 };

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
            let mut first_loss = None;
            let mut saw_death = false;
            let mut saw_repeat = false;
            let mut last_hit = vec![None::<i32>; mobs.len()];
            for tick in 1..=ticks {
                let before: Vec<f32> = mobs.iter().map(|&m| game.entities.mob(m).health).collect();
                game.tick_entities();
                for (i, (&m, prev)) in mobs.iter().zip(before).enumerate() {
                    let hp = game.entities.mob(m).health;
                    let loss = prev - hp;
                    if loss > 0.0 {
                        first_loss.get_or_insert(loss);
                        if f[1] == "rule2_3" {
                            let expected = prev.min(trace_hit_loss);
                            assert!(
                                (loss - expected).abs() < 1e-4,
                                "{line}: tick {tick} mob {i} loss {loss} != {expected}"
                            );
                            if let Some(prev_tick) = last_hit[i] {
                                assert!(
                                    tick - prev_tick >= min_hit_gap,
                                    "{line}: mob {i} hit again after {} ticks (< {min_hit_gap})",
                                    tick - prev_tick
                                );
                                saw_repeat = true;
                            }
                            last_hit[i] = Some(tick);
                        }
                        if hp <= 0.0 {
                            saw_death = true;
                        }
                    }
                }
            }
            if events == 0 {
                assert!(first_loss.is_none(), "{line}: unexpected cramming damage");
            } else {
                assert_eq!(first_loss, Some(exp_loss), "{line}");
                assert_eq!(exp_type, DamageKind::Cramming.registry_name(), "{line}");
                if f[1] == "rule2_3" && cram_ticks.iter().any(|&(_, _, _, hp)| hp == 0.0) {
                    assert!(
                        saw_death,
                        "{line}: expected at least one fatal cramming hit"
                    );
                    assert!(
                        saw_repeat,
                        "{line}: expected at least one repeat cramming hit"
                    );
                }
            }
            checked += 1;
        }

        game.world.set_game_rule(cram_rule, RuleValue::Int(2));
        for line in trace.lines().filter(|l| l.starts_with("cram_edge ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let kind = f[1];
            build_floor(&mut game, true);
            clear_entities(&mut game);
            game.world.board_mut().teams.clear();
            game.world.board_mut().membership.clear();
            game.players[0].position = [2.0, 100.0, 2.0];
            game.players[0].game_mode = GameMode::Survival;
            game.players[0].sleep.bed = None;
            game.players[0].vitals.health = 20.0;
            game.players[0].vitals.invulnerable_ticks = 0;
            game.players[0].vitals.last_damage = None;
            game.players[0].spawn_protection = 0;

            match kind {
                "boats" => {
                    let pig = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    for _ in 0..2 {
                        let boat = game
                            .summon(
                                "minecraft:oak_chest_boat",
                                [8.5, 100.0, 8.5],
                                Compound::new(),
                            )
                            .unwrap();
                        let rider = spawn_mob(
                            &mut game,
                            "pig",
                            [8.5, 100.0, 8.5],
                            false,
                            true,
                            false,
                            false,
                        );
                        game.entities.link_rider(boat, rider);
                    }
                    for _ in 0..40 {
                        if game.entities.mob(pig).health < 10.0 {
                            break;
                        }
                        game.tick_entities();
                    }
                    assert_eq!(game.entities.mob(pig).health, parse_f32(&f, "hp"), "{line}");
                }
                "carts" => {
                    let pig = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    for _ in 0..2 {
                        game.summon(
                            "minecraft:chest_minecart",
                            [8.5, 100.0, 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    }
                    for _ in 0..40 {
                        if game.entities.mob(pig).health < 10.0 {
                            break;
                        }
                        game.tick_entities();
                    }
                    assert_eq!(game.entities.mob(pig).health, parse_f32(&f, "hp"), "{line}");
                }
                "noai_all" => {
                    let pigs: Vec<_> = (0..3)
                        .map(|_| {
                            spawn_mob(
                                &mut game,
                                "pig",
                                [8.5, 100.0, 8.5],
                                true,
                                true,
                                false,
                                false,
                            )
                        })
                        .collect();
                    for _ in 0..40 {
                        game.tick_entities();
                    }
                    let exp: Vec<f32> = field_value(&f, "hp")
                        .split(',')
                        .map(|v| v.parse().unwrap())
                        .collect();
                    let exp_any_hurt = exp.iter().any(|&hp| hp < 10.0);
                    let act_any_hurt = pigs.iter().any(|&m| game.entities.mob(m).health < 10.0);
                    assert_eq!(act_any_hurt, exp_any_hurt, "{line}");
                }
                "ai_with_noai" => {
                    let ai = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    let _na1 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    let _na2 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    for _ in 0..40 {
                        if game.entities.mob(ai).health < 10.0 {
                            break;
                        }
                        game.tick_entities();
                    }
                    assert_eq!(
                        game.entities.mob(ai).health,
                        parse_f32(&f, "aiHp"),
                        "{line}"
                    );
                }
                "ladder" => {
                    game.world
                        .set_block(BlockPos::new(8, 100, 8), state("ladder[facing=south]"));
                    let pigs: Vec<_> = (0..3)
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
                    assert_eq!(
                        super::is_climbable(&game.world, game.entities.mob(pigs[0]).pos),
                        parse_bool(&f, "onClimb"),
                        "{line}"
                    );
                    for _ in 0..40 {
                        game.tick_entities();
                    }
                    let exp: Vec<f32> = field_value(&f, "hp")
                        .split(',')
                        .map(|v| v.parse().unwrap())
                        .collect();
                    for (&m, &ehp) in pigs.iter().zip(&exp) {
                        assert_eq!(game.entities.mob(m).health, ehp, "{line}");
                    }
                }
                "riding" => {
                    let horse = game
                        .summon(
                            "minecraft:horse",
                            [8.5, 100.0, 8.5],
                            Compound::new().with("Tame", true),
                        )
                        .unwrap();
                    let horse_start = game.entities.mob(horse).health;
                    let rider = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    game.entities.link_rider(horse, rider);
                    let p1 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    let p2 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    for _ in 0..40 {
                        game.tick_entities();
                    }
                    assert_eq!(
                        game.entities.mob(horse).health < horse_start,
                        parse_f32(&f, "mountHp") < parse_f32(&f, "mountStart"),
                        "{line}"
                    );
                    // The rider's health depends on whether the horse reared, so
                    // `riderHp` isn't compared.
                    assert_eq!(
                        game.entities.mob(p1).health < 10.0,
                        parse_f32(&f, "p1Hp") < 10.0,
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(p2).health < 10.0,
                        parse_f32(&f, "p2Hp") < 10.0,
                        "{line}"
                    );
                }
                "player_sleeping" => {
                    build_floor(&mut game, false);
                    game.world.set_day_time(18_000);
                    place_red_bed(&mut game, true);
                    game.players[0].game_mode = GameMode::Survival;
                    game.players[0].position = [8.5, 100.6875, 8.5];
                    game.players[0].sleep.bed = Some(BlockPos::new(8, 100, 8));
                    let _sp1 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    let _sp2 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        false,
                    );
                    for _ in 0..40 {
                        if game.players[0].vitals.health < 20.0 {
                            break;
                        }
                        game.push_player_entities(0);
                    }
                    assert_eq!(
                        game.players[0].vitals.health,
                        parse_f32(&f, "pHp"),
                        "{line}"
                    );
                    assert_eq!(
                        game.players[0].vitals.last_damage,
                        Some(DamageKind::Cramming),
                        "{line}"
                    );
                    assert_eq!(
                        game.players[0].sleep.bed.is_some(),
                        parse_bool(&f, "sleeping"),
                        "{line}"
                    );
                    game.world.set_day_time(6_000);
                }
                "player_survival" | "player_creative" | "player_spectator" => {
                    let mode_name = kind.strip_prefix("player_").unwrap();
                    game.players[0].game_mode = parse_mode(mode_name);
                    game.players[0].position = [8.5, 100.0, 8.5];
                    let m1 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    let m2 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    game.rng = crate::rng::Rng::seeded(42);
                    for _ in 0..40 {
                        game.tick_entities();
                        game.tick_vitals(0);
                        game.push_player_entities(0);
                    }
                    assert_eq!(
                        game.players[0].vitals.health < 20.0,
                        parse_f32(&f, "pHp") < 20.0,
                        "{line}"
                    );
                    if parse_f32(&f, "pHp") < 20.0 {
                        assert_eq!(
                            game.players[0].vitals.last_damage,
                            Some(DamageKind::Cramming),
                            "{line}"
                        );
                    }
                    assert_eq!(
                        game.entities.mob(m1).health < 10.0,
                        parse_f32(&f, "m1Hp") < 10.0,
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(m2).health < 10.0,
                        parse_f32(&f, "m2Hp") < 10.0,
                        "{line}"
                    );
                }
                "team_never" => {
                    let t_never = add_team(&mut game, "cram_never", "never");
                    let pigs: Vec<_> = (0..3)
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
                    let exp: Vec<f32> = field_value(&f, "hp")
                        .split(',')
                        .map(|v| v.parse().unwrap())
                        .collect();
                    for (&m, &ehp) in pigs.iter().zip(&exp) {
                        assert_eq!(game.entities.mob(m).health, ehp, "{line}");
                    }
                }
                "team_never_mixed" => {
                    let t_never = add_team(&mut game, "cram_never", "never");
                    let tn = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    join_entity_team(&mut game, tn, t_never);
                    let u1 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    let u2 = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        false,
                    );
                    for _ in 0..40 {
                        game.tick_entities();
                    }
                    assert_eq!(
                        game.entities.mob(tn).health,
                        parse_f32(&f, "neverHp"),
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(u1).health,
                        parse_f32(&f, "u1Hp"),
                        "{line}"
                    );
                    assert_eq!(
                        game.entities.mob(u2).health,
                        parse_f32(&f, "u2Hp"),
                        "{line}"
                    );
                }
                other => panic!("unexpected cram_edge case {other}"),
            }
            checked += 1;
        }

        game.players[0].position = [2.0, 100.0, 2.0];
        game.players[0].game_mode = GameMode::Survival;
        game.players[0].sleep.bed = None;
        game.players[0].vitals.health = 20.0;
        game.players[0].vitals.invulnerable_ticks = 0;
        game.world.set_game_rule(cram_rule, RuleValue::Int(24));
        build_floor(&mut game, false);
    }

    // 11. Team collision rules (`team`, `team_player`, `team_vehicle`).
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
                parse_vec(field_value(&f, "aVel")),
                1e-6,
                line,
            );
            assert_vec_close(
                game.entities.mob(b).vel,
                parse_vec(field_value(&f, "bVel")),
                1e-6,
                line,
            );
            assert_vec_close(
                game.entities.mob(a).pos,
                parse_vec(field_value(&f, "aPos")),
                1e-6,
                line,
            );
            assert_vec_close(
                game.entities.mob(b).pos,
                parse_vec(field_value(&f, "bPos")),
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
            let exp_m = parse_vec(field_value(&f, "mVel"));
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
            let exp_v = parse_vec(field_value(&f, "vVel"));
            let exp_m = parse_vec(field_value(&f, "mVel"));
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
                game.entities.link_rider(boat, rider);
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
                assert_xz_close(game.entities.boat(boat).velocity, exp_v, 1e-6, line);
                assert_xz_close(game.entities.mob(mob).vel, exp_m, 1e-6, line);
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
            }
            checked += 1;
        }
    }

    // 10b. Sleeping players and villagers still count towards cramming (`cram_sleepcount`).
    {
        let cram_rule = find_rule("max_entity_cramming").unwrap();
        for line in trace.lines().filter(|l| l.starts_with("cram_sleepcount ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            let variant = f[1];
            clear_entities(&mut game);
            build_floor(&mut game, false);
            game.world.set_game_rule(cram_rule, RuleValue::Int(2));
            game.world.set_day_time(18_000);
            place_red_bed(&mut game, true);
            game.players[0].position = [2.0, 100.0, 2.0];
            game.players[0].game_mode = GameMode::Survival;
            game.players[0].sleep.bed = None;
            game.players[0].vitals.health = 20.0;
            game.players[0].vitals.invulnerable_ticks = 0;
            game.players[0].vitals.last_damage = None;
            game.players[0].spawn_protection = 0;
            let mut vill = None;
            if variant.starts_with("player") {
                game.players[0].position = [8.5, 100.0, 8.5];
                if variant.ends_with("sleeping") {
                    game.players[0].sleep.bed = Some(BlockPos::new(8, 100, 8));
                }
            } else if variant.starts_with("villager") {
                let mut nbt = Compound::new();
                nbt.insert("NoAI", true);
                nbt.insert("NoGravity", true);
                nbt.insert("Invulnerable", true);
                let v = game
                    .summon("minecraft:villager", [8.5, 100.0, 8.5], nbt)
                    .unwrap();
                if variant.ends_with("sleeping") {
                    game.entities.mob_mut(v).villager_mut().unwrap().sleeping =
                        Some(BlockPos::new(8, 100, 8));
                }
                vill = Some(v);
            }
            let q1 = spawn_mob(&mut game, "pig", [8.5, 100.0, 8.5], true, true, false, true);
            let q2 = spawn_mob(&mut game, "pig", [8.5, 100.0, 8.5], true, true, false, true);
            let mut first_hurt = -1_i32;
            for tick in 0..40 {
                game.tick_entities();
                if first_hurt < 0
                    && (game.entities.mob(q1).health < 10.0 || game.entities.mob(q2).health < 10.0)
                {
                    first_hurt = tick;
                }
            }
            let other_sleeping = vill.map_or_else(
                || game.players[0].sleep.bed.is_some(),
                |v| game.entities.mob(v).villager().unwrap().sleeping.is_some(),
            );
            assert_eq!(
                other_sleeping,
                field_value(&f, "otherSleeping") == "true",
                "{line}"
            );
            let exp_hurt = parse_f32(&f, "q1") < 10.0 || parse_f32(&f, "q2") < 10.0;
            assert_eq!(first_hurt >= 0, exp_hurt, "{line}");
            assert_eq!(
                field_value(&f, "firstHurt").parse::<i32>().unwrap() >= 0,
                exp_hurt,
                "{line}"
            );
            game.players[0].sleep.bed = None;
            game.players[0].position = [2.0, 100.0, 2.0];
            clear_red_bed(&mut game);
            checked += 1;
        }
    }

    // 11. Large-entity prefilter margins (`margin`): tall giant and wide ghast.
    {
        let cram_rule = find_rule("max_entity_cramming").unwrap();
        game.world.set_game_rule(cram_rule, RuleValue::Int(24));
        build_floor(&mut game, false);
        game.world.board_mut().teams.clear();
        game.world.board_mut().membership.clear();
        for line in trace.lines().filter(|l| l.starts_with("margin ")) {
            let f: Vec<_> = line.split_whitespace().collect();
            clear_entities(&mut game);
            game.players[0].position = [2.0, 100.0, 2.0];
            game.players[0].game_mode = GameMode::Survival;
            game.players[0].sleep.bed = None;
            match f[1] {
                "giant_pig" => {
                    let py: f64 = field_value(&f, "y").parse().unwrap();
                    let _giant = spawn_mob(
                        &mut game,
                        "giant",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        true,
                    );
                    let pig = spawn_mob(&mut game, "pig", [8.9, py, 8.5], false, true, false, true);
                    game.tick_mob(pig, 0);
                    assert_xz_close(
                        game.entities.mob(pig).vel,
                        parse_vec(field_value(&f, "pig")),
                        1e-6,
                        line,
                    );
                }
                "giant_turn" => {
                    let py: f64 = field_value(&f, "y").parse().unwrap();
                    let giant = spawn_mob(
                        &mut game,
                        "giant",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        true,
                    );
                    let pig = spawn_mob(&mut game, "pig", [8.9, py, 8.5], false, true, false, true);
                    game.tick_mob(giant, 0);
                    assert_xz_close(
                        game.entities.mob(pig).vel,
                        parse_vec(field_value(&f, "pig")),
                        1e-6,
                        line,
                    );
                }
                "giant_player_mob" => {
                    let giant = spawn_mob(
                        &mut game,
                        "giant",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        true,
                    );
                    game.players[0].position = [8.9, 106.0, 8.5];
                    game.tick_mob(giant, 0);
                    assert_xz_close(
                        game.entities.mob(giant).vel,
                        parse_vec(field_value(&f, "giant")),
                        1e-6,
                        line,
                    );
                }
                "giant_player_turn" => {
                    let giant = spawn_mob(
                        &mut game,
                        "giant",
                        [8.5, 100.0, 8.5],
                        false,
                        true,
                        false,
                        true,
                    );
                    game.players[0].position = [8.9, 106.0, 8.5];
                    game.push_player_entities(0);
                    assert_xz_close(
                        game.entities.mob(giant).vel,
                        parse_vec(field_value(&f, "giant")),
                        1e-6,
                        line,
                    );
                }
                "ghast_pig" => {
                    let dx: f64 = field_value(&f, "dx").parse().unwrap();
                    let _ghast = spawn_mob(
                        &mut game,
                        "ghast",
                        [8.5, 100.0, 8.5],
                        true,
                        true,
                        false,
                        true,
                    );
                    let pig = spawn_mob(
                        &mut game,
                        "pig",
                        [8.5 + dx, 101.0, 8.5],
                        false,
                        true,
                        false,
                        true,
                    );
                    game.tick_mob(pig, 0);
                    assert_xz_close(
                        game.entities.mob(pig).vel,
                        parse_vec(field_value(&f, "pig")),
                        1e-6,
                        line,
                    );
                }
                other => panic!("unexpected margin case {other}"),
            }
            checked += 1;
        }
    }

    assert_eq!(
        checked, total_lines,
        "replay must cover every line of the vanilla push recording"
    );
    game.world.shutdown();
}

fn ridden_horse(game: &mut Game, still: bool, hurt: bool) -> (Slot, Slot) {
    clear_entities(game);
    let pos = [8.5, 100., 8.5];
    let horse = spawn_mob(game, "horse", pos, still, false, false, false);
    let mob = game.entities.mob_mut(horse);
    mob.set_attribute("minecraft:movement_speed", 0.);
    mob.yaw = 0.;
    let pig = spawn_mob(game, "pig", pos, true, false, false, false);
    game.entities.mount(horse, pig);
    if hurt {
        assert!(game.damage_mob(horse, 1., "minecraft:generic", None, 0, false));
    }
    (horse, pig)
}

fn horse_flags(game: &Game, horse: Slot) -> u8 {
    use crate::entity::mob::{Metadata, vanilla::mounts};
    use glowberry_protocol::packets::play::EntityData;
    let mut values = Metadata::new();
    mounts::metadata(game.entities.mob(horse), &mut values);
    let (18, EntityData::Byte(flags)) = values[0] else {
        panic!("missing horse flags")
    };
    flags
}

#[test]
fn saved_hurt_time_does_not_start_a_rear() {
    let (_dir, mut game) = fresh_game();
    game.rng = crate::rng::Rng::seeded(42);
    for _ in 0..32 {
        clear_entities(&mut game);
        let nbt = Compound::new()
            .with("HurtTime", 10_i16)
            .with("NoAI", true)
            .with("OnGround", true);
        let horse = game
            .summon("minecraft:horse", [8.5, 100., 8.5], nbt)
            .unwrap();
        game.entities.mob_mut(horse).on_ground = true;
        assert_eq!(game.entities.mob(horse).hurt_ticks, 10);
        game.tick_entities();
        assert_eq!(horse_flags(&game, horse), 0);
    }
    game.world.shutdown();
}

#[test]
fn rider_physics_matches_vanilla_when_the_pit_alone_hurts_the_horse() {
    let trace = std::env::var_os("GLOWBERRY_RIDER_PHYSICS")
        .map(|path| std::fs::read_to_string(path).unwrap());
    let (_dir, mut game) = fresh_game();
    build_floor(&mut game, true);
    game.rng = crate::rng::Rng::seeded(42);
    let mut rising = 0;
    for _ in 0..128 {
        let (horse, pig) = ridden_horse(&mut game, false, false);
        game.tick_entities();
        if game.entities.parent(pig).is_none() || horse_flags(&game, horse) != 32 {
            continue;
        }
        rising += 1;
        if rising != 1 {
            continue;
        }
        for tick in 1..=6 {
            if tick > 1 {
                game.tick_entities();
            }
            let mount = game.entities.mob(horse);
            let rider = game.entities.mob(pig);
            assert_eq!(mount.health, 52.);
            assert_eq!(rider.health, if tick < 3 { 10. } else { 9. });
            if let Some(rows) = &trace {
                let prefix = format!("seat true wild 2 {tick} true ");
                let row = rows.lines().find_map(|l| l.strip_prefix(&prefix)).unwrap();
                let expected = parse_vec(row.split_whitespace().next().unwrap());
                let offset = std::array::from_fn(|i| rider.pos[i] - mount.pos[i]);
                assert_vec_close(offset, expected, 1e-6, row);
            }
        }
    }
    assert!(rising > 0);
    game.world.shutdown();
}

#[test]
fn horse_turns_match_vanilla_during_damage_and_settling() {
    let Some(path) = std::env::var_os("GLOWBERRY_HORSE_TURNS") else {
        return;
    };
    let rows = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = fresh_game();
    game.rng = crate::rng::Rng::seeded(42);
    // These are the recorded rides where each blow started a rear.
    for (mode, seed) in [
        ("death", 2),
        ("fall", 2),
        ("again", 16),
        ("again", 17),
        ("again", 34),
        ("again", 35),
        ("driver", 2),
    ] {
        let prefix = format!("{mode} {seed} ");
        let trace: Vec<_> = rows.lines().filter(|l| l.starts_with(&prefix)).collect();
        assert!(!trace.is_empty());
        let driver = mode == "driver";
        let _ears = driver.then(|| join_probe(&mut game, [8.5, 100., 8.5]));
        let mut matched = false;
        'rides: for _ in 0..128 {
            let (horse, pig) = ridden_horse(&mut game, !driver && mode != "fall", false);
            if driver || mode == "fall" {
                let mob = game.entities.mob_mut(horse);
                std::sync::Arc::make_mut(mob.extra.get_or_insert_with(Default::default))
                    .insert("Tame", true);
                if driver {
                    mob.set_equipment("saddle", &crate::loot::farm_stack("saddle", 1), None);
                    let id = mob.id;
                    game.entities.remove_where(|_, slot| slot == pig);
                    game.board_player(0, id);
                    assert!(crate::game::riding::controls(
                        &game.players[0],
                        game.entities.mob(horse)
                    ));
                } else {
                    mob.on_ground = false;
                    mob.fall = 10.;
                    mob.vel[1] = -0.1;
                }
            }
            for line in &trace {
                let f: Vec<_> = line.split_whitespace().collect();
                let tick = f[2].parse::<usize>().unwrap();
                if tick == 1 && mode != "fall" || mode == "again" && tick == 21 + seed % 4 {
                    assert!(game.damage_mob(horse, 1., "minecraft:generic", None, 0, false));
                    if horse_flags(&game, horse) & 32 == 0 {
                        continue 'rides;
                    }
                }
                if tick == 8 && mode == "death" {
                    assert!(game.damage_mob(horse, 100., "minecraft:generic", None, 0, false));
                }
                assert_eq!(
                    horse_flags(&game, horse),
                    f[9].parse::<u8>().unwrap(),
                    "{line}"
                );
                game.tick_entities();
                game.sweep_entities();
                if f[3] == "false" {
                    assert!(game.entities.parent(pig).is_none());
                    break;
                }
                let flags = horse_flags(&game, horse);
                if mode == "fall" && tick == 1 && flags & 32 == 0 {
                    continue 'rides;
                }
                assert_eq!(flags, f[5].parse::<u8>().unwrap(), "{line}");
                let pos = if driver {
                    game.players[0].position
                } else {
                    game.entities.mob(pig).pos
                };
                // The probe faces south. An alert horse can turn on landing.
                let mount = game.entities.mob(horse);
                let (sin, cos) = f64::from(mount.yaw).to_radians().sin_cos();
                let [x, y, z] = std::array::from_fn(|i| pos[i] - mount.pos[i]);
                let local = [x * cos + z * sin, y, z * cos - x * sin];
                assert_vec_close(local, parse_vec(f[6]), 1e-6, line);
            }
            matched = true;
            break;
        }
        assert!(matched, "no rear for {prefix}");
    }
    game.world.shutdown();
}

#[test]
fn horse_turns_match_vanilla_when_a_player_is_thrown() {
    let (_dir, mut game) = fresh_game();
    let pos = [8.5, 100., 8.5];
    let _ears = join_probe(&mut game, pos);
    game.rng = crate::rng::Rng::seeded(42);
    let mut thrown = 0;
    for _ in 0..64 {
        clear_entities(&mut game);
        let horse = spawn_mob(&mut game, "horse", pos, false, false, false, false);
        game.entities
            .mob_mut(horse)
            .set_attribute("minecraft:movement_speed", 0.);
        game.board_player(0, game.entities.mob(horse).id);
        for _ in 0..30 {
            game.tick_entities();
            if game.players[0].controls.vehicle == 0 {
                thrown += 1;
                assert_eq!(horse_flags(&game, horse), 32);
                break;
            }
        }
    }
    assert!(thrown > 0);
    game.world.shutdown();
}

#[test]
fn rider_physics_matches_vanilla_when_a_horse_rears() {
    let (_dir, mut game) = fresh_game();
    game.rng = crate::rng::Rng::seeded(42);
    let trace = std::env::var_os("GLOWBERRY_RIDER_PHYSICS")
        .map(|path| std::fs::read_to_string(path).unwrap());
    let mut rising = 0_usize;
    for _ in 0..128 {
        let (horse, pig) = ridden_horse(&mut game, true, true);
        for tick in 1..=40 {
            game.tick_entities();
            let mount = game.entities.mob(horse);
            let rider = game.entities.mob(pig);
            let offset = std::array::from_fn(|i| rider.pos[i] - mount.pos[i]);
            if tick == 2 {
                if offset[2] == 0. {
                    break;
                }
                rising += 1;
                if rising > 1 {
                    break;
                }
            }
            if tick > 1 {
                if let Some(rows) = &trace {
                    // Seed 2 rears on the first hit in both vanilla recordings.
                    let prefix = format!("seat false still 2 {tick} true ");
                    let row = rows.lines().find_map(|l| l.strip_prefix(&prefix)).unwrap();
                    let expected = parse_vec(row.split_whitespace().next().unwrap());
                    assert_vec_close(offset, expected, 1e-6, row);
                }
                if tick == 6 {
                    assert_vec_close(offset, [0., 1.59375, -0.7], 1e-6, "full rear");
                }
                if tick == 25 {
                    assert_vec_close(offset, [0., 1.44375, 0.], 1e-6, "settled");
                }
            }
        }
    }
    if let Some(rows) = trace {
        let expected = rows
            .lines()
            .filter(|l| {
                l.starts_with("seat false still ")
                    && l.split_whitespace().nth(4) == Some("1")
                    && l.ends_with(" 32")
            })
            .count();
        eprintln!("{rising} rears, vanilla {expected}");
        assert!(
            rising.abs_diff(expected) < 25,
            "{rising} rears, vanilla {expected}"
        );
    }
    assert!(rising > 0);
    game.world.shutdown();
}

#[test]
fn rider_physics_matches_vanilla_when_a_horse_bucks() {
    let Some(path) = std::env::var_os("GLOWBERRY_RIDER_PHYSICS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = fresh_game();
    game.rng = crate::rng::Rng::seeded(42);
    // Keep the odd horse ids of the original seat plot.
    game.next_entity_id |= 1;
    for mode in ["wild", "hurt", "tame"] {
        let prefix = format!("seat false {mode} ");
        let expected = trace
            .lines()
            .filter(|l| l.starts_with(&prefix) && l.split_whitespace().nth(5) == Some("false"))
            .count();
        let mut thrown = 0_usize;
        for _ in 0..128 {
            let (horse, pig) = ridden_horse(&mut game, false, mode != "wild");
            if mode == "tame" {
                let mob = game.entities.mob_mut(horse);
                std::sync::Arc::make_mut(mob.extra.get_or_insert_with(Default::default))
                    .insert("Tame", true);
            }
            for tick in 1..=40 {
                game.tick_entities();
                if game.entities.parent(pig).is_none() {
                    assert!(matches!(tick, 1 | 3 | 5));
                    assert_eq!(game.entities.mob(horse).state[0], 0);
                    assert_eq!(game.entities.mob(pig).pos[1], 100.);
                    thrown += 1;
                    break;
                }
            }
        }
        eprintln!("{mode}: {thrown} thrown, vanilla {expected}");
        assert_eq!(thrown == 0, expected == 0, "{mode}");
        assert!(
            thrown.abs_diff(expected) < 13,
            "{mode}: {thrown} thrown, vanilla {expected}"
        );
    }
    game.world.shutdown();
}

#[test]
fn horse_turns_match_vanilla_when_a_moving_horse_throws_a_pig() {
    let Some(path) = std::env::var_os("GLOWBERRY_HORSE_TURNS") else {
        return;
    };
    let rows = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = fresh_game();
    game.rng = crate::rng::Rng::seeded(42);
    let pos = [8.5, 100., 8.5];
    let pig = |game: &mut Game| spawn_mob(game, "pig", pos, true, false, false, false);
    for order in ["older", "newer"] {
        let mut expected = std::collections::BTreeSet::new();
        for line in rows.lines().filter(|l| l.starts_with(order)) {
            let f: Vec<_> = line.split_whitespace().collect();
            if f[3] == "false" {
                expected.insert((
                    f[8].parse::<i32>().unwrap(),
                    f[2].parse::<u32>().unwrap(),
                    f[4].parse::<u32>().unwrap(),
                ));
            }
        }
        let mut actual = std::collections::BTreeSet::new();
        for seed in 0..512 {
            clear_entities(&mut game);
            game.next_entity_id += 1;
            let older = (order == "older").then(|| pig(&mut game));
            let horse = spawn_mob(&mut game, "horse", pos, false, false, false, false);
            let rider = older.unwrap_or_else(|| pig(&mut game));
            game.entities.mount(horse, rider);
            let parity = game.entities.mob(horse).id & 1;
            for tick in 1..=if seed < 8 { 320 } else { 6 } {
                let before = game.entities.mob(rider).ticks;
                game.tick_entities();
                if game.entities.parent(rider).is_none() {
                    actual.insert((parity, tick, game.entities.mob(rider).ticks - before));
                    break;
                }
            }
        }
        assert_eq!(actual, expected, "{order}");
    }
    game.world.shutdown();
}

#[test]
fn rider_physics_matches_vanilla_in_liquids() {
    let Some(path) = std::env::var_os("GLOWBERRY_RIDER_PHYSICS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = fresh_game();
    game.rng = crate::rng::Rng::seeded(42);
    for (name, fluid) in [("pig", "water"), ("strider", "lava")] {
        crate::game::commands::console(
            &mut game,
            &format!("fill 4 100 4 12 102 12 {fluid} strict"),
        );
        for still in [true, false] {
            let mut sums = [[0.; 2]; 5];
            let prefix = format!("drift {name} {still} ");
            let mut pair = None;
            let mut count = 0;
            for row in trace.lines().filter(|line| line.starts_with(&prefix)) {
                let f: Vec<_> = row.split_whitespace().collect();
                let tick = f[4].parse::<usize>().unwrap() - 1;
                if tick == 0 {
                    count += 1;
                    clear_entities(&mut game);
                    pair = Some([8., 8.6].map(|x| {
                        let slot =
                            spawn_mob(&mut game, name, [x, 100., 8.], still, false, false, false);
                        game.entities
                            .mob_mut(slot)
                            .set_attribute("minecraft:movement_speed", 0.);
                        slot
                    }));
                }
                game.tick_entities();
                for (i, slot) in pair.unwrap().into_iter().enumerate() {
                    let mob = game.entities.mob(slot);
                    let pos = parse_vec(f[5 + i * 2]);
                    let vel = parse_vec(f[6 + i * 2]);
                    assert_xz_close(mob.pos, pos, 1e-6, row);
                    assert_xz_close(mob.vel, vel, 1e-6, row);
                    if still {
                        assert_vec_close(mob.vel, vel, 1e-6, row);
                    }
                    sums[tick][0] += mob.vel[1];
                    sums[tick][1] += vel[1];
                }
            }
            assert_eq!(count, 256);
            for [ours, vanilla] in sums {
                let [a, b] = [ours, vanilla].map(|v| v / 512.);
                eprintln!("{prefix}vertical speed {a:.6} vanilla {b:.6}");
                assert!((a - b).abs() < 0.005);
            }
        }
    }
    game.world.shutdown();
}

#[test]
fn no_ai_motion_matches_vanilla() {
    use std::fmt::Write;
    let (_dir, mut game) = fresh_game();
    for (x, z, block) in [
        (7, 8, "piston[facing=east]"),
        (7, 12, "water"),
        (8, 12, "water[level=1]"),
    ] {
        game.world.set_block(BlockPos::new(x, 100, z), state(block));
    }
    let pigs = [
        [8.5, 104., 2.5],
        [8.5, 100., 5.5],
        [8.5, 100., 8.5],
        [8.5, 100., 12.5],
    ]
    .map(|pos| spawn_mob(&mut game, "pig", pos, true, false, false, false));
    let [air, hit, piston, stream] = pigs;
    game.entities.mob_mut(air).on_ground = false;
    game.entities
        .mob_mut(hit)
        .knockback([1., 0.], 0.4, &mut game.rng);
    let mut level = blocks!(game);
    level.set_block(
        BlockPos::new(6, 100, 8),
        block::REDSTONE_BLOCK,
        crate::block::flags::DEFAULT,
    );
    let effects = level.effects;
    game.apply_effects(effects);
    let mut actual = String::new();
    for tick in 1..=4 {
        game.world.tick();
        game.run_block_events();
        game.tick_entities();
        game.tick_moving_blocks();
        for pig in pigs {
            let mob = game.entities.mob(pig);
            let [x, y, z] = mob.pos;
            let [u, v, w] = mob.vel;
            writeln!(
                actual,
                "{tick} {x:.12},{y:.12},{z:.12} {u:.12},{v:.12},{w:.12}"
            )
            .unwrap();
        }
        assert_eq!(game.entities.mob(air).pos[1], 104.);
        assert_eq!(game.entities.mob(hit).pos, [8.5, 100., 5.5]);
        assert_eq!(game.entities.mob(hit).vel, [0.4, 0.4, 0.]);
        assert_eq!(game.entities.mob(stream).pos[0], 8.5);
        assert!((game.entities.mob(stream).vel[0] - f64::from(tick) * 0.014).abs() < 1e-10);
        let end = if tick == 1 {
            8.959999988079
        } else {
            9.459999988079
        };
        assert!((game.entities.mob(piston).pos[0] - end).abs() < 1e-10);
    }
    if let Some(path) = std::env::var_os("GLOWBERRY_NOAI_MOTION_TRACE") {
        assert_eq!(actual, std::fs::read_to_string(path).unwrap());
    }
    game.world.shutdown();
}

#[test]
fn no_ai_pushes_move_the_mob_only_when_ai_resumes() {
    let (_dir, mut game) = fresh_game();
    let at = [8., 100., 8.];
    let _out = join_probe(&mut game, at);
    game.players[0].game_mode = GameMode::Survival;
    let trace = std::env::var_os("GLOWBERRY_NOAI_PUSH_TRACE")
        .map(|path| std::fs::read_to_string(path).unwrap());
    for kind in ["player", "pig", "boat", "cart"] {
        clear_entities(&mut game);
        let target = spawn_mob(&mut game, "pig", [8.6, 100., 8.], true, false, false, true);
        // Like the probe, exclude walking when AI resumes.
        game.entities
            .mob_mut(target)
            .set_attribute("minecraft:movement_speed", 0.);
        match kind {
            "player" => game.push_player_entities(0),
            "pig" => {
                let pig = spawn_mob(&mut game, "pig", at, false, true, false, true);
                game.tick_mob(pig, 0);
            }
            _ => {
                let vehicle = if kind == "boat" {
                    "minecraft:oak_chest_boat"
                } else {
                    "minecraft:minecart"
                };
                let slot = game.summon(vehicle, at, Compound::new()).unwrap();
                // A bat occupies the seat without adding a push of its own.
                let bat = spawn_mob(&mut game, "bat", at, true, true, false, true);
                game.entities.mount(slot, bat);
                if kind == "boat" {
                    game.tick_boat(slot);
                } else {
                    game.entities.cart_mut(slot).velocity[0] = 0.3;
                    game.tick_cart(slot);
                }
            }
        }
        let impulse = game.entities.mob(target).vel[0];
        game.players[0].position = [2., 100., 2.];
        game.entities.remove_where(|_, slot| slot != target);
        game.tick_mob(target, 0);
        let pig = game.entities.mob_mut(target);
        let idle = [pig.pos[0], pig.vel[0]];
        pig.no_ai = false;
        game.tick_mob(target, 0);
        let pig = game.entities.mob(target);
        let actual = [impulse, idle[0], idle[1], pig.pos[0], pig.vel[0]];
        let expected = if let Some(trace) = &trace {
            let line = trace.lines().find(|line| line.starts_with(kind)).unwrap();
            let mut fields = line.split_whitespace().skip(2);
            std::array::from_fn(|_| fields.next().unwrap().parse::<f64>().unwrap())
        } else {
            let (dx, vx) = if kind == "cart" {
                (0.027386128283, 0.014952827780)
            } else {
                (0.038729834039, 0.021146491842)
            };
            [dx, 8.6, dx, 8.6 + dx, vx]
        };
        for (got, want) in actual.into_iter().zip(expected) {
            assert!(
                (got - want).abs() < 1e-8,
                "{kind}: {actual:?} vs {expected:?}"
            );
        }
    }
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

    // Vex is pushed by others, does not push on its own turn, and still takes cramming damage.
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
    game.entities.mob_mut(vex).pos = [8.2, 100.0, 8.0];
    game.entities.mob_mut(vex).vel = [0.0; 3];
    game.tick_mob(pig, 0);
    assert!((game.entities.mob(pig).vel[0] + 0.022_360_680_108).abs() < 1e-9);
    assert!((game.entities.mob(vex).vel[0] - 0.022_360_680_108).abs() < 1e-9);

    clear_entities(&mut game);
    game.world
        .set_game_rule(find_rule("max_entity_cramming").unwrap(), RuleValue::Int(2));
    let vexes: Vec<_> = (0..3)
        .map(|_| spawn_mob(&mut game, "vex", [8.5, 100.0, 8.5], true, true, false, true))
        .collect();
    let pig = spawn_mob(
        &mut game,
        "pig",
        [8.5, 100.0, 8.5],
        true,
        true,
        false,
        false,
    );
    for _ in 0..40 {
        game.tick_entities();
    }
    assert!(
        vexes.iter().all(|&v| game.entities.mob(v).health < 14.0),
        "vexes must still take cramming damage"
    );
    assert!(game.entities.mob(pig).health < 10.0);
    game.world.shutdown();
}

#[test]
fn sleeping_player_pushes_and_crams_without_being_pushed() {
    let (_dir, mut game) = fresh_game();
    let _out = join_probe(&mut game, [8.5, 100.6875, 8.5]);
    game.world.set_day_time(18_000);
    place_red_bed(&mut game, true);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].spawn_protection = 0;
    game.players[0].position = [8.5, 100.6875, 8.5];
    game.players[0].sleep.bed = Some(BlockPos::new(8, 100, 8));

    let pig = spawn_mob(
        &mut game,
        "pig",
        [8.3, 100.0, 8.5],
        false,
        true,
        false,
        true,
    );
    game.tick_mob(pig, 0);
    assert_eq!(
        game.entities.mob(pig).vel[0],
        0.0,
        "pig must not push a sleeping player"
    );
    game.push_player_entities(0);
    assert!(
        (game.entities.mob(pig).vel[0] + 0.022_360_680_108).abs() < 1e-9,
        "sleeping player must still push overlapping mob on its own turn"
    );

    // Sleeping player still crams at rule=2 with two overlapping pigs.
    clear_entities(&mut game);
    game.world
        .set_game_rule(find_rule("max_entity_cramming").unwrap(), RuleValue::Int(2));
    game.players[0].vitals.health = 20.0;
    game.players[0].vitals.last_damage = None;
    game.players[0].sleep.bed = Some(BlockPos::new(8, 100, 8));
    let _p1 = spawn_mob(
        &mut game,
        "pig",
        [8.5, 100.0, 8.5],
        true,
        true,
        false,
        false,
    );
    let _p2 = spawn_mob(
        &mut game,
        "pig",
        [8.5, 100.0, 8.5],
        true,
        true,
        false,
        false,
    );
    for _ in 0..40 {
        if game.players[0].vitals.health < 20.0 {
            break;
        }
        game.push_player_entities(0);
    }
    assert_eq!(game.players[0].vitals.health, 14.0);
    assert_eq!(
        game.players[0].vitals.last_damage,
        Some(DamageKind::Cramming)
    );
    game.world.shutdown();
}

#[test]
fn cramming_rate_passenger_exclusion_and_sleeping_mob_mutants() {
    let (_dir, mut game) = fresh_game();
    let cram_rule = find_rule("max_entity_cramming").unwrap();

    // 1. 1-in-4 cramming roll: 40 overlapping pigs at rule=1 for 1 tick must hurt a fraction, not all 40.
    game.world.set_game_rule(cram_rule, RuleValue::Int(1));
    let pigs: Vec<_> = (0..40)
        .map(|_| {
            spawn_mob(
                &mut game,
                "pig",
                [8.5, 100.0, 8.5],
                true,
                true,
                false,
                false,
            )
        })
        .collect();
    game.rng = crate::rng::Rng::seeded(42);
    game.tick_entities();
    let hurt = pigs
        .iter()
        .filter(|&&m| game.entities.mob(m).health < 10.0)
        .count();
    assert!(
        (1..=24).contains(&hurt),
        "expected 1-in-4 cramming rate in 1..=24 of 40, got {hurt}"
    );

    // 2. Passengers excluded from bystanders' cramming count, while rider counts its own boat (rule=2).
    clear_entities(&mut game);
    game.world.set_game_rule(cram_rule, RuleValue::Int(2));
    let pig_a = spawn_mob(
        &mut game,
        "pig",
        [8.5, 100.0, 8.5],
        true,
        true,
        false,
        false,
    );
    let boat = game
        .summon(
            "minecraft:oak_chest_boat",
            [8.5, 100.0, 8.5],
            Compound::new(),
        )
        .unwrap();
    let pig_b = spawn_mob(
        &mut game,
        "pig",
        [8.5, 100.0, 8.5],
        true,
        true,
        false,
        false,
    );
    game.entities.link_rider(boat, pig_b);
    for _ in 0..40 {
        game.tick_entities();
    }
    assert_eq!(
        game.entities.mob(pig_a).health,
        10.0,
        "passenger must not count towards bystander cramming"
    );
    assert!(
        game.entities.mob(pig_b).health < 10.0,
        "rider must still count its own boat and bystander towards cramming"
    );

    // 3. Sleeping mob is not pushable by an AI mob (NoAI must not hide this).
    clear_entities(&mut game);
    game.world.set_game_rule(cram_rule, RuleValue::Int(24));
    game.world.set_day_time(18_000);
    place_red_bed(&mut game, true);
    let villager = spawn_mob(
        &mut game,
        "villager",
        [8.5, 100.0, 8.5],
        false,
        true,
        false,
        true,
    );
    game.entities
        .mob_mut(villager)
        .villager_mut()
        .unwrap()
        .sleeping = Some(BlockPos::new(8, 100, 8));
    let pig = spawn_mob(
        &mut game,
        "pig",
        [8.3, 100.0, 8.5],
        false,
        true,
        false,
        true,
    );
    game.tick_mob(pig, 0);
    assert_eq!(
        game.entities.mob(pig).vel[0],
        0.0,
        "AI pig must not push a sleeping villager"
    );
    assert_eq!(game.entities.mob(villager).vel[0], 0.0);
    game.tick_mob(villager, 0);
    assert!((game.entities.mob(pig).vel[0] + 0.022_360_680_108).abs() < 1e-9);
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
fn unseated_rider_is_not_repositioned_by_tick_tree() {
    let (_dir, mut game) = fresh_game();
    let boat = game
        .summon(
            "minecraft:oak_chest_boat",
            [8.5, 100.0, 8.5],
            Compound::new(),
        )
        .unwrap();
    let boat_id = game.entities.boat(boat).id;
    let vehicle = crate::entity::riding::Vehicle::of(boat).unwrap();
    let pig = spawn_mob(
        &mut game,
        "pig",
        [20.0, 100.0, 20.0],
        true,
        true,
        false,
        true,
    );
    // The pig is no longer seated on the boat, so `tick_tree` must not snap it
    // back to the vehicle's seat after ticking it.
    game.tick_tree(pig, 0, Some((vehicle, boat_id)));
    assert_eq!(
        game.entities.mob(pig).pos,
        [20.0, 100.0, 20.0],
        "unseated mob must not be snapped back to its former mount"
    );
    game.world.shutdown();
}
