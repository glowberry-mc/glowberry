mod item_edges;
use super::*;
use crate::{
    entity::attributes,
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    net::OutboundReceiver,
    world::chunk::ChunkPos,
};
use glowberry_anvil::gamerules::{RuleValue, find_rule};
use glowberry_data::{ItemId, SyncedRegistry, packets::play::clientbound as ids};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    Reader,
    item::StackCodec,
    packets::block::{BlockPos, UseItem},
};
use uuid::Uuid;

const _: () = {
    assert!(size_of::<Combat>() <= 40);
    assert!(size_of::<crate::vitals::Vitals>() <= 48);
};

fn item(name: &str) -> ItemStack {
    ItemStack::new(
        ItemId::from_name(&format!("minecraft:{name}")).unwrap(),
        1,
        None,
    )
}

fn arena() -> (TestWorld, Game, [OutboundReceiver; 2]) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-combat-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let left = join_probe(&mut game, [8., 100., 4.]);
    let right = join_probe(&mut game, [8., 100., 6.]);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    game.ticks = 100;
    for (p, name) in game.players.iter_mut().zip(["Alice", "Bob"]) {
        p.name = name.into();
        p.game_mode = GameMode::Survival;
        p.awaiting_teleport = None;
        p.spawn_protection = 0;
        p.on_ground = true;
        p.yaw = 0.;
        p.pitch = 0.;
        p.last_tick_position = p.position;
    }
    (dir, game, [left, right])
}

#[test]
fn combat_outlasts_kill_credit_and_ends_on_the_next_check() {
    let (_dir, mut game, [mut alice, mut bob]) = arena();
    let attacker = Some((game.players[0].entity_id, game.players[0].position));
    game.players[1].age = 2;
    assert!(game.hurt_from(1, DamageKind::PlayerAttack, 1., attacker));
    let combat = |rx: &mut OutboundReceiver| {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|body| {
                matches!(
                    Reader::new(body).varint().unwrap(),
                    ids::PLAYER_COMBAT_ENTER | ids::PLAYER_COMBAT_END
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(combat(&mut bob), [encode(&play::PlayerCombatEnter)]);
    for age in 3..320 {
        game.players[1].age = age;
        game.tick_combat(1);
    }
    assert_eq!(game.players[1].combat.credit, 0);
    assert!(combat(&mut bob).is_empty());
    game.players[1].age = 320;
    game.tick_combat(1);
    assert_eq!(combat(&mut bob), [encode(&play::PlayerCombatEnd(318))]);
    assert!(combat(&mut alice).is_empty());
    game.shutdown();
}

#[test]
fn peers_see_punches_at_the_vanilla_cadence() {
    use crate::effects::{Effect, EffectId};

    let (_dir, mut game, [_, mut bob]) = arena();
    let id = game.players[0].entity_id;
    let animation = encode(&play::HandSwing::whack(id, Hand::Main));
    let mut swings = || {
        std::iter::from_fn(|| bob.try_recv().ok())
            .filter(|packet| packet == &animation)
            .count()
    };
    game.handle_packet(0, play::Serverbound::Punch);
    assert_eq!(swings(), 0);
    game.players[1].peers.insert(id);
    for (effect, gap) in [
        (None, 4),
        (Some("minecraft:haste"), 3),
        (Some("minecraft:mining_fatigue"), 6),
    ] {
        game.ticks += 20;
        game.players[0].effects = Default::default();
        if let Some(name) = effect {
            game.add_effect(
                Living::Player(0),
                Effect::new(EffectId::named(name).unwrap(), 60, 1, true),
            );
        }
        for tick in 0..12 {
            game.handle_packet(0, play::Serverbound::Punch);
            assert_eq!(
                swings(),
                usize::from(tick % gap == 0),
                "{effect:?} tick {tick}"
            );
            assert_eq!(game.players[0].last_attack, Some(game.ticks));
            game.ticks += 1;
        }
    }
    game.shutdown();
}

#[test]
fn armour_resists_knockback_from_the_first_turn() {
    let (_dir, mut game, _ears) = arena();
    game.world.set_day_time(18000);
    for (x, after_tick, expected) in [(4., false, 0.4), (12., true, 0.36)] {
        let chest = Compound::new().with("id", "minecraft:netherite_chestplate");
        let nbt = Compound::new()
            .with("NoAI", true)
            .with("equipment", Compound::new().with("chest", chest));
        let slot = game.summon("minecraft:zombie", [x, 100., 8.], nbt).unwrap();
        if after_tick {
            game.tick_entities();
        }
        let armour = Living::Mob(slot).attribute(&game, "minecraft:armor");
        assert_eq!(armour, Some(if after_tick { 10. } else { 2. }));
        let resistance = crate::game::effects::Living::Mob(slot)
            .attribute(&game, "minecraft:knockback_resistance")
            .unwrap();
        assert!((resistance - if after_tick { 0.1 } else { 0. }).abs() < 1e-7);
        let attacker = (game.players[0].entity_id, [x - 1., 100., 8.]);
        assert!(game.damage_mob(slot, 3., "minecraft:mob_attack", Some(attacker), 0, false));
        assert!((game.entities.mob(slot).vel[0] - expected).abs() < 1e-7);
    }
    game.world.shutdown();
}

fn use_hand(game: &mut Game, index: usize, hand: Hand) {
    game.use_equipped_item(
        index,
        UseItem {
            hand,
            sequence: 1,
            yaw: game.players[index].yaw,
            pitch: 0.,
        },
    );
}

#[test]
fn overflowing_kinetic_damage_cannot_kill_an_immune_player() {
    use crate::effects::{Effect, EffectId};
    let (_dir, mut game, _clients) = arena();
    let weapon = crate::game::commands::probe_item(
        "stick[kinetic_weapon={damage_multiplier:1e38f,damage_conditions:{max_duration_ticks:10}}]",
    );
    game.players[0].inventory.set_slot(36, weapon);
    game.players[1]
        .inventory
        .set_slot(6, item("iron_chestplate"));
    game.add_effect(
        Living::Player(1),
        Effect::new(
            EffectId::named("minecraft:resistance").unwrap(),
            60,
            4,
            true,
        ),
    );
    use_hand(&mut game, 0, Hand::Main);
    game.players[0].known_movement = [0., 0., 0.5];
    game.ticks += 1;
    game.tick_spear(0);
    assert!(game.players[0].draw.as_ref().unwrap().contacts.is_some());
    assert_eq!(game.players[1].vitals.health, 20.);
    assert_eq!(
        game.players[1].inventory.slot(6).item(),
        item("iron_chestplate").item()
    );
    assert_eq!(damage(game.players[1].inventory.slot(6)), 0);
}

#[test]
fn a_spear_with_only_knockback_takes_wear_without_launching_a_laden_cube() {
    let (_dir, mut game, _clients) = arena();
    game.players[1].position[0] = 1.;
    let weapon = ItemStack::from_nbt(
        &crate::game::commands::saved_compound(
            "{id:'minecraft:iron_spear',components:{'minecraft:kinetic_weapon':{
            delay_ticks:1,damage_conditions:{max_duration_ticks:225,min_relative_speed:100f},
            knockback_conditions:{max_duration_ticks:135},damage_multiplier:0.95f}}}",
        )
        .unwrap(),
    )
    .unwrap();
    game.players[0].inventory.set_slot(36, weapon);
    let mut data = Compound::new();
    data.insert("Size", 2_i32);
    let slot = game
        .summon("minecraft:sulfur_cube", [8., 100., 7.], data)
        .unwrap();
    game.entities
        .mob_mut(slot)
        .set_equipment("body", &item("dirt"), None);
    game.tick_entities();
    use_hand(&mut game, 0, Hand::Main);
    game.players[0].pitch = 10.;
    assert!(game.players[0].draw.is_some());
    game.ticks += 2;
    game.tick_spear(0);
    game.tick_entities();
    assert_eq!(damage(game.players[0].inventory.main_hand()), 1);
    assert_eq!(game.entities.mob(slot).vel[2], 0.);
}

#[test]
fn axe_disables_both_hands_until_the_cooldown_expires() {
    let (_dir, mut game, _clients) = arena();
    game.players[0].inventory.set_slot(36, item("iron_axe"));
    game.players[1].inventory.set_slot(45, item("shield"));
    game.players[1].inventory.set_slot(36, item("shield"));
    game.players[1].yaw = 180.;
    use_hand(&mut game, 1, Hand::Off);
    game.ticks += 5;
    game.attack(0, game.players[1].entity_id);
    assert_eq!(game.players[1].vitals.health, 20.);
    assert_eq!(game.players[1].cooldowns.remaining("minecraft:shield"), 100);
    for _ in 0..99 {
        game.players[1].tick_cooldowns();
    }
    use_hand(&mut game, 1, Hand::Main);
    assert!(game.players[1].draw.is_none());
    game.players[1].tick_cooldowns();
    use_hand(&mut game, 1, Hand::Main);
    assert!(game.players[1].draw.is_some());
}

#[test]
fn arrows_respect_pvp_and_only_pierce_a_raised_shield_with_piercing() {
    let (_dir, mut game, _clients) = arena();
    let pvp = find_rule("pvp").unwrap();
    game.world.set_game_rule(pvp, RuleValue::Bool(false));
    let shoot = |game: &mut Game, pierce| {
        let mut arrow = crate::entity::arrow::Arrow::new(
            Uuid::new_v4().as_u128(),
            [8., 101., 4.5],
            [0., 0., 3.],
        );
        arrow.id = game.next_entity_id;
        game.next_entity_id += 1;
        arrow.owner_id = game.players[0].entity_id;
        arrow.owner = game.players[0].uuid.as_u128();
        arrow.pierce = pierce;
        let slot = game.entities.add_arrow(arrow);
        game.tick_arrow(slot);
    };
    shoot(&mut game, 0);
    assert_eq!(game.players[1].vitals.health, 20.);
    game.world.set_game_rule(pvp, RuleValue::Bool(true));
    game.players[1].inventory.set_slot(45, item("shield"));
    game.players[1].yaw = 180.;
    use_hand(&mut game, 1, Hand::Off);
    game.ticks += 5;
    shoot(&mut game, 0);
    assert_eq!(game.players[1].vitals.health, 20.);
    assert_eq!(damage(game.players[1].inventory.off_hand()), 7);
    shoot(&mut game, 1);
    assert_eq!(game.players[1].vitals.health, 14.);
}

#[test]
fn a_punch_destroys_a_tracked_bullet_in_reach() {
    let (_dir, mut game, _clients) = arena();
    let shot = game
        .summon(
            crate::entity::fireball::BULLET_NAME,
            [8., 101., 6.],
            Compound::new(),
        )
        .unwrap();
    let id = game.entities.fireball(shot).id;
    game.players[1].tracking.insert(id);
    game.attack(1, id);
    assert!(game.entities.removed(shot));
    assert_eq!(game.players[1].last_attack, Some(game.ticks));
}

#[test]
fn a_raised_shield_stops_the_bullet_and_its_levitation() {
    use crate::entity::{fireball, mob::vanilla::shulker, saved};
    let (_dir, mut game, _clients) = arena();
    super::super::commands::console(&mut game, "gamerule spawn_mobs false");
    let owner = game
        .summon(shulker::NAME, [8., 100., 1.], Compound::new())
        .unwrap();
    let uuid = game.entities.mob(owner).uuid.as_u128();
    game.players[1].inventory.set_slot(45, item("shield"));
    game.players[1].yaw = 180.;
    use_hand(&mut game, 1, Hand::Off);
    game.ticks += 8;
    let bullet = game
        .summon(
            fireball::BULLET_NAME,
            [8., 101., 5.],
            Compound::new().with("Owner", saved::uuid_words(uuid)),
        )
        .unwrap();
    game.entities.fireball_mut(bullet).velocity = [0., 0., 0.4];
    for _ in 0..3 {
        game.tick_fireball(bullet);
    }
    let defender = &game.players[1];
    assert!(game.entities.removed(bullet));
    assert_eq!(defender.vitals.health, 20.);
    assert_eq!(defender.effects.level("minecraft:levitation"), 0);
    assert_eq!(damage(defender.inventory.off_hand()), 5);
}

fn stack(hex: &str) -> ItemStack {
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let mut reader = Reader::new(&bytes);
    let result = ItemStack::decode_optional(&mut reader, StackCodec::Trusted).unwrap();
    assert_eq!(reader.remaining(), 0);
    result
}

#[test]
fn replay_vanilla_tools() {
    let Some(path) = std::env::var_os("GLOWBERRY_MINING_TOOL_TRACE") else {
        return;
    };
    let (_dir, mut game, _clients) = arena();
    let pos = glowberry_protocol::packets::block::BlockPos::new(8, 100, 5);
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let row = line.split_whitespace().collect::<Vec<_>>();
        let [wire, block, progress, drops] = row[..] else {
            panic!("{line}")
        };
        let held = stack(wire);
        let saved = held.to_nbt(|ty| panic!("lost {ty:?}")).unwrap();
        let loaded = ItemStack::from_nbt(&saved).unwrap();
        assert!(held.same_kind(&loaded), "{line}");
        game.players[0].inventory.set_slot(36, loaded);
        let state = glowberry_data::BlockId::from_name(block)
            .unwrap()
            .default_state();
        game.entities.remove_where(|_, _| true);
        game.world.set_block(pos, state);
        assert_eq!(
            game.dig_progress(0, state),
            progress.parse::<f32>().unwrap(),
            "{line}"
        );
        assert!(game.destroy_block(0, pos));
        assert_eq!(
            game.entities
                .all_slots()
                .any(|s| s.pool() == crate::entity::ITEMS),
            drops == "true",
            "{line}"
        );
    }
}

fn death(r: &mut Reader<'_>) -> String {
    let tag = glowberry_nbt::read_network(
        r.bytes(r.remaining()).unwrap(),
        glowberry_nbt::Limits::network(),
    )
    .unwrap();
    let text = tag.as_compound().unwrap();
    let key = text.str("translate").unwrap();
    let args = text.list("with").unwrap();
    let name = |i: usize| args[i].as_compound().unwrap().str("text").unwrap();
    if key == "death.attack.magic" {
        return format!("death:{}_was_killed_by_magic", name(0));
    }
    if matches!(key, "death.attack.magic.item" | "death.attack.cactus.item") {
        return format!("death:{key}");
    }
    if key == "death.attack.badRespawnPoint.message" {
        assert_eq!(
            args[1].as_compound().unwrap().list("with").unwrap()[0]
                .as_compound()
                .unwrap()
                .str("translate"),
            Some("death.attack.badRespawnPoint.link")
        );
        return format!("death:{}_was_killed_by_[Intentional_Game_Design]", name(0));
    }
    let verb = match key {
        "death.attack.spear" | "death.attack.spear.item" => "was_speared_by",
        "death.attack.player" | "death.attack.player.item" => "was_slain_by",
        "death.fell.assist.item" => "was_doomed_to_fall_by",
        _ => panic!("unexpected death key {key}"),
    };
    let mut message = format!("death:{}_{verb}_{}", name(0), name(1));
    if key.ends_with(".item") {
        let brackets = args[2].as_compound().unwrap();
        assert_eq!(brackets.str("translate"), Some("chat.square_brackets"));
        let label = crate::game::commands::plain(&brackets.list("with").unwrap()[0]);
        message.push_str(&format!("_using_[{label}]"));
    }
    message
}

fn vector(value: &str) -> [f64; 3] {
    let mut components = value.split(',');
    std::array::from_fn(|_| components.next().unwrap().parse().unwrap())
}

fn damage(stack: &ItemStack) -> i32 {
    stack
        .integer_component("minecraft:damage", Some(0))
        .unwrap_or_default()
}

fn slots(p: &mut Player) {
    p.inventory.send_changes(&mut Player::sink(&p.out));
}

// The probe clients have no chunk subscriptions. Compare their own entity
// packets and the sounds, animations and particles sent directly to them.
fn packets(
    rx: &mut OutboundReceiver,
    own: i32,
    attacker: i32,
    expected: &str,
    arrow_motion: Option<&str>,
) -> String {
    let mut events = Vec::new();
    while let Ok(body) = rx.try_recv() {
        let mut r = Reader::new(&body);
        let event = match r.varint().unwrap() {
            ids::SOUND => SoundEventId((r.varint().unwrap() - 1) as u16)
                .name()
                .trim_start_matches("minecraft:")
                .to_owned(),
            ids::LEVEL_EVENT if r.bytes(4).unwrap() == 2013_i32.to_be_bytes() => {
                let pos = r.i64().unwrap();
                let data = i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap());
                format!("impact:{pos}:{data}")
            }
            ids::LEVEL_PARTICLES => {
                let registry = StaticRegistry::get("minecraft:particle_type").unwrap();
                let name =
                    registry.entries[r.varint().unwrap() as usize].trim_start_matches("minecraft:");
                r.bytes(50).unwrap();
                format!("particles:{name}:{}", r.varint().unwrap())
            }
            ids::DAMAGE_EVENT if r.varint().unwrap() == own => {
                let registry = SyncedRegistry::get("minecraft:damage_type").unwrap();
                let name =
                    registry.entries[r.varint().unwrap() as usize].trim_start_matches("minecraft:");
                let (cause, direct) = match name {
                    "explosion" => (0, 1000),
                    "arrow" if arrow_motion.is_some() => (attacker + 1, 1000),
                    _ => (attacker + 1, attacker + 1),
                };
                assert_eq!(r.varint().unwrap(), cause);
                assert_eq!(r.varint().unwrap(), direct);
                format!(
                    "damage:{}",
                    if name == "bad_respawn_point" {
                        "badRespawnPoint"
                    } else if name == "player_attack" {
                        "player"
                    } else {
                        name
                    }
                )
            }
            ids::HURT_ANIMATION if r.varint().unwrap() == own => {
                let yaw = r.f32().unwrap();
                let angle = expected
                    .split('/')
                    .find_map(|event| event.strip_prefix("hurt:"))
                    .expect("unexpected hurt animation");
                // The two atan2 implementations differ by a few millionths of a degree.
                assert!(
                    (angle.parse::<f32>().unwrap() - yaw).abs() < 0.0001,
                    "{yaw} != {angle}"
                );
                format!("hurt:{angle}")
            }
            ids::ANIMATE => {
                r.varint().unwrap();
                format!("animate:{}", r.u8().unwrap())
            }
            ids::ENTITY_EVENT => {
                if i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap()) != own {
                    continue;
                }
                format!("event:{}", r.u8().unwrap())
            }
            ids::COOLDOWN => {
                format!(
                    "cooldown:{}:{}",
                    r.string(128).unwrap(),
                    r.varint().unwrap()
                )
            }
            ids::SET_ENTITY_MOTION if r.varint().unwrap() == own => {
                // The raw arrow hit has no entity tracking pass. Its impulse
                // appears in the server velocity column instead.
                let v = arrow_motion
                    .or_else(|| expected.split('/').find_map(|s| s.strip_prefix("motion:")))
                    .expect("unexpected velocity update");
                assert_eq!(
                    body,
                    encode(&play::SetEntityMotion {
                        entity_id: own,
                        velocity: vector(v)
                    })
                );
                if arrow_motion.is_some() {
                    continue;
                }
                format!("motion:{v}")
            }
            ids::ADD_ENTITY_MOTION => {
                let impulse = expected
                    .split('/')
                    .find_map(|s| s.strip_prefix("push:"))
                    .expect("unexpected impulse");
                assert_eq!(
                    body,
                    encode(&play::AddEntityMotion {
                        entity_id: own,
                        impulse: vector(impulse)
                    })
                );
                format!("push:{impulse}")
            }
            ids::EXPLODE => {
                let [x, y, z] = std::array::from_fn(|_| r.f64().unwrap());
                let power = r.f32().unwrap();
                r.bytes(4).unwrap(); // The block count depends on the world random stream.
                assert!(r.bool().unwrap());
                let registry = StaticRegistry::get("minecraft:particle_type").unwrap();
                let particle =
                    registry.entries[r.varint().unwrap() as usize].trim_start_matches("minecraft:");
                assert!(r.bool().unwrap());
                let sound = SoundEventId((r.varint().unwrap() - 1) as u16)
                    .name()
                    .trim_start_matches("minecraft:");
                format!("blast:{x:.5},{y:.5},{z:.5}:{power:?}:{particle}:{sound}")
            }
            ids::CONTAINER_SET_SLOT => {
                r.varint().unwrap();
                r.varint().unwrap();
                format!("slot:{}", r.u16().unwrap())
            }
            ids::SET_HEALTH => format!("hp:{:?}", r.f32().unwrap()),
            ids::PLAYER_COMBAT_KILL => {
                assert_eq!(r.varint().unwrap(), own);
                death(&mut r)
            }
            _ => continue,
        };
        events.push(event);
    }
    if events.is_empty() {
        "-".into()
    } else {
        events.join("/")
    }
}

#[test]
fn a_zombies_enchanted_sword_slows_and_pushes_a_spider() {
    let (_dir, mut game, _clients) = arena();
    let zombie = game
        .summon("minecraft:zombie", [8., 100., 5.], Compound::new())
        .unwrap();
    let spider = game
        .summon("minecraft:spider", [8., 100., 8.], Compound::new())
        .unwrap();
    let sword = ItemStack::from_nbt(&crate::game::commands::saved_compound(
        "{id:'minecraft:iron_sword',components:{'minecraft:enchantments':{'minecraft:bane_of_arthropods':2,'minecraft:knockback':2}}}"
    ).unwrap()).unwrap();
    let attacker = game.entities.mob_mut(zombie);
    attacker.set_equipment("mainhand", &sword, None);
    attacker.yaw = 90.;
    assert!(game.strike_living(zombie, Living::Mob(spider), 3.));
    let victim = game.entities.mob(spider);
    assert_eq!(victim.health, 3.);
    assert_eq!(victim.effects.level("minecraft:slowness"), 4);
    assert!((victim.vel[0] + 1.).abs() < 1e-6);
    game.world.shutdown();
}

#[test]
fn an_unarmed_ravager_adds_knockback_along_its_heading() {
    let (_dir, mut game, _clients) = arena();
    let ravager = game
        .summon("minecraft:ravager", [8., 100., 5.], Compound::new())
        .unwrap();
    let pig = game
        .summon("minecraft:pig", [8., 100., 8.], Compound::new())
        .unwrap();
    game.entities.mob_mut(pig).on_ground = true;
    // Face across the initial push so the two impulses are distinct.
    let attacker = game.entities.mob_mut(ravager);
    attacker.yaw = 90.;
    attacker.vel = [0.25, 0., 0.];
    assert!(game.strike_living(ravager, Living::Mob(pig), 12.));
    let [x, y, z] = game.entities.mob(pig).vel;
    assert!((x + 0.75).abs() < 1e-6);
    assert!((y - 0.4).abs() < 1e-6);
    assert!((z - 0.2).abs() < 1e-6);
    assert!((game.entities.mob(ravager).vel[0] - 0.15).abs() < 1e-6);
    game.world.shutdown();
}

#[test]
fn fire_aspect_lights_a_dying_mob() {
    let (_dir, mut game, _clients) = arena();
    let pig = game
        .summon("minecraft:pig", [8., 100., 5.], Compound::new())
        .unwrap();
    game.entities.mob_mut(pig).health = 1.;
    let sword = crate::game::bows::tests::enchanted("iron_sword", "fire_aspect", 2);
    game.players[0].inventory.set_slot(36, sword);
    game.players[0].update_attack_item(0);
    let id = game.entities.mob(pig).id;
    game.players[0].tracking.insert(id);
    game.attack(0, id);
    let victim = game.entities.mob(pig);
    assert_eq!((victim.health, victim.fire), (0., 160));
    game.world.shutdown();
}

#[test]
fn replay_vanilla_weapons() {
    let Some(path) = std::env::var_os("GLOWBERRY_WEAPON_TRACE") else {
        return;
    };
    let (_dir, mut game, mut clients) = arena();
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    game.world
        .set_game_rule(find_rule("mob_drops").unwrap(), RuleValue::Bool(false));
    // The first mace hit must be outside a stand's initial double hit window.
    for _ in 0..10 {
        game.world.tick();
    }
    let feet = [8., 100., 8.];
    let origin = [8., 100., 5.];
    game.change_attribute(
        Living::Player(1),
        "minecraft:max_health",
        attributes::Change::Base(100.),
    );
    let trace = std::fs::read_to_string(path).unwrap();
    assert_eq!(trace.lines().count(), 501);
    for line in trace.lines() {
        let [
            who,
            tool,
            kind,
            enchant,
            level,
            hp,
            after,
            motion,
            recoil,
            fire,
            slow,
            duration,
            removed,
            count,
            base,
            pierce,
        ] = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let check = |actual: [f64; 3], expected: &str| {
            for (v, e) in actual.into_iter().zip(vector(expected)) {
                assert!((v - e).abs() < 0.00002, "{line}: got {actual:?}");
            }
        };
        game.entities.remove_where(|_, _| true);
        for (i, client) in clients.iter_mut().enumerate() {
            while client.try_recv().is_ok() {}
            let player = &mut game.players[i];
            player.position = [2., 100., 2.];
            player.vitals.invulnerable_ticks = 0;
            player.projectile_fire = 0;
            player.motion = Default::default();
        }
        let tool_name = match tool {
            "throw" => "trident",
            "smash" => "mace",
            _ => tool,
        };
        let weapon = if tool == "air" {
            ItemStack::EMPTY
        } else if level == "0" {
            item(tool_name)
        } else {
            crate::game::bows::tests::enchanted(tool_name, enchant, level.parse().unwrap())
        };
        let initial = hp.parse::<f32>().unwrap();
        let chest = if enchant == "breach" {
            item("diamond_chestplate")
        } else {
            ItemStack::EMPTY
        };
        let target = match kind {
            "player" => {
                let player = &mut game.players[1];
                player.position = feet;
                player.vitals.health = initial;
                player.inventory.set_slot(6, chest);
                Living::Player(1)
            }
            "armor_stand" => Living::Stand(
                game.summon("minecraft:armor_stand", feet, Compound::new())
                    .unwrap(),
            ),
            _ => {
                let name = if kind == "kill" { "pig" } else { kind };
                let slot = game
                    .summon(&format!("minecraft:{name}"), feet, Compound::new())
                    .unwrap();
                let mob = game.entities.mob_mut(slot);
                mob.set_attribute("minecraft:max_health", 100.);
                if !chest.is_empty() {
                    mob.set_equipment("chest", &chest, None);
                    game.tick_entities();
                }
                let mob = game.entities.mob_mut(slot);
                mob.pos = feet;
                mob.vel = [0.; 3];
                mob.health = initial;
                mob.on_ground = true;
                Living::Mob(slot)
            }
        };
        if who == "player" {
            let player = &mut game.players[0];
            player.position = origin;
            player.inventory.set_slot(36, weapon);
            player.last_attack = None;
            player.update_attack_item(0);
            let id = target.id(&game);
            game.players[0].tracking.insert(id);
            game.attack(0, id);
        } else {
            let slot = game
                .summon(&format!("minecraft:{who}"), origin, Compound::new())
                .unwrap();
            let mob = game.entities.mob_mut(slot);
            mob.set_equipment("mainhand", &weapon, None);
            mob.yaw = 90.;
            mob.vel = [0.25, 0., 0.];
            if tool == "smash" || tool == "mace" && enchant != "breach" {
                mob.fall = 5.;
            }
            if count == "0" {
                let damage = mob.registered_attribute("minecraft:attack_damage").unwrap();
                game.strike_living(slot, target, damage as f32);
            } else {
                let ranged = mob.ty.hostile.as_ref().unwrap().ranged.as_ref().unwrap();
                game.shoot_mob_arrow(slot, target, ranged, Hand::Main, feet);
                let shots: Vec<_> = game
                    .entities
                    .all_slots()
                    .filter(|s| s.pool() == crate::entity::ARROWS)
                    .collect();
                assert_eq!(shots.len(), count.parse::<usize>().unwrap(), "{line}");
                let shot = game.entities.arrow_mut(shots[0]);
                assert_eq!(shot.pierce, pierce.parse::<u8>().unwrap(), "{line}");
                if tool == "bow" {
                    shot.base_damage = base.parse().unwrap();
                }
                shot.pos = [8., 100.35, 7.];
                shot.velocity = [0., 0., 1.5];
                game.tick_arrow(shots[0]);
            }
            check(game.entities.mob(slot).vel, recoil);
        }
        let (health, velocity, ticks, effects) = match target {
            Living::Player(i) => {
                let p = &game.players[i];
                (
                    p.vitals.health,
                    p.motion.velocity(),
                    p.projectile_fire,
                    &p.effects,
                )
            }
            Living::Mob(s) => {
                let m = game.entities.mob(s);
                (m.health, m.vel, m.fire, &m.effects)
            }
            Living::Stand(s) => {
                let stand = game.entities.stand(s);
                assert_eq!(stand.removed(), removed == "true", "{line}");
                (stand.health, stand.vel, stand.fire, &stand.effects)
            }
        };
        assert!(
            (health - after.parse::<f32>().unwrap()).abs() < 0.00002,
            "{line}: got {health}"
        );
        check(velocity, motion);
        assert_eq!(ticks.max(0), fire.parse::<i16>().unwrap(), "{line}");
        assert_eq!(
            i32::from(effects.level("minecraft:slowness")),
            slow.parse::<i32>().unwrap() + 1,
            "{line}"
        );
        if slow != "-1" {
            let limit = 20 + 10 * level.parse::<i32>().unwrap();
            for ticks in [
                duration.parse().unwrap(),
                effects.iter().next().unwrap().duration,
            ] {
                assert!((30..=limit).contains(&ticks), "{line}: {ticks}");
            }
        }
    }
    game.world.shutdown();
}

#[test]
fn replay_vanilla_combat() {
    let Some(path) = std::env::var_os("GLOWBERRY_COMBAT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut cases = 0;
    for case in trace.split("setup ").skip(1) {
        let mut lines = case.lines();
        let setup = lines.next().unwrap().split_whitespace().collect::<Vec<_>>();
        let [
            name,
            weapon,
            z,
            yaw,
            hp,
            mob_pos,
            fall,
            movement,
            sprint,
            ground,
            guard,
            main,
            shield,
            chest,
            late,
            swap,
            pvp,
            team,
            friendly,
            charge,
            riding,
            passenger,
        ] = setup[..]
        else {
            panic!("invalid setup {setup:?}")
        };
        let (_dir, mut game, mut clients) = arena();
        if team == "true" {
            game.world
                .board_mut()
                .membership
                .extend([("Alice".into(), 0), ("Bob".into(), 0)]);
            game.world
                .board_mut()
                .teams
                .push(crate::world::scoreboard::Team {
                    data: Compound::new()
                        .with("Name", "arena")
                        .with("AllowFriendlyFire", friendly == "true"),
                });
        }
        game.world
            .set_game_rule(find_rule("pvp").unwrap(), RuleValue::Bool(pvp == "true"));
        let ty = if name.starts_with("zombie") {
            "minecraft:zombie"
        } else {
            "minecraft:pig"
        };
        let mut nbt = Compound::new().with("NoAI", true);
        if name == "zombieAxe" {
            nbt.insert(
                "equipment",
                Compound::new().with(
                    "mainhand",
                    Compound::new()
                        .with("id", "minecraft:iron_axe")
                        .with("count", 1),
                ),
            );
        }
        let other = name
            .ends_with("BothOff")
            .then(|| stack(lines.next().unwrap().strip_prefix("other ").unwrap()));
        let spikes = name
            .ends_with("Thorns")
            .then(|| stack(lines.next().unwrap().strip_prefix("spikes ").unwrap()));
        if spikes.is_some() {
            use crate::effects::{Effect, EffectId};
            game.add_effect(
                Living::Player(0),
                Effect::new(
                    EffectId::named("minecraft:resistance").unwrap(),
                    200,
                    4,
                    true,
                ),
            );
        }
        let slot_mob = game.summon(ty, vector(mob_pos), nbt).unwrap();
        if name == "mobThorns" {
            game.entities
                .mob_mut(slot_mob)
                .set_equipment("chest", spikes.as_ref().unwrap(), None);
        }
        let mob = game.entities.mob_mut(slot_mob);
        if name == "zombieMagic" {
            mob.set_equipment("mainhand", &stack(weapon), None);
        }
        mob.on_ground = true;
        let mob_id = mob.id;
        if riding == "true" {
            // The mount has an impulse, but its seat has not moved yet.
            mob.vel[2] = 0.6;
            game.board_player(0, mob_id);
        } else if passenger == "true" {
            game.board_player(1, mob_id);
        }
        let a = &mut game.players[0];
        a.tracking.insert(mob_id);
        let off = name.ends_with("Off");
        if name.contains("Creative") {
            a.game_mode = GameMode::Creative;
        }
        a.inventory
            .set_slot(if off { 45 } else { 36 }, stack(weapon));
        if let Some(other) = other {
            a.inventory.set_slot(36, other);
        }
        a.update_attack_item(game.ticks - charge.parse::<u64>().unwrap());
        a.sprinting = sprint == "true";
        a.vitals.fall_distance = fall.parse().unwrap();
        a.on_ground = a.vitals.fall_distance == 0.;
        let b = &mut game.players[1];
        b.position[2] = z.parse().unwrap();
        b.yaw = yaw.parse().unwrap();
        // The probe gives the defender room for the harder hits.
        let mut list = Default::default();
        let most = attributes::Change::Base(100.);
        attributes::change(&mut list, "minecraft:max_health", 20., most);
        b.attributes = Some(Box::new(list));
        b.vitals.health = hp.parse().unwrap();
        b.on_ground = ground == "true";
        let slot = if main == "true" { 36 } else { 45 };
        if chest == "true" {
            b.inventory
                .set_slot(6, spikes.unwrap_or_else(|| item("iron_chestplate")));
        }
        let defender = b.entity_id;
        if let Ok(ticks) = guard.parse::<u64>() {
            b.inventory.set_slot(slot, stack(shield));
            use_hand(
                &mut game,
                1,
                if slot == 36 { Hand::Main } else { Hand::Off },
            );
            game.players[1].draw.as_mut().unwrap().start -= ticks;
        }
        for (i, rx) in clients.iter_mut().enumerate() {
            game.tick_player_use(i);
            let player = &mut game.players[i];
            player.sync_vitals();
            slots(player);
            while rx.try_recv().is_ok() {}
        }
        game.players[0].known_movement = vector(movement);
        if late == "true" {
            game.players[1]
                .inventory
                .set_slot(6, item("iron_chestplate"));
        }
        if swap == "true" {
            game.players[1].inventory.set_slot(slot, ItemStack::EMPTY);
        }
        for line in lines {
            let row = line.split_whitespace().collect::<Vec<_>>();
            if let ["loot", count, alive, level] = row[..] {
                let pigs = (0..count.parse::<usize>().unwrap())
                    .map(|_| {
                        let slot = game
                            .summon("minecraft:pig", [8., 101., 7.], Compound::new())
                            .unwrap();
                        game.entities.mob_mut(slot).health = 1.;
                        slot
                    })
                    .collect::<Vec<_>>();
                for _ in 0..12 {
                    game.ticks += 1;
                    game.players[0].known_movement = [0., 0., 0.3];
                    game.finish_combat_tick();
                }
                assert_eq!(
                    pigs.iter()
                        .filter(|&&s| game.entities.mob(s).health > 0.)
                        .count(),
                    alive.parse::<usize>().unwrap()
                );
                let max = game
                    .entities
                    .all_slots()
                    .filter(|s| s.pool() == crate::entity::ITEMS)
                    .map(|s| &game.entities.item(s).stack)
                    .filter(|s| s.item().name() == "minecraft:porkchop")
                    .map(ItemStack::count)
                    .max()
                    .unwrap();
                // Looting 0, X and L have distinct upper bounds over 48 kills.
                assert_eq!(
                    if max > 13 {
                        50
                    } else if max > 3 {
                        10
                    } else {
                        0
                    },
                    level.parse::<i32>().unwrap(),
                    "{name} max drop {max}"
                );
                continue;
            }
            if let ["reach", held, position, expected] = row[..] {
                let bounds = game.players[1].hitbox();
                let mob = game.entities.mob_mut(slot_mob);
                mob.pos = vector(position);
                mob.set_equipment("mainhand", &stack(held), None);
                assert_eq!(
                    crate::game::mobs::hostile::armed_reach(mob, bounds, 0.8),
                    expected == "true",
                    "{line}"
                );
                mob.pos = vector(mob_pos);
                mob.set_equipment("mainhand", &stack(weapon), None);
                continue;
            }
            if let ["landing", y, hp] = row[..] {
                let p = &mut game.players[0];
                p.vitals.fall_distance = 0.;
                p.on_ground = true;
                p.position[1] = y.parse().unwrap();
                let [x, y, z] = p.position;
                game.moved(0, [x, y + 12., z], false);
                assert_eq!(
                    game.players[0].vitals.health,
                    hp.parse::<f32>().unwrap(),
                    "{name} landing"
                );
                continue;
            }
            let [
                scenario,
                tick,
                before,
                after,
                health_a,
                health_b,
                health_mob,
                fall,
                weapon,
                shield,
                armour,
                immunity,
                using,
                disabled,
                sprinting,
                recoil,
                motion,
                velocity,
                left,
                right,
                mounted,
                ridden,
                action,
                forward,
                target,
                target_z,
            ] = row[..]
            else {
                panic!("{line}")
            };
            assert_eq!(scenario, name);
            let close = |value: f32, expected: &str| {
                assert!(
                    (value - expected.parse::<f32>().unwrap()).abs() < 1e-5,
                    "{name} {tick}: {value} != {expected}"
                )
            };
            close(game.players[0].charge(game.ticks), before);
            let a = &game.players[0];
            let attacker = a.entity_id;
            match action {
                "hit" => game.attack(0, defender),
                "mob" => game.attack(0, mob_id),
                "jab" => game.jab(0),
                "zombie" => {
                    game.strike_living(slot_mob, Living::Player(1), 3.);
                }
                "tnt" => {
                    let mut tnt = crate::entity::tnt::PrimedTnt::new(
                        Uuid::new_v4().as_u128(),
                        [8., 100., 12.5],
                        1,
                    );
                    tnt.id = 999;
                    let slot = game.entities.add_tnt(tnt);
                    game.tick_tnt(slot);
                }
                "fall" => {
                    game.players[1].vitals.last_fall_distance = 10.;
                    game.hurt(1, DamageKind::Fall, 200.);
                }
                "arrow" => {
                    game.hurt_with_source(
                        1,
                        DamageKind::Arrow,
                        6.,
                        HitSource {
                            cause: Some((attacker, a.position)),
                            direct: Some(999),
                            direction: Some([0., 1.]),
                            ..HitSource::default()
                        },
                    );
                }
                "start" => {
                    use_hand(&mut game, 0, if off { Hand::Off } else { Hand::Main });
                    // The original plots bypass the item's use sound.
                    if !off {
                        while clients[1].try_recv().is_ok() {}
                    }
                }
                "tick" => {
                    game.ticks += 1;
                    // The probe places both hit boxes at y 100 for each
                    // charge tick, even when a player has taken a seat.
                    if riding == "true" || passenger == "true" {
                        game.players[0].position[1] = 100.;
                        game.players[1].position[1] = 100.;
                    }
                    game.players[1].position[2] = target_z.parse().unwrap();
                    for (i, speed) in [forward, target].into_iter().enumerate() {
                        game.tick_combat(i);
                        game.players[i].vitals.tick();
                        game.tick_player_use(i);
                        let p = &mut game.players[i];
                        p.known_movement = vector(speed).map(|v| v / 20.);
                        p.on_ground = game.entities.links.vehicle(p.entity_id).is_none();
                        slots(p);
                    }
                    game.finish_combat_tick();
                }
                _ => panic!("{action}"),
            }
            let a = &game.players[0];
            let b = &game.players[1];
            let mob = game.entities.mob(slot_mob);
            close(a.charge(game.ticks), after);
            close(a.vitals.health, health_a);
            close(b.vitals.health, health_b);
            close(mob.health, health_mob);
            close(a.vitals.fall_distance as f32, fall);
            for (value, expected) in [
                (damage(a.inventory.slot(if off { 45 } else { 36 })), weapon),
                (damage(b.inventory.slot(slot)), shield),
                (damage(b.inventory.slot(6)), armour),
                (b.vitals.invulnerable_ticks, immunity),
            ] {
                assert_eq!(value, expected.parse::<i32>().unwrap(), "{name} {tick}");
            }
            for (value, expected) in [
                (b.draw.is_some(), using),
                (b.cooldowns.blocks(b.inventory.slot(slot)), disabled),
                (a.sprinting, sprinting),
                (game.entities.links.vehicle(attacker).is_some(), mounted),
                (game.entities.links.vehicle(defender).is_some(), ridden),
            ] {
                assert_eq!(value, expected == "true", "{name} {tick}");
            }
            if name.ends_with("Thorns") && tick == "0" {
                for (actual, expected) in a.motion.velocity().into_iter().zip(vector(recoil)) {
                    assert!(
                        (actual - expected).abs() < 1e-5,
                        "{name}: {actual} != {expected}"
                    );
                }
            }
            for (actual, expected) in mob.vel.into_iter().zip(vector(velocity)) {
                assert!(
                    (actual - expected).abs() < 1e-5,
                    "{name} {tick}: {actual} != {expected}"
                );
            }
            for ((rx, own), expected) in clients
                .iter_mut()
                .zip([attacker, defender])
                .zip([left, right])
            {
                let actual = packets(
                    rx,
                    own,
                    if action == "zombie" || name == "mobThorns" {
                        mob_id
                    } else if name == "magicThorns" && own == attacker {
                        defender
                    } else {
                        attacker
                    },
                    expected,
                    (action == "arrow").then_some(motion),
                );
                assert_eq!(actual, expected, "{name} {tick} player {own}");
            }
        }
        game.world.shutdown();
        cases += 1;
    }
    assert!(cases > 0);
}

#[test]
fn fall_immunity_matches_vanilla() {
    check_falls(false, std::env::var_os("GLOWBERRY_FALL_TRACE"));
}

#[test]
fn packed_fall_immunity_matches_vanilla() {
    if crate::packs::tests::alone() {
        check_falls(true, std::env::var_os("GLOWBERRY_FALL_PACK_TRACE"));
    }
}

fn check_falls(packed: bool, recording: Option<std::ffi::OsString>) {
    let dir = tempfile::tempdir().unwrap();
    if packed {
        crate::packs::tests::Server::write(
            &dir.path().join("datapacks/falls"),
            &[(
                "data/minecraft/tags/entity_type/fall_damage_immune.json",
                r#"{"replace":true,"values":["minecraft:pig","minecraft:player","minecraft:item"]}"#,
            )],
        );
    }
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let _client = join_probe(&mut game, [8., 100., 4.]);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].spawn_protection = 0;
    game.players[0].awaiting_teleport = None;
    let sample = if packed {
        "iron_golem landing 98\npig fall 10\npig landing 10\nplayer ender_pearl 20\nitem fall true"
    } else {
        "iron_golem fall 100\nchicken stalagmite 4\nvex landing 12\npig fall 8\nitem fall false"
    };
    let trace = recording.map(|path| std::fs::read_to_string(path).unwrap());
    let lines = trace.as_deref().unwrap_or(sample);
    assert_eq!(lines.lines().count(), if trace.is_some() { 31 } else { 5 });
    for line in lines.lines() {
        let mut fields = line.split_whitespace();
        let name = fields.next().unwrap();
        let source = fields.next().unwrap();
        let expected = fields.next().unwrap();
        if name == "item" {
            crate::game::commands::console(
                &mut game,
                "summon item 8 100 6 {Item:{id:diamond,count:1}}",
            );
            let item = game.entities.at(0);
            crate::game::commands::console(&mut game, "damage @e[type=item,limit=1] 5 fall");
            assert_eq!(
                !game.entities.removed(item),
                expected.parse::<bool>().unwrap(),
                "{line}"
            );
            continue;
        }
        let health = expected.parse::<f32>().unwrap();
        let target = if name == "player" {
            game.players[0].vitals = Default::default();
            Living::Player(0)
        } else {
            let slot = game
                .summon(
                    &format!("minecraft:{name}"),
                    [8., 100., 6.],
                    Compound::new(),
                )
                .unwrap();
            Living::Mob(slot)
        };
        if source == "landing" {
            match target {
                Living::Player(i) => {
                    game.hurt_from_landing(
                        i,
                        crate::vitals::Landing {
                            distance: 5.,
                            rule: Default::default(),
                        },
                    );
                }
                Living::Mob(slot) => {
                    let mob = game.entities.mob_mut(slot);
                    mob.on_ground = true;
                    let hit = mob.reported_fall(&game.world, -5.).damage;
                    if let Some((_, amount)) = hit {
                        game.damage_mob(slot, amount, "minecraft:fall", None, 0, false);
                    }
                }
                Living::Stand(_) => unreachable!(),
            }
        } else {
            crate::game::commands::console(
                &mut game,
                &format!("damage @e[type={name},limit=1] 2 {source}"),
            );
        }
        assert_eq!(target.health(&game), health, "{line}");
        game.entities.remove_where(|_, _| true);
    }
    game.world.shutdown();
}

#[test]
fn replay_vanilla_damage() {
    let Some(path) = std::env::var_os("GLOWBERRY_DAMAGE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, [mut left, mut right]) = arena();
    let attacker = Some((game.players[0].entity_id, game.players[0].position));
    let mut seen = std::collections::BTreeSet::new();
    let mut fatal = 0;
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if let ["rules", name, accepted] = fields[..] {
            let kind = DamageKind::named(name).unwrap();
            game.players[1].vitals = Default::default();
            let rules = ["fire_damage", "fall_damage", "drowning_damage"];
            for rule in rules {
                game.world
                    .set_game_rule(find_rule(rule).unwrap(), RuleValue::Bool(false));
            }
            assert_eq!(
                game.hurt_from(1, kind, 1., attacker),
                accepted == "true",
                "{line}"
            );
            for rule in rules {
                game.world
                    .set_game_rule(find_rule(rule).unwrap(), RuleValue::Bool(true));
            }
            while right.try_recv().is_ok() {}
            continue;
        }
        if fields[0] == "fatal" {
            replay_fatal(&fields);
            fatal += 1;
            continue;
        }
        let [
            "hit",
            name,
            target,
            hp,
            chest,
            helmet,
            exhaustion,
            velocity,
            initial,
        ] = fields[..]
        else {
            panic!("{line}")
        };
        let kind = DamageKind::named(name).unwrap();
        assert!(seen.insert((name, target)));
        let plate = stack(initial);
        let head = item("iron_helmet");
        let expected = vector(velocity);
        let (health, body, hat) = if target == "player" {
            let p = &mut game.players[1];
            p.vitals = Default::default();
            p.inventory.set_slot(5, head);
            p.inventory.set_slot(6, plate);
            p.sent_equipment[4] = p.inventory.slot(6).clone();
            p.sent_equipment[5] = p.inventory.slot(5).clone();
            let id = p.entity_id;
            game.hurt_from(1, kind, 8., attacker);
            let p = &game.players[1];
            assert_eq!(p.vitals.last_damage, Some(kind), "{line}");
            assert_eq!(
                p.vitals.exhaustion,
                exhaustion.parse::<f32>().unwrap(),
                "{line}"
            );
            let mut motion = None;
            while let Ok(body) = right.try_recv() {
                let mut r = Reader::new(&body);
                if r.varint().unwrap() == ids::SET_ENTITY_MOTION {
                    motion = Some(body);
                }
            }
            assert_eq!(
                motion,
                (expected != [0.; 3]).then(|| encode(&play::SetEntityMotion {
                    entity_id: id,
                    velocity: expected
                })),
                "{line}"
            );
            (
                p.vitals.health,
                damage(p.inventory.slot(6)),
                damage(p.inventory.slot(5)),
            )
        } else {
            assert_eq!(target, "pig");
            let equipment = Compound::new()
                .with("head", head.to_nbt(|_| {}).unwrap())
                .with("chest", plate.to_nbt(|_| {}).unwrap());
            let slot = game
                .summon(
                    "minecraft:pig",
                    [8., 100., 6.],
                    Compound::new().with("equipment", equipment),
                )
                .unwrap();
            game.tick_entities();
            game.entities.mob_mut(slot).vel = [0.; 3];
            game.entities.mob_mut(slot).on_ground = true;
            game.damage_mob(slot, 8., kind.registry_name(), attacker, 0, false);
            let mob = game.entities.mob(slot);
            assert_eq!(mob.player_damage_ticks, 100, "{line}");
            for (actual, want) in mob.vel.into_iter().zip(expected) {
                assert!((actual - want).abs() < 0.00001, "{line} {:?}", mob.vel);
            }
            (
                mob.health,
                damage(&mob.equipment("chest")),
                damage(&mob.equipment("head")),
            )
        };
        assert!(
            (health - hp.parse::<f32>().unwrap()).abs() < 0.0001,
            "{line} got {health}"
        );
        assert_eq!(
            (body, hat),
            (chest.parse().unwrap(), helmet.parse().unwrap()),
            "{line}"
        );
        while left.try_recv().is_ok() {}
        while right.try_recv().is_ok() {}
    }
    assert_eq!(
        seen.len(),
        2 * SyncedRegistry::get("minecraft:damage_type")
            .unwrap()
            .entries
            .len()
    );
    assert_eq!(fatal, 8);
}

fn replay_fatal(fields: &[&str]) {
    let ["fatal", case, hp, key, packets, boots, ref rest @ ..] = *fields else {
        panic!("{fields:?}")
    };
    let (_dir, mut game, [mut left, mut right]) = arena();
    let kind = match case {
        "assist" | "creeper" | "fall" => DamageKind::Fall,
        "hidden" | "keep" => DamageKind::Cactus,
        _ => DamageKind::named(&format!("minecraft:{case}")).unwrap(),
    };
    for (rule, value) in [
        ("keep_inventory", case == "keep"),
        ("show_death_messages", case != "hidden"),
    ] {
        game.world
            .set_game_rule(find_rule(rule).unwrap(), RuleValue::Bool(value));
    }
    let attacker = Some((game.players[0].entity_id, game.players[0].position));
    if case == "creeper" {
        let pos = [8., 100., 4.];
        let slot = game
            .summon("minecraft:creeper", pos, Compound::new())
            .unwrap();
        let id = game.entities.mob(slot).id;
        game.hurt_from(1, DamageKind::PlayerExplosion, 1., Some((id, pos)));
        game.entities.remove_where(|_, candidate| candidate == slot);
        assert!(game.entities.by_id(id).is_none());
        game.players[1].vitals.last_fall_distance = 30.;
    } else if case == "assist" {
        game.hurt_from(1, DamageKind::PlayerAttack, 1., attacker);
        game.players[1].vitals.last_fall_distance = 30.;
    } else if !matches!(case, "keep" | "hidden") {
        game.players[1].inventory.set_slot(
            if case == "fall" { 36 } else { 45 },
            item("totem_of_undying"),
        );
    }
    let p = &mut game.players[1];
    p.inventory.set_slot(6, item("iron_chestplate"));
    p.inventory.set_slot(8, stack(boots));
    p.experience.level = 5;
    while left.try_recv().is_ok() {}
    while right.try_recv().is_ok() {}
    game.hurt(1, kind, 100.);
    let p = &game.players[1];
    assert_eq!(p.vitals.health, hp.parse::<f32>().unwrap(), "{case}");
    assert_eq!(p.vitals.last_damage, Some(kind));
    let mut screen = None;
    let mut pops = 0;
    while let Ok(body) = right.try_recv() {
        let mut r = Reader::new(&body);
        match r.varint().unwrap() {
            ids::PLAYER_COMBAT_KILL => {
                assert_eq!(r.varint().unwrap(), p.entity_id);
                let tag = glowberry_nbt::read_network(
                    r.bytes(r.remaining()).unwrap(),
                    glowberry_nbt::Limits::network(),
                )
                .unwrap();
                assert_eq!(
                    tag.as_compound()
                        .and_then(|c| c.str("translate"))
                        .unwrap_or("empty"),
                    key,
                    "{case}"
                );
                if case == "creeper" {
                    let args = tag.as_compound().unwrap().list("with").unwrap();
                    assert_eq!(
                        args[1].as_compound().unwrap().str("translate"),
                        Some("entity.minecraft.creeper")
                    );
                }
                screen = Some(tag);
            }
            ids::ENTITY_EVENT => {
                r.bytes(4).unwrap();
                if r.u8().unwrap() == 35 {
                    pops += 1;
                }
            }
            _ => {}
        }
    }
    assert_eq!(pops, usize::from(packets.contains("event:35")), "{case}");
    assert_eq!(screen.is_some(), key != "-");
    let mut announced = false;
    while let Ok(body) = left.try_recv() {
        let mut r = Reader::new(&body);
        if r.varint().unwrap() == ids::SYSTEM_CHAT {
            let text = glowberry_nbt::read_network(
                r.bytes(r.remaining() - 1).unwrap(),
                glowberry_nbt::Limits::network(),
            )
            .unwrap();
            if text
                .as_compound()
                .and_then(|c| c.str("translate"))
                .is_some_and(|k| k.starts_with("chat.type.advancement."))
            {
                continue;
            }
            assert_eq!(Some(text), screen);
            announced = true;
        }
    }
    assert_eq!(announced, screen.is_some() && case != "hidden");
    assert_eq!(
        p.experience.level,
        if case == "keep" || pops > 0 { 5 } else { 0 }
    );
    if pops > 0 {
        assert!(p.inventory.main_hand().is_empty() && p.inventory.off_hand().is_empty());
        assert!(p.death_location().is_none());
    }
    if case == "keep" {
        assert!(!p.inventory.slot(8).is_empty());
    }
    let mut actual: Vec<_> = p
        .effects
        .iter()
        .map(|e| format!("{}:{}:{}", e.id.name(), e.amplifier, e.duration))
        .collect();
    actual.extend(
        game.entities
            .slots()
            .filter(|s| s.pool() == crate::entity::ITEMS)
            .map(|s| game.entities.item(s).stack.item().name().to_owned()),
    );
    let xp: i32 = game
        .entities
        .orb_slots()
        .map(|s| {
            let o = game.entities.orb(s);
            o.points * o.count
        })
        .sum();
    actual.push(format!("xp={xp}"));
    actual.sort();
    let mut expected = rest.to_vec();
    expected.sort();
    assert_eq!(actual, expected, "{case}");
}

#[test]
fn both_hands_protect_in_order_and_consumption_survives_the_next_hit() {
    let (_dir, mut game, _clients) = arena();
    let totem = item("totem_of_undying");
    game.players[1].inventory.set_slot(36, totem.clone());
    game.players[1].inventory.set_slot(45, totem.clone());
    game.hurt(1, DamageKind::Fall, 100.);
    assert_eq!(game.players[1].vitals.health, 1.);
    assert!(game.players[1].inventory.main_hand().is_empty());
    assert_eq!(game.players[1].inventory.off_hand().item(), totem.item());
    game.players[1].vitals.invulnerable_ticks = 0;
    game.hurt(1, DamageKind::Campfire, 100.);
    assert_eq!(game.players[1].inventory.off_hand().item(), totem.item());
    game.hurt(1, DamageKind::Cactus, 100.);
    assert!(game.players[1].inventory.off_hand().is_empty());
    assert_eq!(game.players[1].vitals.health, 1.);
    game.kill(1);
    assert!(game.players[1].vitals.is_dead());

    let equipment = Compound::new().with("offhand", totem.to_nbt(|_| {}).unwrap());
    let slot = game
        .summon(
            "minecraft:pig",
            [8., 100., 8.],
            Compound::new().with("equipment", equipment),
        )
        .unwrap();
    game.damage_mob(slot, 100., "minecraft:cactus", None, 0, false);
    let pig = game.entities.mob(slot);
    assert_eq!(pig.health, 1.);
    assert!(pig.equipment("offhand").is_empty());
    assert_eq!(pig.effects.level("minecraft:regeneration"), 2);
    assert_eq!(pig.effects.absorption(), 8.);
}

#[test]
fn cramming_counts_other_entities_and_zero_disables_it() {
    let (_dir, mut game, _clients) = arena();
    let rule = find_rule("max_entity_cramming").unwrap();
    let pos = game.players[1].position;
    game.summon("minecraft:pig", pos, Compound::new()).unwrap();
    for limit in [0, 2, 1] {
        game.world.set_game_rule(rule, RuleValue::Int(limit));
        for _ in 0..128 {
            game.push_player_entities(1);
        }
        assert_eq!(
            game.players[1].vitals.last_damage,
            (limit == 1).then_some(DamageKind::Cramming)
        );
    }
}

#[test]
fn registered_enchantment_effects_match_vanilla() {
    use glowberry_data::enchantments::Sound as Cue;
    use glowberry_protocol::item::Enchantment;
    let Some(path) = std::env::var_os("GLOWBERRY_ENCHANTMENT_EFFECTS") else {
        return;
    };
    let dump = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, [mut rx, _other]) = arena();
    let gear = |base: &str, names: &[&str], level: u8| {
        let entries: Vec<_> = names
            .iter()
            .map(|name| Enchantment {
                id: SyncedRegistry::get("minecraft:enchantment")
                    .unwrap()
                    .id_of(&format!("minecraft:{name}"))
                    .unwrap() as i32,
                level,
            })
            .collect();
        enchantments::with_list(&item(base), false, &entries)
    };
    game.players[1].position[2] = 14.;
    let mut counts = [0; 9];
    for line in dump.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let number = |i: usize| fields[i].parse::<f32>().unwrap();
        let level = || fields[1].parse::<u8>().unwrap();
        match fields[0] {
            "gear" => {
                counts[0] += 1;
                let rod = gear("fishing_rod", &["lure", "luck_of_the_sea"], level());
                let bow = gear("crossbow", &["quick_charge", "piercing"], level());
                let spin = gear("trident", &["riptide"], level());
                let loyalty = gear("trident", &["loyalty"], level());
                for (stack, kind, i) in [
                    (&rod, ValueKind::FishingTimeReduction, 2),
                    (&rod, ValueKind::FishingLuckBonus, 3),
                    (&loyalty, ValueKind::Loyalty, 4),
                    (&spin, ValueKind::SpinStrength, 5),
                    (&bow, ValueKind::Piercing, 10),
                ] {
                    assert_eq!(
                        enchantments::projectile_value(stack, kind, 0.),
                        number(i),
                        "{line}"
                    );
                }
                for (stack, kind, i) in [
                    (&spin, Cue::Spin, 6),
                    (&bow, Cue::ChargeStart, 7),
                    (&bow, Cue::ChargeEnd, 9),
                ] {
                    assert_eq!(enchantments::sound(stack, kind, ""), Some(fields[i]));
                }
                assert_eq!(
                    enchantments::sound(&bow, Cue::ChargeMiddle, "default").is_some(),
                    fields[8] == "true"
                );
            }
            "melee" => {
                counts[1] += 1;
                let sword = gear("iron_sword", &["sweeping_edge"], level());
                let slot = if fields[2] == "mainhand" {
                    MAIN
                } else {
                    enchantments::OFF
                };
                assert_eq!(
                    enchantments::attribute_value(
                        &sword,
                        slot,
                        "minecraft:sweeping_damage_ratio",
                        0.
                    ) as f32,
                    number(3)
                );
                for (name, kind, base, i) in [
                    ("breach", ValueKind::ArmourEffectiveness, 0.8, 4),
                    ("density", ValueKind::SmashDamage, 0., 5),
                ] {
                    assert!(
                        (enchantments::modify(
                            &gear("mace", &[name], level()),
                            MAIN,
                            kind,
                            base,
                            Context::melee("minecraft:pig"),
                            None
                        ) - number(i))
                        .abs()
                            < 1e-6,
                        "{line}"
                    );
                }
            }
            "lunge" => {
                counts[2] += 1;
                let spear = gear("iron_spear", &["lunge"], level());
                let player = &mut game.players[0];
                player.pitch = 30.;
                player.vitals.food = number(2) as i32;
                player.vitals.exhaustion = 0.;
                player.inventory.set_slot(36, spear);
                player.update_attack_item(0);
                player.last_attack = None;
                while rx.try_recv().is_ok() {}
                game.jab(0);
                let player = &game.players[0];
                assert_eq!(
                    damage(player.inventory.main_hand()),
                    number(3) as i32,
                    "{line}"
                );
                assert_eq!(player.vitals.exhaustion, number(4));
                let expected = encode(&play::AddEntityMotion {
                    entity_id: player.entity_id,
                    impulse: [0., 0., fields[5].parse().unwrap()],
                });
                let mut sent = false;
                while let Ok(body) = rx.try_recv() {
                    if Reader::new(&body).varint().unwrap() == ids::ADD_ENTITY_MOTION {
                        assert_eq!(body, expected, "{line}");
                        sent = true;
                    }
                }
                assert_eq!(sent, number(5) != 0.);
            }
            "step" => {
                counts[3] += 1;
                game.players[0]
                    .inventory
                    .set_slot(8, gear("iron_boots", &["soul_speed"], 3));
                game.players[0].on_ground = fields[1] != "minecraft:air";
                game.world.set_block(
                    glowberry_protocol::packets::block::BlockPos::new(8, 99, 4),
                    glowberry_data::BlockId::from_name(fields[1])
                        .unwrap()
                        .default_state(),
                );
                game.tick_boots(0, true);
                let p = &game.players[0];
                for (name, base, i) in [
                    ("minecraft:movement_speed", p.walk_speed, 2),
                    ("minecraft:movement_efficiency", 0., 3),
                ] {
                    if let Some(id) = fields.get(i + 2) {
                        assert_eq!(
                            p.location_modifiers(name).next().map_or("-", |m| m.id),
                            *id,
                            "{line}"
                        );
                    }
                    let value = base
                        + p.location_modifiers(name)
                            .map(|m| m.amount as f32)
                            .sum::<f32>();
                    assert!((value - number(i)).abs() < 1e-6, "{line}");
                }
            }
            "stepmod" => {
                let modifier = game.players[0]
                    .location_modifiers("minecraft:movement_speed")
                    .next()
                    .unwrap();
                assert_eq!(modifier.id, fields[1]);
                assert_eq!(modifier.amount as f32, number(2));
                assert_eq!((modifier.operation, fields[3]), (0, "ADD_VALUE"));
            }
            "wear-roll" | "stationary" | "worn-still" => {
                let floor = glowberry_protocol::packets::block::BlockPos::new(8, 99, 4);
                game.world
                    .set_block(floor, glowberry_data::block::SOUL_SAND);
                let pos = game.players[0].position;
                let slot = game.summon("minecraft:pig", pos, Compound::new()).unwrap();
                let boots = gear("iron_boots", &["soul_speed"], 3);
                let mob = game.entities.mob_mut(slot);
                mob.on_ground = true;
                mob.equip_loot("feet", &boots);
                game.mob_boots(slot, pos);
                let damage = |game: &Game| {
                    super::super::survival::tool_damage(&game.entities.mob(slot).equipment("feet"))
                        .unwrap()
                        .0
                };
                if fields[0] == "wear-roll" {
                    let trials = fields[1].parse::<i32>().unwrap();
                    let mut extra = 0;
                    for _ in 0..trials {
                        if damage(&game) >= 100 {
                            game.entities.mob_mut(slot).equip_loot("feet", &boots);
                            game.mob_boots(slot, pos);
                        }
                        let before = damage(&game);
                        assert!(!game.wear_mob_armour(slot, 2, "feet", 1));
                        game.mob_boots(slot, pos);
                        extra += damage(&game) - before - 1;
                    }
                    // Independent 4% rolls in the two runs.
                    assert!(
                        (extra as f32 - number(2)).abs() < 0.025 * trials as f32,
                        "{line}: {extra}"
                    );
                    continue;
                }
                game.players[0].inventory.set_slot(8, boots);
                game.players[0].last_tick_position[0] -= 1.;
                game.tick_player_use(0);
                // Settle any wear caused by activating Soul Speed itself.
                while !crate::inventory::same_stack(
                    game.players[0].inventory.slot(8),
                    &game.players[0].sent_equipment[2],
                ) {
                    game.tick_player_use(0);
                }
                loop {
                    let before = damage(&game);
                    game.mob_boots(slot, pos);
                    if damage(&game) == before {
                        break;
                    }
                }
                game.world.set_block(floor, glowberry_data::block::STONE);
                if fields[0] == "worn-still" {
                    game.wear_equipment(0, 8, 1, 52);
                    assert!(!game.wear_mob_armour(slot, 2, "feet", 1));
                }
                game.tick_player_use(0);
                game.mob_boots(slot, pos);
                assert_eq!(
                    game.entities.mob(slot).effects.location_efficiency(),
                    number(1)
                );
                assert_eq!(
                    game.players[0]
                        .location_modifiers("minecraft:movement_efficiency")
                        .map(|m| m.amount as f32)
                        .sum::<f32>(),
                    number(1)
                );
            }
            "wearer" => {
                game.world.set_block(
                    glowberry_protocol::packets::block::BlockPos::new(8, 99, 4),
                    glowberry_data::block::SOUL_SAND,
                );
                let pos = game.players[0].position;
                let slot = game.summon("minecraft:pig", pos, Compound::new()).unwrap();
                let mob = game.entities.mob_mut(slot);
                mob.on_ground = true;
                mob.equip_loot("feet", &gear("iron_boots", &["soul_speed"], 3));
                game.mob_boots(slot, pos);
                let wearer = Living::Mob(slot);
                assert_eq!(
                    game.entities.mob(slot).effects.location_efficiency(),
                    number(1)
                );
                let bounds = wearer.bounds(&game);
                assert_eq!((bounds.max[0] - bounds.min[0]) as f32, number(2));
                assert_eq!(wearer.sound_source(&game), number(3) as i32);
            }
            "drift" => {
                let pos = [8.5, 99.875, 4.5];
                let slot = game.summon("minecraft:pig", pos, Compound::new()).unwrap();
                let mob = game.entities.mob_mut(slot);
                mob.on_ground = true;
                mob.vel = [0.1, -0.08, 0.];
                if fields[1] == "true" {
                    mob.equip_loot("feet", &gear("iron_boots", &["soul_speed"], 3));
                }
                game.mob_boots(slot, pos);
                let mob = game.entities.mob_mut(slot);
                mob.tick(&game.world, None, None, &mut game.rng);
                assert!(
                    (mob.vel[0] as f32 - number(2)).abs() < 1e-7,
                    "{line}: {:?}",
                    mob.vel
                );
            }
            "frost" => {
                let floor = glowberry_protocol::packets::block::BlockPos::new(8, 99, 4);
                game.world.set_block(floor, glowberry_data::block::WATER);
                game.players[0]
                    .inventory
                    .set_slot(8, gear("iron_boots", &["frost_walker"], 2));
                game.players[0].controls.vehicle = i32::from(fields[1] == "true");
                game.player_frost(0);
                assert_eq!(
                    game.world.block(floor).block() == glowberry_data::block::FROSTED_ICE.block(),
                    fields[2] == "true"
                );
            }
            "items" => {
                counts[4] += 1;
                let boots = gear("iron_boots", &["binding_curse", "vanishing_curse"], 1);
                for (i, action) in [(1, Action::Binding), (2, Action::Vanishing)] {
                    assert_eq!(
                        enchantments::enabled(&boots, enchantments::FEET, action),
                        fields[i] == "true"
                    );
                }
                for (i, ammo) in [(3, "arrow"), (4, "spectral_arrow")] {
                    let context = Context {
                        item: Some(item(ammo).item()),
                        ..Default::default()
                    };
                    assert_eq!(
                        enchantments::modify(
                            &gear("bow", &["infinity"], 1),
                            MAIN,
                            ValueKind::AmmoUse,
                            1.,
                            context,
                            None
                        ),
                        number(i)
                    );
                }
                for (i, name, kind) in [
                    (5, "silk_touch", ValueKind::BlockExperience),
                    (6, "mending", ValueKind::RepairWithXp),
                ] {
                    assert_eq!(
                        enchantments::modify(
                            &gear("iron_pickaxe", &[name], 1),
                            MAIN,
                            kind,
                            9.,
                            Context::default(),
                            None
                        ),
                        number(i)
                    );
                }
            }
            "attribute" => {
                counts[5] += 1;
                let mask = match fields[2] {
                    "mainhand" => MAIN,
                    "head" => enchantments::HEAD,
                    "chest" => enchantments::CHEST,
                    "legs" => enchantments::LEGS,
                    "feet" => enchantments::FEET,
                    _ => panic!("unexpected slot {line}"),
                };
                let stack = gear(
                    "iron_boots",
                    &[fields[1].trim_start_matches("minecraft:")],
                    2,
                );
                let values = enchantments::attributes(&stack, mask, fields[3]);
                assert_eq!(
                    values.as_slice(),
                    &[(
                        fields[4],
                        fields[6].parse().unwrap(),
                        fields[5].parse().unwrap()
                    )],
                    "{line}"
                );
            }
            "wear" => {
                counts[6] += 1;
                let tool = gear(
                    fields[1].trim_start_matches("minecraft:"),
                    &["unbreaking"],
                    3,
                );
                let worn = enchantments::durability(&tool, 60000, &mut game.rng);
                // Independent binomial draws, with a bound over eight standard deviations.
                assert!((worn - number(2) as i32).abs() < 1500, "{line}");
            }
            "hit" => {
                counts[7] += 1;
                let sword = gear("iron_sword", &["fire_aspect"], 2);
                let context = Context::melee("minecraft:pig");
                assert_eq!(enchantments::burn_seconds(&sword, context) * 20., number(1));
                assert_eq!(
                    enchantments::projectile_fire_ticks(&gear("bow", &["flame"], 1)) as f32,
                    number(2)
                );
                let bane = gear("iron_sword", &["bane_of_arthropods"], 2);
                let inflicted = enchantments::inflicted(
                    &bane,
                    Context::melee("minecraft:spider"),
                    &mut game.rng,
                );
                assert_eq!(inflicted[0].amplifier, number(3) as u8);
                assert!(enchantments::inflicted(&bane, context, &mut game.rng).is_empty());
                for (name, rank, kind, i) in [
                    ("looting", 3, ValueKind::EquipmentDrops, 4),
                    ("knockback", 2, ValueKind::Knockback, 5),
                ] {
                    assert_eq!(
                        enchantments::modify(
                            &gear("iron_sword", &[name], rank),
                            MAIN,
                            kind,
                            0.,
                            context,
                            None
                        ),
                        number(i)
                    );
                }
            }
            "thorns" => {
                counts[8] += 1;
                let chest = gear("iron_chestplate", &["thorns"], 10);
                assert_eq!(
                    enchantments::retaliation(
                        &chest,
                        enchantments::CHEST,
                        Context::default(),
                        &mut game.rng
                    )[0]
                    .1,
                    number(1) as u16
                );
            }
            _ => panic!("unknown enchantment recording {line}"),
        }
    }
    assert_eq!(counts, [3, 6, 6, 5, 1, 13, 2, 1, 1]);
}

#[test]
fn soul_speed_follows_the_wearer_and_stops_on_unequip() {
    use crate::game::bows::tests::enchanted;
    use glowberry_data::block;
    use glowberry_protocol::packets::block::BlockPos;

    let (_dir, mut game, [mut rx, _]) = arena();
    let boots = enchanted("iron_boots", "soul_speed", 3);
    game.world
        .set_block(BlockPos::new(8, 99, 4), block::SOUL_SOIL);
    let pos = game.players[0].position;
    let pig = game.summon("minecraft:pig", pos, Compound::new()).unwrap();
    let mob = game.entities.mob_mut(pig);
    mob.on_ground = true;
    let speed = mob.speed();
    mob.equip_loot("feet", &boots);
    game.mob_boots(pig, pos);
    assert!((game.entities.mob(pig).speed() - speed - 0.0615).abs() < 1e-6);
    game.entities.mob_mut(pig).vehicle = 1;
    game.mob_boots(pig, [7., 100., 4.]);
    assert_eq!(game.entities.mob(pig).speed(), speed);

    game.players[0].inventory.set_slot(8, boots);
    let soul = StaticRegistry::get("minecraft:particle_type")
        .unwrap()
        .id_of("minecraft:soul")
        .unwrap() as i32;
    while rx.try_recv().is_ok() {}
    for (tick, dx, expected) in [(4, 0.2, false), (5, 0.2, true), (10, 0., false)] {
        game.players[0].age = tick;
        game.players[0].known_movement = [dx, 0., 0.];
        game.tick_boots(0, false);
        let mut emitted = false;
        while let Ok(packet) = rx.try_recv() {
            let mut reader = Reader::new(&packet);
            if reader.varint().unwrap() == ids::LEVEL_PARTICLES && reader.varint().unwrap() == soul
            {
                emitted = true;
            }
        }
        assert_eq!(emitted, expected);
    }
    game.players[0].on_ground = false;
    game.players[0].inventory.set_slot(8, ItemStack::EMPTY);
    game.tick_boots(0, false);
    assert_eq!(game.players[0].location_groups, 0);
}

#[test]
fn armour_timing_matches_vanilla() {
    use crate::{
        entity::saved::StoredEntity,
        game::{commands, effects::Living},
    };
    let Some(path) = std::env::var_os("GLOWBERRY_ARMOUR_TIMING") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, _clients) = arena();
    let gear = "equipment:{chest:{id:netherite_chestplate},mainhand:{id:iron_sword}}";
    let who = "@e[tag=target,limit=1]";
    commands::console(&mut game, "time set midnight");
    assert_eq!(trace.lines().count(), 30);
    for line in trace.lines() {
        let mut fields = line.split_whitespace();
        let mode = fields.next().unwrap();
        let frozen = fields.next().unwrap() == "true";
        let age = fields.next().unwrap().parse::<usize>().unwrap();
        commands::console(&mut game, "tick unfreeze");
        let initial = if matches!(mode, "data" | "item") {
            String::new()
        } else {
            format!(",{gear}")
        };
        commands::console(
            &mut game,
            &format!("summon zombie 8 100 8 {{Tags:[target],NoAI:1b,NoGravity:1b{initial}}}"),
        );
        let slot = game.entities.at(0);
        if mode != "summon" {
            game.tick();
            game.tick();
        }
        match mode {
            "summon" => (),
            "item" => {
                commands::console(
                    &mut game,
                    &format!("item replace entity {who} armor.chest with netherite_chestplate"),
                );
                commands::console(
                    &mut game,
                    &format!("item replace entity {who} weapon.mainhand with iron_sword"),
                );
            }
            "data" => {
                commands::console(&mut game, &format!("data merge entity {who} {{{gear}}}"));
            }
            "remove" => {
                commands::console(
                    &mut game,
                    &format!("item replace entity {who} armor.chest with air"),
                );
            }
            "load" => {
                let tag = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
                let StoredEntity::Mob(mut restored) = StoredEntity::read_counting(
                    tag,
                    game.world.mob_registry(),
                    &mut Default::default(),
                )
                .unwrap() else {
                    panic!()
                };
                restored.id = game.entities.mob(slot).id;
                *game.entities.mob_mut(slot) = restored;
            }
            _ => panic!("{line}"),
        }
        if frozen {
            commands::console(&mut game, "tick freeze");
        }
        for _ in 0..age {
            game.tick();
        }
        for name in [
            "armor",
            "armor_toughness",
            "knockback_resistance",
            "attack_damage",
        ] {
            let actual = Living::Mob(slot)
                .attribute(&game, &format!("minecraft:{name}"))
                .unwrap();
            assert_eq!(
                actual as f32,
                fields.next().unwrap().parse::<f32>().unwrap(),
                "{name} {line}"
            );
        }
        let before = game.entities.mob(slot).health;
        commands::console(&mut game, &format!("damage {who} 8 minecraft:mob_attack"));
        assert_eq!(
            before - game.entities.mob(slot).health,
            fields.next().unwrap().parse::<f32>().unwrap(),
            "{line}"
        );
        game.entities.remove_where(|_, _| true);
    }
    game.world.shutdown();
}

#[test]
fn worn_matches_vanilla() {
    use crate::{block::dispenser::Target, entity::mob::vanilla::companions, game::commands};
    use glowberry_protocol::packets::block::BlockPos;
    let Some(path) = std::env::var_os("GLOWBERRY_WORN") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, _clients) = arena();
    commands::console(&mut game, "time set midnight");
    commands::console(&mut game, "fill 4 99 4 14 99 14 stone");
    let pos = [8.5, 100., 8.5];
    let mut rows = trace.lines();
    let check = |game: &mut Game, slot, name: &str, row: &str| {
        let fields: Vec<_> = row.split_whitespace().collect();
        let mob = game.entities.mob(slot);
        assert_eq!(
            i32::from(!mob.equipment(name).is_empty()),
            fields[1].parse::<i32>().unwrap(),
            "{row}"
        );
        if name == "chest" {
            assert_eq!(mob.health, fields[2].parse::<f32>().unwrap(), "{row}");
        }
        for value in &fields[fields.len() - 2..] {
            assert_eq!(
                Living::Mob(slot).attribute(game, "minecraft:armor"),
                value.parse().ok(),
                "{row}"
            );
            game.tick();
        }
    };
    for (kind, gear) in [("horse", "diamond_horse_armor"), ("wolf", "wolf_armor")] {
        let slot = game
            .summon(
                &format!("minecraft:{kind}"),
                pos,
                Compound::new().with("Tame", true).with("NoAI", true),
            )
            .unwrap();
        if kind == "wolf" {
            companions::tame(game.entities.mob_mut(slot), game.players[0].uuid);
        }
        let id = game.entities.mob(slot).id;
        game.tick();
        game.tick();
        for held in [gear, "shears"] {
            game.players[0].tracking.insert(id);
            game.players[0].position = [8.5, 100., 6.];
            game.players[0].inventory.set_slot(36, item(held));
            game.interact_mob(0, id, Hand::Main);
            check(&mut game, slot, "body", rows.next().unwrap());
        }
        game.entities.remove_where(|_, _| true);
    }
    let wolf = game.summon("minecraft:wolf", pos, Compound::new()).unwrap();
    let pet = game.entities.mob_mut(wolf);
    companions::tame(pet, game.players[0].uuid);
    let armour = item("wolf_armor");
    let remaining = i32::from(armour.item().max_damage().unwrap()) - 1;
    let damage = glowberry_protocol::item::ComponentType::from_name("minecraft:damage").unwrap();
    pet.equip_loot(
        "body",
        &armour.with_component(
            damage,
            Some(glowberry_protocol::item::Component::Integer(remaining)),
        ),
    );
    game.tick();
    assert!(game.damage_mob(wolf, 2., "minecraft:generic", None, 0, false));
    check(&mut game, wolf, "body", rows.next().unwrap());
    game.entities.remove_where(|_, _| true);
    while let Some(row) = rows.next() {
        let mode = row.split_whitespace().next().unwrap();
        let mut data = Compound::new()
            .with("CanPickUpLoot", true)
            .with("NoAI", true);
        let chest = item("diamond_chestplate").to_nbt(|_| {}).unwrap();
        if matches!(mode, "break" | "mixed-break" | "wall" | "fire") {
            data.insert("equipment", Compound::new().with("chest", chest.clone()));
        }
        if mode == "fire" {
            data.insert("Fire", 40i16);
        }
        let slot = game.summon("minecraft:zombie", pos, data).unwrap();
        if !matches!(mode, "wall" | "fire" | "enchants") {
            game.tick();
            game.tick();
        }
        if matches!(mode, "mixed" | "mixed-break") {
            commands::console(
                &mut game,
                "item replace entity @e[type=zombie,limit=1] armor.head with iron_helmet",
            );
        }
        match mode {
            "dispense" | "mixed" => {
                assert!(game.dispenser_target(
                    BlockPos::new(8, 100, 8),
                    Target::Equip,
                    &item("diamond_chestplate")
                ));
            }
            "pickup" => {
                game.summon("minecraft:item", pos, Compound::new().with("Item", chest))
                    .unwrap();
                game.tick();
            }
            "break" | "mixed-break" => assert!(game.wear_mob_armour(slot, 4, "chest", 1000)),
            "fire" => game.tick(),
            "wall" => {
                commands::console(&mut game, "setblock 8 101 8 stone");
                game.tick();
                commands::console(&mut game, "setblock 8 101 8 air");
            }
            "enchants" => {
                let gear = commands::saved_compound("{id:'minecraft:diamond_chestplate',components:{'minecraft:enchantments':{'minecraft:fire_protection':4,'minecraft:blast_protection':4}}}").unwrap();
                game.entities.mob_mut(slot).set_equipment(
                    "chest",
                    &ItemStack::from_nbt(&gear).unwrap(),
                    None,
                );
                for line in [row, rows.next().unwrap()] {
                    let fields: Vec<_> = line.split_whitespace().collect();
                    let mob = game.entities.mob_mut(slot);
                    for (ticks, expected) in [200, 21, 22, 23].into_iter().zip(&fields[1..5]) {
                        mob.fire = 0;
                        mob.ignite(ticks);
                        assert_eq!(mob.fire, expected.parse::<i16>().unwrap(), "{line}");
                    }
                    mob.fire = 0;
                    assert!(
                        (mob.enchanted_attribute("minecraft:explosion_knockback_resistance", 0.)
                            - fields[5].parse::<f64>().unwrap())
                        .abs()
                            < 1e-6,
                        "{line}"
                    );
                    game.tick();
                }
                break;
            }
            _ => panic!("{row}"),
        }
        check(&mut game, slot, "chest", row);
        game.entities.remove_where(|_, _| true);
    }
    check_hands_and_fire(&mut game, Some(&trace));
}

#[test]
fn worn_armour_waits_for_a_turn_but_breaks_at_once() {
    let (_dir, mut game, _clients) = arena();
    let slot = game
        .summon(
            "minecraft:zombie",
            [8.5, 100., 8.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    game.tick();
    let armour = |game: &Game| {
        Living::Mob(slot)
            .attribute(game, "minecraft:armor")
            .unwrap()
    };
    let bare = armour(&game);
    let gear = crate::game::commands::saved_compound(
        "{id:'minecraft:diamond_chestplate',components:{'minecraft:enchantments':{'minecraft:fire_protection':4}}}",
    )
    .unwrap();
    let gear = ItemStack::from_nbt(&gear).unwrap();
    let burn = |game: &mut Game| {
        let mob = game.entities.mob_mut(slot);
        mob.fire = 0;
        mob.ignite(21);
        std::mem::take(&mut mob.fire)
    };
    game.entities
        .mob_mut(slot)
        .set_equipment("chest", &gear, None);
    assert_eq!((armour(&game), burn(&mut game)), (bare, 21));
    game.tick();
    // Fire Protection IV leaves 8.4 ticks, which round up.
    assert_eq!((armour(&game), burn(&mut game)), (bare + 8., 9));

    // The helmet still waits when the chestplate breaks before the next turn.
    game.entities
        .mob_mut(slot)
        .set_equipment("head", &item("iron_helmet"), None);
    assert!(game.wear_mob_armour(slot, 4, "chest", 1000));
    assert_eq!(armour(&game), bare);
    game.tick();
    assert_eq!(armour(&game), bare + 2.);
    game.world.shutdown();
}

#[test]
fn hand_saddle_and_player_fire_timing() {
    let (_dir, mut game, _clients) = arena();
    check_hands_and_fire(&mut game, None);
    game.world.shutdown();
}

fn check_hands_and_fire(game: &mut Game, trace: Option<&str>) {
    let gear = |name: &str| {
        let data = crate::game::commands::saved_compound(&format!(
            "{{id:'minecraft:{name}',components:{{'minecraft:attribute_modifiers':[{{id:'test:gear',type:'minecraft:armor',amount:5.0d,operation:'add_value'}}]}}}}"
        )).unwrap();
        ItemStack::from_nbt(&data).unwrap()
    };
    let coat = crate::game::commands::saved_compound(
        "{id:'minecraft:diamond_chestplate',components:{'minecraft:enchantments':{'minecraft:fire_protection':4}}}",
    ).unwrap();
    game.players[0]
        .inventory
        .set_slot(6, ItemStack::from_nbt(&coat).unwrap());
    game.tick();
    let times = [200, 21, 22, 23].map(|ticks| {
        game.set_player_alight(0, ticks);
        std::mem::take(&mut game.players[0].projectile_fire)
    });
    assert_eq!(times, [80, 9, 9, 10]);
    if let Some(trace) = trace {
        assert_eq!(trace.lines().nth(14), Some("player 80 9 9 10"));
    }
    for mode in ["mainhand", "offhand", "totem", "saddle"] {
        let slot = game
            .summon(
                "minecraft:pig",
                [8.5, 100., 8.5],
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        let name = if mode == "totem" { "offhand" } else { mode };
        let saddle = mode == "saddle";
        if !saddle {
            game.entities
                .mob_mut(slot)
                .set_equipment(name, &gear("totem_of_undying"), None);
        }
        game.tick();
        game.tick();
        match mode {
            "saddle" => {
                crate::entity::riding::put_on_saddle(game.entities.mob_mut(slot), &gear("saddle"))
                    .unwrap();
            }
            "totem" => {
                game.damage_mob(slot, 100., "minecraft:generic", None, 0, false);
            }
            "mainhand" => game.entities.mob_mut(slot).hold(&ItemStack::default()),
            _ => game.entities.mob_mut(slot).strip([1]),
        }
        let count = game.entities.mob(slot).equipment(name).count();
        let armour = |game: &Game| {
            Living::Mob(slot)
                .attribute(game, "minecraft:armor")
                .unwrap()
        };
        let before = armour(game);
        game.tick();
        let after = armour(game);
        assert_eq!(
            (count, before, after),
            if saddle { (1, 0., 5.) } else { (0, 5., 0.) },
            "{mode}"
        );
        if let Some(trace) = trace {
            let row = format!("{mode} {count} {before:.1} {after:.1}");
            assert!(trace.lines().any(|line| line == row), "{row}");
        }
        game.entities.remove_where(|_, _| true);
    }
}

#[test]
fn sharpness_hits_the_pig_beside_the_target() {
    let (_dir, mut game, _clients) = arena();
    let pig = game
        .summon("minecraft:pig", [9., 100., 6.], Compound::new())
        .unwrap();
    let sword = crate::game::bows::tests::enchanted("diamond_sword", "sharpness", 5);
    game.players[0].inventory.set_slot(36, sword);
    game.players[0].update_attack_item(0);
    game.attack(0, game.players[1].entity_id);
    assert_eq!(game.entities.mob(pig).health, 6.);
    game.world.shutdown();
}

#[test]
fn sweeps_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_SWEEP_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    assert_eq!(trace.lines().count(), 12);
    for line in trace.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let [name, ticks, weapon, thorns, rest @ ..] = fields.as_slice() else {
            panic!("{line}")
        };
        let (_dir, mut game, [_, mut observer]) = arena();
        let a = &mut game.players[0];
        a.inventory.set_slot(36, stack(weapon));
        a.update_attack_item(game.ticks - ticks.parse::<u64>().unwrap());
        a.on_ground = *name != "critical";
        a.vitals.fall_distance = if a.on_ground { 0. } else { 1. };
        game.players[1].position[0] = 9.;
        game.players[1].projectile_fire = -20;
        let mut attributes = Compound::new();
        attributes::change(
            &mut attributes,
            "minecraft:max_health",
            20.,
            attributes::Change::Base(100.),
        );
        game.players[1].attributes = Some(Box::new(attributes));
        game.players[1].vitals.health = 100.;
        let targets = [
            ("minecraft:pig", 8., 6.),
            ("minecraft:skeleton", 7., 6.),
            ("minecraft:spider", 8., 6.8),
            ("minecraft:cod", 8., 5.2),
        ]
        .map(|(kind, x, z)| {
            let slot = game
                .summon(kind, [x, 100., z], Compound::new().with("NoAI", true))
                .unwrap();
            let mob = game.entities.mob_mut(slot);
            mob.set_attribute("minecraft:max_health", 100.);
            mob.health = 100.;
            mob.on_ground = true;
            game.players[0].tracking.insert(mob.id);
            slot
        });
        if *name == "thorns" {
            let spikes = crate::game::bows::tests::enchanted("iron_chestplate", "thorns", 10);
            game.entities
                .mob_mut(targets[1])
                .set_equipment("chest", &spikes, None);
        }
        let id = if *name == "player" {
            game.players[1].entity_id
        } else {
            game.entities.mob(targets[0]).id
        };
        game.attack(0, id);
        assert_eq!(
            game.players[0].vitals.health < 20.,
            *thorns == "true",
            "{line}"
        );
        let (sent, rest) = rest.split_last().unwrap();
        assert_eq!(rest.len(), 15);
        for (i, row) in rest.as_chunks::<3>().0.iter().enumerate() {
            let (hp, fire, v) = if i == 4 {
                let b = &game.players[1];
                (b.vitals.health, b.projectile_fire, b.motion.velocity())
            } else {
                let mob = game.entities.mob(targets[i]);
                (mob.health, mob.fire, mob.vel)
            };
            assert_eq!(hp, row[0].parse::<f32>().unwrap(), "{name} {i}");
            assert_eq!(fire, row[1].parse::<i16>().unwrap(), "{name} {i}");
            if i == 4 && *name == "player" {
                let packet = encode(&play::SetEntityMotion {
                    entity_id: id,
                    velocity: vector(sent.strip_prefix("motion:").unwrap()),
                });
                assert!(std::iter::from_fn(|| observer.try_recv().ok()).any(|body| body == packet));
            }
            for (actual, expected) in v.into_iter().zip(vector(row[2])) {
                assert!(
                    (actual - expected).abs() < 1e-5,
                    "{name} {i}: {actual} != {expected}"
                );
            }
        }
        game.world.shutdown();
    }
}

#[test]
fn player_snapshot_tracks_gliding_and_portal_delay() {
    let (_dir, mut game, _clients) = arena();
    let conn = game.players[0].conn;
    game.tick();
    let data = game.snapshot_player(conn).unwrap();
    assert_eq!(data.short("Fire"), Some(-20));
    assert_eq!(data.int("PortalCooldown"), Some(0));
    assert_eq!(data.byte("FallFlying"), Some(0));
    game.players[0].portal_cooldown = 17;
    game.players[0].inventory.set_slot(6, item("elytra"));
    game.players[0].on_ground = false;
    game.start_gliding(0);
    let data = game.snapshot_player(conn).unwrap();
    assert_eq!(data.int("PortalCooldown"), Some(17));
    assert_eq!(data.byte("FallFlying"), Some(1));
    game.world.shutdown();
}

#[test]
fn both_listeners_get_the_mace_impact() {
    let (_dir, mut game, mut clients) = arena();
    let a = &mut game.players[0];
    a.inventory.set_slot(36, item("mace"));
    a.update_attack_item(0);
    a.on_ground = false;
    a.vitals.fall_distance = 5.;
    game.attack(0, game.players[1].entity_id);
    for client in &mut clients {
        let mut impacts = Vec::new();
        while let Ok(bytes) = client.try_recv() {
            let mut r = Reader::new(&bytes);
            if r.varint().unwrap() == ids::LEVEL_EVENT
                && i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap()) == 2013
            {
                impacts.push((
                    r.i64().unwrap(),
                    i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap()),
                ));
            }
        }
        assert_eq!(
            impacts,
            [(
                glowberry_protocol::packets::block::BlockPos::new(8, 99, 6).packed(),
                750
            )]
        );
    }
    game.world.shutdown();
}

#[test]
fn player_fields_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_FIELD_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    assert_eq!(trace.lines().count(), 5);
    for line in trace.lines() {
        let (state, text) = line.split_once(' ').unwrap();
        let expected = crate::game::commands::saved_compound(text).unwrap();
        let (_dir, mut game, _clients) = arena();
        let p = &mut game.players[0];
        p.previous_game_mode = Some(GameMode::Creative);
        p.projectile_fire = -20;
        let conn = p.conn;
        match state {
            "rest" => {}
            "glide" => {
                p.inventory.set_slot(6, item("elytra"));
                p.on_ground = false;
                game.start_gliding(0);
            }
            "ride" => {
                let pig = game
                    .summon("minecraft:pig", [8., 100., 4.], Compound::new())
                    .unwrap();
                game.board_player(0, game.entities.mob(pig).id);
            }
            "sleep" => {
                p.sleep.bed = Some(glowberry_protocol::packets::block::BlockPos::new(8, 100, 8))
            }
            "burn" => {
                p.projectile_fire = 80;
                p.portal_cooldown = 17;
            }
            _ => panic!("{line}"),
        }
        let actual = game.snapshot_player(conn).unwrap();
        for (key, value) in expected.iter() {
            let got = actual
                .get(key)
                .unwrap_or_else(|| panic!("{state}: missing {key}"));
            assert_eq!(
                std::mem::discriminant(value),
                std::mem::discriminant(got),
                "{state} {key}"
            );
            if matches!(
                key,
                "Fire"
                    | "PortalCooldown"
                    | "FallFlying"
                    | "Invulnerable"
                    | "equipment"
                    | "SleepTimer"
                    | "sleeping_pos"
                    | "Brain"
                    | "Score"
                    | "spawn_extra_particles_on_fall"
                    | "current_impulse_context_reset_grace_time"
                    | "post_effects"
            ) {
                assert_eq!(value, got, "{state} {key}");
            }
        }
        for entry in expected.list("attributes").unwrap() {
            let name = entry.as_compound().unwrap().str("id").unwrap();
            assert_eq!(
                attributes::entry(Some(&actual), name),
                entry.as_compound(),
                "{state} {name}"
            );
        }
        game.world.shutdown();
    }
}

#[test]
fn burn_edge_water_arrives_after_damage() {
    let (_dir, mut game, _clients) = arena();
    game.set_player_alight(0, 300);
    game.world
        .set_block(BlockPos::new(8, 100, 4), glowberry_data::block::WATER);
    game.tick();
    assert_eq!(game.players[0].vitals.health, 19.);
    assert_eq!(game.players[0].projectile_fire, -20);
    game.world.shutdown();
}

#[test]
fn burn_edge_respawn_clears_the_old_pose() {
    let (_dir, mut game, _clients) = arena();
    game.players[0].motion.start_swimming();
    game.players[0].motion.set_flames(true);
    game.kill(0);
    game.finish_respawn(0, game.dimension(), [8., 100., 4.], [0.; 2]);
    assert_eq!(game.players[0].shared_flags() & 0x11, 0);
    game.world.shutdown();
}

#[test]
fn burn_edge_lethal_contact() {
    let (_dir, mut game, _clients) = arena();
    game.players[0].vitals.health = 1.;
    game.players[0].position = [8.99, 100., 8.5];
    game.world
        .set_block(BlockPos::new(8, 100, 8), glowberry_data::block::FIRE);
    game.world
        .set_block(BlockPos::new(9, 100, 8), glowberry_data::block::LAVA);
    game.tick_player_contact(0);
    assert!(game.players[0].vitals.is_dead());
    assert_eq!(game.players[0].projectile_fire, -20);
    game.world.shutdown();
}

#[test]
fn burn_edge_death_extinguishes_before_respawn() {
    let (_dir, mut game, _clients) = arena();
    game.players[0].vitals.health = 1.;
    game.set_player_alight(0, 100);
    game.tick_player_projectiles(0);
    assert!(game.players[0].vitals.is_dead());
    assert_eq!(game.players[0].projectile_fire, -20);
    assert!(!game.players[0].motion.flames());
    game.world.shutdown();
}

#[test]
fn burn_edges_match_vanilla() {
    use crate::{
        entity::projectile::{SPLASH, Thrown},
        game::{fireballs::Impact, potions::tests::launch},
    };
    use glowberry_data::block;
    use std::fmt::Write;
    let Some(path) = std::env::var_os("GLOWBERRY_BURN_EDGES_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, [_actor, mut watcher]) = arena();
    let mut got = String::new();
    game.players[1].game_mode = GameMode::Spectator;
    game.players[1].position = [9., 100., 8.];
    game.tick_player_projectiles(1);
    writeln!(got, "idle {}", game.players[1].projectile_fire).unwrap();
    let at = BlockPos::new(8, 100, 8);
    let pos = [8.5, 100., 8.5];
    game.world.set_block(at, block::FIRE);
    // A fresh body enters fire without a dry tick first.
    game.world
        .set_block(BlockPos::new(8, 99, 8), block::SOUL_SOIL);
    game.players[0].position = pos;
    for trial in ["join", "splash", "death", "respawn", "spectator"] {
        match trial {
            "splash" => {
                let stack = crate::game::commands::saved_compound(
                    "{id:'minecraft:splash_potion',components:{'minecraft:potion_contents':{potion:'minecraft:water'}}}",
                ).unwrap();
                let bottle = launch(
                    &mut game,
                    &SPLASH,
                    [11., 100., 8.],
                    ItemStack::from_nbt(&stack).unwrap(),
                );
                game.shatter_potion(bottle, Thrown::Splash, Impact::Air);
            }
            "death" => {
                game.players[0].vitals.health = 1.;
                game.players[0].vitals.invulnerable_ticks = 0;
                game.players[0].projectile_fire = 100;
                game.world.set_block(at, block::LAVA);
            }
            "respawn" => {
                game.finish_respawn(0, game.dimension(), pos, [0.; 2]);
                game.world.set_block(at, block::FIRE);
            }
            "spectator" => game.players[0].game_mode = GameMode::Spectator,
            _ => {}
        }
        let before = game.players[0].projectile_fire;
        game.tick();
        let p = &game.players[0];
        writeln!(
            got,
            "{trial} {before} {} {} {:.1}",
            p.projectile_fire,
            p.motion.flames(),
            p.vitals.health
        )
        .unwrap();
        if trial == "death" {
            game.world.set_block(at, block::WATER);
            while watcher.try_recv().is_ok() {}
            game.tick();
            let splash = std::iter::from_fn(|| watcher.try_recv().ok()).any(|packet| {
                let mut r = Reader::new(&packet);
                r.varint().unwrap() == ids::SOUND
                    && SoundEventId((r.varint().unwrap() - 1) as u16).name()
                        == "minecraft:entity.player.splash"
            });
            writeln!(got, "corpse {splash}").unwrap();
        }
    }
    game.world.shutdown();
    let (_dir, mut game, _clients) = arena();
    game.players[1].position = [8.99, 100., 8.5];
    game.players[1].vitals.health = 1.;
    game.world.set_block(at, block::FIRE);
    game.world.set_block(BlockPos::new(9, 100, 8), block::LAVA);
    game.tick_player_contact(1);
    let mixed = &game.players[1];
    writeln!(
        got,
        "mixed {} {:.1}",
        mixed.projectile_fire, mixed.vitals.health
    )
    .unwrap();
    game.players[0].game_mode = GameMode::Creative;
    let sword = crate::game::bows::tests::enchanted("diamond_sword", "fire_aspect", 2);
    game.players[0].inventory.set_slot(36, sword);
    game.players[0].update_attack_item(0);
    let pig = game
        .summon("minecraft:pig", [8., 100., 6.], Compound::new())
        .unwrap();
    let stand = game
        .summon("minecraft:armor_stand", [9., 100., 6.], Compound::new())
        .unwrap();
    game.players[0].tracking.insert(game.entities.mob(pig).id);
    game.attack(0, game.entities.mob(pig).id);
    let stand = game.entities.stand(stand);
    writeln!(
        got,
        "stand {} {} {}",
        stand.removed(),
        stand.fire,
        game.entities.mob(pig).fire
    )
    .unwrap();
    assert_eq!(got, trace);
    game.world.shutdown();
}

#[test]
fn direct_hit_sends_knockback_without_replacing_motion() {
    let (_dir, mut game, [_, mut bob]) = arena();
    let b = &mut game.players[1];
    let id = b.entity_id;
    b.nudge([0.25, -0.125, 0.]);
    b.on_ground = false;
    game.attack(0, id);
    let expected = encode(&play::SetEntityMotion {
        entity_id: id,
        velocity: [0., 0., 0.4_f32.into()],
    });
    assert!(std::iter::from_fn(|| bob.try_recv().ok()).any(|body| body == expected));
    assert_eq!(game.players[1].motion.velocity(), [0.25, -0.125, 0.]);
    game.shutdown();
}

#[test]
fn hit_motion_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_HIT_MOTION") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let rows = trace.lines().collect::<Vec<_>>();
    assert_eq!(rows.len(), 18 * 6);
    for sample in rows.as_chunks::<6>().0 {
        let fields = sample[0].split_whitespace().collect::<Vec<_>>();
        let [hit, pose, "-1", _, before, _] = fields[..] else {
            panic!("{}", sample[0])
        };
        let after = sample[1].split_whitespace().collect::<Vec<_>>();
        assert!(after[3].parse::<f32>().unwrap() < 100., "{}", sample[1]);
        if !matches!(hit, "direct" | "smash") {
            assert_ne!(before, after[4], "{}", sample[1]);
            continue;
        }
        let (_dir, mut game, _clients) = arena();
        game.world
            .set_block(BlockPos::new(9, 99, 6), glowberry_data::block::STONE);
        let a = &mut game.players[0];
        a.inventory.set_slot(
            36,
            item(if hit == "smash" {
                "mace"
            } else {
                "diamond_sword"
            }),
        );
        a.update_attack_item(50);
        if hit == "smash" {
            a.on_ground = false;
            a.vitals.fall_distance = 5.;
        }
        let b = &mut game.players[1];
        b.position[0] = 9.;
        b.on_ground = pose != "air";
        if !b.on_ground {
            b.position[1] += 0.5;
        }
        let mut attributes = Compound::new();
        attributes::change(
            &mut attributes,
            "minecraft:max_health",
            20.,
            attributes::Change::Base(100.),
        );
        b.attributes = Some(Box::new(attributes));
        b.vitals.health = 100.;
        b.nudge(vector(before));
        let id = b.entity_id;
        game.attack(0, id);
        assert_eq!(
            game.players[1].vitals.health,
            after[3].parse::<f32>().unwrap(),
            "{}",
            sample[1]
        );
        for (tick, row) in sample[1..].iter().enumerate() {
            if tick != 0 {
                // Feed back the fall between ticks as a moving client would.
                let y = game.players[1].position[1] + game.players[1].motion.velocity()[1];
                game.tick_movement(1);
                game.players[1].position[1] = y.max(100.);
            }
            let velocity = game.players[1].motion.velocity();
            let recorded = row.split_whitespace().nth(4).unwrap();
            let [x, y, z] = velocity;
            assert_eq!(format!("{x:.5},{y:.5},{z:.5}"), recorded, "{row}");
        }
        game.shutdown();
    }
}
