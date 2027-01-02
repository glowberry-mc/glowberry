mod vehicles;

use std::{fs, path::PathBuf};

use glowberry_data::{ItemId, SoundEventId, block, packets::play::clientbound as ids};
use glowberry_nbt::Compound;
use glowberry_protocol::{Reader, item::StackCodec, packets::block::BlockPos};
use uuid::Uuid;

use super::*;
use crate::{
    entity::{Slot, arrow::Kind, saved::StoredEntity},
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    world::chunk::ChunkPos,
};

const START: [f64; 3] = [8.5, 100.0, 4.5];

fn fixture() -> (TestWorld, Game) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-projectiles-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    join_probe(&mut game, START);
    game.players[0].last_tick_position = START;
    game.players[0].awaiting_teleport = None;
    game.players[0].game_mode = GameMode::Survival;
    game.rng = crate::rng::Rng::seeded(68);
    (dir, game)
}

fn item(name: &str) -> ItemStack {
    ItemStack::new(
        ItemId::from_name(&format!("minecraft:{name}")).unwrap(),
        1,
        None,
    )
}

pub(in crate::game) fn enchanted(item: &str, id: &str, level: i32) -> ItemStack {
    ItemStack::from_nbt(
        &Compound::new()
            .with("id", format!("minecraft:{item}"))
            .with(
                "components",
                Compound::new().with(
                    "minecraft:enchantments",
                    Compound::new().with(format!("minecraft:{id}"), level),
                ),
            ),
    )
    .unwrap()
}

pub(in crate::game) fn use_item(game: &mut Game, hand: Hand, pitch: f32) {
    game.use_equipped_item(
        0,
        UseItem {
            hand,
            sequence: 1,
            yaw: 0.,
            pitch,
        },
    );
}

pub(in crate::game) fn release(game: &mut Game, ticks: u64) {
    game.ticks += ticks;
    game.release_bow(0);
}

fn launch(game: &mut Game, weapon: ItemStack, ammo: ItemStack) -> Slot {
    let crossbow = weapon.item().name() == CROSSBOW;
    let slot = game.entities.len();
    game.players[0].inventory.set_slot(36, weapon);
    game.players[0].inventory.set_slot(OFF_HAND, ammo);
    use_item(game, Hand::Main, 0.);
    release(game, if crossbow { 25 } else { 10 });
    if crossbow {
        use_item(game, Hand::Main, 0.);
    }
    game.entities.at(slot)
}

fn wear(stack: &ItemStack) -> i32 {
    stack
        .integer_component("minecraft:damage", Some(0))
        .unwrap()
}

fn trace(name: &str) -> Option<String> {
    let root = PathBuf::from(std::env::var_os("GLOWBERRY_PROJECTILE_TRACE")?);
    Some(fs::read_to_string(root.join(name)).unwrap())
}

fn close(got: f64, expected: &str) {
    assert!(
        (got - expected.parse::<f64>().unwrap()).abs() < 1e-5,
        "{got} vs {expected}"
    );
}

#[test]
fn observer_sees_the_archer_stand_up_after_cancelling_a_draw() {
    use glowberry_protocol::packets::block::PlayerInput;

    let (_dir, mut game) = fixture();
    game.acknowledge_spawn(0);
    let mut observer = join_probe(&mut game, [9.5, 100., 4.5]);
    game.players[1].chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    game.sync_peers();
    game.players[0].inventory.set_slot(36, item("bow"));
    game.players[0].inventory.set_slot(OFF_HAND, item("arrow"));
    game.handle_packet(0, play::Serverbound::PlayerInput(PlayerInput(32)));
    use_item(&mut game, Hand::Main, 0.);
    assert!(game.players[0].draw.is_some());
    game.cancel_bow(0);
    let mut check_pose = |player: &Player, pose| {
        let mut values = player.hands_metadata();
        let (_, value) = values
            .iter_mut()
            .find(|(key, _)| *key == play::ENTITY_POSE)
            .unwrap();
        *value = EntityData::Pose(pose);
        let expected = encode(&play::SetEntityData {
            entity_id: player.entity_id,
            values: &values,
        });
        let last = std::iter::from_fn(|| observer.try_recv().ok())
            .filter(|body| Reader::new(body).varint().unwrap() == ids::SET_ENTITY_DATA)
            .last();
        assert_eq!(last, Some(expected));
    };
    check_pose(&game.players[0], play::EntityPose::Crouching);
    game.handle_packet(0, play::Serverbound::PlayerInput(PlayerInput(0)));
    check_pose(&game.players[0], play::EntityPose::Standing);
    game.shutdown();
}

#[test]
fn cancelled_draw_and_saved_multishot_preserve_the_ammunition() {
    let (_dir, mut game) = fixture();
    let bow = enchanted("crossbow", "multishot", 1);
    game.players[0].inventory.set_slot(36, bow);
    game.players[0]
        .inventory
        .set_slot(OFF_HAND, item("spectral_arrow"));
    game.players[0].inventory.set_slot(37, item("arrow"));
    use_item(&mut game, Hand::Main, 0.);
    game.ticks += 25;
    game.cancel_bow(0);
    assert_eq!(game.players[0].inventory.off_hand().count(), 1);
    use_item(&mut game, Hand::Main, 0.);
    release(&mut game, 25);
    let inv = &mut game.players[0].inventory;
    assert!(inv.off_hand().is_empty());
    assert_eq!(inv.slot(37).count(), 1);
    let saved = inv
        .main_hand()
        .to_nbt(|_| panic!("lost loaded stack"))
        .unwrap();
    let loaded = ItemStack::from_nbt(&saved).unwrap();
    assert_eq!(charged(&loaded).len(), 3);
    inv.set_slot(36, ItemStack::EMPTY);
    inv.set_slot(OFF_HAND, loaded);
    use_item(&mut game, Hand::Off, 0.);
    assert_eq!(game.entities.len(), 3);
    assert_eq!(wear(game.players[0].inventory.off_hand()), 3);
    for i in 0..3 {
        let slot = game.entities.at(i);
        let arrow = game.entities.arrow_mut(slot);
        assert_eq!(arrow.kind.name(), "minecraft:spectral_arrow");
        assert_eq!(
            arrow.pickup,
            if i == 0 {
                Pickup::Allowed
            } else {
                Pickup::Creative
            }
        );
        arrow.in_ground = true;
    }
    game.pick_up_arrows(0);
    assert_eq!(
        game.players[0].inventory.slot(36).item().name(),
        "minecraft:spectral_arrow"
    );
    assert!(!game.entities.removed(game.entities.at(1)));
    game.shutdown();
}

#[test]
fn offhand_bow_prefers_main_hand_and_infinity_only_spares_plain_arrows() {
    let (_dir, mut game) = fixture();
    game.players[0]
        .inventory
        .set_slot(OFF_HAND, enchanted("bow", "infinity", 1));
    game.players[0].inventory.set_slot(37, item("arrow"));
    for (i, name) in ["tipped_arrow", "spectral_arrow", "arrow"]
        .into_iter()
        .enumerate()
    {
        game.players[0].inventory.set_slot(36, item(name));
        use_item(&mut game, Hand::Off, 0.);
        release(&mut game, 20);
        let arrow = game.entities.arrow(game.entities.at(i));
        assert_eq!(arrow.stack.item(), item(name).item());
        assert_eq!(arrow.pickup == Pickup::Creative, i == 2);
        assert_eq!(game.players[0].inventory.main_hand().is_empty(), i != 2);
    }
    game.players[0].game_mode = GameMode::Creative;
    let slot = launch(&mut game, item("bow"), item("spectral_arrow"));
    assert_eq!(game.entities.arrow(slot).pickup, Pickup::Creative);
    assert_eq!(game.players[0].inventory.off_hand().count(), 1);
    game.shutdown();
}

#[test]
fn only_the_owner_can_recover_the_saved_trident() {
    let (_dir, mut game) = fixture();
    let stack = enchanted("trident", "impaling", 3);
    game.players[0].inventory.set_slot(36, stack.clone());
    use_item(&mut game, Hand::Main, 0.);
    release(&mut game, 9);
    assert_eq!(game.entities.len(), 0);
    let slot = launch(&mut game, stack, ItemStack::EMPTY);
    assert!(game.players[0].inventory.main_hand().is_empty());
    let arrow = game.entities.arrow_mut(slot);
    arrow.in_ground = true;
    let pos = arrow.pos;
    let nbt = StoredEntity::Arrow(arrow.clone()).into_nbt().unwrap();
    assert_eq!(nbt.str("id"), Some(TRIDENT));
    assert!(!nbt.contains("weapon"));
    game.entities.remove_where(|_, _| true);
    let slot = game.summon(TRIDENT, pos, nbt).unwrap();
    join_probe(&mut game, START);
    game.pick_up_arrows(1);
    assert!(!game.entities.removed(slot));
    game.pick_up_arrows(0);
    assert!(game.entities.removed(slot));
    let recovered = game.players[0].inventory.main_hand();
    assert_eq!(wear(recovered), 1);
    assert_eq!(
        crate::loot::enchantment_level(recovered, "minecraft:impaling"),
        3
    );
    game.shutdown();
}

#[test]
fn riptide_needs_water_at_release_and_a_usable_trident() {
    let (_dir, mut game) = fixture();
    let feet = block_at(START);
    let trident = enchanted("trident", "riptide", 1);
    game.players[0].inventory.set_slot(36, trident.clone());
    game.world.set_block(feet, block::WATER);
    use_item(&mut game, Hand::Main, 0.);
    assert!(game.players[0].draw.is_some());
    game.world.set_block(feet, block::AIR);
    release(&mut game, 10);
    assert!(game.players[0].combat.spin.is_none());
    assert_eq!(wear(game.players[0].inventory.main_hand()), 0);
    assert_eq!(game.entities.len(), 0);

    let last_use = i32::from(trident.item().max_damage().unwrap()) - 1;
    let worn = trident.with_component(
        ComponentType::from_name("minecraft:damage").unwrap(),
        Some(Component::Integer(last_use)),
    );
    game.world.set_block(feet, block::WATER);
    game.players[0].inventory.set_slot(36, worn);
    use_item(&mut game, Hand::Main, 0.);
    assert!(game.players[0].draw.is_none());
    game.shutdown();
}

#[test]
fn charge_release_and_spread_match_vanilla() {
    let Some(rows) = trace("vanilla.tsv") else {
        return;
    };
    let (_dir, mut game) = fixture();
    let mut sums = [[0.; 2]; 3];
    let mut samples = 0;
    for row in rows.lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        match f[0] {
            "charge" | "release" => {
                let level = f[1].parse().unwrap();
                let stack = if level == 0 {
                    item("crossbow")
                } else {
                    enchanted("crossbow", "quick_charge", level)
                };
                game.players[0].inventory.set_slot(36, stack);
                game.players[0]
                    .inventory
                    .set_slot(OFF_HAND, item("arrow").with_count(2));
                use_item(&mut game, Hand::Main, 0.);
                let ticks = f[2].parse().unwrap();
                if f[0] == "charge" {
                    for _ in 1..ticks {
                        game.ticks += 1;
                        game.tick_player_use(0);
                        assert!(charged(game.players[0].inventory.main_hand()).is_empty());
                    }
                    game.ticks += 1;
                    game.tick_player_use(0);
                    assert_eq!(
                        game.players[0].inventory.off_hand().count(),
                        f[3].parse::<i32>().unwrap()
                    );
                    assert_eq!(
                        wear(game.players[0].inventory.main_hand()),
                        f[4].parse::<i32>().unwrap()
                    );
                    // Each row starts with a fresh hand, even after a full charge.
                    game.release_bow(0);
                } else {
                    release(&mut game, ticks);
                    assert_eq!(
                        !charged(game.players[0].inventory.main_hand()).is_empty(),
                        f[3] == "true",
                        "{row}"
                    );
                }
            }
            "wear" => {
                let count: usize = f[2].parse().unwrap();
                sums = [[0.; 2]; 3];
                let weapon = if count == 3 {
                    enchanted("crossbow", "multishot", 1)
                } else {
                    item("crossbow")
                };
                for _ in 0..256 {
                    game.entities.remove_where(|_, _| true);
                    launch(&mut game, weapon.clone(), item(f[1]).with_count(4));
                    assert_eq!(game.entities.len(), count);
                    for (i, sum) in sums.iter_mut().take(count).enumerate() {
                        let slot = game.entities.at(i);
                        let v = if slot.pool() == crate::entity::ARROWS {
                            game.entities.arrow(slot).velocity
                        } else {
                            game.entities.fireball(slot).velocity
                        };
                        sum[0] += v[0].atan2(v[2]).to_degrees();
                        sum[1] += projectile::length_squared(v).sqrt();
                    }
                }
                assert_eq!(
                    wear(game.players[0].inventory.main_hand()),
                    f[3].parse::<i32>().unwrap()
                );
                assert_eq!(
                    game.players[0].inventory.off_hand().count(),
                    f[4].parse::<i32>().unwrap()
                );
            }
            "spread" => {
                let [angle, speed] = sums[f[3].parse::<usize>().unwrap()];
                assert!(
                    (angle / 256. - f[4].parse::<f64>().unwrap()).abs() < 0.2,
                    "{row}"
                );
                assert!(
                    (speed / 256. - f[5].parse::<f64>().unwrap()).abs() < 0.01,
                    "{row}"
                );
                samples += 1;
            }
            _ => panic!("{row}"),
        }
    }
    assert_eq!(samples, 12);
    game.shutdown();
}

#[test]
fn flights_and_returns_match_vanilla() {
    let Some(rows) = trace("flight.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    game.world
        .set_block(BlockPos::new(8, 101, 13), block::STONE);
    let mut mobs = Vec::new();
    let mut picked_up = 0;
    let mut launches = 0;
    for row in rows
        .lines()
        .filter(|line| line.starts_with("flight ") || line.starts_with("launch "))
    {
        let f: Vec<_> = row.split_whitespace().collect();
        if f[0] == "launch" {
            game.entities.remove_where(|_, _| true);
            mobs.clear();
            let (weapon, ammo) = match f[1] {
                "piercing" => (enchanted("crossbow", "piercing", 2), item("arrow")),
                "rocket" => (item("crossbow"), item("firework_rocket")),
                "spectral" => (item("crossbow"), item("spectral_arrow")),
                "trident" | "submerged" => (item("trident"), ItemStack::EMPTY),
                "loyalty1" => (enchanted("trident", "loyalty", 1), ItemStack::EMPTY),
                "loyalty3" => (enchanted("trident", "loyalty", 3), ItemStack::EMPTY),
                _ => panic!("{row}"),
            };
            for z in 4..13 {
                game.world.set_block(
                    BlockPos::new(8, 101, z),
                    if f[1] == "submerged" {
                        block::WATER
                    } else {
                        block::AIR
                    },
                );
            }
            game.players[0].known_movement = [0.5, 0., 0.];
            let slot = launch(&mut game, weapon, ammo);
            let velocity = [0., 0., 2.5];
            // The sideways launch distinguishes inherited motion despite random spread.
            let dx = if f[1] == "rocket" {
                game.entities.fireball(slot).velocity[0]
            } else {
                game.entities.arrow(slot).velocity[0]
            };
            assert!((dx - f[3].parse::<f64>().unwrap()).abs() < 0.15, "{row}");
            if f[1] == "rocket" {
                let rocket = game.entities.fireball_mut(slot);
                rocket.velocity = velocity;
                // Remove random spread from the starting angles too.
                let launch = crate::game::commands::probe_tag(f[4]);
                for (angle, saved) in rocket
                    .rotation
                    .iter_mut()
                    .zip(launch.list("Rotation").unwrap())
                {
                    *angle = saved.as_float().unwrap();
                }
            } else {
                game.entities.arrow_mut(slot).velocity = velocity;
            }
            if f[1] == "piercing" {
                for z in [6., 7., 9., 11.] {
                    mobs.push(
                        game.summon("minecraft:cow", [8.5, 100.5, z], Compound::new())
                            .unwrap(),
                    );
                }
            }
            launches += 1;
            continue;
        }
        let slot = game.entities.at(0);
        let (pos, v, ground) = if f[1] == "rocket" {
            game.tick_fireball(slot);
            let rocket = game.entities.fireball(slot);
            if f[2] == "5" {
                let reference = rows
                    .lines()
                    .find_map(|line| line.strip_prefix("saved rocket "))
                    .unwrap();
                let expected = crate::game::commands::probe_tag(reference);
                let actual = StoredEntity::Fireball(rocket.clone()).into_nbt().unwrap();
                for (a, b) in actual
                    .list("Rotation")
                    .unwrap()
                    .iter()
                    .zip(expected.list("Rotation").unwrap())
                {
                    assert!((a.as_float().unwrap() - b.as_float().unwrap()).abs() < 1e-5);
                }
            }
            (rocket.pos, rocket.velocity, false)
        } else {
            game.tick_arrow(slot);
            let arrow = game.entities.arrow(slot);
            (arrow.pos, arrow.velocity, arrow.in_ground)
        };
        for (got, expected) in [pos[1], pos[2], v[1], v[2]].into_iter().zip(&f[3..7]) {
            close(got, expected);
        }
        assert_eq!(ground, f[7] == "true", "{row}");
        assert_eq!(game.entities.removed(slot), f[8] == "true", "{row}");
        assert_eq!(
            mobs.iter()
                .filter(|&&s| game.entities.mob(s).health < 10.)
                .count(),
            f[9].parse::<usize>().unwrap(),
            "{row}"
        );
        if f[1].starts_with("loyalty") {
            game.pick_up_arrows(0);
            if game.entities.removed(slot) {
                assert_eq!(wear(game.players[0].inventory.main_hand()), 1);
                picked_up += 1;
            }
        }
    }
    assert_eq!((launches, picked_up), (7, 2));
    game.shutdown();
}

#[test]
fn riptide_launch_and_spin_window_match_vanilla() {
    let Some(rows) = trace("flight.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    let mut ticks = 0;
    for row in rows.lines().filter(|line| line.starts_with("spin ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        if f[2] == "0" {
            game.world.set_block(
                BlockPos::new(8, 100, 4),
                if f[1] == "dry" {
                    block::AIR
                } else {
                    block::WATER
                },
            );
            let player = &mut game.players[0];
            player.position = START;
            player.on_ground = true;
            player.known_movement = [0.; 3];
            player.inventory.set_slot(
                36,
                enchanted("trident", "riptide", if f[1] == "riptide3" { 3 } else { 1 }),
            );
            use_item(&mut game, Hand::Main, -30.);
            release(&mut game, 10);
            close(game.players[0].position[1], f[3]);
            close(game.players[0].known_movement[1], f[4]);
            close(game.players[0].known_movement[2], f[5]);
        } else {
            game.tick_combat(0);
        }
        assert_eq!(
            game.players[0].combat.spin.is_some(),
            f[6] == "true",
            "{row}"
        );
        assert_eq!(
            wear(game.players[0].inventory.main_hand()),
            f[7].parse::<i32>().unwrap()
        );
        let player = &game.players[0];
        assert_eq!(
            player.pose() == play::EntityPose::SpinAttack,
            f[8] == "SPIN_ATTACK",
            "{row}"
        );
        let bounds = player.hitbox();
        close(bounds.max[1] - bounds.min[1], f[9]);
        ticks += 1;
    }
    assert_eq!(ticks, 66);
    game.shutdown();
}

#[test]
fn spin_contacts_during_teleport_and_with_pvp_off_match_vanilla() {
    use glowberry_anvil::gamerules::{RuleValue, find_rule};

    let Some(rows) = trace("mobs.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    game.world
        .set_game_rule(find_rule("pvp").unwrap(), RuleValue::Bool(false));
    game.world.set_block(BlockPos::new(8, 100, 4), block::WATER);
    join_probe(&mut game, START);
    game.players[1].game_mode = GameMode::Survival;
    game.players[1].spawn_protection = 0;
    let mut cases = 0;
    for row in rows.lines().filter(|line| line.starts_with("spinEnd ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let player = &mut game.players[0];
        player.on_ground = false;
        player.awaiting_teleport = None;
        player.known_movement = [0.; 3];
        player
            .inventory
            .set_slot(36, enchanted("trident", "riptide", 2));
        player.update_attack_item(game.ticks);
        use_item(&mut game, Hand::Main, 0.);
        release(&mut game, 10);
        assert!(game.players[0].combat.spin.is_some());
        let near = [8.5, 100., 4.8];
        if f[1] == "protected" {
            game.players[1].position = near;
        } else {
            game.players[1].position = [8.5, 100., 12.5];
            game.teleport_player(0, START, [0.; 2], [false; 5]);
        }
        let cow = (f[1] == "pendingHit")
            .then(|| game.summon("minecraft:cow", near, Compound::new()).unwrap());
        game.tick_combat(0);
        assert_eq!(
            game.players[0].combat.spin.is_some(),
            f[2] == "true",
            "{row}"
        );
        if f[1] == "protected" {
            // The client applies its own water drag. Check the direction of the bounce.
            let z: f64 = f[3].rsplit(',').next().unwrap().parse().unwrap();
            assert_eq!(game.players[0].known_movement[2].signum(), z.signum());
        }
        let hp = cow.map_or(game.players[1].vitals.health, |slot| {
            game.entities.mob(slot).health
        });
        close(f64::from(hp), f[4]);
        for _ in 0..20 {
            game.tick_combat(0);
        }
        cases += 1;
    }
    assert_eq!(cases, 3);
    game.shutdown();
}

#[test]
fn loaded_stack_bytes_and_charging_sounds_match_vanilla() {
    let Some(rows) = trace("mobs.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    let (out, mut packets) = crate::net::play_channel();
    game.players[0].out = out;
    let mut sounds = Vec::new();
    for level in 0..=3 {
        let stack = if level == 0 {
            enchanted("crossbow", "multishot", 1)
        } else {
            enchanted("crossbow", "quick_charge", level)
        };
        game.players[0].inventory.set_slot(36, stack);
        game.players[0].inventory.set_slot(OFF_HAND, item("arrow"));
        use_item(&mut game, Hand::Main, 0.);
        for t in 1..=26 {
            game.ticks += 1;
            game.tick_player_use(0);
            while let Ok(body) = packets.try_recv() {
                let mut reader = Reader::new(&body);
                if reader.varint().unwrap() == ids::SOUND {
                    let id = SoundEventId((reader.varint().unwrap() - 1) as u16);
                    sounds.push(format!(
                        "sound {level} {t} {}",
                        id.name().trim_start_matches("minecraft:")
                    ));
                }
            }
        }
        if level == 0 {
            let mut bytes = Vec::new();
            game.players[0]
                .inventory
                .main_hand()
                .encode_optional(&mut bytes, StackCodec::Trusted);
            let hex = rows
                .lines()
                .find_map(|line| line.strip_prefix("wire "))
                .unwrap();
            let expected: Vec<_> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            assert_eq!(bytes, expected);
        }
        game.release_bow(0);
    }
    assert_eq!(
        sounds,
        rows.lines()
            .filter(|line| line.starts_with("sound "))
            .collect::<Vec<_>>()
    );
    game.shutdown();
}

#[test]
fn damage_effects_and_channeling_match_vanilla() {
    let Some(rows) = trace("mobs.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    let mut hits = 0;
    for row in rows.lines().filter(|line| line.starts_with("hit ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let test = f[1];
        hits += 1;
        game.entities.remove_where(|_, _| true);
        game.bolts.clear();
        let spin = test.starts_with("spin");
        let storm = matches!(test, "thunder" | "roof");
        let rain = storm || matches!(test, "rain" | "spinRain");
        game.world.set_weather(0, 6000, rain, storm);
        for _ in 0..100 {
            game.world.step_time_and_weather();
        }
        if test == "roof" {
            for x in 6..=10 {
                for z in 4..=8 {
                    game.world.set_block(BlockPos::new(x, 106, z), block::STONE);
                }
            }
            game.world.tick();
        }
        game.world.set_block(
            BlockPos::new(8, 100, 4),
            if spin && test != "spinRain" {
                block::WATER
            } else {
                block::AIR
            },
        );
        let pos = if spin {
            [8.5, 100., 4.8]
        } else if test == "thunder" {
            [8.8, 101.4, 6.7]
        } else {
            [8.5, 101., 6.5]
        };
        let target = game.summon("minecraft:cow", pos, Compound::new()).unwrap();
        game.entities
            .mob_mut(target)
            .set_attribute("minecraft:max_health", 100.);
        game.entities.mob_mut(target).health = 100.;
        if spin {
            let player = &mut game.players[0];
            player.on_ground = false;
            player
                .inventory
                .set_slot(36, enchanted("trident", "riptide", 2));
            player.attack_item = ItemStack::EMPTY.item();
            use_item(&mut game, Hand::Main, 0.);
            game.ticks += 1;
            game.players[0].update_attack_item(game.ticks);
            release(&mut game, if test == "spinFull" { 29 } else { 9 });
            game.tick_combat(0);
            assert!(game.players[0].combat.spin.is_none());
            assert_eq!(
                wear(game.players[0].inventory.main_hand()),
                f[5].parse::<i32>().unwrap()
            );
        } else {
            let (weapon, ammo) = match test {
                "spectral" => (item("bow"), item("spectral_arrow")),
                "plain" => (item("trident"), ItemStack::EMPTY),
                "impaling" | "aquatic" => (enchanted("trident", "impaling", 3), ItemStack::EMPTY),
                _ => (enchanted("trident", "channeling", 1), ItemStack::EMPTY),
            };
            let slot = launch(&mut game, weapon, ammo);
            game.entities.arrow_mut(slot).velocity = [0., 0., 2.5];
            if test == "aquatic" {
                // Exercise the aquatic tag even when squid cannot spawn in this world.
                let context = EnchantContext {
                    target: Some("minecraft:squid"),
                    direct: Some(TRIDENT),
                    damage: Some(TRIDENT),
                    ..Default::default()
                };
                close(
                    f64::from(game.entities.arrow(slot).damage(context, &mut game.rng)),
                    f[2],
                );
                continue;
            }
            game.tick_arrow(slot);
            let arrow = game.entities.arrow(slot);
            if matches!(arrow.kind, Kind::Trident { .. }) {
                for (got, expected) in arrow.velocity.into_iter().zip(f[6].split(',')) {
                    close(got, expected);
                }
            }
        }
        let mob = game.entities.mob(target);
        close(f64::from(100. - mob.health), f[2]);
        let glow = mob
            .effects
            .iter()
            .find(|e| e.id.name() == "minecraft:glowing")
            .map_or(0, |e| e.duration);
        assert_eq!(glow, f[3].parse::<i32>().unwrap(), "{row}");
        assert_eq!(game.bolts.len(), f[4].parse::<usize>().unwrap(), "{row}");
        if let Some(bolt) = game.bolts.first() {
            let expected = rows
                .lines()
                .find_map(|line| line.strip_prefix("bolt thunder "))
                .unwrap();
            for (got, want) in bolt.position.into_iter().zip(expected.split(',')) {
                close(got, want);
            }
        }
    }
    assert_eq!(hits, 10);
    game.shutdown();
}

#[test]
fn channeling_a_villager_credits_the_thrower() {
    let (_dir, mut game) = fixture();
    game.world.set_weather(0, 6000, true, true);
    for _ in 0..100 {
        game.world.step_time_and_weather();
    }
    game.summon("minecraft:villager", [8.5, 100., 6.5], Compound::new())
        .unwrap();
    let slot = launch(
        &mut game,
        enchanted("trident", "channeling", 1),
        ItemStack::EMPTY,
    );
    game.entities.arrow_mut(slot).velocity = [0., 0., 2.5];
    game.tick_arrow(slot);
    game.tick_lightning();
    let advancement =
        glowberry_data::advancements::find("minecraft:adventure/very_very_frightening").unwrap();
    assert!(game.players[0].progress.done(advancement));
    game.shutdown();
}

#[test]
fn channeling_rod_strikes_match_vanilla() {
    let Some(rows) = trace("mobs.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    game.world.set_weather(0, 6000, true, true);
    for _ in 0..100 {
        game.world.step_time_and_weather();
    }
    let mut cases = 0;
    for row in rows.lines().filter(|line| line.starts_with("rod ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let (rod, pos, velocity, ticks) = match f[1] {
            "rodSide" => (
                BlockPos::new(8, 101, 13),
                [8.5, 101.3, 6.5],
                [0., 0., 2.5],
                3,
            ),
            "rodTop" => (BlockPos::new(8, 95, 9), [8.5, 99.5, 9.5], [0., -2.5, 0.], 2),
            _ => panic!("{row}"),
        };
        game.world.set_block(rod, block::LIGHTNING_ROD);
        let slot = launch(
            &mut game,
            enchanted("trident", "channeling", 1),
            ItemStack::EMPTY,
        );
        let arrow = game.entities.arrow_mut(slot);
        arrow.pos = pos;
        arrow.velocity = velocity;
        for _ in 0..ticks {
            game.tick_arrow(slot);
        }
        assert_eq!(game.bolts.len(), 1, "{row}");
        for (got, want) in game.bolts[0].position.into_iter().zip(f[2].split(',')) {
            close(got, want);
        }
        game.tick_lightning();
        assert_eq!(
            game.world.block(rod).get(glowberry_data::property::POWERED),
            Some(f[3] == "true")
        );
        game.bolts.clear();
        game.world.set_block(rod, block::AIR);
        cases += 1;
    }
    assert_eq!(cases, 2);
    game.shutdown();
}

fn rocket_item(stars: usize) -> Compound {
    let star = glowberry_nbt::Tag::compound(
        Compound::new()
            .with("shape", "star")
            .with("colors", vec![glowberry_nbt::Tag::Int(0xff0000)]),
    );
    Compound::new()
        .with("id", "minecraft:firework_rocket")
        .with("count", 1_i32)
        .with(
            "components",
            Compound::new().with(
                "minecraft:fireworks",
                Compound::new()
                    .with("flight_duration", 1_i8)
                    .with("explosions", vec![star; stars]),
            ),
        )
}

#[test]
fn firework_damage_at_distance_matches_vanilla() {
    let Some(rows) = trace("mobs.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    let mut cases = 0;
    for row in rows.lines().filter(|line| line.starts_with("burst ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let stars = f[1].parse::<usize>().unwrap();
        let distance = f[2].parse::<f64>().unwrap();
        game.entities.remove_where(|_, _| true);
        let data = Compound::new()
            .with("ShotAtAngle", true)
            .with("LifeTime", 0_i32)
            .with("FireworksItem", rocket_item(stars));
        let rocket = game
            .summon("minecraft:firework_rocket", [8.5, 101., 9.5], data)
            .unwrap();
        let target = game
            .summon(
                "minecraft:cow",
                [8.5 + distance, 101., 9.5],
                Compound::new(),
            )
            .unwrap();
        let cow = game.entities.mob_mut(target);
        cow.set_attribute("minecraft:max_health", 100.);
        cow.health = 100.;
        game.tick_fireball(rocket);
        assert!(game.entities.removed(rocket));
        close(f64::from(100. - game.entities.mob(target).health), f[3]);
        cases += 1;
    }
    assert_eq!(cases, 16);
    game.shutdown();
}

#[test]
fn star_rocket_contact_matches_vanilla() {
    let Some(rows) = trace("flight.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    game.world
        .set_block(BlockPos::new(8, 101, 13), block::STONE);
    let mut bursts = 0;
    for row in rows.lines().filter(|line| line.starts_with("contact ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        if f[2] == "1" {
            game.entities.remove_where(|_, _| true);
            let ammo = ItemStack::from_nbt(&rocket_item(1)).unwrap();
            let slot = launch(&mut game, item("crossbow"), ammo);
            let rocket = game.entities.fireball_mut(slot);
            rocket.velocity = [0., 0., 2.5];
            rocket.pos[1] = 101.;
            let saved = StoredEntity::Fireball(rocket.clone()).into_nbt().unwrap();
            assert_eq!(saved.compound("FireworksItem"), Some(&rocket_item(1)));
            if f[1] == "cow" {
                game.summon("minecraft:cow", [8.5, 100.5, 10.5], Compound::new())
                    .unwrap();
            }
        }
        let slot = game.entities.at(0);
        game.tick_fireball(slot);
        close(game.entities.fireball(slot).pos[2], f[3]);
        assert_eq!(game.entities.removed(slot), f[4] == "true", "{row}");
        bursts += usize::from(game.entities.removed(slot));
    }
    assert_eq!(bursts, 2);
    game.shutdown();
}

#[test]
fn hand_rockets_save_their_stars_and_only_boost_the_attached_player() {
    use crate::entity::projectile::{RocketFlight, Thrown};
    use glowberry_protocol::packets::block::{BlockHit, UseItemOn};
    let (_dir, mut game) = fixture();
    let player = &mut game.players[0];
    player.spawn_protection = 0;
    player.inventory.set_slot(6, item("elytra"));
    let rockets = ItemStack::from_nbt(&rocket_item(1)).unwrap().with_count(2);
    player.inventory.set_slot(OFF_HAND, rockets);
    use_item(&mut game, Hand::Off, 0.);
    assert_eq!(game.players[0].inventory.off_hand().count(), 2);
    let floor = BlockPos::new(8, 99, 4);
    game.world.set_block(floor, block::STONE);
    game.use_item_on(
        0,
        UseItemOn {
            hand: Hand::Off,
            sequence: 2,
            hit: BlockHit {
                pos: floor,
                face: glowberry_data::property::Direction::Up,
                cursor: [0.5, 1., 0.5],
                inside: false,
                world_border: false,
            },
        },
    );
    let slot = game.entities.at(0);
    game.tick_fireball(slot);
    let rocket = game.entities.fireball(slot);
    close(rocket.pos[1], "100.24");
    let data = StoredEntity::Fireball(rocket.clone()).into_nbt().unwrap();
    assert_eq!(data.compound("FireworksItem"), Some(&rocket_item(1)));
    let StoredEntity::Fireball(restored) =
        StoredEntity::read_counting(data, game.world.mob_registry(), &mut Default::default())
            .unwrap()
    else {
        panic!("missing hand rocket")
    };
    assert_eq!(restored.owner, game.players[0].uuid.as_u128());
    assert_eq!(restored.thrown(), rocket.thrown());
    assert_eq!(restored.stars(), 1);

    game.players[0].on_ground = false;
    game.start_gliding(0);
    use_item(&mut game, Hand::Off, 0.);
    assert!(game.players[0].inventory.off_hand().is_empty());
    let attached = game.entities.at(1);
    assert!(matches!(
        game.entities.fireball(attached).thrown(),
        Some(Thrown::Rocket {
            flight: RocketFlight::Attached,
            lifetime: 20..=31,
            ..
        })
    ));
    game.players[0].position[2] += 6.;
    for _ in 0..32 {
        game.tick_fireball(attached);
    }
    assert!(game.entities.removed(attached));
    assert!(!game.entities.removed(slot));
    assert_eq!(game.players[0].vitals.health, 13.);
    game.shutdown();
}

#[test]
fn pack_enchantment_tools() {
    use crate::packs::tests::{Server, alone};
    if !alone() {
        return;
    }
    let server = Server::new("enchantment-tools");
    server.pack(
        "world/datapacks/tools",
        &[(
            "data/test/enchantment/tools.json",
            include_str!("../../../../../tools/enchantment-probe/tools.json"),
        )],
    );
    let mut game = open_game(&server.config().world);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let _client = join_probe(&mut game, START);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].awaiting_teleport = None;
    let gear = |name: &str, count, damage: i32| {
        let mut patch = Compound::new().with(
            "minecraft:enchantments",
            Compound::new().with("test:tools", 1),
        );
        if damage < 0 {
            patch.insert("!minecraft:damage", Compound::new());
        } else {
            patch.insert("minecraft:damage", damage);
        }
        ItemStack::from_nbt(
            &Compound::new()
                .with("id", name)
                .with("count", count)
                .with("components", patch),
        )
        .unwrap()
    };
    let bow = gear("minecraft:bow", 1, 1);
    let mut trace = String::new();
    let damage_key = ComponentType::from_name("minecraft:damage").unwrap();
    for name in ["arrow", "spectral_arrow"] {
        for count in 1..=6 {
            for damage in [-1, 0, 1] {
                let mut ammo = item(name).with_count(count);
                if damage >= 0 {
                    ammo = ammo.with_component(damage_key, Some(Component::Integer(damage)));
                }
                let player = &mut game.players[0];
                player.inventory.set_slot(OFF_HAND, ammo);
                let shot = take_ammo(player, &bow, EnchantContext::default(), 1).unwrap();
                let used = count - player.inventory.off_hand().count();
                let expected = match (name, count, damage) {
                    ("arrow", 3..=5, _) => 0,
                    (_, 2, 1) => 2,
                    _ => 1,
                };
                assert_eq!(used, expected, "{name} {count} {damage}");
                assert_eq!(shot.stack.count(), used.max(1));
                assert_eq!(shot.free, used == 0);
                trace.push_str(&format!("ammo minecraft:{name} {count} {damage} {used}\n"));
            }
        }
    }
    for count in 1..=2 {
        for damage in [-1, 0, 1] {
            let pick = gear("minecraft:iron_pickaxe", count, damage);
            let wear = enchanting::durability(&pick, 1, &mut game.rng);
            let xp = enchanting::modify(
                &pick,
                enchanting::ANY,
                ValueKind::BlockExperience,
                2.,
                EnchantContext::default(),
                Some(&mut game.rng),
            );
            assert_eq!(wear, if count == 1 { 4 } else { 1 });
            assert_eq!(xp, if damage == 0 { 7. } else { 2. });
            trace.push_str(&format!("pick {count} {damage} {wear} {xp}\n"));
        }
    }
    if let Some(file) = std::env::var_os("GLOWBERRY_ENCHANTMENT_TOOLS") {
        assert_eq!(trace, fs::read_to_string(file).unwrap());
    }
    for count in [2, 3, 5, 6] {
        let shot = launch(&mut game, bow.clone(), item("arrow").with_count(count));
        let free = (3..=5).contains(&count);
        assert_eq!(game.entities.arrow(shot).pickup == Pickup::Creative, free);
        assert_eq!(
            game.players[0].inventory.off_hand().count(),
            count - i32::from(!free)
        );
    }
    for (count, left) in [(2, 1), (4, 4)] {
        let inventory = &mut game.players[0].inventory;
        inventory.set_slot(36, gear("minecraft:crossbow", 1, 0));
        inventory.set_slot(OFF_HAND, item("arrow").with_count(count));
        use_item(&mut game, Hand::Main, 0.);
        release(&mut game, 25);
        let inventory = &game.players[0].inventory;
        assert_eq!(inventory.off_hand().count(), left);
        assert_eq!(charged(inventory.main_hand()).len(), 1);
    }
    game.shutdown();
}

#[test]
fn pack_ammunition_costs() {
    use crate::packs::tests::{Server, alone};
    if !alone() {
        return;
    }
    let server = Server::new("ammo-costs");
    let mut definition: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tools/enchantment-probe/tools.json"
    ))
    .unwrap();
    for (id, cost) in [
        ("two", 2),
        ("grow", -2),
        ("large", 10_000_000),
        ("overflow", -10_000_000),
    ] {
        definition["effects"] = serde_json::json!({"minecraft:ammo_use":[{
            "effect":{"type":"minecraft:set", "value":cost}
        }]});
        server.pack(
            "world/datapacks/tools",
            &[(
                &format!("data/test/enchantment/{id}.json"),
                &definition.to_string(),
            )],
        );
    }
    let mut game = open_game(&server.config().world);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let _client = join_probe(&mut game, START);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].awaiting_teleport = None;
    for (id, arrows, left, primary) in [
        ("two", 1, 1, 0),
        ("two", 5, 3, 2),
        ("grow", 5, 7, 0),
        ("grow", 64, 66, 0),
        ("grow", 97, 99, 0),
        ("grow", 98, 98, 0),
        ("two", 99, 97, 2),
        ("large", 5, 5, 0),
        ("overflow", 5, 5, 0),
    ] {
        for (weapon, multi) in [("bow", false), ("crossbow", false), ("crossbow", true)] {
            let mut enchants = Compound::new().with(format!("test:{id}"), 1);
            if multi {
                enchants.insert("minecraft:multishot", 1);
            }
            let stack = ItemStack::from_nbt(
                &Compound::new()
                    .with("id", format!("minecraft:{weapon}"))
                    .with(
                        "components",
                        Compound::new().with("minecraft:enchantments", enchants),
                    ),
            )
            .unwrap();
            let (out, mut packets) = crate::net::play_channel();
            game.players[0].out = out;
            let used = |game: &Game| {
                game.players[0]
                    .statistics
                    .get(glowberry_data::stat_type::USED, item("bow").item().0)
            };
            let uses = used(&game);
            let before = game.entities.len();
            let inventory = &mut game.players[0].inventory;
            inventory.set_slot(36, stack.clone());
            inventory.set_slot(OFF_HAND, item("arrow").with_count(arrows));
            use_item(&mut game, Hand::Main, 0.);
            release(&mut game, 25);
            let inventory = &game.players[0].inventory;
            assert_eq!(inventory.off_hand().count(), left, "{id} {weapon} {arrows}");
            let held = inventory.main_hand();
            if weapon == "bow" {
                assert_eq!(game.entities.len() - before, usize::from(primary > 0));
                assert_eq!(wear(held), i32::from(primary > 0));
                assert_eq!(used(&game), uses + 1);
                let mut sounds = 0;
                while let Ok(body) = packets.try_recv() {
                    let mut reader = Reader::new(&body);
                    if reader.varint().unwrap() == ids::SOUND
                        && SoundEventId((reader.varint().unwrap() - 1) as u16).name()
                            == "minecraft:entity.arrow.shoot"
                    {
                        sounds += 1;
                    }
                }
                assert_eq!(sounds, 1);
            } else {
                let shots = charged(held);
                assert_eq!(
                    shots.len(),
                    usize::from(primary > 0) + if multi { 2 } else { 0 }
                );
                for (index, shot) in shots.iter().enumerate() {
                    let ComponentValue::Stack(ammo) = shot else {
                        panic!("expected ammunition")
                    };
                    let copy = primary == 0 || index != 0;
                    assert_eq!(ammo.count(), if copy { 1 } else { primary });
                    assert_eq!(ammo.has_unit_component(INTANGIBLE), copy);
                }
                if primary > 0 {
                    use_item(&mut game, Hand::Main, 0.);
                }
            }
            if primary > 0 {
                let arrow = game.entities.arrow(game.entities.at(before));
                assert_eq!(arrow.stack.count(), 1);
                if weapon == "crossbow" && !multi {
                    let slot = launch(&mut game, stack, item("firework_rocket").with_count(5));
                    let rocket = game.entities.fireball(slot);
                    assert_eq!(rocket.stack(rocket.thrown().unwrap()).count(), 2);
                }
            }
        }
    }
    game.shutdown();
}
