use super::*;
use crate::{
    entity::{
        mob::{MobRegistry, test_type},
        physics::tests::Grid,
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
    assert_eq!(game.vehicle(0), Some(horse));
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

#[test]
fn riding_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_RIDING_TRACE") else {
        return;
    };
    let path = std::path::Path::new(&path);
    let mut mob = Mob::new(test_type("pig"), 1, [0.; 3]);
    let mut ticks = 0;
    for line in std::fs::read_to_string(path.join("mobs.txt"))
        .unwrap()
        .lines()
    {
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
                assert_eq!(leads::leashable(&mob), allowed == "true", "{kind}");
                if leads::leashable(&mob) {
                    assert_eq!((elastic, snap), ("6.0", "12.0"));
                }
            }
            ["seat", _, mounted, offset] => {
                let can_mount = mob.type_id.name() == storm::HORSE || stick(&mob).is_some();
                assert_eq!(can_mount, mounted == "true");
                let at = seat(&mob, None);
                close(std::array::from_fn(|i| at[i] - mob.pos[i]), offset);
            }
            ["exit", _, yaw, blocked, at] => {
                mob.yaw = yaw.parse().unwrap();
                let mut grid = Grid::default();
                for x in 3..15 {
                    for z in 3..15 {
                        grid.0.insert((x, 99, z), block::STONE);
                    }
                }
                for x in [7, 9].into_iter().take(blocked.parse().unwrap()) {
                    for y in [100, 101] {
                        grid.0.insert((x, y, 8), block::STONE);
                    }
                }
                close(dismount_position(&grid, &mob, mob.yaw), at);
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
                assert_eq!(stick(&mob).unwrap().1, wear.parse::<u16>().unwrap());
                mob.state[3..].copy_from_slice(&duration.parse::<u16>().unwrap().to_ne_bytes());
            }
            ["boost", _, wear, "-"] => {
                assert_eq!(stick(&mob).unwrap().1, wear.parse::<u16>().unwrap())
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
                let intact = leads::within_reach(delta, 1.8 - cow.dimensions()[1]);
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
                close(seat(&parent, Some(&child)), offset);
            }
            ["positions", first, second] => {
                let cow = Mob::new(test_type("cow"), 1, [15.5, 100., 8.5]);
                let mut chicken = Mob::new(test_type("chicken"), 2, [0.; 3]);
                let mut zombie = Mob::new(test_type("zombie"), 3, [0.; 3]);
                zombie.set_age(-24000);
                chicken.pos = seat(&cow, Some(&chicken));
                close(chicken.pos, first);
                close(seat(&chicken, Some(&zombie)), second);
            }
            ["tree", _, _, "3"] | ["untie", "true", "true"] => {}
            _ => panic!("unexpected trace row {line}"),
        }
    }
    assert_eq!(ticks, 1040);
    let bytes = std::fs::read(path.join("riding.nbt")).unwrap();
    let data =
        glowberry_nbt::read_disk_compound_slice(&mut &bytes[..], Limits::unlimited()).unwrap();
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
