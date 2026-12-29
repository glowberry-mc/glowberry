use super::*;
use crate::world::wait::Wait;
use crate::{
    game::entity_chunks::tests::{load, open_game},
    net::OutboundReceiver,
    world::chunk::ChunkPos,
};
use glowberry_data::packets::play::clientbound as id;
use glowberry_protocol::Reader;

const KINDS: [&str; 10] = [
    "armor_stand",
    "pig",
    "item",
    "oak_boat",
    "minecart",
    "arrow",
    "tnt",
    "experience_orb",
    "painting",
    "item_frame",
];

fn console(game: &mut Game, command: &str) {
    dispatch(game, Sender::Console, command, 4);
    game.enter(Dimension::Overworld);
}

fn summon(game: &mut Game, kind: &str, nbt: &str) {
    console(
        game,
        &format!(
            "summon {kind} 4.5 -60 4.5 {{NoAI:1b,NoGravity:1b,Tags:[moved],Motion:[1d,1d,1d]{nbt}}}"
        ),
    );
}

fn watcher(game: &mut Game) -> OutboundReceiver {
    let (out, packets) = crate::net::play_channel();
    game.join(
        crate::game::Joining {
            conn: 1,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: Uuid::from_u128(1),
            name: "Alice".to_owned(),
            properties: Vec::new(),
            client: Default::default(),
            out,
        },
        Ok(None),
    );
    game.players[0].game_mode = crate::game::GameMode::Spectator;
    game.teleport_player(0, [0.5, -60., 0.5], [0.; 2], [false; 5]);
    packets
}

/// The ids of the packets sent since the last time.
fn kinds_sent(packets: &mut OutboundReceiver) -> Vec<i32> {
    std::iter::from_fn(|| packets.try_recv().ok())
        .map(|packet| Reader::new(&packet).varint().unwrap())
        .collect()
}

fn slots(game: &Game) -> Vec<crate::entity::Slot> {
    game.entities.all_slots().collect()
}

#[test]
fn summoned_lightning_is_selectable_until_its_last_flash() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "forceload add 0 0");
    console(&mut game, "summon lightning_bolt 10 30 10 {Tags:[b]}");
    console(&mut game, "tag @e[type=lightning_bolt,tag=b] add check");
    console(&mut game, "tp @e[tag=check] 12 32 11");
    console(
        &mut game,
        "data merge entity @e[tag=check,limit=1] {Glowing:1b}",
    );
    let slot = slots(&game)[0];
    let (id, _, pos) = game.entities.identity(slot);
    assert_eq!(pos, [12.5, 32., 11.5]);
    assert_eq!(
        game.entities.snapshot_data(slot).unwrap().bool("Glowing"),
        Some(true)
    );
    assert!(game.entities.snapshot(slot).is_none());
    for tick in 1..=40 {
        game.tick();
        game.enter(Dimension::Overworld);
        if game.entities.by_id(id).is_none() {
            assert!(tick >= 5);
            return;
        }
        assert_eq!(game.bolts[0].position, pos);
    }
    panic!("bolt survived all its flashes");
}

#[test]
fn commands_move_a_restored_fence_knot_and_its_lead() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "forceload add 0 0");
    console(&mut game, "setblock 4 -60 4 oak_fence");
    console(&mut game, "summon cow 3 -60 4 {NoAI:1b,leash:[I;4,-60,4]}");
    game.tick();
    console(&mut game, "tag @e[type=leash_knot] add tied");
    console(
        &mut game,
        "data merge entity @e[tag=tied,limit=1] {Glowing:1b}",
    );
    console(&mut game, "tp @e[tag=tied,nbt={Glowing:1b}] 6 -60 4");
    let cow = game.entities.mob_slots().next().unwrap();
    let data = game.entities.snapshot_data(cow).unwrap();
    assert_eq!(data.int_array("leash"), Some([6, -60, 4].as_slice()));
}

#[test]
fn a_piston_breaks_the_first_shared_knot_before_the_lead_drops() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for command in [
        "forceload add 0 0",
        "setblock 4 -60 4 oak_fence",
        "summon leash_knot 4 -60 4",
        "summon leash_knot 4 -60 4",
        "summon cow 4 -60 7 {NoAI:1b,leash:[I;4,-60,4]}",
        "setblock 3 -60 4 piston[facing=east]",
    ] {
        console(&mut game, command);
    }
    game.tick();
    game.enter(Dimension::Overworld);
    let first = game.entities.knots().next().unwrap().id;
    assert_eq!(game.entities.links.leads[0].holder, first);
    console(&mut game, "setblock 2 -60 4 redstone_block");
    game.tick();
    game.enter(Dimension::Overworld);
    assert_eq!(game.entities.knots().count(), 0);
    assert_eq!(game.entities.links.leads.len(), 1);
    game.tick();
    game.enter(Dimension::Overworld);
    assert!(game.entities.links.leads.is_empty());
}

#[test]
fn a_summoned_knot_follows_its_block_until_the_support_check() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "gamerule spawn_mobs false");
    console(&mut game, "forceload add 0 0");
    console(
        &mut game,
        "summon leash_knot 4 -60 4 {Tags:[k],block_pos:[I;9,-60,6]}",
    );
    let slot = slots(&game)[0];
    let (id, _, pos) = game.entities.identity(slot);
    assert_eq!(pos, [4.5, -59.625, 4.5]);
    assert!(!game.entities.carries(slot));
    assert_eq!(game.entities.eye_height(slot), 0.0625);
    assert!(game.entities.snapshot_data(slot).is_some());
    assert!(game.entities.snapshot(slot).is_none());
    console(&mut game, "tp @e[tag=k] 5.3 -58.2 7.8");
    for _ in 0..100 {
        game.tick();
        game.enter(Dimension::Overworld);
    }
    assert_eq!(
        game.entities.identity(game.entities.by_id(id).unwrap()).2,
        [5.5, -58.625, 7.5]
    );
    game.tick();
    game.enter(Dimension::Overworld);
    assert!(game.entities.by_id(id).is_none());
}

#[test]
fn a_knot_teleports_then_tracks_from_its_previous_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut packets = watcher(&mut game);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "gamerule spawn_mobs false");
    console(&mut game, "summon leash_knot 4 -60 4 {Tags:[k]}");
    let knot = game.entities.identity(slots(&game)[0]).0;
    let mut wait = Wait::new("knot in view");
    while !game.players[0].tracking.contains(&knot) {
        wait.on_world(&game.world);
        game.players[0].chunks.batches_in_flight = 0;
        game.tick();
        game.enter(Dimension::Overworld);
    }
    kinds_sent(&mut packets);
    // The first teleport also changes OnGround. Only the second is relative.
    for (x, follow) in [
        (5, id::ENTITY_POSITION_SYNC),
        (6, id::MOVE_ENTITY_POS),
        (15, id::ENTITY_POSITION_SYNC),
    ] {
        console(&mut game, &format!("tp @e[tag=k] {x} -60 4"));
        for _ in 0..3 {
            game.tick();
            game.enter(Dimension::Overworld);
        }
        let moves: Vec<_> = kinds_sent(&mut packets)
            .into_iter()
            .filter(|kind| {
                matches!(
                    *kind,
                    id::TELEPORT_ENTITY
                        | id::ENTITY_POSITION_SYNC
                        | id::MOVE_ENTITY_POS
                        | id::MOVE_ENTITY_POS_ROT
                )
            })
            .collect();
        assert_eq!(moves, [id::TELEPORT_ENTITY, follow]);
    }
    console(
        &mut game,
        "execute in the_nether run tp @e[tag=k] 4.1 -50.8 4.9",
    );
    game.enter(Dimension::Nether);
    let prop = game.entities.prop(game.entities.by_id(knot).unwrap());
    assert_eq!(prop.pos, [4.5, -50.625, 4.5]);
    assert_eq!(prop.sent_pos(), prop.pos);
    let packets = crate::game::props::pairing(prop);
    let mut add = Reader::new(&packets[0]);
    assert_eq!(add.varint().unwrap(), id::ADD_ENTITY);
    assert_eq!(add.varint().unwrap(), knot);
    assert_eq!(add.uuid().unwrap().as_u128(), prop.uuid);
    add.varint().unwrap();
    assert_eq!(std::array::from_fn(|_| add.f64().unwrap()), [4., -51., 4.]);
    let mut step = Reader::new(packets.last().unwrap());
    assert_eq!(step.varint().unwrap(), id::MOVE_ENTITY_POS);
    assert_eq!(step.varint().unwrap(), knot);
    assert_eq!(step.bytes(7).unwrap(), &[1, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn a_summoned_knot_breaks_on_damage() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(
        &mut game,
        "summon leash_knot 4 -60 4 {Tags:[k],block_pos:[I;4,-60,4]}",
    );
    let slot = slots(&game)[0];
    console(&mut game, "damage @e[tag=k,limit=1] 3 generic");
    assert!(game.entities.removed(slot));
    game.tick();
    game.enter(Dimension::Overworld);
    assert!(slots(&game).is_empty());
}

#[test]
fn teleport_clears_an_ominous_spawners_saved_motion() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    summon(
        &mut game,
        "ominous_item_spawner",
        ",spawn_item_after_ticks:50L,item:{id:stone,count:1}",
    );
    let slot = slots(&game)[0];
    assert_eq!(game.entities.ominous_item(slot).saved.motion(), [1.; 3]);
    console(&mut game, "tp @e[tag=moved] 7.25 -58 6.75");
    let item = game.entities.ominous_item(slot);
    assert_eq!(item.pos, [7.25, -58., 6.75]);
    assert_eq!(item.saved.motion(), [0.; 3]);
}

#[test]
fn stationary_entities_move_on_tracking_updates_without_a_teleport() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut packets = watcher(&mut game);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "gamerule spawn_mobs false");
    console(&mut game, "summon evoker_fangs 7 165 5 {Warmup:50}");
    console(
        &mut game,
        "summon ominous_item_spawner 9 165 5 {spawn_item_after_ticks:50L,item:{id:stone,count:1}}",
    );
    let mut wait = Wait::new("both stationary entities in view");
    while game.players[0].tracking.len() < 2 {
        wait.on_world(&game.world);
        game.players[0].chunks.batches_in_flight = 0;
        game.tick();
        game.enter(Dimension::Overworld);
        kinds_sent(&mut packets);
    }
    console(&mut game, "tp @e[type=!player] 8 166 8");
    let mut updates = 0;
    for _ in 0..3 {
        game.sync_entities();
        let sent = kinds_sent(&mut packets);
        assert!(!sent.contains(&id::TELEPORT_ENTITY));
        updates += sent
            .iter()
            .filter(|&&p| p == id::ENTITY_POSITION_SYNC)
            .count();
    }
    assert_eq!(updates, 2);
}

#[test]
fn a_late_viewer_of_moved_fangs_starts_where_the_others_saw_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "gamerule spawn_mobs false");
    console(&mut game, "summon evoker_fangs 7.5 165 5.5 {Warmup:50}");
    let slot = slots(&game)[0];
    let old = game.entities.fangs(slot).now();
    console(&mut game, "tp @e[type=evoker_fangs] 8.5 166 8.5 90 0");
    let fangs = game.entities.fangs(slot);
    assert_eq!(fangs.sync.shown(fangs.now()), old);

    // Nothing of that is left to send on the other side.
    console(
        &mut game,
        "execute in the_nether run tp @e[type=evoker_fangs] 8.5 100 8.5",
    );
    game.enter(Dimension::Nether);
    let slot = slots(&game)[0];
    let fangs = game.entities.fangs(slot);
    assert_eq!(fangs.sync.shown(fangs.now()).pos, [8.5, 100., 8.5]);
}

#[test]
fn fangs_show_a_turn_on_the_spot() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut packets = watcher(&mut game);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "gamerule spawn_mobs false");
    console(
        &mut game,
        "summon evoker_fangs 7.5 165 5.5 {Warmup:50,OnGround:1b}",
    );
    let mut wait = Wait::new("the fangs in view");
    while game.players[0].tracking.is_empty() {
        wait.on_world(&game.world);
        game.players[0].chunks.batches_in_flight = 0;
        game.tick();
        game.enter(Dimension::Overworld);
    }
    for turn in [
        "data merge entity @e[type=evoker_fangs,limit=1] {Rotation:[45f,0f]}",
        "data merge entity @e[type=evoker_fangs,limit=1] {Rotation:[10f,0f]}",
    ] {
        kinds_sent(&mut packets);
        console(&mut game, turn);
        for _ in 0..2 {
            game.sync_entities();
        }
        let sent = kinds_sent(&mut packets);
        assert_eq!(
            sent.iter().filter(|&&p| p == id::MOVE_ENTITY_ROT).count(),
            1
        );
    }
}

/// Vanilla's cows, whichever way they were told to look.
#[test]
fn a_glider_with_a_will_levels_out_and_does_not_walk_on_air() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "gamerule spawn_mobs false");
    for (x, data) in [
        (2, "Rotation:[0f,30f]"),
        (5, "Rotation:[0f,-30f]"),
        (8, "NoGravity:1b"),
    ] {
        console(
            &mut game,
            &format!(
                "summon cow {x}.5 190 4.5 {{FallFlying:1b,equipment:{{chest:{{id:elytra}}}},{data}}}"
            ),
        );
    }
    let cows = slots(&game);
    for _ in 0..6 {
        game.tick_entities();
    }
    for &slot in &cows[..2] {
        let mob = game.entities.mob(slot);
        assert_eq!(mob.pitch, 0.);
        let recorded = [0., -0.07911496222691929, 0.028627673379502894];
        for (ours, theirs) in mob.vel.into_iter().zip(recorded) {
            assert!((ours - theirs).abs() < 1e-7, "{:?}", mob.vel);
        }
    }
    assert_eq!(game.entities.mob(cows[2]).pos, [8.5, 190., 4.5]);
}

#[test]
fn gliding_needs_wings_and_the_flag_and_survives_a_teleport() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "gamerule spawn_mobs false");
    for (x, data) in [
        (5, "FallFlying:1b"),
        (7, "FallFlying:1b,equipment:{chest:{id:elytra}}"),
        (9, "equipment:{chest:{id:elytra}}"),
        (11, "NoAI:1b,FallFlying:1b,equipment:{chest:{id:elytra}}"),
    ] {
        console(
            &mut game,
            &format!("summon cow {x}.5 175 1.5 {{Motion:[0d,-0.5d,0d],{data}}}"),
        );
    }
    game.tick_entities();
    let [bare, flying, dressed, still] = slots(&game)[..] else {
        panic!("expected four cows")
    };
    for slot in [bare, dressed] {
        let mob = game.entities.mob(slot);
        assert!(!mob.gliding());
        assert_eq!(mob.pos[1], 174.5);
    }
    let mob = game.entities.mob(flying);
    assert!((mob.pos[1] - 174.54135999107362).abs() < 1e-10);
    assert!((mob.pos[2] - 1.5463320004463197).abs() < 1e-10);
    assert_eq!(game.entities.mob(still).pos, [11.5, 175., 1.5]);
    console(
        &mut game,
        "tp @e[type=cow,x=7,y=175,z=1,distance=..2] 4.5 185 4.5",
    );
    game.tick_entities();
    let mob = game.entities.mob(flying);
    assert!(mob.gliding() && !mob.on_ground);
    assert!((mob.pos[1] - 184.98235999965667).abs() < 1e-10);
    for _ in 2..20 {
        game.tick_entities();
    }
    let still = game.entities.mob(still);
    assert_eq!(still.pos, [11.5, 175., 1.5]);
    assert_eq!(still.vel, [0., -0.5, 0.]);
    assert_eq!(
        still
            .equipment("chest")
            .integer_component("minecraft:damage", None),
        Some(1)
    );
}

#[test]
fn every_kind_moves_and_crosses() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for kind in KINDS {
        let nbt = match kind {
            "item" => r#",Item:{id:"minecraft:stick",count:1}"#,
            _ => "",
        };
        summon(&mut game, kind, nbt);
    }
    let before: Vec<_> = slots(&game)
        .into_iter()
        .map(|slot| game.entities.identity(slot).1)
        .collect();
    assert_eq!(before.len(), KINDS.len());
    for line in [
        "tp @e[tag=moved] 9.5 -58 9.5",
        "execute in the_nether run tp @e[tag=moved] 9.5 100 9.5",
    ] {
        console(&mut game, line);
        let (dimension, y) = match line.contains("the_nether") {
            true => (Dimension::Nether, 100),
            false => (Dimension::Overworld, -58),
        };
        game.enter(dimension);
        let mut after = Vec::new();
        for slot in slots(&game) {
            let (_, uuid, at) = game.entities.identity(slot);
            after.push(uuid);
            let kind = game.entities.description(slot).0;
            // What hangs is put on the wall of the block it is sent to.
            assert_eq!(at.map(|n| n.floor() as i32), [9, y, 9], "{kind}");
            if slot.is_mob() {
                assert_eq!(game.entities.mob(slot).vel, [0.; 3], "{kind}");
            }
        }
        assert_eq!(after, before);
    }
    game.enter(Dimension::Overworld);
    assert!(slots(&game).is_empty());
}

#[test]
fn riders_picked_with_their_mount_cross_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    summon(
        &mut game,
        "pig",
        r#",Passengers:[{id:"chicken",Tags:[moved],Passengers:[{id:"bat",Tags:[moved]}]}]"#,
    );
    console(
        &mut game,
        "execute in the_nether run tp @e[tag=moved] 9.5 100 9.5",
    );
    assert!(slots(&game).is_empty());
    game.enter(Dimension::Nether);
    let entities = &game.entities;
    let mut seats: Vec<_> = slots(&game)
        .into_iter()
        .map(|slot| {
            let mount = entities.parent(slot).and_then(|id| entities.by_id(id));
            let mount = mount.map(|mount| entities.description(mount).0);
            (entities.description(slot).0, mount)
        })
        .collect();
    seats.sort_unstable();
    assert_eq!(
        seats,
        [
            ("minecraft:bat", Some("minecraft:chicken")),
            ("minecraft:chicken", Some("minecraft:pig")),
            ("minecraft:pig", None),
        ]
    );
    // A rider that is sent off alone gets down.
    game.enter(Dimension::Overworld);
    summon(
        &mut game,
        "pig",
        r#",Passengers:[{id:"parrot",Tags:[alone]}]"#,
    );
    console(
        &mut game,
        "execute in the_nether run tp @e[tag=alone] 2.5 100 2.5",
    );
    let left = slots(&game)[0];
    let left = game.entities.identity(left).0;
    assert_eq!(game.entities.links.riders(left).count(), 0);
    game.enter(Dimension::Nether);
    let parrot = slots(&game)
        .into_iter()
        .find(|&slot| game.entities.description(slot).0 == "minecraft:parrot")
        .unwrap();
    assert_eq!(game.entities.parent(parrot), None);
    assert_eq!(game.entities.identity(parrot).2, [2.5, 100., 2.5]);
}

/// Data packs animate mobs with a teleport every tick.
#[test]
fn a_mob_moved_every_tick_is_never_shown_afresh() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut packets = watcher(&mut game);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    summon(&mut game, "pig", "");
    let mut wait = Wait::new("somebody to see the pig");
    while !kinds_sent(&mut packets).contains(&id::ADD_ENTITY) {
        wait.on_world(&game.world);
        game.players[0].chunks.batches_in_flight = 0;
        game.tick();
        game.enter(Dimension::Overworld);
    }
    // Clear the velocity it kept from the summon.
    console(&mut game, "tp @e[tag=moved] 4.5 -60 4.5");
    game.tick();
    game.enter(Dimension::Overworld);
    kinds_sent(&mut packets);
    let mut moves = 0;
    for _ in 0..40 {
        console(
            &mut game,
            "execute as @e[tag=moved] at @s run tp @s ~0.05 ~ ~ ~5 ~",
        );
        game.tick();
        game.enter(Dimension::Overworld);
        let sent = kinds_sent(&mut packets);
        for unwanted in [id::ADD_ENTITY, id::REMOVE_ENTITIES, id::TELEPORT_ENTITY] {
            assert!(!sent.contains(&unwanted), "{sent:?}");
        }
        moves += sent
            .iter()
            .filter(|&&kind| kind == id::MOVE_ENTITY_POS_ROT || kind == id::ENTITY_POSITION_SYNC)
            .count();
    }
    // One a tick at most.
    assert!((10..=40).contains(&moves), "{moves}");
    let pig = slots(&game)[0];
    let [x, y, z] = game.entities.identity(pig).2;
    assert!(
        (x - 6.5).abs() < 1e-6 && [y, z] == [-60., 4.5],
        "{x} {y} {z}"
    );
}

#[test]
fn a_command_into_the_end_keeps_the_way_a_mob_faces() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    summon(&mut game, "bat", ",Rotation:[37f,12f]");
    // The command can't name the End while it is off, which it is for every
    // other test in this process.
    let slot = slots(&game)[0];
    let id = game.entities.identity(slot).0;
    let to = [22.5, 75., 6.5];
    game.transfer_tree(id, Dimension::Overworld, Dimension::End, to, None);
    game.enter(Dimension::End);
    let [slot] = slots(&game)[..] else {
        panic!("the bat should be alone in the End")
    };
    let bat = game.entities.mob(slot);
    assert_eq!([bat.yaw, bat.pitch, bat.head_yaw], [37., 12., 37.]);
}

#[test]
fn the_void_reaches_mobs_that_never_move() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    summon(&mut game, "bat", "");
    console(&mut game, "tp @e[tag=moved] 3.5 -600 2.5");
    game.tick();
    game.tick();
    let [slot] = slots(&game)[..] else {
        panic!("the bat should have survived the first hit")
    };
    assert_eq!(game.entities.mob(slot).health, 2.);
    for _ in 0..12 {
        game.tick();
    }
    assert!(
        slots(&game)
            .iter()
            .all(|&slot| game.entities.mob(slot).health <= 0.)
    );
}
