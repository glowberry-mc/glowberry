use super::*;
use crate::entity::saved::StoredEntity;
use glowberry_data::spawns::{self, Category};

fn compound(hex: &str) -> glowberry_nbt::Compound {
    let bytes: Vec<_> = hex
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    glowberry_nbt::read_disk_compound_slice(&mut &bytes[..], glowberry_nbt::Limits::unlimited())
        .unwrap()
}

#[test]
fn guardian_bounds_and_elders_match_monument() {
    let Some(path) = std::env::var_os("GLOWBERRY_MONUMENT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let start = compound(trace.lines().find_map(|l| l.strip_prefix("nbt ")).unwrap());
    let root = ChunkPos {
        x: start.int("ChunkX").unwrap(),
        z: start.int("ChunkZ").unwrap(),
    };
    let bounds = glowberry_structures::Bounds::from_nbt(
        start
            .list("Children")
            .unwrap()
            .iter()
            .next()
            .unwrap()
            .as_compound()
            .unwrap(),
    )
    .unwrap();
    let id = "minecraft:monument";
    tests::scratch_world("guardian-bounds", |world| {
        world.add_test_chunk(root, 0);
        storage::set_structure_start(world.chunks.get_mut(&root).unwrap(), id, start);
        let mut faces = 0;
        for line in trace.lines().filter_map(|l| l.strip_prefix("boundary ")) {
            let mut fields = line.split_whitespace();
            let [x, y, z] = std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
            let pos = BlockPos::new(x, y, z);
            let chunk = ChunkPos::of_block(pos);
            if world.loaded(chunk).is_none() {
                world.add_test_chunk(chunk, 0);
            }
            storage::set_structure_references(
                world.chunks.get_mut(&chunk).unwrap(),
                id,
                &[(root.x, root.z)],
            );
            let list = world.spawn_override(pos, Category::Monster);
            let inside = fields.next() == Some("true");
            assert_eq!(list.is_some(), inside, "{line}");
            if let Some(list) = list {
                let [entry] = list.entries else {
                    panic!("expected one monster");
                };
                assert_eq!(
                    (entry.entity.name(), entry.min, entry.max),
                    ("minecraft:guardian", 2, 4)
                );
                assert_eq!(spawns::category(entry.entity), Some(Category::Monster));
                assert!(
                    world
                        .mob_registry()
                        .get(entry.entity)
                        .unwrap()
                        .natural_spawn()
                        .is_some()
                );
            }
            if let (Some(axolotls_empty), Some(underground_empty)) = (fields.next(), fields.next())
            {
                for (category, expected_empty) in [
                    (Category::Axolotls, axolotls_empty == "true"),
                    (
                        Category::UndergroundWaterCreature,
                        underground_empty == "true",
                    ),
                ] {
                    let over = world.spawn_override(pos, category);
                    assert_eq!(over.is_some(), inside, "{line}");
                    if let Some(over) = over {
                        assert_eq!(over.weight == 0, expected_empty, "{line}");
                    }
                }
            }
            faces += 1;
        }
        assert_eq!(faces, 12);
        let mut elders = 0;
        for hex in trace
            .lines()
            .filter_map(|l| l.strip_prefix("final entity "))
        {
            let mut tag = compound(hex.split_whitespace().next().unwrap());
            let mut uuid = None;
            for _ in 0..2 {
                let StoredEntity::Mob(mob) =
                    StoredEntity::read_counting(tag, world.mob_registry(), &mut Default::default())
                        .unwrap()
                else {
                    panic!("dormant elder")
                };
                assert_eq!(mob.type_id.name(), "minecraft:elder_guardian");
                assert!(mob.excluded_from_spawn_caps());
                assert_eq!(mob.health, 80.);
                assert!(bounds.contains(mob.pos.map(|v| v.floor() as i32)));
                assert_eq!(*uuid.get_or_insert(mob.uuid), mob.uuid);
                tag = StoredEntity::Mob(mob).into_nbt().unwrap();
            }
            elders += 1;
        }
        assert_eq!(elders, 3);
    });
}

#[test]
fn monument_override_and_saved_elders_work_without_trace() {
    use glowberry_nbt::{Compound, Tag};

    let id = "minecraft:monument";
    let root = ChunkPos { x: 2, z: 3 };
    let bounds = [19, 39, 51, 76, 61, 108];
    let piece = Compound::new().with("BB", Tag::int_array(bounds));
    let start = Compound::new()
        .with("id", id)
        .with("ChunkX", root.x)
        .with("ChunkZ", root.z)
        .with("Children", vec![Tag::compound(piece)]);

    tests::scratch_world("monument-unit", |world| {
        world.add_test_chunk(root, 0);
        storage::set_structure_start(world.chunks.get_mut(&root).unwrap(), id, start);

        let inside = BlockPos::new(48, 50, 80);
        let outside = BlockPos::new(48, 62, 80);
        for pos in [inside, outside] {
            let chunk = ChunkPos::of_block(pos);
            if world.loaded(chunk).is_none() {
                world.add_test_chunk(chunk, 0);
            }
            storage::set_structure_references(
                world.chunks.get_mut(&chunk).unwrap(),
                id,
                &[(root.x, root.z)],
            );
        }

        let monsters = world.spawn_override(inside, Category::Monster).unwrap();
        assert_eq!(monsters.entries.len(), 1);
        assert_eq!(monsters.entries[0].entity.name(), "minecraft:guardian");
        assert!(world.spawn_override(outside, Category::Monster).is_none());
        assert_eq!(
            world
                .spawn_override(inside, Category::Axolotls)
                .unwrap()
                .weight,
            0
        );
        assert_eq!(
            world
                .spawn_override(inside, Category::UndergroundWaterCreature)
                .unwrap()
                .weight,
            0
        );
        assert!(world.spawn_override(outside, Category::Axolotls).is_none());

        let elder_nbt = Compound::new()
            .with("id", "minecraft:elder_guardian")
            .with("UUID", Tag::int_array([1, 2, 3, 4]))
            .with(
                "Pos",
                vec![Tag::Double(48.5), Tag::Double(50.0), Tag::Double(80.5)],
            )
            .with(
                "Motion",
                vec![Tag::Double(0.0), Tag::Double(0.0), Tag::Double(0.0)],
            )
            .with("Rotation", vec![Tag::Float(0.0), Tag::Float(0.0)])
            .with("Health", 80.0f32)
            .with("PersistenceRequired", true);
        let StoredEntity::Mob(mob) =
            StoredEntity::read_counting(elder_nbt, world.mob_registry(), &mut Default::default())
                .unwrap()
        else {
            panic!("elder guardian went dormant");
        };
        assert_eq!(mob.type_id.name(), "minecraft:elder_guardian");
        assert!(mob.excluded_from_spawn_caps());
        assert_eq!(mob.health, 80.0);
    });
}
