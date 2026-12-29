//! Replay the storm plots from tools/fire-probe, including writes and
//! scheduled ticks in the order in which vanilla observed them.
use std::fmt::Write;

use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_data::{BlockState, ItemId, block, property::POWERED};
use glowberry_features::random::CarverRandom;
use glowberry_nbt::Compound;
use glowberry_protocol::{Clientbound, Reader, item::ItemStack, packets::play};

use super::*;
use crate::{
    enchantments,
    entity::saved::StoredEntity,
    game::{
        entity_chunks::tests::join_probe,
        fire_tests::{drain, plot, step},
    },
    net::OutboundReceiver,
    world::Dimension,
};

const P: BlockPos = BlockPos::new(15, 180, 8);
const CHUNK: ChunkPos = ChunkPos { x: 0, z: 0 };

fn surface(game: &mut Game, out: &mut String) {
    game.world.tick();
    game.world.trace = Some(Vec::new());
    for t in 1..=10 {
        for x in 10..=20 {
            game.precipitate_column(ChunkPos { x: x >> 4, z: 0 }, (x & 15) as usize, 8);
        }
        game.precipitate_column(CHUNK, 15, 5);
        drain(game, t, out);
    }
    game.world.trace = None;
}

fn strike(game: &mut Game, visual: bool, out: &mut String) {
    for name in ["creeper", "pig", "villager", "mooshroom", "cow"] {
        if name == "creeper" && game.world.difficulty() == Difficulty::Peaceful {
            continue;
        }
        game.summon(&format!("minecraft:{name}"), foot(P), Compound::new())
            .unwrap();
    }
    game.world.tick();
    game.world.trace = Some(Vec::new());
    game.strike(foot(P), visual, None);
    game.bolts[0].random = Legacy::new(3);
    for tick in 0..=1 {
        game.tick_lightning();
        drain(game, tick, out);
        let mut hits = 0;
        for index in 0..game.entities.len() {
            let slot = game.entities.at(index);
            if !slot.is_mob() || game.entities.mob(slot).health <= 0.0 {
                continue;
            }
            let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
            let mob = game.entities.mob(slot);
            let name = mob.type_id.name().trim_start_matches("minecraft:");
            let detail = match name {
                "creeper" => nbt.bool("powered").unwrap().to_string(),
                "mooshroom" => nbt.str("Type").unwrap().to_owned(),
                _ => "-".to_owned(),
            };
            writeln!(
                out,
                "{tick} mob {name} {:?} {detail} {}",
                mob.health, mob.fire
            )
            .unwrap();
            if game.bolts[0].hit.contains(&mob.id) {
                hits += 1;
            }
        }
        writeln!(out, "{tick} hits {hits} {}", game.bolts[0].fires).unwrap();
    }
    game.bolts.clear();
}

fn collect_weather(rx: &mut OutboundReceiver, tick: i32, out: &mut String) {
    while let Ok(body) = rx.try_recv() {
        let mut reader = Reader::new(&body);
        if reader.varint().unwrap() != play::GameEvent::ID {
            continue;
        }
        let kind = match reader.u8().unwrap() {
            1 => "start",
            2 => "stop",
            7 => "rain",
            8 => "thunder",
            _ => continue,
        };
        writeln!(out, "{tick} {kind} {}", reader.f32().unwrap().to_bits()).unwrap();
    }
}

fn weather(game: &mut Game, out: &mut String) {
    let mut rx = join_probe(game, foot(P));
    let mut current = Dimension::Overworld;
    for t in 1..=240 {
        if t == 1 || t == 135 {
            game.world.set_weather(0, 6000, t == 1, t == 1);
        }
        if matches!(t, 60 | 70 | 111 | 120) {
            let (dest, name) = match t {
                60 => (Dimension::Nether, "the_nether"),
                111 => (Dimension::End, "the_end"),
                _ => (Dimension::Overworld, "overworld"),
            };
            game.enter(current);
            game.change_dimension(0, dest, foot(P), None, false);
            collect_weather(&mut rx, t, out);
            writeln!(out, "{t} enter {name}").unwrap();
            current = dest;
            game.enter(Dimension::Overworld);
        }
        let step = game.world.step_time_and_weather();
        game.apply_time_weather(step);
        collect_weather(&mut rx, t, out);
    }
}

fn trials(game: &mut Game, fields: &[&str]) {
    for x in 0..16 {
        for z in 0..16 {
            game.world.set_block(BlockPos::new(x, 179, z), block::STONE);
        }
    }
    game.world.tick();
    game.rng = crate::rng::Rng::seeded(42);
    let runs = fields[1].parse::<usize>().unwrap();
    // The two engines use different random streams. Compare the two
    // counts within five standard deviations of their difference.
    let compare = |event: &str, actual: usize, recorded: &str| {
        let expected = recorded.parse::<f64>().unwrap();
        eprintln!("{event} over {runs} trials, Glowberry {actual}, vanilla {recorded}");
        assert_eq!(actual == 0, expected == 0., "{event}");
        assert!(
            (actual as f64 - expected).abs() <= 5. * (2. * expected).sqrt(),
            "{actual} vs {expected}"
        );
    };
    if fields[0] == "sample" {
        let speed = fields[2].parse().unwrap();
        let mut snow = 0;
        for _ in 0..runs {
            game.random_tick_chunk(CHUNK, speed);
            for x in 0..16 {
                for z in 0..16 {
                    let pos = BlockPos::new(x, 180, z);
                    if game.world.block(pos).block() == block::SNOW.block() {
                        snow += 1;
                        game.world.set_block(pos, block::AIR);
                    }
                }
            }
        }
        compare("snow-covered cells", snow, fields[3]);
    } else {
        assert_eq!(
            game.world.regional_difficulty(CHUNK),
            fields[4].parse::<f32>().unwrap()
        );
        for _ in 0..runs {
            game.tick_storm(CHUNK);
        }
        compare("strikes", game.bolts.len(), fields[2]);
        let horses = game
            .entities
            .mob_slots()
            .filter(|&slot| game.entities.mob(slot).type_id.name() == storm::HORSE)
            .count();
        compare("trap horses", horses, fields[3]);
        assert_eq!(game.bolts.iter().filter(|b| b.visual).count(), horses);
        game.bolts.clear();
        game.entities.remove_where(|_, _| true);
        join_probe(game, [3.5, 180., 8.5]);
        game.spawn_trap(foot(P));
    }
}

fn replay(input: &str) {
    let mut lines = input.lines();
    let header = lines.next().unwrap();
    let fields = header.split_whitespace().collect::<Vec<_>>();
    let (_dir, mut game) = plot(Dimension::Overworld, fields[4], -1);
    game.world.set_difficulty(
        [
            Difficulty::Peaceful,
            Difficulty::Easy,
            Difficulty::Normal,
            Difficulty::Hard,
        ][fields[2].parse::<usize>().unwrap()],
    );
    game.world.set_game_rule(
        find_rule("fire_spread_radius_around_player").unwrap(),
        RuleValue::Int(fields[5].parse().unwrap()),
    );
    game.world
        .set_weather(0, 6000, fields[3] == "true", fields[0] == "traps");
    for _ in 0..101 {
        game.world.step_time_and_weather();
    }
    let mut actual = String::new();
    let mut expected = String::new();
    for line in lines {
        let f = line.split_whitespace().collect::<Vec<_>>();
        let number = |index: usize| f[index].parse::<i32>().unwrap();
        let pos = || BlockPos::new(number(1), number(2), number(3));
        match f[0] {
            "put" => {
                game.world
                    .set_block(pos(), BlockState(f[4].parse().unwrap()));
            }
            "limit" => {
                game.world.set_game_rule(
                    find_rule("max_snow_accumulation_height").unwrap(),
                    RuleValue::Int(number(1)),
                );
            }
            "columns" => surface(&mut game, &mut actual),
            "melt" => {
                game.world.tick();
                game.world.trace = Some(Vec::new());
                for at in [P, BlockPos::new(10, 180, 8)] {
                    step(&mut game, 11, Some(at));
                    drain(&mut game, 11, &mut actual);
                }
            }
            "cow" => {
                game.summon("minecraft:cow", foot(pos()), Compound::new())
                    .unwrap();
            }
            "spectator" => {
                join_probe(&mut game, foot(pos()));
                game.players[0].game_mode = GameMode::Spectator;
            }
            "target" => {
                game.world.tick();
                game.world.block_random = Legacy::new(f[1].parse().unwrap());
                let x = 15 + number(2);
                let y = game
                    .world
                    .loaded(ChunkPos { x: x >> 4, z: 0 })
                    .unwrap()
                    .height(2, (x & 15) as usize, 8);
                assert_eq!(
                    game.lightning_target(BlockPos::new(x, y, 8)),
                    BlockPos::new(number(3), number(4), number(5)),
                    "{line}"
                );
            }
            "clean" => {
                game.world.tick();
                game.world.trace = Some(Vec::new());
                game.world.block_random = Legacy::new(i64::from(number(1)));
                let at = if number(1) == 3 {
                    relative(P, Direction::Down)
                } else {
                    P
                };
                game.strike(foot(at), number(1) == 42, None);
                game.bolts[0].random = Legacy::new(123);
                game.tick_lightning();
                drain(&mut game, 0, &mut actual);
            }
            "strike" => strike(&mut game, f[1] == "true", &mut actual),
            "run" => {
                for t in 1..=i64::from(number(1)) {
                    step(&mut game, t, None);
                    drain(&mut game, t, &mut actual);
                }
            }
            "packets" => weather(&mut game, &mut actual),
            "earned" => {
                let direct = f[1] == "true";
                if !direct {
                    join_probe(&mut game, [3.5, 180., 8.5]);
                }
                let site = if direct { P } else { BlockPos::new(21, 180, 8) };
                game.summon("minecraft:villager", foot(site), Compound::new())
                    .unwrap();
                game.strike(foot(P), false, direct.then_some(game.players[0].entity_id));
                while !game.bolts.is_empty() {
                    game.tick_lightning();
                }
                let done = |id| {
                    game.players[0]
                        .progress
                        .done(glowberry_data::advancements::find(id).unwrap())
                };
                assert_eq!(
                    (
                        done("minecraft:adventure/lightning_rod_with_villager_no_fire"),
                        done("minecraft:adventure/very_very_frightening")
                    ),
                    (f[2] == "true", f[3] == "true")
                );
                game.entities.remove_where(|_, _| true);
            }
            "summoned" => {
                game.strike([17., 180., 8.], true, None);
                game.tick_lightning();
                assert_eq!(block_at(game.bolts[0].position), pos());
                assert_eq!(
                    game.world.block(BlockPos::new(15, 179, 8)).get(POWERED),
                    Some(f[4] == "true")
                );
            }
            "trials" | "sample" => trials(&mut game, &f),
            "trap" => {
                let slot = game.entities.at(0);
                if number(1) == 10 {
                    game.players[0].position[0] = 7.5;
                }
                game.tick_trap(slot);
                assert_eq!(game.entities.mob(slot).state[0] != 0, f[2] == "true");
                let count = |name: &str| {
                    game.entities
                        .mob_slots()
                        .filter(|&s| {
                            let mob = game.entities.mob(s);
                            mob.type_id.name() == name && (name == storm::HORSE || mob.vehicle != 0)
                        })
                        .count() as i32
                };
                assert_eq!(
                    [
                        count(storm::HORSE),
                        count("minecraft:skeleton"),
                        game.bolts.len() as i32
                    ],
                    [number(3), number(4), number(5)]
                );
                if number(1) == 10 {
                    for mount in game.entities.mob_slots() {
                        let horse = game.entities.mob(mount);
                        let Some(riding) = game.entities.links.riders(horse.id).next() else {
                            continue;
                        };
                        let rider = game.entities.mob(game.entities.by_id(riding).unwrap());
                        let enchanted =
                            |slot| !enchantments::list(&rider.equipment(slot), false).is_empty();
                        writeln!(
                            actual,
                            "rider {} {} {} {} {}",
                            mount == slot,
                            horse.spawn_protection,
                            rider.spawn_protection,
                            enchanted("mainhand"),
                            enchanted("head")
                        )
                        .unwrap();
                    }
                }
            }
            "rider" => writeln!(expected, "{line}").unwrap(),
            "gear" => {
                let mut rng = CarverRandom::new(f[1].parse().unwrap());
                let stack = ItemStack::new(ItemId::from_name(f[3]).unwrap(), 1, None);
                let gear = traps::enchant_gear(&mut rng, f[2].parse().unwrap(), &stack);
                let mut rolls = enchantments::list(&gear, false)
                    .iter()
                    .map(|e| {
                        let name = glowberry_data::enchantments::definition(e.id).unwrap().name;
                        format!("{name}={}", e.level)
                    })
                    .collect::<Vec<_>>();
                rolls.sort_unstable();
                assert_eq!(rolls, f[4..], "{line}");
            }
            _ if f[0].parse::<i32>().is_ok() => writeln!(expected, "{line}").unwrap(),
            _ => panic!("unknown trace line {line}"),
        }
    }
    assert_eq!(actual, expected, "{header}");
    game.shutdown();
}

#[test]
fn matches_vanilla_storm_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_STORM_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    assert!(trace.starts_with("plot surface ") && trace.contains("trap 19 "));
    for input in trace.split("plot ").skip(1) {
        replay(input);
    }
}

#[test]
fn trap_riders_survive_a_save_and_reload_once_each() {
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", 0);
    game.world.set_difficulty(Difficulty::Normal);
    game.spawn_trap(foot(P));
    game.tick_trap(game.entities.at(0));
    let records: Vec<_> = (0..game.entities.len())
        .filter_map(|i| game.entities.snapshot(game.entities.at(i)))
        .map(|saved| saved.into_nbt().unwrap())
        .collect();
    assert_eq!(records.len(), 4);
    game.entities.remove_where(|_, _| true);
    for record in records {
        assert_eq!(record.list("Passengers").unwrap().len(), 1);
        let StoredEntity::Tree(tree) =
            StoredEntity::read_counting(record, game.world.mob_registry(), &mut Default::default())
                .unwrap()
        else {
            panic!("unexpected passenger tree")
        };
        let id = game.next_entity_id;
        game.next_entity_id += 1;
        game.install_tree(*tree, id);
    }
    assert_eq!(game.entities.len(), 8);
    for slot in game.entities.mob_slots() {
        let mob = game.entities.mob(slot);
        if let Some(rider) = game.entities.links.riders(mob.id).next() {
            let skeleton = game.entities.mob(game.entities.by_id(rider).unwrap());
            assert_eq!(skeleton.vehicle, mob.id);
            for slot in ["head", "mainhand"] {
                assert!(!enchantments::list(&skeleton.equipment(slot), false).is_empty());
            }
        } else {
            assert!(mob.vehicle != 0);
        }
    }
    game.shutdown();
}

#[test]
fn expired_traps_do_not_suffocate_on_their_last_tick() {
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", -1);
    game.world
        .set_block(relative(P, Direction::Up), block::STONE);
    let horse = game
        .summon(
            storm::HORSE,
            foot(P),
            Compound::new()
                .with("SkeletonTrap", true)
                .with("SkeletonTrapTime", 18000),
        )
        .unwrap();
    let before = game.entities.mob(horse).health;
    game.tick_entities();
    let mob = game.entities.mob(horse);
    assert_eq!(mob.death_ticks, 20);
    assert_eq!(mob.health, before);
    game.shutdown();
}

#[test]
fn only_the_first_completion_announces_an_advancement() {
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", 0);
    let mut observer = join_probe(&mut game, [80., 180., 8.]);
    while observer.try_recv().is_ok() {}
    let mut announcements = || {
        let mut count = 0;
        while let Ok(body) = observer.try_recv() {
            let mut reader = Reader::new(&body);
            if reader.varint().unwrap() == play::SystemChat::ID {
                let text = glowberry_nbt::read_network(
                    reader.bytes(reader.remaining()).unwrap(),
                    glowberry_nbt::Limits::network(),
                )
                .unwrap();
                assert_eq!(
                    text.as_compound().unwrap().str("translate"),
                    Some("chat.type.advancement.task")
                );
                count += 1;
            }
        }
        count
    };
    let id = game.players[0].entity_id;
    let villager = game
        .summon("minecraft:villager", foot(P), Compound::new())
        .unwrap();
    let victims = [game.entities.identity(villager).0];
    game.channelled_lightning(id, &victims);
    game.channelled_lightning(id, &victims);
    assert_eq!(announcements(), 1);
    game.world.set_game_rule(
        find_rule("show_advancement_messages").unwrap(),
        RuleValue::Bool(false),
    );
    game.channelled_lightning(game.players[1].entity_id, &victims);
    assert!(game.players[1].progress.done(
        glowberry_data::advancements::find("minecraft:adventure/very_very_frightening").unwrap()
    ));
    assert_eq!(announcements(), 0);
    game.shutdown();
}

#[test]
fn only_a_real_strike_hurts_survival_players() {
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", 0);
    game.players[0].position = foot(P);
    game.players[0].spawn_protection = 0;
    game.players[0].projectile_fire = -1;
    for (mode, visual, health) in [
        (GameMode::Survival, true, 20.),
        (GameMode::Spectator, false, 20.),
        (GameMode::Survival, false, 15.),
    ] {
        game.players[0].game_mode = mode;
        game.strike(foot(P), visual, None);
        game.tick_lightning();
        assert_eq!(game.players[0].vitals.health, health);
        game.bolts.clear();
    }
    assert_eq!(game.players[0].projectile_fire, 160);
    let helmet = ItemStack::new(ItemId::from_name("iron_helmet").unwrap(), 1, None);
    let protection = glowberry_protocol::item::Enchantment {
        id: glowberry_data::SyncedRegistry::get("minecraft:enchantment")
            .unwrap()
            .id_of("minecraft:fire_protection")
            .unwrap() as i32,
        level: 1,
    };
    game.players[0].inventory.set_slot(
        crate::inventory::ARMOUR.start,
        enchantments::with_list(&helmet, false, &[protection]),
    );
    game.players[0].projectile_fire = 0;
    game.strike(foot(P), false, None);
    game.tick_lightning();
    assert_eq!(game.players[0].projectile_fire, 1);
    game.shutdown();
}

#[test]
fn a_roof_switches_the_target_from_the_rod_to_an_exposed_cow() {
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", -1);
    let rod = BlockPos::new(17, 180, 8);
    let cow = BlockPos::new(13, 180, 8);
    game.world.set_block(rod, block::WAXED_LIGHTNING_ROD);
    game.summon("minecraft:cow", foot(cow), Compound::new())
        .unwrap();
    game.world.tick();
    assert_eq!(game.lightning_target(P), relative(rod, Direction::Up));
    game.world
        .set_block(BlockPos::new(17, 182, 8), block::STONE);
    game.world.tick();
    assert_eq!(game.lightning_target(P), cow);
    game.world
        .set_block(BlockPos::new(13, 182, 8), block::STONE);
    game.world.tick();
    assert_eq!(game.lightning_target(P), P);
    game.shutdown();
}

#[test]
fn taiga_has_rain_on_the_flat_surface_and_snow_higher_up() {
    let (_dir, mut game) = plot(Dimension::Overworld, "taiga", -1);
    game.world
        .set_block(BlockPos::new(12, -61, 8), block::STONE);
    game.world
        .set_block(BlockPos::new(15, 179, 8), block::STONE);
    game.world.tick();
    game.world.set_weather(0, 6000, true, false);
    for _ in 0..20 {
        game.world.step_time_and_weather();
    }
    game.precipitate_column(CHUNK, 12, 8);
    game.precipitate_column(CHUNK, 15, 8);
    assert_eq!(game.world.block(BlockPos::new(12, -60, 8)), block::AIR);
    assert_eq!(game.world.block(P), block::SNOW);
    game.shutdown();
}

#[test]
fn a_strike_needs_another_entity_for_a_bystander() {
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", 0);
    game.players[0].position = [40., 180., 8.];
    game.strike(foot(P), false, None);
    assert!(game.lightning_bystanders(&game.bolts[0]).is_empty());
    let cow = game
        .summon("minecraft:cow", [8., 180., 8.], Compound::new())
        .unwrap();
    assert_eq!(
        game.lightning_bystanders(&game.bolts[0]).as_slice(),
        &[game.entities.identity(cow).0]
    );
}

#[test]
fn command_data_cannot_make_a_harmless_bolt() {
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", 0);
    let player = &mut game.players[0];
    player.position = foot(P);
    player.spawn_protection = 0;
    player.game_mode = GameMode::Survival;
    let tag = Compound::new().with("visual", true);
    let slot = game.summon_command(NAME, foot(P), Some(tag)).unwrap();
    let mut data = game.entities.snapshot_data(slot).unwrap();
    assert!(!data.contains("visual"));
    data.insert("visual", true);
    assert!(game.edit_entity(slot, data));
    assert!(
        !game
            .entities
            .snapshot_data(slot)
            .unwrap()
            .contains("visual")
    );
    game.tick_lightning();
    assert_eq!(game.players[0].vitals.health, 15.);
}

#[test]
fn a_cosmetic_strike_stays_cosmetic_after_an_edit_and_transfer() {
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", 0);
    let id = game.strike(foot(P), true, None);
    let slot = game.entities.by_id(id).unwrap();
    let edited = Prop::read(NAME, &Compound::new().with("Glowing", true), 0, foot(P)).unwrap();
    game.entities.prop_mut(slot).become_edited(edited);
    game.transfer_tree(
        id,
        Dimension::Overworld,
        Dimension::Nether,
        [8., 60., 8.],
        None,
    );
    game.enter(Dimension::Nether);
    assert!(game.bolts.iter().any(|bolt| bolt.id == id && bolt.visual));
}

#[test]
fn springs_lift_silently_but_blasts_send_bolt_motion_and_wind_leaves_knots_still() {
    use crate::entity::prop::flag;
    use crate::game::explosion::{Explosion, Interaction};
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", 0);
    let id = game.strike(foot(P), false, None);
    let bolt = game.entities.by_id(id).unwrap();
    let knot = game
        .summon("minecraft:leash_knot", foot(P), Compound::new())
        .unwrap();
    game.entities.lift(bolt, |up, _| *up += 0.2);
    assert_eq!(game.entities.prop(bolt).velocity()[1], 0.2);
    assert!(!game.entities.prop(bolt).is(flag::PUSHED));
    game.explode(Explosion {
        centre: [14.5, 180., 8.5],
        power: 1.2,
        fire: false,
        interaction: Interaction::Wind,
        source: None,
    });
    assert_eq!(game.entities.prop(knot).velocity(), [0.; 3]);
    assert!(!game.entities.removed(knot));
    assert!(game.entities.prop(bolt).is(flag::PUSHED));
}
