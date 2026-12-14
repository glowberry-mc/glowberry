use super::*;
use crate::{
    entity::{
        mob::{MobRegistry, test_type, vanilla::storm},
        physics::tests::Grid,
        riding::seat,
        saved::{StoredEntity, uuid_words},
    },
    game::{
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        leads,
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
    game.tick_leads();
    assert_eq!(game.entities.links.knots.len(), 1);
    game.save_entities();
    // Save before the next tick has moved the passengers to the new chunk.
    let before = game.entities.mob(root).pos;
    game.entities.mob_mut(root).pos[0] = 16.5;
    game.entities.refile(root, before);
    game.shutdown_entities();
    game.world.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, EAST);
    game.tick_leads();
    assert_eq!(game.entities.len(), 5);
    assert!(game.entities.links.knots.is_empty());
    load(&mut game, WEST);
    game.tick_leads();
    assert_eq!(game.entities.len(), 6);
    assert_eq!(uuids(&game), expected);
    let [knot] = &game.entities.links.knots[..] else {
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
    game.tick_entities();
    for slot in [cow, chicken, zombie] {
        assert_eq!(game.entities.mob(slot).ticks, 1);
    }
    game.world.set_block(fence, block::AIR);
    game.tick_leads();
    game.tick_leads();
    assert!(game.entities.links.knots.is_empty());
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
    game.entities.mob_mut(horse).on_ground = true;
    game.charge_jump(0, 90);
    game.tick_entities();
    game.position_players();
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
                for &(x, z) in &blocked {
                    for y in [100, 101] {
                        grid.0.insert((x, y, z), block::STONE);
                    }
                }
                close(dismount_position(&grid, &mob, mob.yaw), at);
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
                close(dismount_position(&grid, &mob, 0.), at);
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
                    leads::pull(&mut cow, delta, 1.8);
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
    let Vehicle::Mob(slot) = game.vehicle(0).unwrap();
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
    game.position_players();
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
            .summon(&format!("minecraft:{name}"), [8.5, 100., 8.5], nbt)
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
        let seated = rider.is_some_and(|s| game.entities.excluded_from_spawn_caps(s));
        game.tick_entities();
        assert_eq!(game.entities.removed(root), root_gone == "true", "{line}");
        if let Some(rider) = rider {
            assert_eq!(game.entities.removed(rider), rider_gone == "true", "{line}");
            let counted = usize::from(!game.entities.excluded_from_spawn_caps(rider));
            let row = format!("passenger {kind} {} {counted}", !seated);
            assert!(trace.lines().any(|s| s == row), "{row}");
        }
        game.entities.remove_where(|_, _| true);
    }
    game.players[0].position = [8.5, 100., 8.5];
    replay_leads(&mut game, &mut packets, trace);
    game.entities.remove_where(|_, _| true);
    replay_order(&mut game, trace);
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
    game.tick_leads();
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
    game.position_players();
    close(game.players[0].position, before);
    game.entities.mob_mut(pig).pos[0] += 0.25;
    game.tick_entities();
    game.position_players();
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
    game.tick_leads();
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
    let knot = game.entities.links.knots[0].id;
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
    assert!(game.use_knot(0, knot, true));
    check(packets, game, "punch");
    game.tick_leads();
    check(packets, game, "after-punch");
}
