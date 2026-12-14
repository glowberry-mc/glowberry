use super::*;
use crate::{
    config::{Config, LevelType},
    world::{Dimension, chunk::LIGHT_HEIGHT},
};
use glowberry_anvil::{ChunkData, Compression, RegionStorage};
use glowberry_protocol::{Clientbound, item::ItemStack};

fn filled(id: i32) -> ItemStack {
    ItemStack::from_nbt(
        &Compound::new()
            .with("id", "minecraft:filled_map")
            .with("components", Compound::new().with("minecraft:map_id", id)),
    )
    .unwrap()
}

#[test]
fn maps_match_vanilla_pixels_and_packets() {
    let Some(dir) = std::env::var_os("GLOWBERRY_MAP_PROBE") else {
        return;
    };
    for terrain in ["flat", "normal"] {
        let path = Path::new(&dir).join(terrain);
        let scratch = tempfile::tempdir().unwrap();
        let mut world = World::open(&Config {
            world: scratch.path().to_owned(),
            level_type: LevelType::Flat,
            generate_structures: false,
            ..Config::default()
        })
        .unwrap();
        let source = path.join("world");
        let mut regions = RegionStorage::new(
            Dimension::Overworld.folder(&source).join("region"),
            Compression::default(),
            4,
        );
        for z in -5..=10 {
            for x in -5..=11 {
                let Some(bytes) = regions.read(x, z).unwrap() else {
                    continue;
                };
                let data = ChunkData::from_bytes(&bytes).unwrap();
                if data.status.as_ref() != "minecraft:full" && data.status.as_ref() != "full" {
                    continue;
                }
                let chunk = storage::load(data, LIGHT_HEIGHT).unwrap();
                world.chunks.insert(ChunkPos { x, z }, Box::new(chunk));
            }
        }
        let trace = fs::read_to_string(path.join("maps.txt")).unwrap();
        for scale in 0..=4 {
            let id = scale * 3;
            let mut file = read(&source, id).unwrap();
            assert_eq!(i32::from(file.header.scale), scale);
            file.pixels.fill(0);
            world.maps().last = id;
            world.maps().loaded(id, Some(file));
            let stack = filled(id);
            for ingredient in ["paper", "map", "glass_pane"] {
                use glowberry_protocol::item::{Component, ComponentValue as V};
                let input = ItemStack::new(
                    glowberry_data::ItemId::from_name(ingredient).unwrap(),
                    1,
                    None,
                );
                let result = crate::crafting::maps::cartography(world.maps(), &stack, &input)
                    .unwrap_or_default();
                let action = match crate::enchantments::component(
                    &result,
                    "minecraft:map_post_processing",
                ) {
                    Some(Some(Component::Other(V::VarInt(0)))) => "LOCK",
                    Some(Some(Component::Other(V::VarInt(1)))) => "SCALE",
                    _ => "null",
                };
                let expected = format!(
                    "table {scale} minecraft:{ingredient} {} {action}",
                    result.count()
                );
                assert!(trace.lines().any(|line| line == expected), "{expected}");
            }
            for t in 0..20 {
                let name = format!("{scale}-{t}");
                world.carry_map(
                    &stack,
                    1,
                    [if t < 16 { 0.5 } else { 24.5 }, 90., -0.5],
                    18. * t as f32,
                    true,
                );
                let mut body = None;
                world.maps().finish_tick(|_, packet| {
                    let mut bytes = bytes::BytesMut::new();
                    packet.write(&mut bytes);
                    body = Some(bytes.to_vec());
                });
                let pixels = &world.maps().active[&id].file.pixels;
                let expected = fs::read(path.join(format!("{name}.pixels"))).unwrap();
                let diff = expected
                    .iter()
                    .zip(pixels.iter())
                    .enumerate()
                    .filter(|(_, (a, b))| a != b)
                    .map(|(i, (a, b))| (i % 128, i / 128, a, b))
                    .collect::<Vec<_>>();
                assert!(
                    diff.is_empty(),
                    "{terrain} {name} {} differing pixels, first {:?}",
                    diff.len(),
                    &diff[..diff.len().min(12)]
                );
                let packet = fs::read(path.join(format!("{name}.bin"))).ok();
                assert!(
                    body == packet,
                    "{terrain} {name} expected {:?} got {:?}",
                    packet.as_ref().map(|p| &p[..p.len().min(24)]),
                    body.as_ref().map(|p| &p[..p.len().min(24)])
                );
            }
        }
        world.shutdown();
    }
}

#[test]
fn copies_share_pixels_but_each_viewer_gets_their_own_first_patch() {
    use glowberry_data::{StaticRegistry, block};
    use glowberry_protocol::packets::inventory::MapDecoration;
    let scratch = tempfile::tempdir().unwrap();
    let mut world = World::open(&Config {
        world: scratch.path().to_owned(),
        level_type: LevelType::Flat,
        generate_structures: false,
        ..Config::default()
    })
    .unwrap();
    let origin = ChunkPos { x: 0, z: 0 };
    crate::world::tests::load_all(&mut world, &[origin]);
    let point = BlockPos::new(1, -60, 2);
    let id = world.maps().survey("minecraft:overworld", point).unwrap();
    let map = filled(id);
    let copy = crate::crafting::maps::cartography(
        world.maps(),
        &map,
        &ItemStack::new(glowberry_data::ItemId::from_name("map").unwrap(), 1, None),
    )
    .unwrap();
    assert_eq!(copy.count(), 2);
    let types = StaticRegistry::get("minecraft:map_decoration_type").unwrap();
    let kind = |m: &MapDecoration| types.entries[m.kind as usize];
    world.carry_map(&map, 1, [1., -60., 2.], 0., true);
    world.maps().finish_tick(|who, p| {
        assert_eq!(who, 1);
        assert_eq!(p.patch.unwrap().max, [127; 2]);
    });
    world.set_block(BlockPos::new(2, -60, 3), block::DIAMOND_BLOCK);
    let mut updates = Vec::new();
    for _ in 0..5 {
        world.carry_map(&map, 1, [1., -60., 2.], 0., true);
        world.carry_map(&copy, 2, [80., -60., 2.], 0., false);
        world.maps().finish_tick(|who, p| {
            if let Some(rect) = p.patch {
                updates.push((who, rect.min, rect.max));
            }
            if let Some(arrows) = p.decorations {
                assert_eq!(arrows.len(), 2);
                assert_eq!(kind(&arrows[1]), "minecraft:player_off_map");
                assert_eq!(arrows[1].x, 127);
            }
        });
    }
    assert_eq!(updates, [(1, [66, 67], [66, 68]), (2, [0, 0], [127, 127])]);
    assert_eq!(world.maps().active.len(), 1);
    let mut nether = world.open_dimension(Dimension::Nether);
    let mut removed = false;
    for _ in 0..5 {
        world.carry_map(&map, 1, [1., -60., 2.], 0., true);
        world.hand_over(&mut nether);
        nether.carry_map(&copy, 2, [2., 50., 1.], 0., true);
        nether.hand_over(&mut world);
        world.maps().finish_tick(|_, p| {
            if let Some(arrows) = p.decorations {
                assert_eq!(arrows.len(), 1);
                removed = true;
            }
        });
    }
    assert!(removed);
    nether.shutdown();
    let locked = world.maps().lock(id).unwrap();
    assert_eq!(world.maps().can_extend(locked), Some(false));
    let pixels = world.maps().active[&id].file.pixels.clone();
    world.maps().finish_tick(|_, _| unreachable!());
    assert!(world.maps().active.contains_key(&id));
    world.save_level_files();
    world.maps().finish_tick(|_, _| unreachable!());
    assert!(world.maps().active.is_empty());
    world.flush_save().recv().unwrap();
    assert_eq!(last_id(scratch.path()).unwrap(), locked);
    for check in [id, locked] {
        let saved = read(scratch.path(), check).unwrap();
        assert_eq!(saved.header.locked, check == locked);
        assert_eq!(saved.pixels, pixels);
    }
    world.shutdown();
}

#[test]
fn shipwreck_map_search_and_missing_destination() {
    use crate::block_entity::{BlockEntityData, StorageBlockEntity, StorageKind};
    use glowberry_data::block;
    let probe = std::env::var_os("GLOWBERRY_MAP_PROBE");
    for enabled in [false, true] {
        if enabled && probe.is_none() {
            continue;
        }
        let scratch = tempfile::tempdir().unwrap();
        let mut world = World::open(&Config {
            world: scratch.path().to_owned(),
            seed: Some(42),
            level_type: if enabled {
                LevelType::Normal
            } else {
                LevelType::Flat
            },
            generate_structures: enabled,
            ..Config::default()
        })
        .unwrap();
        let pos = BlockPos::new(1, 80, 1);
        world.add_test_chunk(ChunkPos { x: 0, z: 0 }, 0);
        world.set_block(pos, block::CHEST);
        let mut chest = StorageBlockEntity::new(StorageKind::Chest);
        chest.extra = Some(Box::new(
            Compound::new()
                .with("LootTable", "minecraft:chests/shipwreck_map")
                .with("LootTableSeed", 42_i64),
        ));
        world.set_block_entity(pos, BlockEntityData::Storage(chest));
        world.roll_container_loot(pos, 0.);
        assert_eq!(world.waiting_for_map(pos), enabled);
        let start = std::time::Instant::now();
        while world.waiting_for_map(pos) {
            assert!(start.elapsed().as_secs() < 60);
            world.tick();
            world.finish_map_chests();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let chest = world.block_entity(pos).unwrap().as_storage().unwrap();
        let found = chest
            .items
            .iter()
            .find(|s| s.item().name() == "minecraft:buried_treasure_map");
        if enabled {
            let item = found.unwrap().to_nbt(|_| panic!()).unwrap();
            let components = item.compound("components").unwrap();
            let marker = components
                .compound("minecraft:map_decorations")
                .unwrap()
                .compound("+")
                .unwrap();
            assert_eq!(marker.str("type"), Some("minecraft:red_x"));
            let starts =
                fs::read_to_string(Path::new(probe.as_ref().unwrap()).join("starts.txt")).unwrap();
            let expected = starts
                .lines()
                .filter_map(|line| {
                    let mut words = line
                        .split_once("start 42 minecraft:buried_treasure ")?
                        .1
                        .split_whitespace();
                    Some((
                        words.next()?.parse::<i32>().ok()?,
                        words.next()?.parse::<i32>().ok()?,
                    ))
                })
                .min_by_key(|&(x, z)| x.abs().max(z.abs()))
                .unwrap();
            assert_eq!(marker.double("x"), Some(f64::from(expected.0 * 16)));
            assert_eq!(marker.double("z"), Some(f64::from(expected.1 * 16)));
        } else {
            assert!(found.is_none());
            assert!(chest.items.iter().any(|s| !s.is_empty()));
            assert_eq!(world.maps().last, -1);
        }
        world.shutdown();
    }
}

#[test]
fn breaking_an_unopened_camp_chest_still_locates_its_map() {
    use crate::{
        block_entity::{StorageBlockEntity, StorageKind},
        rng::Rng,
    };
    use glowberry_data::block;
    let Some(dir) = std::env::var_os("GLOWBERRY_MAP_PROBE") else {
        return;
    };
    let starts = fs::read_to_string(Path::new(&dir).join("starts.txt")).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut world = World::open(&Config {
        world: scratch.path().to_owned(),
        seed: Some(42),
        level_type: LevelType::Normal,
        generate_structures: true,
        ..Config::default()
    })
    .unwrap();
    world.add_test_chunk(ChunkPos { x: 0, z: 0 }, 0);
    let pos = BlockPos::new(1, 80, 1);
    let mut rng = Rng::seeded(1);
    let mut chest = StorageBlockEntity::new(StorageKind::Chest);
    // This seed selects the swamp camp from the common chest table.
    chest.extra = Some(Box::new(
        Compound::new()
            .with("LootTable", "minecraft:chests/abandoned_camp_common_chest")
            .with("LootTableSeed", 5_i64),
    ));
    assert!(
        world
            .broken_chest(pos, block::CHEST, chest, &mut rng)
            .is_none()
    );
    let start = std::time::Instant::now();
    let (at, storage) = loop {
        assert!(start.elapsed().as_secs() < 60);
        world.tick();
        if let Some(drop) = world.finish_map_chests().pop() {
            break drop;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert_eq!(at, pos);
    let item = storage
        .into_items()
        .find(|s| s.item().name() == "minecraft:abandoned_camp_map")
        .unwrap()
        .to_nbt(|_| panic!())
        .unwrap();
    let components = item.compound("components").unwrap();
    let marker = components
        .compound("minecraft:map_decorations")
        .unwrap()
        .compound("+")
        .unwrap();
    let x = marker.double("x").unwrap() as i32 / 16;
    let z = marker.double("z").unwrap() as i32 / 16;
    assert!(
        starts.contains(&format!("start 42 minecraft:abandoned_camp_swamp {x} {z} ")),
        "{marker:?}"
    );
    assert_eq!(
        components
            .compound("minecraft:item_name")
            .unwrap()
            .str("translate"),
        Some("filled_map.swamp_camp_map")
    );
    world.shutdown();
}
