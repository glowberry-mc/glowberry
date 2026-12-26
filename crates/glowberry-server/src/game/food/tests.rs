use super::*;
use crate::{
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    net::OutboundReceiver,
    vitals::{DamageKind, Vitals},
    world::chunk::ChunkPos,
};
use glowberry_anvil::Difficulty;
use glowberry_data::{block as blocks, packets::play::clientbound as ids, property::Direction};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Reader,
    packets::block::{BlockHit, BlockPos, UseItemOn},
};

const START: [f64; 3] = [8.5, 100., 8.];

fn fixture() -> (TestWorld, Game, [OutboundReceiver; 2]) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-food-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let eater = join_probe(&mut game, START);
    let observer = join_probe(&mut game, [8.5, 100., 7.]);
    game.world.set_difficulty(Difficulty::Normal);
    for p in &mut game.players {
        p.game_mode = GameMode::Survival;
        p.awaiting_teleport = None;
        p.spawn_protection = 0;
        p.on_ground = true;
        p.last_tick_position = p.position;
    }
    game.rng = crate::rng::Rng::seeded(42);
    game.ticks = 100;
    (dir, game, [eater, observer])
}

fn stack(name: &str, components: Compound) -> ItemStack {
    ItemStack::from_nbt(
        &Compound::new()
            .with("id", format!("minecraft:{name}"))
            .with("components", components),
    )
    .unwrap()
}

#[test]
fn food_and_use_are_independent_on_patched_stacks() {
    let (_dir, mut game, _rx) = fixture();
    let apple = stack(
        "apple",
        Compound::new().with("!minecraft:food", Compound::new()),
    );
    game.players[0].vitals.saturation = 0.;
    game.players[0].inventory.set_slot(36, apple);
    game.start_eating(0, Hand::Main, 36);
    game.ticks += 32;
    game.tick_player_use(0);
    assert!(game.players[0].inventory.main_hand().is_empty());
    assert_eq!(game.players[0].vitals.saturation, 0.);

    let mut patch = Compound::new()
        .with(
            "minecraft:food",
            Compound::new()
                .with("nutrition", 2)
                .with("saturation", 1_f32),
        )
        .with(
            "minecraft:use_remainder",
            Compound::new().with("id", "minecraft:bowl"),
        );
    assert!(meal(&stack("stone", patch.clone())).is_none());
    patch.insert(
        "minecraft:consumable",
        Compound::new().with("consume_seconds", 1_f32).with(
            "on_consume_effects",
            vec![Tag::compound(
                Compound::new()
                    .with("type", "minecraft:remove_effects")
                    .with("effects", "minecraft:poison"),
            )],
        ),
    );
    patch.insert(
        "minecraft:use_cooldown",
        Compound::new().with("seconds", 1_f32),
    );
    let consumable = stack("stone", patch);
    game.add_effect(
        Living::Player(0),
        Effect::new(EffectId::named("minecraft:poison").unwrap(), 300, 0, true),
    );
    game.players[0].vitals.food = 12;
    game.players[0]
        .inventory
        .set_slot(36, consumable.with_count(2));
    game.start_eating(0, Hand::Main, 36);
    game.ticks += 20;
    game.tick_player_use(0);
    let p = &game.players[0];
    assert_eq!((p.vitals.food, p.vitals.saturation), (14, 1.));
    assert_eq!(p.effects.level("minecraft:poison"), 0);
    assert_eq!(p.inventory.main_hand().count(), 1);
    assert_eq!(p.inventory.slot(37).item().name(), "minecraft:bowl");
    game.start_eating(0, Hand::Main, 36);
    assert!(game.players[0].draw.is_none());
}

fn coords([x, y, z]: [i32; 3]) -> String {
    format!("@{x}/{y}/{z}")
}

fn events(rx: &mut OutboundReceiver, tick: u64, out: &mut Vec<String>) {
    while let Ok(body) = rx.try_recv() {
        let mut reader = Reader::new(&body);
        match reader.varint().unwrap() {
            ids::SOUND => {
                let id = SoundEventId((reader.varint().unwrap() - 1) as u16);
                let name = id.name().trim_start_matches("minecraft:");
                let mut event = format!("{tick}:{name}");
                if matches!(
                    name,
                    "item.chorus_fruit.teleport" | "item.ominous_bottle.dispose"
                ) {
                    reader.varint().unwrap();
                    event.push_str(&coords(std::array::from_fn(|_| {
                        i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap())
                    })));
                }
                out.push(event);
            }
            ids::COOLDOWN => {
                let group = reader.string(128).unwrap();
                out.push(format!("{tick}:{group}:{}", reader.varint().unwrap()));
            }
            _ => {}
        }
    }
}

fn consume(game: &mut Game, rx: &mut [OutboundReceiver; 2], row: &[&str], draws: &mut Vec<f64>) {
    let name = row[1];
    let mut patch = Compound::new();
    let mut start = START;
    let expected = [10, 11, 12].map(|i| row[i].parse::<f64>().unwrap());
    let item = match name {
        "full" => "apple",
        "interrupt" => "milk_bucket",
        "weaker" => "ominous_bottle",
        "strong" | "stronger" => {
            patch.insert("minecraft:ominous_bottle_amplifier", 4);
            "ominous_bottle"
        }
        "combined" | "potion" => {
            if name == "combined" {
                patch.insert(
                    "minecraft:suspicious_stew_effects",
                    vec![Tag::compound(
                        Compound::new()
                            .with("id", "minecraft:poison")
                            .with("duration", 300),
                    )],
                );
                patch.insert(
                    "minecraft:consumable",
                    Compound::new()
                        .with("consume_seconds", 1.8_f32)
                        .with("sound", "minecraft:entity.generic.eat")
                        .with(
                            "on_consume_effects",
                            vec![Tag::compound(
                                Compound::new().with("type", "minecraft:clear_all_effects"),
                            )],
                        ),
                );
                patch.insert("minecraft:use_cooldown", shared());
            }
            patch.insert(
                "minecraft:potion_contents",
                Compound::new().with("potion", "minecraft:swiftness"),
            );
            "potion"
        }
        "roof" => {
            let eater = game.players.remove(0);
            game.enter(crate::world::Dimension::Nether);
            game.players.push(eater);
            load(game, ChunkPos { x: 0, z: 0 });
            start[1] = 128.;
            floor(game, 0, 110..128, blocks::BEDROCK);
            "chorus_fruit"
        }
        "border" => {
            let edge = -super::super::WORLD_BORDER as i32;
            load(game, ChunkPos { x: edge >> 4, z: 0 });
            floor(game, edge, 90..100, blocks::STONE);
            start[0] = edge as f64 + 1.5;
            game.players[1].position[0] = start[0];
            "chorus_fruit"
        }
        "ridden" | "blocked" => {
            game.players[1].position[0] = START[0];
            if name == "blocked" {
                floor(game, 0, 100..101, blocks::WATER);
            }
            "chorus_fruit"
        }
        _ => name,
    };
    game.clear_effects(Living::Player(0), None);
    if matches!(name, "weaker" | "stronger") {
        let level = if name == "weaker" { 4 } else { 0 };
        game.add_effect(
            Living::Player(0),
            Effect::new(
                EffectId::named("minecraft:bad_omen").unwrap(),
                150032,
                level,
                true,
            ),
        );
    }
    if matches!(item, "honey_bottle" | "milk_bucket") {
        for effect in ["minecraft:poison", "minecraft:speed"] {
            game.add_effect(
                Living::Player(0),
                Effect::new(EffectId::named(effect).unwrap(), 300, 0, true),
            );
        }
    }
    let p = &mut game.players[0];
    p.position = start;
    p.awaiting_teleport = None;
    p.vitals.food = if name == "mushroom_stew" { 10 } else { 20 };
    p.vitals.saturation = 0.;
    p.inventory.set_slot(36, stack(item, patch));
    if item == "chorus_fruit" {
        let mount = matches!(name, "ridden" | "blocked").then(|| {
            let pig = game
                .summon("minecraft:pig", START, Compound::new())
                .unwrap();
            game.entities.mob_mut(pig).yaw = 90.;
            let id = game.entities.identity(pig).0;
            game.board_player(0, id);
            id
        });
        let mut offsets = draws.drain(..);
        let to = game.random_landing(Living::Player(0), 16., |_| offsets.next().unwrap());
        assert_eq!(offsets.len(), 0);
        if name == "ridden" {
            let [x, y, z] = to.unwrap();
            assert_eq!([x, z], [expected[0], expected[2]]);
            // The pig's seat height differs by less than one float rounding step.
            assert!((y - expected[1]).abs() < 1e-7, "{y} != {}", expected[1]);
        } else {
            assert_eq!(to.unwrap_or(game.players[0].position), expected, "{name}");
        }
        if let Some(id) = mount {
            // Repeat the use through the live tick path from the same seat.
            game.board_player(0, id);
            game.players[0].awaiting_teleport = None;
        }
    }
    for queue in &mut *rx {
        while queue.try_recv().is_ok() {}
    }
    let mut packets = [Vec::new(), Vec::new()];
    game.start_eating(0, Hand::Main, 36);
    let mut ticks = 0;
    while game.players[0].draw.is_some() {
        ticks += 1;
        assert!(ticks <= 45);
        if name == "interrupt" && ticks == 12 {
            game.release_bow(0);
        }
        game.ticks += 1;
        if matches!(name, "weaker" | "stronger") {
            game.tick_player_effects(0);
        }
        game.tick_player_use(0);
        for i in 0..2 {
            events(&mut rx[i], ticks, &mut packets[i]);
        }
    }
    let p = &game.players[0];
    assert_eq!(ticks.to_string(), row[2], "{name}");
    assert_eq!(
        p.inventory
            .main_hand()
            .item()
            .name()
            .trim_start_matches("minecraft:"),
        row[3],
        "{name}"
    );
    assert_eq!(p.vitals.food, row[4].parse::<i32>().unwrap());
    assert_eq!(p.vitals.saturation, row[5].parse::<f32>().unwrap());
    for (i, key) in [(6, "minecraft:poison"), (7, "minecraft:speed")] {
        assert_eq!(p.effects.level(key) > 0, row[i] == "true", "{name} {key}");
    }
    let omen = p
        .effects
        .iter()
        .find(|e| e.id.name() == "minecraft:bad_omen");
    assert_eq!(
        omen.map_or(-1, |e| i32::from(e.amplifier)),
        row[8].parse::<i32>().unwrap()
    );
    assert_eq!(
        omen.map_or(0, |e| e.duration),
        row[9].parse::<i32>().unwrap()
    );
    assert_eq!(omen.is_some_and(Effect::visible), row[15] == "true");
    assert_eq!(
        omen.is_some_and(|e| e.packet(p.entity_id, false).flags & 4 != 0),
        row[16] == "true"
    );
    assert_eq!(
        game.entities.links.vehicle(p.entity_id).is_some(),
        row[17] == "true"
    );
    if matches!(name, "roof" | "blocked") {
        assert_eq!(p.position, expected);
    }
    for i in 0..2 {
        // Each implementation draws independently during live use. Both sounds
        // must follow their own landing, down to the packet's eighth of a block.
        let sound = |pos: [f64; 3]| {
            format!(
                "item.chorus_fruit.teleport{}",
                coords(pos.map(|v| (v * 8.) as i32))
            )
        };
        // The probe reads the packet through vanilla's float sound getters.
        // At the world border those lose the low bits of the packed coordinate.
        let recorded = row[13 + i].replace(
            &sound(expected.map(|v| f64::from(v as f32))),
            &sound(p.position),
        );
        assert_eq!(packets[i].join(","), recorded, "{name} listener {i}");
    }
}

fn floor(
    game: &mut Game,
    edge: i32,
    layers: std::ops::Range<i32>,
    block: glowberry_data::BlockState,
) {
    for x in edge..edge + 16 {
        for z in 0..16 {
            for y in layers.clone() {
                game.world.set_block(BlockPos::new(x, y, z), block);
            }
        }
    }
}

fn shared() -> Compound {
    Compound::new()
        .with("seconds", 2_f32)
        .with("cooldown_group", "probe:shared")
}

#[test]
fn hunger_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_HUNGER_TRACE") else {
        return;
    };
    let (_dir, mut game, mut rx) = fixture();
    floor(&mut game, 0, 90..100, blocks::STONE);
    game.players[0].vitals.food = 10;
    game.players[0].vitals.saturation = 0.;
    let mut difficulty = Difficulty::Normal;
    let mut regen = false;
    let mut draws = Vec::new();
    for (n, line) in std::fs::read_to_string(path).unwrap().lines().enumerate() {
        let row: Vec<_> = line.split(' ').collect();
        match row[0] {
            "clock" => {
                difficulty = [
                    Difficulty::Peaceful,
                    Difficulty::Easy,
                    Difficulty::Normal,
                    Difficulty::Hard,
                ][row[1].parse::<usize>().unwrap()];
                regen = row[2] == "true";
                game.players[0].vitals = Vitals {
                    health: row[4].parse().unwrap(),
                    food: row[3].parse().unwrap(),
                    saturation: if row[3] == "20" { 5. } else { 0. },
                    ..Default::default()
                };
                continue;
            }
            "tick" => {
                let v = &mut game.players[0].vitals;
                v.tick();
                if let Some(amount) = v.tick_food(difficulty, regen, crate::vitals::MAX_HEALTH) {
                    v.hurt(DamageKind::Starve, amount, 20.0, |hit| hit);
                }
            }
            "attempt" => {
                draws.extend(row[1..].iter().map(|x| x.parse::<f64>().unwrap()));
                continue;
            }
            "use" => {
                consume(&mut game, &mut rx, &row, &mut draws);
                continue;
            }
            "groups" => {
                let pearl = stack(
                    "ender_pearl",
                    Compound::new().with("minecraft:use_cooldown", shared()),
                );
                let wind = stack("wind_charge", Compound::new());
                let (group, ticks) = super::super::cooldowns::settings(&wind);
                let player = &mut game.players[0];
                player.start_cooldown(group, ticks);
                for (i, item) in [pearl, wind, stack("ender_pearl", Compound::new())]
                    .iter()
                    .enumerate()
                {
                    assert_eq!(player.cooldowns.blocks(item), row[i + 1] == "true");
                }
                // The probe waits 22 ticks, then resets the player for one more.
                for _ in 0..23 {
                    player.tick_cooldowns();
                }
                continue;
            }
            "expiry" => {
                game.players[0].awaiting_teleport = None;
                game.players[0]
                    .inventory
                    .set_slot(36, stack("chorus_fruit", Compound::new()));
                let mut packets = Vec::new();
                for tick in 1..=20 {
                    game.start_eating(0, Hand::Main, 36);
                    assert!(game.players[0].draw.is_none());
                    game.ticks += 1;
                    game.tick_player_use(0);
                    events(&mut rx[0], tick, &mut packets);
                    if !packets.is_empty() {
                        break;
                    }
                }
                assert_eq!(packets, [row[1]]);
                continue;
            }
            activity => exercise(&mut game, activity),
        }
        let v = &game.players[0].vitals;
        let actual = [v.health, v.food as f32, v.saturation, v.exhaustion];
        assert_eq!(
            actual,
            [1, 2, 3, 4].map(|i| row[i].parse::<f32>().unwrap()),
            "line {} {line}",
            n + 1
        );
    }
}

/// The recording's first rows, so a break shows without it.
#[test]
fn activities_cost_what_vanilla_charges() {
    let (_dir, mut game, _rx) = fixture();
    floor(&mut game, 0, 90..100, blocks::STONE);
    for (action, exhaustion) in [
        ("walk", 0.),
        ("sprint", 0.029000001),
        ("jump", 0.079),
        ("land", 0.079),
        ("sprint_jump", 0.279),
        ("land", 0.279),
        ("wade", 0.28190002),
        ("swim", 0.28570002),
        ("damage", 0.38570002),
        ("attack", 0.4857),
    ] {
        exercise(&mut game, action);
        assert_eq!(game.players[0].vitals.exhaustion, exhaustion, "{action}");
    }
}

fn exercise(game: &mut Game, action: &str) {
    for y in 0..2 {
        for z in 8..=12 {
            let wet = action == "swim" || (action == "wade" && y == 0);
            game.world.set_block(
                BlockPos::new(8, 100 + y, z),
                if wet { blocks::WATER } else { blocks::AIR },
            );
        }
    }
    let other = game.players[1].entity_id;
    match action {
        "damage" => {
            game.hurt_from(
                0,
                DamageKind::PlayerAttack,
                2.,
                Some((other, game.players[1].position)),
            );
        }
        "attack" => game.attack(0, other),
        "cake" => {
            let pos = BlockPos::new(8, 100, 8);
            game.world.set_block(pos, blocks::CAKE);
            game.use_item_on(
                0,
                UseItemOn {
                    hand: Hand::Main,
                    sequence: 1,
                    hit: BlockHit {
                        pos,
                        face: Direction::Up,
                        cursor: [0.5; 3],
                        inside: false,
                        world_border: false,
                    },
                },
            );
            game.world.set_block(pos, blocks::AIR);
        }
        _ => {
            let p = &mut game.players[0];
            p.sprinting = action.starts_with("sprint") || action == "swim";
            let y = match action {
                "jump" | "sprint_jump" => 100.42,
                "wade" => 100.25,
                "swim" => 100.5,
                _ => 100.,
            };
            if action.ends_with("jump") {
                // The recorder lets the last landing settle first. A jump on
                // the very next tick costs nothing in vanilla either.
                for _ in 0..12 {
                    game.tick_movement(0);
                }
                game.players[0].on_ground = true;
            }
            game.tick_movement(0);
            if action == "wade" {
                game.players[0].on_ground = false;
            }
            let z = game.players[0].position[2] + 0.287;
            game.move_player(
                0,
                super::super::play::MovePlayer {
                    position: Some([8.5, y, z]),
                    rotation: None,
                    on_ground: y == 100.,
                },
            );
            game.handle_packet(0, super::super::play::Serverbound::ClientTickEnd);
        }
    }
}
