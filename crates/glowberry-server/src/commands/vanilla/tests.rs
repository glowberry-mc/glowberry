use bytes::Bytes;
use glowberry_data::SyncedRegistry;

use super::*;
use crate::{
    game::entity_chunks::tests::{join_probe, load, open_game},
    net::play_channel,
    world::chunk::ChunkPos,
};

fn operator() -> (tempfile::TempDir, Game) {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    join_probe(&mut game, [0.5, -60.0, 0.5]);
    let player = &game.players[0];
    game.shared
        .admin
        .write()
        .unwrap()
        .op(player.uuid, player.name.clone());
    (dir, game)
}

fn run(game: &mut Game, command: &str, expected: Text) -> Vec<Bytes> {
    let (out, mut packets) = play_channel();
    game.players[0].out = out;
    execute(game, 0, command);
    let packets: Vec<_> = std::iter::from_fn(|| packets.try_recv().ok()).collect();
    let message = encode(&play::SystemChat {
        text: &expected,
        overlay: false,
    });
    assert!(
        packets.contains(&message),
        "{command} did not send {expected:?}: {packets:?}"
    );
    packets
}

#[test]
fn kill_pigs_sends_death_and_drops_loot_once() {
    let (_dir, mut game) = operator();
    execute(&mut game, 0, "summon pig");
    execute(&mut game, 0, "summon pig ~ ~ ~1 {Invulnerable:1b}");
    execute(&mut game, 0, "summon zombie");
    let pigs = [game.entities.at(0), game.entities.at(1)];
    let zombie = game.entities.at(2);
    let id = game.entities.mob(pigs[0]).id;
    game.players[0].tracking.insert(id);

    let packets = run(
        &mut game,
        "kill @e[type=pig]",
        Text::translate("commands.kill.success.multiple", [2.into()]),
    );
    assert!(
        pigs.iter()
            .all(|&slot| game.entities.mob(slot).health == 0.0)
    );
    assert!(game.entities.mob(zombie).health > 0.0);
    assert!(!game.players[0].vitals.is_dead());
    let damage = encode(&play::DamageEvent {
        entity_id: id,
        source_type: SyncedRegistry::get("minecraft:damage_type")
            .unwrap()
            .id_of("minecraft:generic_kill")
            .unwrap() as i32,
        source_cause_id: None,
        source_direct_id: None,
        source_position: None,
    });
    let death = encode(&play::EntityEvent {
        entity_id: id,
        event: 3,
    });
    let hit = packets.iter().position(|p| *p == damage).unwrap();
    assert!(packets[hit + 1..].contains(&death));

    run(
        &mut game,
        "kill @e[type=pig]",
        Text::default()
            .color("red")
            .append(Text::translate("argument.entity.notfound.entity", [])),
    );
    assert_eq!(game.entities.slots().count(), 2);
    for slot in game.entities.slots() {
        assert_eq!(
            game.entities.item(slot).stack.item().name(),
            "minecraft:porkchop"
        );
    }
    assert_eq!(game.entities.orb_slots().count(), 0);
    game.world.shutdown();
}

#[test]
fn kill_by_uuid_preserves_credit_for_a_recent_player_hit() {
    let (_dir, mut game) = operator();
    execute(&mut game, 0, "summon pig ~ ~ ~2");
    let pig = game.entities.at(0);
    let uuid = game.entities.mob(pig).uuid;
    let attacker = (game.players[0].entity_id, game.players[0].position);
    game.damage_mob(
        pig,
        1.0,
        "minecraft:player_attack",
        Some(attacker),
        0,
        false,
    );
    run(
        &mut game,
        &format!("kill {uuid}"),
        Text::translate(
            "commands.kill.success.single",
            [Text::translate("entity.minecraft.pig", []).into()],
        ),
    );
    let xp: i32 = game
        .entities
        .orb_slots()
        .map(|slot| {
            let orb = game.entities.orb(slot);
            orb.points * orb.count
        })
        .sum();
    assert!((1..=3).contains(&xp));
    game.world.shutdown();
}

#[test]
fn kill_all_removes_the_original_entities_and_leaves_new_drops() {
    let (_dir, mut game) = operator();
    for kind in [
        "pig",
        "experience_orb",
        "arrow",
        "fireball",
        "small_fireball",
        "ice_ball",
        "falling_block",
        "tnt",
    ] {
        execute(&mut game, 0, &format!("summon {kind}"));
    }
    execute(
        &mut game,
        0,
        r#"summon item ~ ~ ~ {Item:{id:"minecraft:stone",count:1}}"#,
    );
    assert_eq!(game.entities.len(), 9);
    let arrow = game.entities.arrow(game.entities.at(2)).id;
    game.players[0].tracking.insert(arrow);
    let packets = run(
        &mut game,
        "kill @e",
        Text::translate("commands.kill.success.multiple", [10.into()]),
    );
    assert!(game.players[0].vitals.is_dead());
    assert!(packets.contains(&encode(&play::RemoveEntities(&[arrow]))));
    assert_eq!(game.entities.len(), 2);
    assert_eq!(game.entities.mob(game.entities.at(0)).health, 0.0);
    assert_eq!(
        game.entities.item(game.entities.at(1)).stack.item().name(),
        "minecraft:porkchop"
    );
    game.world.shutdown();
}

#[test]
fn kill_limits_the_combined_selection_and_respects_distance_across_dimensions() {
    let (_dir, mut game) = operator();
    execute(&mut game, 0, "summon pig ~ ~ ~5");
    execute(&mut game, 0, "summon arrow ~ ~ ~2");
    game.enter(Dimension::End);
    game.summon(
        "minecraft:pig",
        [0.5, 64.0, 0.5],
        glowberry_nbt::Compound::new().with("CustomName", "Rose"),
    )
    .unwrap();
    game.enter(Dimension::Overworld);

    run(
        &mut game,
        "kill @e[type=!player,sort=nearest,limit=1]",
        Text::translate(
            "commands.kill.success.single",
            [Text::translate("entity.minecraft.arrow", []).into()],
        ),
    );
    assert_eq!(game.entities.len(), 1);
    run(
        &mut game,
        "kill @e[type=pig,distance=0..]",
        Text::translate(
            "commands.kill.success.single",
            [Text::translate("entity.minecraft.pig", []).into()],
        ),
    );
    run(
        &mut game,
        "kill @e[type=minecraft:pig,name=Rose]",
        Text::translate("commands.kill.success.single", [Text::plain("Rose").into()]),
    );
    assert_eq!(game.dimension(), Dimension::Overworld);
    game.enter(Dimension::End);
    assert_eq!(game.entities.mob(game.entities.at(0)).health, 0.0);
    game.shutdown();
}

#[test]
fn kill_without_mob_drops_still_splits_cubes_after_twenty_ticks() {
    let (_dir, mut game) = operator();
    load(&mut game, ChunkPos { x: 0, z: 0 });
    execute(&mut game, 0, "difficulty normal");
    execute(&mut game, 0, "gamerule mob_drops false");
    execute(&mut game, 0, "summon pig");
    execute(&mut game, 0, "summon magma_cube ~3 ~ ~3 {Size:3}");
    run(
        &mut game,
        "kill @e[name=Pig]",
        Text::translate(
            "commands.kill.success.single",
            [Text::translate("entity.minecraft.pig", []).into()],
        ),
    );
    run(
        &mut game,
        r#"kill @e[name="Magma Cube"]"#,
        Text::translate(
            "commands.kill.success.single",
            [Text::translate("entity.minecraft.magma_cube", []).into()],
        ),
    );
    for _ in 0..19 {
        game.tick_entities();
        game.sweep_entities();
    }
    assert_eq!(game.entities.len(), 2);
    assert!(
        game.entities
            .mob_slots()
            .all(|slot| game.entities.mob(slot).death_ticks == 19)
    );
    game.tick_entities();
    game.sweep_entities();
    assert!((2..=4).contains(&game.entities.len()));
    for slot in game.entities.all_slots() {
        let child = game.entities.mob(slot);
        assert_eq!(child.type_id.name(), "minecraft:magma_cube");
        assert!(child.health > 0.0);
    }
    game.world.shutdown();
}
