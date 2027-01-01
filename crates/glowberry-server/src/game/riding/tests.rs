use std::collections::HashMap;
use std::sync::Arc;

use super::*;
use crate::{
    entity::{
        mob::{
            MobRegistry, test_type,
            vanilla::{cube, storm},
        },
        physics::tests::Grid,
        riding::{Post, seat},
        saved::{StoredEntity, uuid_words},
    },
    game::{
        entity_chunks::tests::{TestWorld, join_probe, load, open_game, open_game_with_mobs},
        leads,
        trials::tests::{Plot, Replay, clear_plot, due, open_replay, plots},
    },
    world::chunk::ChunkPos,
};
use glowberry_data::{block, packets::play::clientbound as ids};
use glowberry_nbt::{Compound, Limits, Tag};
use glowberry_protocol::Reader;
use uuid::Uuid;

const WEST: ChunkPos = ChunkPos { x: 0, z: 0 };
const EAST: ChunkPos = ChunkPos { x: 1, z: 0 };

fn world() -> TestWorld {
    TestWorld(std::env::temp_dir().join(format!("glowberry-riding-{}", Uuid::new_v4())))
}

#[test]
fn a_dragon_carries_passengers_below_its_back() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let rider = Compound::new()
        .with("id", "minecraft:pig")
        .with("NoAI", true);
    let data = Compound::new()
        .with("NoAI", true)
        .with("NoGravity", true)
        .with("Passengers", vec![Tag::compound(rider)]);
    let dragon = game
        .summon("minecraft:ender_dragon", [8.5, 100., 8.5], data)
        .unwrap();
    game.tick_entities();
    let mount = game.entities.mob(dragon);
    let rider = game.entities.links.riders(mount.id).next().unwrap();
    let pig = game.entities.mob(game.entities.by_id(rider).unwrap());
    assert_eq!(pig.pos[1] - mount.pos[1], 3.);
}

#[test]
fn camel_seats_shift_for_animals_only_when_full() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    for (riders, expected) in [
        (&["cow"][..], &[13.][..]),
        (&["pig", "cow"], &[13.2, 12.]),
        (&["villager", "zombie"], &[13., 11.8]),
    ] {
        let passengers = riders
            .iter()
            .map(|&name| Tag::compound(Compound::new().with("id", name).with("NoAI", true)))
            .collect::<Vec<_>>();
        let nbt = Compound::new()
            .with("NoAI", true)
            .with("Passengers", passengers);
        let root = game
            .summon("minecraft:camel", [12.5, -60., 12.5], nbt)
            .unwrap();
        let camel = game.entities.mob(root);
        let vehicle = Vehicle::of(root).unwrap();
        for (i, &z) in expected.iter().enumerate() {
            let id = game.entities.links.riders(camel.id).nth(i).unwrap();
            let at = vehicle.seat(&game.entities, id);
            assert!((at[2] - z).abs() < 1e-6, "{riders:?} {at:?}");
        }
    }
}

#[test]
fn a_fence_and_its_summoned_knot_share_the_same_leads() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let _rx = join_probe(&mut game, [4.5, -60., 2.5]);
    game.players[0].game_mode = GameMode::Survival;
    let fence = BlockPos::new(4, -60, 4);
    game.world.set_block(fence, block::OAK_FENCE);
    let slot = game
        .summon("minecraft:leash_knot", [4., -60., 4.], Compound::new())
        .unwrap();
    let (id, uuid, _) = game.entities.identity(slot);
    assert!(game.use_knot(0, id, true));
    assert!(!game.entities.removed(slot));
    game.players[0].tracking.insert(id);
    for x in [3, 5] {
        let cow = game
            .summon(
                "minecraft:cow",
                [f64::from(x) + 0.5, -60., 4.5],
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        game.players[0]
            .inventory
            .set_slot(36, crate::loot::farm_stack("lead", 1));
        assert!(game.lead_interaction(0, cow, Hand::Main));
        if x == 3 {
            assert!(game.tie_fence(0, fence));
        } else {
            assert!(game.use_prop(0, id, Hand::Main));
        }
    }
    game.tick();
    game.enter(crate::world::Dimension::Overworld);
    assert_eq!(game.entities.knots().count(), 1);
    assert_eq!(game.entities.identity(slot).1, uuid);
    assert!(game.entities.snapshot(slot).is_none());
    game.players[0].sneaking = true;
    game.use_prop(0, id, Hand::Main);
    assert_eq!(game.entities.links.leads.len(), 2);
    assert!(
        game.entities
            .links
            .leads
            .iter()
            .all(|link| link.holder == id)
    );
    game.entities.put(slot, [6., -60., 4.]);
    for link in &game.entities.links.leads {
        let cow = game.entities.by_id(link.mob).unwrap();
        let saved = game.entities.snapshot_data(cow).unwrap();
        assert_eq!(saved.get("leash"), Some(&Tag::int_array([6, -60, 4])));
    }
    game.players[0].sneaking = false;
    game.players[0].tracking.insert(id);
    game.use_prop(0, id, Hand::Main);
    assert!(game.entities.removed(slot));
    assert!(
        game.entities
            .links
            .leads
            .iter()
            .all(|link| link.holder == game.players[0].entity_id)
    );
}

#[test]
fn nested_riders_and_a_shared_knot_survive_a_chunk_crossing() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    load(&mut game, EAST);
    let fence = BlockPos::new(15, -60, 8);
    game.world.set_block(fence, block::OAK_FENCE);
    let tether = Compound::new()
        .with("leash", vec![15_i32, -60, 8])
        .with("NoAI", true);
    let child = Compound::new().with("id", "chicken").with(
        "Passengers",
        vec![Tag::compound(
            Compound::new().with("id", "zombie").with("IsBaby", true),
        )],
    );
    let stack = tether.clone().with(
        "Passengers",
        vec![
            Tag::compound(child),
            Tag::compound(Compound::new().with("id", "sheep").with("Color", 7_i8)),
        ],
    );
    let root = game
        .summon("minecraft:cow", [14.5, -60., 8.5], stack)
        .unwrap();
    let pig = game
        .summon("minecraft:pig", [14.5, -60., 7.5], tether)
        .unwrap();
    let owner = game.entities.mob(pig).uuid.as_u128();
    game.summon(
        "minecraft:strider",
        [16.5, -60., 7.5],
        Compound::new().with("leash", Compound::new().with("UUID", uuid_words(owner))),
    )
    .unwrap();
    let uuids = |game: &Game| {
        game.entities
            .mob_slots()
            .map(|slot| game.entities.mob(slot).uuid)
            .collect::<std::collections::BTreeSet<_>>()
    };
    let expected = uuids(&game);
    assert_eq!(expected.len(), 6);
    game.tick_entities();
    assert_eq!(game.entities.knots().count(), 1);
    game.save_entities();
    // Save before the next tick has moved the passengers to the new chunk.
    let before = game.entities.mob(root).pos;
    game.entities.mob_mut(root).pos[0] = 16.5;
    game.entities.refile(root, before);
    game.shutdown_entities();
    game.world.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, EAST);
    game.tick_entities();
    assert_eq!(game.entities.len(), 5);
    assert!(game.entities.knots().next().is_none());
    load(&mut game, WEST);
    game.tick_entities();
    assert_eq!(game.entities.len(), 7);
    assert_eq!(uuids(&game), expected);
    let [knot] = &game.entities.knots().collect::<Vec<_>>()[..] else {
        panic!("expected a single knot")
    };
    assert_eq!(game.entities.links.leads.len(), 3);
    assert_eq!(
        game.entities
            .links
            .leads
            .iter()
            .filter(|l| l.holder == knot.id)
            .count(),
        2
    );
    let slot = |name: &str| {
        game.entities
            .mob_slots()
            .find(|&s| game.entities.mob(s).type_id.name() == name)
            .unwrap()
    };
    let cow = slot("minecraft:cow");
    let chicken = slot("minecraft:chicken");
    let zombie = slot("minecraft:zombie");
    assert_eq!(
        game.entities.mob(zombie).vehicle,
        game.entities.mob(chicken).id
    );
    assert_eq!(game.entities.root(zombie), cow);
    assert!(game.entities.mob(zombie).age < 0);
    assert_eq!(game.entities.mob(slot("minecraft:sheep")).state[0] & 15, 7);
    let pig_id = game.entities.mob(slot("minecraft:pig")).id;
    let strider_id = game.entities.mob(slot("minecraft:strider")).id;
    let mut observer = join_probe(&mut game, [15.5, -60., 6.5]);
    game.players[0].chunks.sent.extend([WEST, EAST]);
    game.sync_entities();
    let mut links = Vec::new();
    let mut seats = Vec::new();
    while let Ok(body) = observer.try_recv() {
        let mut r = Reader::new(&body);
        match r.varint().unwrap() {
            ids::SET_ENTITY_LINK => links.push((
                i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap()),
                i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap()),
            )),
            ids::SET_PASSENGERS => {
                let vehicle = r.varint().unwrap();
                let riders = (0..r.varint().unwrap())
                    .map(|_| r.varint().unwrap())
                    .collect::<Vec<_>>();
                seats.push((vehicle, riders));
            }
            _ => {}
        }
    }
    assert_eq!(links.len(), 3);
    assert!(links.contains(&(strider_id, pig_id)));
    assert!(seats.contains(&(
        game.entities.mob(chicken).id,
        vec![game.entities.mob(zombie).id]
    )));
    assert!(
        seats
            .iter()
            .any(|(id, riders)| *id == game.entities.mob(cow).id && riders.len() == 2)
    );
    let ticks = game.entities.mob(cow).ticks;
    game.tick_entities();
    for slot in [cow, chicken, zombie] {
        assert_eq!(game.entities.mob(slot).ticks, ticks + 1);
    }
    game.world.set_block(fence, block::AIR);
    for _ in 0..100 {
        game.tick_entities();
    }
    game.tick_entities();
    assert!(game.entities.knots().next().is_none());
    assert_eq!(game.entities.links.leads.len(), 1);
    assert_eq!(game.entities.links.leads[0].holder, pig_id);
    assert_eq!(
        game.entities
            .slots()
            .map(|s| game.entities.item(s).stack.count())
            .sum::<i32>(),
        2
    );
    game.shutdown();
}

#[test]
fn horse_jump_and_reported_movement_do_not_move_a_vehicle_twice() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let pos = [7.5, -60., 7.5];
    let _rx = join_probe(&mut game, pos);
    let horse = game
        .summon(storm::HORSE, pos, Compound::new().with("Tame", true))
        .unwrap();
    let id = game.entities.mob(horse).id;
    let p = &mut game.players[0];
    p.game_mode = GameMode::Survival;
    p.awaiting_teleport = None;
    p.tracking.insert(id);
    p.last_tick_position = pos;
    p.inventory
        .set_slot(36, crate::loot::farm_stack("saddle", 1));
    game.interact_mob(0, id, Hand::Main);
    game.interact_mob(0, id, Hand::Main);
    assert_eq!(game.vehicle(0), Some(Vehicle::Mob(horse)));
    game.players[0].awaiting_teleport = None;
    game.entities.mob_mut(horse).on_ground = true;
    game.charge_jump(0, 90);
    game.tick_entities();
    assert!(game.players[0].position[1] > -59.);
    let report = play::VehiclePosition {
        position: [7.5, -59., 8.],
        rotation: [0., 0.],
    };
    game.move_vehicle(0, report, false);
    game.tick_entities();
    assert_eq!(game.entities.mob(horse).pos, report.position);
    game.move_vehicle(
        0,
        play::VehiclePosition {
            position: [27.5, -59., 8.],
            ..report
        },
        false,
    );
    assert_eq!(game.entities.mob(horse).pos, report.position);
    game.tick_entities();
    assert_eq!(game.entities.mob(horse).pos, report.position);
    game.dismount(0);
    assert!(game.vehicle(0).is_none());
    game.shutdown();
}

fn vector(value: &str) -> [f64; 3] {
    let mut values = value.split(',').map(|v| v.parse().unwrap());
    std::array::from_fn(|_| values.next().unwrap())
}

fn close(actual: [f64; 3], expected: &str) {
    assert!(
        actual
            .into_iter()
            .zip(vector(expected))
            .all(|(a, b)| (a - b).abs() < 0.00001),
        "{actual:?} vs {expected}"
    );
}

fn floor() -> Grid {
    let mut grid = Grid::default();
    for x in 3..15 {
        for z in 3..16 {
            grid.0.insert((x, 99, z), block::STONE);
        }
    }
    grid
}

fn stick_wear(mob: &Mob) -> u16 {
    let Some(Steering::Stick { wear, .. }) = steering(mob) else {
        panic!("no steering item")
    };
    *wear
}

fn player(yaw: f32) -> Leaver<'static> {
    Leaver {
        width: 0.6,
        stances: &[1.8, 1.5, 0.6],
        yaw,
    }
}

#[test]
fn riding_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_RIDING_TRACE") else {
        return;
    };
    let path = std::path::Path::new(&path);
    let mut mob = Mob::new(test_type("pig"), 1, [0.; 3]);
    let mut ticks = 0;
    let mut blocked = Vec::new();
    let mut exits = 0;
    let trace = std::fs::read_to_string(path.join("mobs.txt")).unwrap();
    let (actions, motion) = trace.split_once("motion\n").unwrap();
    replay_actions(actions);
    for line in motion.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["jump", kind, strength] => {
                let horse = Mob::new(test_type(kind), 1, [0.; 3]);
                assert!(
                    (jump_velocity(&horse, 1.) - strength.parse::<f64>().unwrap()).abs() < 1e-6,
                    "{line}"
                );
            }
            ["lead", kind, allowed, elastic, snap] => {
                mob = Mob::new(test_type(kind), 1, [8.5, 100., 8.5]);
                assert_eq!(mob.ty.riding.leash.is_some(), allowed == "true", "{kind}");
                if let Some(leash) = mob.ty.riding.leash {
                    assert_eq!(leash.elastic, elastic.parse::<f64>().unwrap());
                    assert_eq!(leash.snap, snap.parse::<f64>().unwrap());
                }
            }
            ["seat", _, mounted, offset] => {
                let can_mount = mob.ty.riding.saddle.is_some();
                assert_eq!(can_mount, mounted == "true");
                let at = seat(&mob, 0.6);
                close(std::array::from_fn(|i| at[i] - mob.pos[i]), offset);
            }
            ["exit", kind, yaw, index, at] => {
                mob.yaw = yaw.parse().unwrap();
                if index == "0" {
                    blocked.clear();
                }
                assert_eq!(blocked.len(), index.parse::<usize>().unwrap());
                let mut grid = floor();
                let wall = if kind == "skeleton_horse" { 3 } else { 2 };
                for &(x, z) in &blocked {
                    for y in 100..100 + wall {
                        grid.0.insert((x, y, z), block::STONE);
                    }
                }
                close(dismount_position(&grid, &mob, &player(mob.yaw)), at);
                let pos = block_at(vector(at));
                blocked.push((pos.x, pos.z));
                if kind == "pig" && yaw == "0" {
                    exits += 1;
                }
            }
            ["obstacle", _, h, at] => {
                let mut grid = floor();
                grid.0
                    .insert((7, 100 + h.parse::<i32>().unwrap(), 8), block::STONE);
                close(dismount_position(&grid, &mob, &player(0.)), at);
            }
            ["start", _, speed] => {
                assert!(
                    (steering_speed(&mut mob) - speed.parse::<f32>().unwrap()).abs() < 1e-6,
                    "{line}"
                );
                if mob.ty.hooks.lava_walker {
                    mob.state[0] = 1;
                }
            }
            ["boost", _, wear, "18", duration] => {
                assert_eq!(stick_wear(&mob), wear.parse::<u16>().unwrap());
                mob.state[3..].copy_from_slice(&duration.parse::<u16>().unwrap().to_ne_bytes());
            }
            ["boost", _, wear, "-"] => {
                assert_eq!(stick_wear(&mob), wear.parse::<u16>().unwrap())
            }
            ["drive", _, _, speed] => {
                let got = steering_speed(&mut mob);
                assert!(
                    (got - speed.parse::<f32>().unwrap()).abs() < 1e-6,
                    "{line} vs {got}"
                );
                ticks += 1;
            }
            ["stretch", dx, attached, velocity] => {
                let mut cow = Mob::new(test_type("cow"), 1, [0.; 3]);
                let distance = dx.parse::<f64>().unwrap();
                let delta = [-distance, 0., 0.];
                let intact = leads::within_reach(
                    delta,
                    1.8 - cow.dimensions()[1],
                    cow.ty.riding.leash.unwrap().snap,
                );
                assert_eq!(intact, attached == "true", "{line}");
                if intact {
                    let player = Post::at(delta, 1.8);
                    cow.vel = leads::pull(&Post::of(&cow), cow.vel, &player, 6., false).force;
                }
                close(cow.vel, velocity);
            }
            ["offset", mount, rider, offset] => {
                let parent = Mob::new(test_type(mount), 1, [0.; 3]);
                let mut child = Mob::new(test_type(rider), 2, [0.; 3]);
                if matches!(rider, "minecraft:zombie" | "minecraft:strider") {
                    child.set_age(-24000);
                }
                close(
                    seat(&parent, (child.ty.riding.rider_offset)(&child)),
                    offset,
                );
            }
            ["positions", first, second] => {
                let cow = Mob::new(test_type("cow"), 1, [15.5, 100., 8.5]);
                let mut chicken = Mob::new(test_type("chicken"), 2, [0.; 3]);
                let mut zombie = Mob::new(test_type("zombie"), 3, [0.; 3]);
                zombie.set_age(-24000);
                chicken.pos = seat(&cow, (chicken.ty.riding.rider_offset)(&chicken));
                close(chicken.pos, first);
                close(
                    seat(&chicken, (zombie.ty.riding.rider_offset)(&zombie)),
                    second,
                );
            }
            ["tree", _, _, "3"] | ["untie", "true", "true"] => {}
            _ => panic!("unexpected trace row {line}"),
        }
    }
    assert_eq!(ticks, 1040);
    assert_eq!(exits, 9, "eight exits and the fallback");
    let bytes = std::fs::read(path.join("riding.nbt")).unwrap();
    let data =
        glowberry_nbt::read_disk_compound_slice(&mut &bytes[..], Limits::unlimited()).unwrap();
    restore_recorded_vehicle(data.compound("vehicle").unwrap());
    let mobs = MobRegistry::vanilla();
    for holder in ["player", "fence"] {
        let nbt = data.compound(holder).unwrap();
        let tree =
            StoredEntity::read_counting(nbt.clone(), &mobs, &mut Default::default()).unwrap();
        assert!(matches!(tree, StoredEntity::Tree(_)));
        let saved = tree.into_nbt().unwrap();
        assert_eq!(saved.get("leash"), nbt.get("leash"));
        let child = saved.list("Passengers").unwrap()[0].as_compound().unwrap();
        assert_eq!(
            child.list("Passengers").unwrap()[0]
                .as_compound()
                .unwrap()
                .str("id"),
            Some("minecraft:zombie")
        );
    }
}

fn login(
    game: &mut Game,
    uuid: Uuid,
    data: glowberry_anvil::PlayerData,
) -> crate::net::OutboundReceiver {
    let (out, packets) = crate::net::play_channel();
    game.join(
        crate::game::Joining {
            conn: 1,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid,
            name: "Rider".into(),
            properties: Vec::new(),
            client: Default::default(),
            out,
        },
        Ok(Some(data)),
    );
    packets
}

fn restore_recorded_vehicle(vehicle: &Compound) {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let uuid = Uuid::new_v4();
    let mut data = glowberry_anvil::PlayerData::new(uuid.as_u128(), glowberry_data::WORLD_VERSION);
    data.data.insert("RootVehicle", vehicle.clone());
    let _rx = login(&mut game, uuid, data);
    let Vehicle::Mob(slot) = game.vehicle(0).unwrap() else {
        panic!("expected a mob")
    };
    let pig = game.entities.mob(slot);
    assert_eq!(Some(pig.uuid.as_u128()), read_uuid(vehicle, "Attach"));
    assert_eq!(pig.type_id.name(), "minecraft:pig");
    assert_eq!(pig.equipment("saddle").count(), 1);
    game.shutdown();
}

#[test]
fn player_file_owns_the_whole_tree_until_dismount() {
    use glowberry_anvil::PlayerData;
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let pos = [8.5, -60., 8.5];
    let _rx = join_probe(&mut game, pos);
    let uuid = game.players[0].uuid;
    let root = game
        .summon(
            "minecraft:cow",
            pos,
            Compound::new().with(
                "Passengers",
                vec![
                    Tag::compound(Compound::new().with("id", "pig")),
                    Tag::compound(Compound::new().with("id", "sheep")),
                ],
            ),
        )
        .unwrap();
    let saved_root = game.entities.identity(root).1;
    let seat = game
        .entities
        .links
        .riders(game.entities.identity(root).0)
        .next()
        .unwrap();
    let attach = game.entities.identity(game.entities.by_id(seat).unwrap()).1;
    // First write an ordinary entity chunk. Mounting must clear its old copy.
    game.save_and_flush();
    game.board_player(0, seat);
    game.save_and_flush();
    let file = || PlayerData::read(&dir.0, uuid.as_u128()).unwrap().unwrap();
    let check_tree = |data: &PlayerData| {
        let vehicle = data.data.compound("RootVehicle").unwrap();
        assert_eq!(read_uuid(vehicle, "Attach"), Some(attach));
        let root = vehicle.compound("Entity").unwrap();
        assert_eq!(read_uuid(root, "UUID"), Some(saved_root));
        assert_eq!(root.list("Passengers").unwrap().len(), 2);
    };
    check_tree(&file());
    assert_eq!(game.entities.len(), 3);
    game.leave(1, None);
    assert_eq!(game.entities.len(), 0);
    game.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    assert_eq!(game.entities.len(), 0);
    let data = file();
    check_tree(&data);
    let _rx = login(&mut game, uuid, data);
    assert_eq!(game.entities.len(), 3);
    let slot = game.vehicle(0).unwrap().slot();
    assert_eq!(game.entities.identity(slot).1, attach);
    assert_eq!(
        game.entities.identity(game.entities.root(slot)).1,
        saved_root
    );
    game.dismount(0);
    game.shutdown();
    assert!(!file().data.contains("RootVehicle"));
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    assert_eq!(game.entities.len(), 3);
    game.shutdown();
}

/// Logs in from the player's own file, the way a restart does.
fn return_to(dir: &std::path::Path, uuid: Uuid) -> (Game, crate::net::OutboundReceiver) {
    let mut game = open_game(dir);
    load(&mut game, WEST);
    let data = glowberry_anvil::PlayerData::read(dir, uuid.as_u128())
        .unwrap()
        .unwrap();
    let packets = login(&mut game, uuid, data);
    (game, packets)
}

fn saddled(game: &mut Game, kind: &str, uuid: Uuid) -> i32 {
    let gear = |id: &str| Tag::compound(Compound::new().with("id", id).with("count", 1));
    let equipment = Compound::new()
        .with("body", gear("minecraft:white_harness"))
        .with("saddle", gear("minecraft:saddle"));
    let data = Compound::new()
        .with("Tame", true)
        .with("Owner", uuid_words(uuid.as_u128()))
        .with("equipment", equipment);
    let pos = [8.5, -60., 4.5];
    game.summon(&format!("minecraft:{kind}"), pos, data)
        .unwrap();
    let slot = game.entities.all_slots().next().unwrap();
    game.entities.identity(slot).0
}

fn take_reins(game: &mut Game, index: usize, id: i32) {
    let player = &mut game.players[index];
    player.game_mode = GameMode::Survival;
    for (slot, stick) in [(36, "carrot_on_a_stick"), (45, "warped_fungus_on_a_stick")] {
        let stick = crate::loot::farm_stack(stick, 1);
        player.inventory.set_slot(slot, stick);
    }
    game.climb_aboard(index, id);
}

fn motion(game: &Game, id: i32) -> ([f64; 3], [f64; 3]) {
    match game.entities.by_id(id).and_then(Vehicle::of).unwrap() {
        Vehicle::Boat(slot) => {
            let boat = game.entities.boat(slot);
            (boat.pos, boat.velocity)
        }
        vehicle => {
            let mob = game.entities.mob(vehicle.slot());
            (mob.pos, mob.vel)
        }
    }
}

#[test]
fn taking_control_stops_a_fall_only_on_the_mounted_turn() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let _rx = join_probe(&mut game, [5.5, -60., 4.5]);
    let uuid = game.players[0].uuid;
    let id = saddled(&mut game, "horse", uuid);
    let slot = game.entities.by_id(id).unwrap();
    let mob = game.entities.mob_mut(slot);
    mob.pos[1] += 5.;
    mob.vel = [0.16, -0.08, 0.];
    let start = mob.pos;
    game.climb_aboard(0, id);
    game.dismount(0);
    game.tick_dimension();
    let (at, _) = motion(&game, id);
    assert!(at[0] > start[0] && at[1] < start[1]);
    game.climb_aboard(0, id);
    game.tick_dimension();
    assert_eq!(motion(&game, id), (at, [0.; 3]));
    game.shutdown();
}

/// Every mount in the handover plots stayed exactly where its rider's client
/// last put it: through a shove, a logout and a change of driver.
#[test]
fn a_mount_rests_where_its_last_driver_left_it() {
    for kind in [
        "happy_ghast",
        "horse",
        "camel",
        "nautilus",
        "pig",
        "strider",
        "oak_boat",
    ] {
        let rise = if kind == "happy_ghast" { 0.8 } else { 0. };
        let dir = world();
        let uuid = Uuid::new_v4();
        let mut game = open_game(&dir.0);
        load(&mut game, WEST);
        let data = glowberry_anvil::PlayerData::new(uuid.as_u128(), glowberry_data::WORLD_VERSION);
        let _rx = login(&mut game, uuid, data);
        let mut id = saddled(&mut game, kind, uuid);
        take_reins(&mut game, 0, id);
        let mut at = motion(&game, id).0;
        let report = |game: &mut Game, index: usize, at: &mut [f64; 3]| {
            at[1] += rise;
            at[2] += 0.5;
            let player = &mut game.players[index];
            player.awaiting_teleport = None;
            player.last_tick_position = player.position;
            let report = play::VehiclePosition {
                position: *at,
                rotation: [0.; 2],
            };
            game.move_vehicle(index, report, rise == 0.);
        };
        let rests = |game: &mut Game, id: i32, at: [f64; 3]| {
            for _ in 0..20 {
                game.tick_entities();
            }
            let now = motion(game, id).0;
            assert!(
                (0..3).all(|i| (now[i] - at[i]).abs() < 0.01),
                "{kind}: {now:?} against {at:?}"
            );
        };
        for _ in 0..3 {
            report(&mut game, 0, &mut at);
            game.tick_entities();
        }
        assert_eq!(motion(&game, id), (at, [0.; 3]), "{kind}");
        if let Some(Vehicle::Mob(slot)) = game.vehicle(0) {
            game.entities.mob_mut(slot).vel = [0.4; 3];
        }
        rests(&mut game, id, at);
        // The last report has no tick of its own before the logout.
        report(&mut game, 0, &mut at);
        game.leave(1, None);
        game.shutdown();

        let (mut game, _rx) = return_to(&dir.0, uuid);
        id = game.players[0].controls.vehicle;
        assert_ne!(id, 0, "{kind}");
        assert_eq!(motion(&game, id), (at, [0.; 3]), "{kind}");
        // These two walk on by themselves until their client reports.
        let waits = !matches!(kind, "pig" | "strider");
        if waits {
            rests(&mut game, id, at);
        }
        report(&mut game, 0, &mut at);
        game.tick_entities();
        let rider = game.players[0].entity_id;
        game.unseat(rider);
        let _other = join_probe(&mut game, at);
        take_reins(&mut game, 1, id);
        assert_eq!(motion(&game, id), (at, [0.; 3]), "{kind}");
        if waits {
            rests(&mut game, id, at);
        }
        game.shutdown();
    }
}

#[test]
fn a_rearing_horse_coasts_until_its_hooves_come_down() {
    let dir = world();
    let uuid = Uuid::new_v4();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let data = glowberry_anvil::PlayerData::new(uuid.as_u128(), glowberry_data::WORLD_VERSION);
    let _rx = login(&mut game, uuid, data);
    let id = saddled(&mut game, "horse", uuid);
    take_reins(&mut game, 0, id);
    let slot = game.entities.by_id(id).unwrap();
    let turn = |game: &mut Game| {
        let player = &mut game.players[0];
        player.awaiting_teleport = None;
        player.controls.input = PlayerInput(1);
        game.tick_entities();
        let (_, vel) = motion(game, id);
        vel[0].hypot(vel[2])
    };
    let mut before = 0.;
    for _ in 0..4 {
        before = turn(&mut game);
    }
    assert!(before > 0.05);
    // It had broken into a gallop, and has to work up to one again.
    let mob = game.entities.mob_mut(slot);
    mob.state[4] = 6;
    mounts::rear(mob);
    for _ in 0..20 {
        let after = turn(&mut game);
        assert!(
            after < before * 0.55 || after == 0.,
            "{after} after {before}"
        );
        before = after;
        assert!(game.entities.mob(slot).state[4] < 2);
    }
    assert!(turn(&mut game) > 0.05);

    // A leap takes it off the ground before its hooves come down.
    mounts::rear(game.entities.mob_mut(slot));
    turn(&mut game);
    let ([_, floor, _], _) = motion(&game, id);
    game.charge_jump(0, 90);
    assert!(turn(&mut game) > 0.1);
    assert!(motion(&game, id).0[1] > floor + 0.2);
    game.shutdown();
}

/// Vanilla files what the keys built up, and the mount carries on from it.
#[test]
fn momentum_from_the_keys_lasts_over_a_restart() {
    let dir = world();
    let uuid = Uuid::new_v4();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let data = glowberry_anvil::PlayerData::new(uuid.as_u128(), glowberry_data::WORLD_VERSION);
    let _rx = login(&mut game, uuid, data);
    let id = saddled(&mut game, "happy_ghast", uuid);
    take_reins(&mut game, 0, id);
    game.players[0].controls.input = glowberry_protocol::packets::block::PlayerInput(1 | 16);
    for _ in 0..10 {
        game.tick_entities();
    }
    let (before, speed) = motion(&game, id);
    assert!(speed[1] > 0.02 && speed[2] > 0.02, "{speed:?}");
    game.leave(1, None);
    game.shutdown();

    let (mut game, _rx) = return_to(&dir.0, uuid);
    let id = game.players[0].controls.vehicle;
    assert_eq!(motion(&game, id), (before, speed));
    game.tick_entities();
    let after = motion(&game, id).0;
    assert!(
        after[1] > before[1] && after[2] > before[2],
        "{before:?} {after:?}"
    );
    game.shutdown();
}

#[test]
fn failed_restore_does_not_displace_the_next_mount() {
    use glowberry_anvil::PlayerData;
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let pos = [8.5, -60., 8.5];
    let pig = game.summon("minecraft:pig", pos, Compound::new()).unwrap();
    let duplicate = game.entities.identity(pig).1;
    let saved = game.entities.snapshot(pig).unwrap().into_nbt().unwrap();
    let uuid = Uuid::new_v4();
    let mut data = PlayerData::new(uuid.as_u128(), glowberry_data::WORLD_VERSION);
    data.data.insert(
        "RootVehicle",
        Compound::new()
            .with("Attach", uuid_words(duplicate))
            .with("Entity", saved),
    );
    let _rx = login(&mut game, uuid, data);
    assert!(game.vehicle(0).is_none());
    assert_eq!(game.entities.len(), 1);
    let next = game
        .summon("minecraft:strider", pos, Compound::new())
        .unwrap();
    let (id, expected, _) = game.entities.identity(next);
    game.board_player(0, id);
    game.leave(1, None);
    game.shutdown();
    let data = PlayerData::read(&dir.0, uuid.as_u128()).unwrap().unwrap();
    let vehicle = data.data.compound("RootVehicle").unwrap();
    assert_eq!(read_uuid(vehicle, "Attach"), Some(expected));
}

#[test]
fn rider_stays_on_dying_chicken_until_removal() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let pos = [8.5, -60., 8.5];
    let chicken = game
        .summon(
            "minecraft:chicken",
            pos,
            Compound::new().with("IsChickenJockey", true),
        )
        .unwrap();
    let rider = game
        .summon(
            "minecraft:zombie",
            pos,
            Compound::new().with("IsBaby", true),
        )
        .unwrap();
    game.entities.mount(chicken, rider);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    game.world.set_day_time(18000);
    game.damage_mob(chicken, 10., "minecraft:generic", None, 0, false);
    for _ in 0..19 {
        game.tick_entities();
        game.sweep_entities();
        assert_eq!(
            game.entities.parent(rider),
            Some(game.entities.identity(chicken).0)
        );
        assert!(game.entities.excluded_from_spawn_caps(rider));
    }
    let at = game.entities.mob(rider).pos;
    game.tick_entities();
    game.sweep_entities();
    assert_eq!(game.entities.parent(rider), None);
    assert_eq!(game.entities.mob(rider).pos, at);
    game.shutdown();
}

/// The probe stops walking but keeps gravity and travel active.
fn drop_mob(game: &mut Game, name: &str, pos: [f64; 3], data: Compound) -> Slot {
    let slot = game.summon(name, pos, data).unwrap();
    game.entities
        .mob_mut(slot)
        .set_attribute("minecraft:movement_speed", 0.);
    slot
}

fn replay_turns(game: &mut Game, trace: &str) {
    crate::game::commands::console(game, "gamerule spawn_mobs false");
    game.world.set_day_time(18000);
    let start = [8.5, 100., 8.5];
    let floor = BlockPos::new(8, 99, 8);
    game.world.set_block(floor, block::BEDROCK);
    game.world
        .set_block(BlockPos::new(11, 99, 8), block::BEDROCK);
    game.players[0].position = [1.5, 100., 8.5];
    let mut rows = 0;
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["drop", when, tick, alive, attached, age, y] => {
                if tick == "0" {
                    game.entities.remove_where(|_, _| true);
                    let bomb = BlockPos::new(12, 100, 8);
                    if when == "tnt-before" {
                        game.prime_tnt(bomb, 1, 0., None);
                    }
                    let x = if when == "snap" { 14.6 } else { 11.5 };
                    let cow = game
                        .summon(
                            "minecraft:cow",
                            [x, 100., 8.5],
                            Compound::new()
                                .with("NoAI", true)
                                .with("NoGravity", true)
                                .with("Health", 1_f32),
                        )
                        .unwrap();
                    game.players[0]
                        .inventory
                        .set_slot(36, crate::loot::farm_stack("lead", 1));
                    assert!(game.lead_interaction(0, cow, Hand::Main));
                    if when == "tnt-after" {
                        game.prime_tnt(bomb, 1, 0., None);
                    }
                    if when == "between" {
                        game.damage_mob(cow, 5., "minecraft:generic", None, 0, false);
                    }
                }
                game.tick_entities();
                let cow = game.entities.mob(game.entities.mob_slots().next().unwrap());
                assert_eq!(cow.health > 0., alive == "true", "{line}");
                assert_eq!(cow.flags.leashed(), attached == "true", "{line}");
                let mut leads = game
                    .entities
                    .slots()
                    .map(|s| game.entities.item(s))
                    .filter(|item| item.stack.item().name() == "minecraft:lead");
                let lead = leads.next();
                assert!(leads.next().is_none(), "{line}");
                assert_eq!(
                    lead.map_or(-1, |item| item.age),
                    age.parse::<i16>().unwrap(),
                    "{line}"
                );
                if let Some(item) = lead {
                    assert!(
                        (item.pos[1] - y.parse::<f64>().unwrap()).abs() < 1e-6,
                        "{line} vs {:?}",
                        item.pos
                    );
                }
            }
            ["orb", when, tick, pig, seat, velocity] => {
                if tick == "0" {
                    game.entities.remove_where(|_, _| true);
                    let orb = [9.5, 108., 8.5];
                    if when == "before" {
                        game.add_experience_orb(orb, 1);
                    }
                    let slot = drop_mob(game, "minecraft:pig", [8.5, 112., 8.5], Compound::new());
                    game.board_player(0, game.entities.identity(slot).0);
                    if when == "after" {
                        game.add_experience_orb(orb, 1);
                    }
                    let slot = game.entities.orb_slots().next().unwrap();
                    let orb = game.entities.orb_mut(slot);
                    orb.saved.no_gravity = true;
                    orb.velocity = [0.; 3];
                }
                game.tick_entities();
                let slot = game.vehicle(0).unwrap().slot();
                close(game.entities.mob(slot).pos, pig);
                close(game.players[0].position, seat);
                close(
                    game.entities
                        .orb(game.entities.orb_slots().next().unwrap())
                        .velocity,
                    velocity,
                );
                if tick == "4" {
                    game.unseat(game.players[0].entity_id);
                }
            }
            ["corpse", tick, removed, seated, at, teleport] => {
                if tick == "0" {
                    game.entities.remove_where(|_, _| true);
                    let pig = game
                        .summon("minecraft:pig", start, Compound::new())
                        .unwrap();
                    game.board_player(0, game.entities.identity(pig).0);
                    game.damage_mob(pig, 20., "minecraft:generic", None, 0, false);
                }
                game.tick_entities();
                game.sweep_entities();
                assert_eq!(
                    game.entities.mob_slots().next().is_none(),
                    removed == "true",
                    "{line}"
                );
                assert_eq!(
                    game.players[0].controls.vehicle != 0,
                    seated == "true",
                    "{line}"
                );
                assert_eq!(
                    game.players[0].awaiting_teleport.take().is_some(),
                    teleport == "true",
                    "{line}"
                );
                close(game.players[0].position, at);
            }
            ["landing", surface, rider, height, mount_hp, rider_hp, y] => {
                game.entities.remove_where(|_, _| true);
                let block = match surface {
                    "stone" => block::STONE,
                    "hay_block" => block::HAY_BLOCK,
                    "slime_block" => block::SLIME_BLOCK,
                    "white_bed" => block::WHITE_BED,
                    _ => panic!("{line}"),
                };
                game.world.set_block(floor, block);
                let pos = [8.5, 100. + height.parse::<f64>().unwrap(), 8.5];
                let pig = drop_mob(game, "minecraft:pig", pos, Compound::new());
                game.players[0].vitals = Default::default();
                let child = if rider == "player" {
                    game.board_player(0, game.entities.identity(pig).0);
                    None
                } else {
                    let zombie = game
                        .summon("minecraft:zombie", pos, Compound::new().with("NoAI", true))
                        .unwrap();
                    game.entities.mount(pig, zombie);
                    Some(zombie)
                };
                for _ in 0..40 {
                    game.tick_entities();
                    if game.entities.mob(pig).on_ground {
                        break;
                    }
                }
                let pig = game.entities.mob(pig);
                assert_eq!(pig.pos[1], y.parse::<f64>().unwrap(), "{line}");
                assert_eq!(pig.health, mount_hp.parse::<f32>().unwrap(), "{line}");
                let health = child.map_or(game.players[0].vitals.health, |s| {
                    game.entities.mob(s).health
                });
                assert_eq!(health, rider_hp.parse::<f32>().unwrap(), "{line}");
                game.unseat(game.players[0].entity_id);
            }
            _ => continue,
        }
        rows += 1;
    }
    assert_eq!(rows, 12 + 10 + 20 + 32);
    game.entities.remove_where(|_, _| true);
    game.players[0].vitals = Default::default();
}

fn replay_actions(trace: &str) {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let mut packets = join_probe(&mut game, [400., 100., 8.5]);
    let player = &mut game.players[0];
    player.game_mode = GameMode::Survival;
    player.spawn_protection = 0;
    player.awaiting_teleport = None;
    for line in trace.lines().filter(|s| s.starts_with("despawn ")) {
        let fields: Vec<_> = line.split_whitespace().collect();
        let ["despawn", kind, creatures, monsters, root_gone, rider_gone] = fields[..] else {
            panic!("{line}")
        };
        let (name, passenger) = match kind {
            "chicken" => ("chicken", Some("zombie")),
            "plain" => ("chicken", None),
            "spider" => ("spider", Some("skeleton")),
            "strider" => ("strider", Some("zombified_piglin")),
            "zoglin" => ("zoglin", None),
            _ => panic!("{line}"),
        };
        let mut nbt = Compound::new();
        if let Some(rider) = passenger {
            let mut child = Compound::new().with("id", rider);
            if kind == "chicken" {
                nbt.insert("IsChickenJockey", true);
                child.insert("IsBaby", true);
            }
            nbt.insert("Passengers", vec![Tag::compound(child)]);
        }
        if kind == "zoglin" {
            nbt.insert(
                "leash",
                Compound::new().with("UUID", uuid_words(game.players[0].uuid.as_u128())),
            );
        }
        let root = game
            .summon(&format!("minecraft:{name}"), [8.5, 100., 8.5], nbt.clone())
            .unwrap();
        let rider = game
            .entities
            .links
            .riders(game.entities.identity(root).0)
            .next()
            .and_then(|id| game.entities.by_id(id));
        let counted = |category| {
            game.entities
                .mob_slots()
                .filter(|&s| {
                    !game.entities.excluded_from_spawn_caps(s)
                        && glowberry_data::spawns::category(game.entities.mob(s).type_id)
                            == Some(category)
                })
                .count()
        };
        use glowberry_data::spawns::Category;
        assert_eq!(
            counted(Category::Creature),
            creatures.parse::<usize>().unwrap(),
            "{line}"
        );
        assert_eq!(
            counted(Category::Monster),
            monsters.parse::<usize>().unwrap(),
            "{line}"
        );
        // The probe checks despawn without advancing motion or snapping the
        // zoglin's lead. Check the rider on either side of the mount's turn.
        let seated_gone = rider.is_some_and(|s| game.check_despawn(s, 0));
        assert_eq!(game.check_despawn(root, 0), root_gone == "true", "{line}");
        if let Some(rider) = rider {
            let counted = usize::from(!game.entities.excluded_from_spawn_caps(rider));
            let row = format!("passenger {kind} {seated_gone} {counted}");
            assert!(trace.lines().any(|s| s == row), "{row}");
            assert_eq!(game.check_despawn(rider, 0), rider_gone == "true", "{line}");
        }
        game.entities.remove_where(|_, _| true);
        game.players[0].position = [72.5, 100., 8.5];
        game.rng = crate::rng::Rng::seeded(42);
        let root = game
            .summon(&format!("minecraft:{name}"), [8.5, 100., 8.5], nbt)
            .unwrap();
        let rider = game
            .entities
            .links
            .riders(game.entities.identity(root).0)
            .next()
            .and_then(|id| game.entities.by_id(id));
        for _ in 0..16384 {
            if let Some(child) = rider {
                game.check_despawn(child, 0);
            }
            if game.check_despawn(root, 0) {
                break;
            }
        }
        let seated_gone = rider.is_some_and(|s| game.entities.removed(s));
        let after = rider.map_or("-".to_owned(), |s| {
            for _ in 0..16384 {
                if game.check_despawn(s, 0) {
                    break;
                }
            }
            game.entities.removed(s).to_string()
        });
        let row = format!(
            "random {kind} {} {seated_gone} {after}",
            game.entities.removed(root)
        );
        assert!(trace.lines().any(|s| s == row), "{row}");
        game.entities.remove_where(|_, _| true);
        game.players[0].position = [400., 100., 8.5];
    }
    game.players[0].position = [8.5, 100., 8.5];
    replay_leads(&mut game, &mut packets, trace);
    game.entities.remove_where(|_, _| true);
    replay_order(&mut game, trace);
    replay_turns(&mut game, trace);
    let fall = trace.lines().find_map(|s| s.strip_prefix("fall ")).unwrap();
    let [distance, pig_hp, player_hp]: [f64; 3] = fall
        .split_whitespace()
        .map(|v| v.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let start = [8.5, -60. + distance, 8.5];
    let pig = game
        .summon("minecraft:pig", start, Compound::new().with("NoAI", true))
        .unwrap();
    game.players[0].position = start;
    game.players[0]
        .inventory
        .set_slot(36, crate::loot::farm_stack("saddle", 1));
    assert!(game.riding_interaction(0, pig, Hand::Main));
    game.players[0]
        .inventory
        .set_slot(36, crate::loot::farm_stack("carrot_on_a_stick", 1));
    assert!(game.riding_interaction(0, pig, Hand::Main));
    game.players[0].awaiting_teleport = None;
    for step in 1..=5 {
        let ground = step == 5;
        let position = [8.5, start[1] - f64::from(step) * distance / 5., 8.5];
        game.move_vehicle(
            0,
            play::VehiclePosition {
                position,
                rotation: [0.; 2],
            },
            ground,
        );
        game.tick_entities();
        assert_eq!(game.entities.mob(pig).pos, position);
        game.players[0].last_tick_position = game.players[0].position;
    }
    assert_eq!(f64::from(game.entities.mob(pig).health), pig_hp);
    assert_eq!(f64::from(game.players[0].vitals.health), player_hp);
    let id = game.entities.identity(pig).0;
    game.leave(1, None);
    assert_eq!(
        game.entities.by_id(id).is_none(),
        trace.lines().any(|s| s == "logout true")
    );
    game.shutdown();
}

fn replay_order(game: &mut Game, trace: &str) {
    let row = |name| {
        trace
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap()
    };
    let (pos, vel) = row("pull-tick ").split_once(' ').unwrap();
    let holder = Compound::new().with("UUID", uuid_words(game.players[0].uuid.as_u128()));
    game.players[0].position = [8.5, 100., 8.5];
    let cow = game
        .summon(
            "minecraft:cow",
            [15.5, 100., 8.5],
            Compound::new().with("leash", holder),
        )
        .unwrap();
    game.entities.mob_mut(cow).yaw = 0.;
    game.tick_entities();
    close(game.entities.mob(cow).pos, pos);
    close(game.entities.mob(cow).vel, vel);
    game.entities.remove_where(|_, _| true);

    let (before, moved) = row("seat-tick ").split_once(' ').unwrap();
    let (vehicle, after) = moved.split_once(' ').unwrap();
    let pig = game
        .summon(
            "minecraft:pig",
            [8.5, 100., 8.5],
            Compound::new().with("NoAI", true).with("NoGravity", true),
        )
        .unwrap();
    game.board_player(0, game.entities.identity(pig).0);
    close(game.players[0].position, before);
    game.entities.mob_mut(pig).pos[0] += 0.25;
    game.tick_entities();
    close(game.entities.mob(pig).pos, vehicle);
    close(game.players[0].position, after);
    game.unseat(game.players[0].entity_id);
    game.entities.remove_where(|_, _| true);
}

fn replay_leads(game: &mut Game, packets: &mut crate::net::OutboundReceiver, trace: &str) {
    let mut drops = 0;
    let mut check = |packets: &mut crate::net::OutboundReceiver, game: &Game, action: &str| {
        let mut sounds = Vec::new();
        while let Ok(body) = packets.try_recv() {
            let mut r = Reader::new(&body);
            if r.varint().unwrap() != ids::SOUND {
                continue;
            }
            let sound = glowberry_data::SoundEventId((r.varint().unwrap() - 1) as u16).name();
            assert_eq!(r.varint().unwrap(), 6);
            let [x, y, z] = std::array::from_fn(|_| {
                f64::from(i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap())) / 8.
            });
            let (volume, pitch) = (r.f32().unwrap(), r.f32().unwrap());
            sounds.push(format!(
                "{} NEUTRAL {x:.5},{y:.5},{z:.5} {volume:.1} {pitch:.1}",
                sound.trim_start_matches("minecraft:")
            ));
        }
        let total: i32 = game
            .entities
            .slots()
            .map(|s| game.entities.item(s))
            .filter(|item| item.stack.item().name() == "minecraft:lead")
            .map(|item| item.stack.count())
            .sum();
        let sound = if sounds.is_empty() {
            "-".to_owned()
        } else {
            sounds.join("/")
        };
        let row = format!("sound {action} {} {sound}", total - drops);
        assert!(trace.lines().any(|s| s == row), "{row}");
        drops = total;
    };
    let attach = |game: &mut Game, slot| {
        game.players[0]
            .inventory
            .set_slot(36, crate::loot::farm_stack("lead", 1));
        assert!(game.lead_interaction(0, slot, Hand::Main));
    };
    let cow = game
        .summon("minecraft:cow", [10.5, 100., 8.5], Compound::new())
        .unwrap();
    attach(game, cow);
    check(packets, game, "attach");
    assert!(game.lead_interaction(0, cow, Hand::Main));
    check(packets, game, "release");
    attach(game, cow);
    check(packets, game, "attach");
    let before = game.entities.mob(cow).pos;
    game.entities.mob_mut(cow).pos[0] = 21.5;
    game.entities.refile(cow, before);
    game.tick_lead(cow);
    check(packets, game, "snap");

    let fence = BlockPos::new(8, 100, 8);
    game.world.set_block(fence, block::OAK_FENCE);
    game.players[0].position = [8.5, 100., 14.5];
    let mut herd = Vec::new();
    for line in trace.lines().filter_map(|s| s.strip_prefix("range ")) {
        let (dz, tied) = line.split_once(' ').unwrap();
        let slot = game
            .summon(
                "minecraft:cow",
                [8.5, 100., 8.5 + dz.parse::<f64>().unwrap()],
                Compound::new(),
            )
            .unwrap();
        attach(game, slot);
        herd.push((slot, tied == "true"));
    }
    while packets.try_recv().is_ok() {}
    assert!(game.tie_fence(0, fence));
    check(packets, game, "tie");
    let knot = game.entities.knots().next().unwrap().id;
    for &(slot, tied) in &herd {
        let mob = game.entities.mob(slot);
        let i = game.entities.links.lead(mob.id).unwrap();
        assert_eq!(
            game.entities.links.leads[i].holder == knot,
            tied,
            "{:?}",
            mob.pos
        );
    }
    let keep = herd[1].0;
    game.entities.remove_where(|_, s| s.is_mob() && s != keep);
    game.players[0].position = [9.5, 100., 9.5];
    game.players[0].tracking.insert(knot);
    assert!(game.use_knot(0, knot, false));
    check(packets, game, "take");
    game.players[0].sneaking = true;
    assert!(game.tie_fence(0, fence));
    check(packets, game, "sneak");
    game.players[0].sneaking = false;
    let knot = game.entities.knots().next().unwrap().id;
    game.players[0].tracking.insert(knot);
    assert!(game.use_knot(0, knot, true));
    check(packets, game, "punch");
    game.tick_lead(keep);
    check(packets, game, "after-punch");
    game.world.set_block(fence, block::AIR);
}

#[test]
fn mounts_match_vanilla() {
    use crate::{
        container::BlockEntityStore, entity::mob::vanilla::mounts::Menu, loot::farm_stack,
    };
    let Some(path) = std::env::var_os("GLOWBERRY_MOUNT_TRACE") else {
        return;
    };
    let data = std::fs::read_to_string(path).unwrap();
    let dir = world();
    let mut game = open_game_with_mobs(&dir.0, MobRegistry::vanilla(), false);
    load(&mut game, WEST);
    let pos = [8.5, -60., 8.5];
    let _rx = join_probe(&mut game, pos);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].awaiting_teleport = None;
    let mut count = 0;
    let mut strength = None;
    let mut current = None;
    let at = BlockPos::new(8, -60, 8);
    for line in data.lines() {
        let row: Vec<_> = line.split_whitespace().collect();
        if let ["strength", _, value] = row[..] {
            strength = Some(value.parse::<i32>().unwrap());
            continue;
        }
        if let ["wild", name, board, tame, temper, hp, speed, jump, leash] = row[..] {
            if game.players[0].controls.vehicle != 0 {
                game.dismount(0);
            }
            let mut tag = Compound::new();
            if let Some(value) = strength {
                tag.insert("Strength", value);
            }
            let slot = game
                .summon_command(&format!("minecraft:{name}"), pos, Some(tag))
                .unwrap();
            let mob = game.entities.mob(slot);
            let kind = mob.ty.hooks.mount.unwrap();
            let id = mob.id;
            assert_eq!(mounts::tame(mob), tame == "true");
            assert_eq!(kind.max_temper(), temper.parse::<u32>().unwrap());
            assert_eq!(mob.max_health(), hp.parse::<f32>().unwrap());
            assert!(
                (mob.speed() - speed.parse::<f64>().unwrap()).abs() < 1e-6,
                "{line}"
            );
            assert!((kind.jump() - jump.parse::<f64>().unwrap()).abs() < 1e-6);
            assert_eq!(mob.ty.riding.leash.is_some(), leash == "true");
            game.players[0].position = pos;
            game.players[0].tracking.insert(id);
            game.players[0].inventory.set_slot(36, ItemStack::EMPTY);
            game.interact_mob(0, id, Hand::Main);
            assert_eq!(game.vehicle(0).is_some(), board == "true", "{line}");
            current = Some(slot);
            count += 1;
            continue;
        }
        let slot = current.unwrap();
        let id = game.entities.mob(slot).id;
        match row[..] {
            ["tame", _, expected] => {
                let mob = game.entities.mob_mut(slot);
                let kind = mob.ty.hooks.mount.unwrap();
                mob.state[0] = kind.max_temper() as u8;
                // Older traces rolled llama attributes between boarding and taming.
                if strength.take().is_none() && kind.llama() {
                    mounts::generate(
                        mob,
                        &mut None,
                        &mut glowberry_features::random::CarverRandom::new(800),
                    );
                }
                for _ in 0..2000 {
                    if mounts::tame(game.entities.mob(slot)) || kind == mounts::Kind::Skeleton {
                        break;
                    }
                    game.tick_mount(slot, kind);
                }
                assert_eq!(mounts::tame(game.entities.mob(slot)), expected == "true");
                if game.vehicle(0).is_some() {
                    game.dismount(0);
                }
                let mob = game.entities.mob_mut(slot);
                Arc::make_mut(mob.extra.get_or_insert_with(Default::default)).insert("Tame", true);
                game.players[0].position = pos;
                for item in ["chest", "saddle", "diamond_horse_armor", "red_carpet"] {
                    game.players[0].inventory.set_slot(36, farm_stack(item, 1));
                    game.interact_mob(0, id, Hand::Main);
                    if game.vehicle(0).is_some() {
                        game.dismount(0);
                    }
                    game.players[0].position = pos;
                }
            }
            ["seat", _, cols, jump, offset] => {
                let mob = game.entities.mob(slot);
                let seat = seat(mob, 0.6);
                close(std::array::from_fn(|i| seat[i] - pos[i]), offset);
                assert_eq!(mounts::columns(mob), cols.parse::<u8>().unwrap(), "{line}");
                assert_eq!(controls(&game.players[0], mob), jump == "true", "{line}");
                game.board_player(0, id);
            }
            ["pack", _, strength, items, body] => {
                let mob = game.entities.mob_mut(slot);
                if mob.ty.hooks.mount.unwrap().llama() {
                    assert_eq!(mob.state[1], strength.parse::<u8>().unwrap());
                }
                let mut menu = Menu::read(mob);
                if menu.columns > 0 {
                    menu.set_storage_slot(at, 2, farm_stack("diamond", 7));
                }
                menu.write(mob);
                let nbt = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
                let tree = EntityTree::read(&nbt, &MobRegistry::vanilla(), 0).unwrap();
                let StoredEntity::Mob(reloaded) = tree.entity else {
                    panic!()
                };
                assert_eq!(
                    reloaded.equipment("body").count(),
                    body.parse::<i32>().unwrap(),
                    "{line}"
                );
                assert_eq!(
                    Menu::read(&reloaded)
                        .cargo()
                        .map(|s| s.count())
                        .sum::<i32>(),
                    items.parse::<i32>().unwrap()
                );
                assert_eq!(
                    reloaded.extra.as_ref().unwrap().get("Owner"),
                    mob.extra.as_ref().unwrap().get("Owner")
                );
            }
            ["shear", _, cut, body, saddle, damage] => {
                if game.vehicle(0).is_some() {
                    game.dismount(0);
                }
                game.players[0].position = pos;
                if cut == "1" {
                    game.players[0]
                        .inventory
                        .set_slot(36, farm_stack("shears", 1));
                }
                game.interact_mob(0, id, Hand::Main);
                let mob = game.entities.mob(slot);
                let wear = game.players[0]
                    .inventory
                    .main_hand()
                    .integer_component("minecraft:damage", Some(0))
                    .unwrap();
                assert_eq!(
                    [
                        mob.equipment("body").count(),
                        mob.equipment("saddle").count(),
                        wear
                    ],
                    [body, saddle, damage].map(|s| s.parse::<i32>().unwrap()),
                    "{line}"
                );
            }
            ["child", name, hp, speed, jump]
                if matches!(name, "horse" | "donkey" | "llama" | "trader_llama") =>
            {
                use glowberry_features::random::CarverRandom;
                let mut random = CarverRandom::new(909);
                let parent = game.entities.mob(slot).clone();
                if name == "horse" {
                    // Coat, markings and a fresh marking on this seed.
                    for _ in 0..3 {
                        random.next_i32();
                    }
                }
                let mate = Mob::new(test_type(parent.type_id.name()), 777, pos);
                let mut child = mate.clone();
                mounts::inherit(&mut child, &parent, &mate, || random.next_f64());
                for (actual, expected) in [
                    (f64::from(child.max_health()), hp),
                    (child.speed(), speed),
                    (jump_velocity(&child, 1.), jump),
                ] {
                    assert!(
                        (actual - expected.parse::<f64>().unwrap()).abs() < 1e-5,
                        "{line}: {actual}"
                    );
                }
            }
            ["rear", _, offset] => {
                let pig = game
                    .summon("minecraft:pig", pos, Default::default())
                    .unwrap();
                game.entities.mount(slot, pig);
                let point = Vehicle::Mob(slot).seat(&game.entities, game.entities.mob(pig).id);
                close(std::array::from_fn(|i| point[i] - pos[i]), offset);
            }
            ["sit", _, cooldown, pose, height] => {
                let mob = game.entities.mob_mut(slot);
                assert_eq!(mob.state[2], cooldown.parse::<u8>().unwrap());
                Arc::make_mut(mob.extra.as_mut().unwrap())
                    .insert("LastPoseTick", pose.parse::<i64>().unwrap());
                assert!(mounts::sitting(mob));
                assert!((mob.dimensions()[1] - height.parse::<f64>().unwrap()).abs() < 1e-6);
            }
            ["target", scenario, shots] => check_llama_target(scenario, shots.parse().unwrap()),
            ["avoid", distance] => check_wolf_avoidance(distance.parse().unwrap()),
            ["spit", step, velocity] => {
                let mut shot = crate::entity::fireball::Fireball::new(99, pos, [0., 0., 1.]);
                shot.throw(crate::entity::projectile::Thrown::Spit);
                shot.velocity = [0., 0.2, 1.];
                shot.id = game.next_entity_id;
                game.next_entity_id += 1;
                shot.pos[1] += 7.;
                let before = shot.pos;
                let s = game.entities.add_fireball(shot);
                game.tick_fireball(s);
                let shot = game.entities.fireball(s);
                close(std::array::from_fn(|i| shot.pos[i] - before[i]), step);
                close(shot.velocity, velocity);
            }
            ["jump", _, delta, _] => {
                game.players[0].yaw = 0.;
                game.players[0].controls.input = PlayerInput(1);
                game.entities.mob_mut(slot).on_ground = true;
                game.charge_jump(0, 90);
                game.drive(slot).unwrap();
                close(game.entities.mob(slot).vel, delta);
            }
            _ => {}
        }
    }
    assert_eq!(count, 9);
    game.shutdown();
    check_caravan(&data);
}

fn check_caravan(data: &str) {
    let dir = world();
    let mut game = open_game_with_mobs(&dir.0, MobRegistry::vanilla(), false);
    load(&mut game, WEST);
    let pos = [8.5, -60., 13.5];
    let _rx = join_probe(&mut game, pos);
    let holder = |uuid: Uuid| {
        Compound::new().with(
            "leash",
            Compound::new().with("UUID", uuid_words(uuid.as_u128())),
        )
    };
    let mut lead = holder(game.players[0].uuid);
    lead.insert("NoAI", true);
    game.summon("minecraft:llama", [8.5, -60., 11.5], lead)
        .unwrap();
    let tail = game
        .summon_command("minecraft:llama", [8.5, -60., 5.5], None)
        .unwrap();
    for _ in 0..40 {
        game.tick_entities();
    }
    let row = data
        .lines()
        .find(|l| l.starts_with("caravan "))
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>();
    let mob = game.entities.mob(tail);
    assert_eq!(mob.goal_target != 0, row[1] == "true");
    // Initial stroll timing varies, even between successive vanilla runs.
    assert!(
        (mob.pos[2] - vector(row[2])[2]).abs() < 2.5,
        "{:?}",
        mob.pos
    );
    let trader = game
        .summon(
            mounts::WANDERER,
            [3.5, -60., 3.5],
            Compound::new().with("DespawnDelay", 5),
        )
        .unwrap();
    let animal = game
        .summon(
            "minecraft:trader_llama",
            [4.5, -60., 3.5],
            holder(game.entities.mob(trader).uuid),
        )
        .unwrap();
    let ids = [trader, animal].map(|s| game.entities.mob(s).id);
    for line in data.lines().filter(|l| l.starts_with("trader ")) {
        game.tick_entities();
        let gone = ids.map(|id| {
            game.entities
                .by_id(id)
                .is_none_or(|s| game.entities.removed(s))
        });
        let mut expected = line.split_whitespace().skip(2);
        assert_eq!(
            gone,
            std::array::from_fn(|_| expected.next() == Some("true")),
            "{line}"
        );
    }
    game.shutdown();
}

#[test]
fn courting_mounts_produce_a_sterile_mule_and_an_ordinary_llama() {
    let dir = world();
    let mut game = open_game_with_mobs(&dir.0, MobRegistry::vanilla(), false);
    load(&mut game, WEST);
    for (name, x) in [
        ("donkey", 3.),
        ("horse", 4.),
        ("trader_llama", 11.),
        ("llama", 12.),
    ] {
        let slot = game
            .summon(
                &format!("minecraft:{name}"),
                [x, -60., 8.5],
                Compound::new().with("Tame", true),
            )
            .unwrap();
        game.entities.mob_mut(slot).goals.set_in_love(600);
    }
    for _ in 0..80 {
        game.tick_entities();
    }
    let mut babies = game
        .entities
        .mob_slots()
        .map(|s| game.entities.mob(s))
        .filter(|m| m.age < 0)
        .map(|m| (m.type_id.name(), m.ty.breeding.is_some()))
        .collect::<Vec<_>>();
    babies.sort_unstable();
    assert_eq!(
        babies,
        [("minecraft:llama", true), ("minecraft:mule", false)]
    );
    game.shutdown();
}

#[test]
fn bare_summons_roll_mount_attributes_and_explicit_tags_keep_defaults() {
    let dir = world();
    let mut game = open_game_with_mobs(&dir.0, MobRegistry::vanilla(), false);
    load(&mut game, WEST);
    game.rng = crate::rng::Rng::seeded(25);
    let pos = [8.5, -60., 8.5];
    for name in ["minecraft:horse", "minecraft:llama"] {
        let mut coats = std::collections::HashSet::new();
        let mut strongest = 0;
        for _ in 0..16 {
            let slot = game.summon_command(name, pos, None).unwrap();
            let mob = game.entities.mob(slot);
            assert!((15.0..=30.0).contains(&mob.max_health()));
            assert_eq!(mob.health, mob.max_health());
            coats.insert((mob.variant, mob.voice));
            if name == "minecraft:horse" {
                assert_ne!(mob.speed(), mob.ty.speed);
                assert_ne!(jump_velocity(mob, 1.), 0.7);
            } else {
                strongest = strongest.max(mob.state[1]);
            }
        }
        assert!(coats.len() > 1);
        if name == "minecraft:llama" {
            assert!((2..=5).contains(&strongest));
        }
        let slot = game
            .summon_command(name, pos, Some(Compound::new()))
            .unwrap();
        assert_eq!(game.entities.mob(slot).max_health(), 53.);
    }
    game.shutdown();
}

#[test]
fn no_ai_does_not_suspend_trader_departure() {
    let dir = world();
    let mut game = open_game_with_mobs(&dir.0, MobRegistry::vanilla(), false);
    load(&mut game, WEST);
    let ids = [mounts::WANDERER, "minecraft:trader_llama"].map(|name| {
        let s = game
            .summon(
                name,
                [8.5, -60., 8.5],
                Compound::new().with("NoAI", true).with("DespawnDelay", 40),
            )
            .unwrap();
        game.entities.mob(s).id
    });
    for tick in 1..=40 {
        game.tick_entities();
        for id in ids {
            assert_eq!(
                game.entities
                    .by_id(id)
                    .is_none_or(|s| game.entities.removed(s)),
                tick == 40,
                "{tick} {id}"
            );
        }
    }
    game.shutdown();
}

#[test]
fn idle_mounts_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_CAMEL_IDLE") else {
        return;
    };
    let data = std::fs::read_to_string(path).unwrap();
    let dir = world();
    let mut game = open_game_with_mobs(&dir.0, MobRegistry::vanilla(), false);
    load(&mut game, WEST);
    game.rng = crate::rng::Rng::seeded(25);
    let start = 100_000;
    game.world.tick_at(start);
    let mut camels = Vec::new();
    let mut expected = [Vec::new(), Vec::new()];
    let mut previous = 0;
    for line in data.lines() {
        let row: Vec<_> = line.split_whitespace().collect();
        let time = row[3].parse::<i64>().unwrap();
        if row[2] == "0" {
            let s = game
                .summon_command("minecraft:camel", [8.5, -60., 8.5], None)
                .unwrap();
            game.entities.mob_mut(s).on_ground = true;
            assert_eq!(mounts::pose(game.entities.mob(s)), start + time);
            camels.push(s);
        } else {
            expected[usize::from(row[4] == "true")].push(time - previous);
        }
        previous = time;
    }
    assert_eq!(camels.len(), 30);
    let mut actual = [Vec::new(), Vec::new()];
    for tick in 1..=7200 {
        game.world.tick_at(start + tick);
        for &s in &camels {
            let last = mounts::pose(game.entities.mob(s));
            game.tick_mount(s, mounts::Kind::Camel);
            let now = mounts::pose(game.entities.mob(s));
            if now != last {
                actual[usize::from(now < 0)].push(now.abs() - last.abs());
            }
        }
    }
    for (got, want) in actual.iter().zip(expected.iter()) {
        let mean = |v: &Vec<i64>| v.iter().sum::<i64>() / v.len() as i64;
        assert!(got.len().abs_diff(want.len()) < 25);
        assert!(got.iter().all(|&n| n >= 400));
        assert!(mean(got).abs_diff(mean(want)) < 30);
    }
    game.shutdown();
}

// Keep the victims still and the shots in flight, as in the probe.
fn check_llama_target(scenario: &str, expected: usize) {
    let dir = world();
    let mut game = open_game_with_mobs(&dir.0, MobRegistry::vanilla(), false);
    load(&mut game, WEST);
    game.rng = crate::rng::Rng::seeded(25);
    let pos = [8.5, -60., 8.5];
    let _rx = join_probe(&mut game, [8.5, -60., 10.5]);
    game.players[0].game_mode = if scenario == "creative" {
        GameMode::Creative
    } else {
        GameMode::Survival
    };
    let (llama, victim) = if scenario == "trader" {
        let trader = game
            .summon(
                mounts::WANDERER,
                [6.5, -60., 8.5],
                Compound::new().with("NoAI", true).with("DespawnDelay", 600),
            )
            .unwrap();
        let lead =
            Compound::new().with("UUID", uuid_words(game.entities.mob(trader).uuid.as_u128()));
        let llama = game
            .summon(
                "minecraft:trader_llama",
                pos,
                Compound::new().with("leash", lead),
            )
            .unwrap();
        game.tick_lead(llama);
        (llama, trader)
    } else {
        let llama = game.summon_command("minecraft:llama", pos, None).unwrap();
        (llama, llama)
    };
    match scenario {
        "wolf" => {
            game.summon_command("minecraft:wolf", [8.5, -60., 11.5], None)
                .unwrap();
        }
        "trader" | "mob" => {
            let at = [8.5, -60., 12.5];
            let zombie = game
                .summon("minecraft:zombie", at, Compound::new().with("NoAI", true))
                .unwrap();
            assert!(game.damage_mob(
                victim,
                1.,
                "minecraft:mob_attack",
                Some((game.entities.mob(zombie).id, at)),
                0,
                false
            ));
        }
        "creative" | "survival" => {
            let player = &game.players[0];
            assert!(game.damage_mob(
                victim,
                1.,
                "minecraft:player_attack",
                Some((player.entity_id, player.position)),
                0,
                false
            ));
        }
        _ => panic!("{scenario}"),
    }
    for _ in 0..110 {
        let mob = game.entities.mob_mut(llama);
        mob.ticks += 1;
        let kind = mob.ty.hooks.mount.unwrap();
        game.tick_mount(llama, kind);
    }
    let shots = game
        .entities
        .all_slots()
        .filter(|s| s.pool() == crate::entity::projectile::SPIT.pool)
        .count();
    if scenario == "wolf" {
        assert!(
            shots > 0 && shots.abs_diff(expected) <= 1,
            "{scenario} {shots}"
        );
    } else {
        assert_eq!(shots, expected, "{scenario}");
    }
    game.shutdown();
}

fn check_wolf_avoidance(distance_squared: f64) {
    let dir = world();
    let mut game = open_game_with_mobs(&dir.0, MobRegistry::vanilla(), false);
    load(&mut game, WEST);
    game.rng = crate::rng::Rng::seeded(25);
    game.summon(
        "minecraft:llama",
        [8.5, -60., 4.5],
        Compound::new().with("NoAI", true).with("Strength", 5),
    )
    .unwrap();
    let wolf = game
        .summon_command("minecraft:wolf", [8.5, -60., 7.5], None)
        .unwrap();
    for _ in 0..40 {
        game.tick_entities();
    }
    let [x, _, z] = game.entities.mob(wolf).pos;
    let distance = (x - 8.5).hypot(z - 4.5);
    // Vanilla's flee target is random: recorded pairs ended 7.8 to 11.3 blocks
    // apart, so check the range rather than one recording's value.
    assert!(
        (7.5..=11.5).contains(&distance),
        "{distance}, recorded {}",
        distance_squared.sqrt()
    );
    game.shutdown();
}

#[test]
fn bounces_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BOUNCE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let start = [1.5, 100., 8.5];
    let _rx = join_probe(&mut game, start);
    let mut drops = 0;
    for plot in trace.split("drop ").skip(1) {
        let (header, ticks) = plot.split_once('\n').unwrap();
        let mut fields = header.split_whitespace();
        let floor = match fields.next().unwrap() {
            "slime_block" => block::SLIME_BLOCK,
            "white_bed" => block::WHITE_BED,
            _ => panic!("{header}"),
        };
        game.world.set_block(BlockPos::new(8, 99, 8), floor);
        let kind = fields.next().unwrap();
        let ridden = kind == "ridden";
        let height = fields.next().unwrap().parse::<f64>().unwrap();
        let cover = match kind {
            "carpet" => block::WHITE_CARPET,
            "snow" => "minecraft:snow[layers=2]".parse().unwrap(),
            _ => block::AIR,
        };
        game.world.set_block(BlockPos::new(8, 100, 8), cover);
        let name = match kind {
            "ridden" | "carpet" | "snow" | "slow_falling" => "pig",
            _ => kind,
        };
        let mut data = Compound::new();
        if kind == "slime" {
            data.insert("Size", 3);
            data.insert("Health", 16_f32);
        }
        let slot = drop_mob(
            &mut game,
            &format!("minecraft:{name}"),
            [8.5, 100. + height, 8.5],
            data,
        );
        if kind == "slime" {
            // The probe removes the jump goal for the duration of the fall.
            cube::set_jump_delay(game.entities.mob_mut(slot), u8::MAX);
        }
        if kind == "slow_falling" {
            use crate::effects::{Effect, EffectId};
            let mob = game.entities.mob_mut(slot);
            mob.effects.add(
                mob.id,
                Effect::new(
                    EffectId::named("minecraft:slow_falling").unwrap(),
                    -1,
                    0,
                    true,
                ),
            );
        }
        if ridden {
            game.board_player(0, game.entities.identity(slot).0);
        }
        let mut grounded = 0;
        for (tick, line) in ticks.lines().enumerate() {
            let mut fields = line.split_whitespace();
            assert_eq!(fields.next(), Some("tick"));
            assert_eq!(fields.next().unwrap().parse::<usize>().unwrap(), tick);
            game.tick_entities();
            let mob = game.entities.mob(slot);
            let check = |actual: f64, expected: &str| {
                assert!(
                    (actual - expected.parse::<f64>().unwrap()).abs() < 1e-6,
                    "{header}: {line}, got {actual} for {expected}"
                );
            };
            check(mob.pos[1], fields.next().unwrap());
            check(mob.vel[1], fields.next().unwrap());
            assert_eq!(
                mob.on_ground,
                fields.next() == Some("true"),
                "{header}: {line}"
            );
            grounded = if mob.on_ground { grounded + 1 } else { 0 };
            if ridden {
                check(game.players[0].position[1], fields.next().unwrap());
                check(game.players[0].motion.velocity()[1], fields.next().unwrap());
            }
        }
        assert_eq!(grounded, 5, "{header}");
        if ridden {
            game.unseat(game.players[0].entity_id);
            game.players[0].position = start;
        }
        game.entities.remove_where(|_, _| true);
        drops += 1;
    }
    assert_eq!(drops, 27);
    game.shutdown();
}

/// Plays a plot of `mount-jumps.txt` and returns the first mob's height and
/// whether it is on the ground, a tick at a time.
fn play_jumps(replay: &mut Replay, plot: &Plot) -> Vec<(f64, bool)> {
    let rider = replay.game.players[0].entity_id;
    replay.game.unseat(rider);
    replay.game.players[0].controls = Default::default();
    clear_plot(replay, plot.site);
    let mut mount = 0;
    let mut path = Vec::new();
    let mut pilot = false;
    for tick in 0..100 {
        for (_, verb, rest) in plot.actions.iter().filter(|(when, ..)| due(when, tick)) {
            let game = &mut replay.game;
            match verb.as_str() {
                "fresh" | "lean" | "tie" => {}
                "pilot" => pilot = true,
                "interact" => {
                    game.players[0].tracking.insert(mount);
                    game.interact_mob(0, mount, Hand::Main);
                    if pilot {
                        game.players[0].controls.awaiting_drive = false;
                    }
                }
                "leap" => game.charge_jump(0, rest[2..].parse().unwrap()),
                _ => replay.act(plot, verb, rest),
            }
            if rest.starts_with("summon ") {
                let entities = &replay.game.entities;
                let slot = entities
                    .mob_slots()
                    .find(|&slot| entities.mob(slot).vehicle == 0);
                mount = entities.mob(slot.unwrap()).id;
            }
        }
        let game = &mut replay.game;
        game.players[0].awaiting_teleport = None;
        game.ticks += 1;
        game.tick_dimension();
        let mob = game.entities.mob(game.entities.by_id(mount).unwrap());
        path.push((mob.pos[1], mob.on_ground));
    }
    path
}

fn jump_plots() -> HashMap<String, Plot> {
    let script = include_str!("../../../../../tools/mob-probe/mount-jumps.txt");
    let plots = plots(script).into_iter();
    plots.map(|plot| (plot.name.clone(), plot)).collect()
}

/// A horse saves a jump for its landing and a camel forgets it.
#[test]
fn only_a_horse_remembers_a_jump_asked_for_in_the_air() {
    let (_dir, mut replay) = open_replay();
    for (name, jumps) in [("air_horse", true), ("air_camel", false)] {
        let path = play_jumps(&mut replay, &jump_plots()[name]);
        let landed = path.iter().position(|&(_, ground)| ground).unwrap();
        let floor = path[landed].0;
        let jumped = path[landed..].iter().any(|&(y, _)| y > floor + 0.5);
        assert_eq!(jumped, jumps, "{name}");
    }
}

/// The camel sinks into the ground a little every tick, and that comes off
/// its dash.
#[test]
fn a_dash_starts_from_the_speed_the_camel_had() {
    let (_dir, mut replay) = open_replay();
    let path = play_jumps(&mut replay, &jump_plots()["dash_fresh_0"]);
    let rise = path[10].0 - path[9].0;
    assert!((rise - 0.521_57).abs() < 1e-5, "{rise}");
}

#[test]
fn mount_jumps_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_MOUNT_JUMPS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let plots = jump_plots();
    let (_dir, mut replay) = open_replay();
    let mut wrong = Vec::new();
    let mut checked = 0;
    for case in trace.split("\ncase ").skip(1) {
        let name = case.split(' ').next().unwrap();
        let path = play_jumps(&mut replay, &plots[name]);
        let mut tick = 0;
        for row in case.lines() {
            if let Some(rest) = row.strip_prefix("t ") {
                tick = rest.split(' ').next().unwrap().parse().unwrap();
            } else if let Some(rest) = row.strip_prefix("at E0 ") {
                let f = rest.split(' ').collect::<Vec<_>>();
                let want = (f[2].parse::<f64>().unwrap(), f[10] == "true");
                let got = path[tick];
                checked += 1;
                if (got.0 - want.0).abs() > 1e-6 || got.1 != want.1 {
                    wrong.push(format!("{name} at {tick}: got {got:?}, want {want:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(checked > 0);
}

#[test]
fn a_mount_can_reach_the_viewer_before_its_rider() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let mut viewer = join_probe(&mut game, [8., -60., 6.]);
    let _rider = join_probe(&mut game, [8., -60., 5.]);
    let rider = game.players[1].entity_id;
    let uuid = game.players[1].uuid;
    let vehicle = saddled(&mut game, "horse", uuid);
    let cow = game
        .summon("minecraft:cow", [8., -60., 6.], Compound::new())
        .unwrap();
    let mob = game.entities.identity(cow).0;
    game.entities.links.set_lead(crate::entity::riding::Lead {
        mob,
        holder: rider,
        target: crate::entity::riding::LeadTarget::Entity(uuid),
        unresolved_ticks: 0,
        spin: 0.,
    });
    game.players[0].tracking.insert(mob);
    game.players[0].tracking.insert(vehicle);
    game.players[0].chunks.sent.insert(WEST);
    while viewer.try_recv().is_ok() {}
    assert!(game.ride(rider, vehicle));
    game.sync_peers();

    let link = |holder| {
        encode(&play::SetEntityLink {
            entity: mob,
            holder,
        })
    };
    let seats = |passengers: &[i32]| {
        encode(&play::SetPassengers {
            vehicle,
            passengers,
        })
    };
    let mut packets = || std::iter::from_fn(|| viewer.try_recv().ok()).collect::<Vec<_>>();
    let paired = packets();
    let spawn = paired
        .iter()
        .position(|body| {
            let mut r = Reader::new(body);
            r.varint().unwrap() == ids::ADD_ENTITY && r.varint().unwrap() == rider
        })
        .unwrap();
    for body in [link(rider), seats(&[rider])] {
        assert!(!paired[..spawn].contains(&body));
        assert!(paired[spawn + 1..].contains(&body));
    }
    game.players[0].position[0] = 600.;
    game.sync_peers();
    let removed = packets();
    assert!(removed.contains(&link(0)));
    assert!(removed.contains(&seats(&[])));
    game.players[0].position[0] = 8.;
    game.sync_peers();
    let returned = packets();
    assert!(returned.contains(&link(rider)));
    assert!(returned.contains(&seats(&[rider])));
    game.shutdown();
}

#[test]
fn steering_continues_across_a_restart_and_ends_after_the_extra_tick() {
    fn steering_data(game: &Game) -> Compound {
        let (_, root) = Game::save_vehicle(&game.entities, &game.players[0]).unwrap();
        root.compound("Entity")
            .unwrap()
            .compound("item_based_steering")
            .unwrap()
            .clone()
    }
    for (kind, hand, slot) in [("pig", Hand::Main, 36), ("strider", Hand::Off, 45)] {
        let dir = world();
        let uuid = Uuid::new_v4();
        let mut game = open_game(&dir.0);
        load(&mut game, WEST);
        let data = glowberry_anvil::PlayerData::new(uuid.as_u128(), glowberry_data::WORLD_VERSION);
        let _rx = login(&mut game, uuid, data);
        let id = saddled(&mut game, kind, uuid);
        take_reins(&mut game, 0, id);
        assert_eq!(steering_data(&game).bool("boosting"), Some(false));
        game.boost(0, hand, slot);
        for _ in 0..3 {
            game.tick();
        }
        let saved = steering_data(&game);
        assert_eq!(saved.int("boost_time"), Some(3));
        let duration = saved.int("boost_time_total").unwrap();
        assert!((140..=980).contains(&duration));
        game.leave(1, None);
        game.shutdown();

        let (mut game, _rx) = return_to(&dir.0, uuid);
        game.boost(0, hand, slot);
        assert_eq!(steering_data(&game), saved);
        game.tick();
        assert_eq!(steering_data(&game).int("boost_time"), Some(4));
        let vehicle = game.players[0].controls.vehicle;
        let seat = game.entities.by_id(vehicle).unwrap();
        assert_eq!(boost_duration(game.entities.mob(seat)), Some(duration));
        // The short boost in the probe is active through tick five.
        Boost {
            elapsed: 4,
            total: Some(4),
        }
        .set(game.entities.mob_mut(seat));
        game.tick();
        assert_eq!(steering_data(&game).bool("boosting"), Some(true));
        game.tick();
        let ended = steering_data(&game);
        assert_eq!(ended.bool("boosting"), Some(false));
        assert_eq!(ended.int("boost_time"), Some(6));
        assert_eq!(ended.int("boost_time_total"), Some(0));
        game.boost(0, hand, slot);
        assert_eq!(steering_data(&game).int("boost_time"), Some(0));
        game.shutdown();
    }
}

#[test]
fn mount_clicks_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_MOUNT_CLICKS") else {
        return;
    };
    let rows = std::fs::read_to_string(path).unwrap();
    assert_eq!(rows.lines().count(), 450);
    mount_clicks(&rows);
}

#[test]
fn gear_clicks_leave_room_for_boarding_and_inventory() {
    mount_clicks(
        "camel saddle 8 true false 1 true false false
camel_husk red_carpet 1 true false 1 false false false
camel saddle 3 false true 1 false false false
donkey saddle 2 false false 0 true false false
horse chest 2 false false 1 false false false
nautilus stick[equippable={slot:saddle,equip_on_interact:false}] 16 true false 1 false false false",
    );
}

fn mount_clicks(rows: &str) {
    use crate::entity::mob::vanilla::companions;
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, WEST);
    let pos = [8.5, 96., 8.5];
    let mut clients = [join_probe(&mut game, pos), join_probe(&mut game, pos)];
    game.world.set_day_time(18000);
    for p in &mut game.players {
        p.game_mode = GameMode::Survival;
        p.awaiting_teleport = None;
    }
    for row in rows.lines() {
        let mut fields = row.splitn(4, ' ');
        let kind = fields.next().unwrap();
        let item = crate::game::commands::probe_item(fields.next().unwrap());
        let flags: u8 = fields.next().unwrap().parse().unwrap();
        let expected = fields.next().unwrap();
        let data = Compound::new()
            .with("NoAI", true)
            .with("NoGravity", true)
            .with("Tame", true);
        let slot = game
            .summon(&format!("minecraft:{kind}"), pos, data)
            .unwrap();
        let mob = game.entities.mob_mut(slot);
        companions::tame(mob, game.players[0].uuid);
        if flags & 8 != 0 {
            mob.equip_loot("saddle", &crate::loot::farm_stack("saddle", 1));
        }
        let id = mob.id;
        game.players[0].tracking.insert(id);
        game.players[0].position = [8.5, 96., 6.5];
        game.players[1].position = [8.5, 96., 10.5];
        if flags & 16 == 0 {
            game.climb_aboard(usize::from(flags & 4 == 0), id);
        }
        game.tick_entities();
        let hand = if flags & 1 == 0 {
            Hand::Main
        } else {
            Hand::Off
        };
        let player = &mut game.players[0];
        player.sneaking = flags & 2 != 0;
        let held = crate::game::bows::hand_slot(player, hand);
        player.inventory.set_slot(held, item);
        game.interact_mob(0, id, hand);
        let player = &game.players[0];
        let mob = game.entities.mob(slot);
        let actual = format!(
            "{} {} {} {} {} {}",
            player.controls.vehicle == id,
            player.open_container.is_some(),
            player.inventory.slot(held).count(),
            !mob.equipment("saddle").is_empty(),
            !mob.equipment("body").is_empty(),
            mounts::columns(mob) > 0
        );
        assert_eq!(actual, expected, "{row}");
        game.close_open_container(0, true);
        game.players[0].inventory.set_slot(held, ItemStack::EMPTY);
        game.players[0].tracking.remove(&id);
        for (i, client) in clients.iter_mut().enumerate() {
            if game.players[i].controls.vehicle != 0 {
                game.dismount(i);
            }
            while client.try_recv().is_ok() {}
        }
        game.entities.remove_where(|_, _| true);
    }
    game.shutdown();
}

#[test]
fn a_dead_rider_cannot_drive_open_or_leave_the_mount() {
    for kind in ["horse", "oak_chest_boat"] {
        let dir = world();
        let mut game = open_game(&dir.0);
        load(&mut game, WEST);
        let _rx = join_probe(&mut game, [8.5, -60., 4.5]);
        let uuid = game.players[0].uuid;
        let id = saddled(&mut game, kind, uuid);
        take_reins(&mut game, 0, id);
        game.players[0].awaiting_teleport = None;
        game.players[0].spawn_protection = 0;
        let at = motion(&game, id).0;
        let yaw = game.players[0].yaw;
        game.kill(0);
        use play::{PlayerCommand, Serverbound};
        for packet in [
            Serverbound::MovePlayer(play::MovePlayer {
                position: None,
                rotation: Some([yaw + 90., 30.]),
                on_ground: false,
            }),
            Serverbound::PlayerInput(PlayerInput(1 | 16)),
            Serverbound::PaddleBoat([true, true]),
            Serverbound::PlayerCommand(PlayerCommand::Jump(90)),
            Serverbound::PlayerCommand(PlayerCommand::OpenInventory),
            Serverbound::MoveVehicle(
                play::VehiclePosition {
                    position: [at[0] + 1., at[1], at[2]],
                    rotation: [0.; 2],
                },
                true,
            ),
        ] {
            game.handle_packet(0, packet);
        }
        game.tick_entities();
        assert_eq!(game.players[0].yaw, yaw, "{kind}");
        assert_eq!(motion(&game, id).0, at, "{kind}");
        assert!(game.players[0].open_container.is_none());
        game.handle_packet(0, Serverbound::PlayerInput(PlayerInput(32)));
        game.tick_entities();
        assert_eq!(game.players[0].controls.vehicle, id, "{kind}");
    }
}

#[test]
fn deep_water_only_dismounts_a_living_rider() {
    for dead in [false, true] {
        let dir = world();
        let mut game = open_game(&dir.0);
        load(&mut game, WEST);
        let _rx = join_probe(&mut game, [8.5, -60., 4.5]);
        let uuid = game.players[0].uuid;
        let id = saddled(&mut game, "horse", uuid);
        take_reins(&mut game, 0, id);
        game.players[0].spawn_protection = 0;
        if dead {
            game.kill(0);
        }
        for y in -60..=-55 {
            game.world.set_block(BlockPos::new(8, y, 4), block::WATER);
        }
        game.tick_entities();
        assert_eq!(game.players[0].controls.vehicle == id, dead);
    }
}
