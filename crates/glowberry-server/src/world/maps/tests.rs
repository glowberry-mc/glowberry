use super::*;
use crate::{
    config::{Config, LevelType},
    world::{Dimension, chunk::LIGHT_HEIGHT, wait::Wait},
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
                check_update(&mut world, &path, id, &name);
            }
        }
        if terrain == "flat" {
            for (id, mode, count) in [(15, "idle", 30), (16, "nether", 100)] {
                let mut file = read(&source, id).unwrap();
                file.pixels.fill(0);
                world.maps().last = id;
                world.maps().loaded(id, Some(file));
                let stack = filled(id);
                if mode == "nether" {
                    let mut nether = world.open_dimension(Dimension::Nether);
                    world.hand_over(&mut nether);
                    // Ceiling pixels need a loaded chunk but sample no terrain.
                    for z in -5..=4 {
                        for x in -4..=4 {
                            nether.add_test_chunk(ChunkPos { x, z }, 0);
                        }
                    }
                    for t in 0..count {
                        nether.time = if t < 40 { t } else { 24000 * (t / 40) + 10 * t };
                        nether.set_day_time(nether.time * 3);
                        nether.carry_map(&stack, 1, [0.5, 70., -0.5], 90., true);
                        check_update(&mut nether, &path, id, &format!("{mode}-{t}"));
                    }
                    nether.hand_over(&mut world);
                    nether.shutdown();
                } else {
                    for t in 0..count {
                        let yaw = 18. * (t - 11).max(0) as f32;
                        world.carry_map(&stack, 1, [0.5, 90., -0.5], yaw, true);
                        check_update(&mut world, &path, id, &format!("{mode}-{t}"));
                    }
                }
            }
        }
        world.shutdown();
    }
}

fn recorded_frame(path: &Path) -> crate::entity::frame::Frame {
    use crate::entity::{mob::MobRegistry, saved::StoredEntity};
    let nbt = glowberry_nbt::read_disk_compound(
        fs::File::open(path.join("frame.nbt")).unwrap(),
        Limits::network(),
    )
    .unwrap();
    let Ok(StoredEntity::Frame(frame)) =
        StoredEntity::read_counting(nbt, &MobRegistry::vanilla(), &mut Default::default())
    else {
        panic!("missing frame");
    };
    frame
}

#[test]
fn marker_rotations_and_silent_ticks_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_MAP_PROBE") else {
        return;
    };
    let path = Path::new(&dir).join("flat");
    let mut frame = recorded_frame(&path);
    let scratch = tempfile::tempdir().unwrap();
    let mut world = World::open(&Config {
        world: scratch.path().to_owned(),
        inline_io: true,
        ..Config::default()
    })
    .unwrap();
    let mut nether = world.open_dimension(Dimension::Nether);
    for (id, name, in_nether) in [
        (17, "nether", true),
        (18, "overworld", false),
        (19, "away", true),
        (20, "return", false),
    ] {
        if in_nether {
            world.hand_over(&mut nether);
        }
        let pos = BlockPos::new(2, if in_nether { 90 } else { -60 }, -3);
        let level = if in_nether { &mut nether } else { &mut world };
        let mut file = read(&path.join("world"), id).unwrap();
        file.extra.remove("banners");
        file.extra.remove("frames");
        level.maps().last = id;
        level.maps().loaded(id, Some(file));
        frame.item = filled(id);
        level.add_test_chunk(ChunkPos { x: 0, z: -1 }, 0);
        level.set_block(
            pos,
            glowberry_data::BlockId::from_name("red_banner")
                .unwrap()
                .default_state(),
        );
        for t in 0..46 {
            level.time = 10 + t;
            if t == 0 {
                assert!(level.mark_banner(id, pos));
            }
            if matches!(t, 0 | 10 | 40) {
                level.maps().display(&frame, std::iter::once(1), 10 + t);
            }
            level.carry_map(
                &frame.item,
                1,
                [if t < 30 { 100. } else { 400. }, 90., 0.],
                90.,
                false,
            );
            check_update(level, &path, id, &format!("markers-{name}-{t}"));
        }
        if in_nether {
            nether.hand_over(&mut world);
        }
    }
    nether.shutdown();
    world.shutdown();
}

fn check_update(world: &mut World, path: &Path, id: i32, name: &str) {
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
        "{name} {} differing pixels, first {:?}",
        diff.len(),
        &diff[..diff.len().min(12)]
    );
    let packet = fs::read(path.join(format!("{name}.bin"))).ok();
    assert!(
        body == packet,
        "{name} expected {:?} got {:?}",
        packet.as_ref().map(|p| &p[..p.len().min(24)]),
        body.as_ref().map(|p| &p[..p.len().min(24)])
    );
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
        inline_io: true,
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
            inline_io: true,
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
        assert!(world.roll_container_loot(pos, 0., None, Default::default()));
        assert_eq!(world.waiting_for_map(pos), enabled);
        let mut wait = Wait::new("the map's destination");
        while world.waiting_for_map(pos) {
            wait.on_world(&world);
            world.tick();
            world.finish_map_chests(Default::default());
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
fn repeat_maps_finish_while_chunks_are_still_generating() {
    let scratch = tempfile::tempdir().unwrap();
    let mut world = World::open(&Config {
        world: scratch.path().to_owned(),
        seed: Some(42),
        level_type: LevelType::Flat,
        generate_structures: true,
        inline_io: true,
        ..Config::default()
    })
    .unwrap();
    // Each distant request queues its own 5 by 5 square of terrain.
    for x in [100, 200, 300] {
        assert!(world.chunk(ChunkPos { x, z: 0 }).is_none());
    }
    let target = MapTarget {
        structures: &["minecraft:village_plains"],
        decoration: "minecraft:village_plains",
        radius: 100,
        zoom: 2,
        skip_known: true,
    };
    for (x, z) in [(9, 11), (-29, -21)] {
        let mut search = world.search_map(BlockPos::new(8, -60, 8), target);
        let mut wait = Wait::new("the next village map");
        let map = loop {
            wait.on_world(&world);
            world.tick();
            assert!(
                world.waiting_chunks() > 0,
                "generation drained before the map"
            );
            if let Poll::Ready(map) = world.poll_map(&mut search) {
                break map.unwrap();
            }
        };
        let marker = map
            .compound("minecraft:map_decorations")
            .unwrap()
            .compound("+")
            .unwrap();
        assert_eq!(marker.double("x"), Some(f64::from(x * 16)));
        assert_eq!(marker.double("z"), Some(f64::from(z * 16)));
    }
    world.shutdown();
}

#[test]
fn one_landmark_search_leaves_the_workers_before_the_next_joins() {
    let scratch = tempfile::tempdir().unwrap();
    let world = World::open(&Config {
        world: scratch.path().to_owned(),
        level_type: LevelType::Flat,
        ..Config::default()
    })
    .unwrap();
    let look = || {
        let target = MapTarget {
            structures: &[],
            decoration: "",
            radius: 1,
            zoom: 0,
            skip_known: false,
        };
        world.search_landmark(BlockPos::new(0, 0, 0), target)
    };
    let resume = world.io.pause();
    let first = look();
    assert!(first.is_some() && look().is_none());
    // The dolphin is gone, but its job is still in the queue.
    drop(first);
    assert!(look().is_none());
    drop(resume);
    let wait = Wait::new("the first search to end");
    while look().is_none() {
        wait.on_thread();
    }
}

#[test]
fn breaking_an_unopened_camp_chest_still_locates_its_map() {
    use crate::block_entity::{StorageBlockEntity, StorageKind};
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
        inline_io: true,
        ..Config::default()
    })
    .unwrap();
    world.add_test_chunk(ChunkPos { x: 0, z: 0 }, 0);
    let pos = BlockPos::new(1, 80, 1);
    let mut chest = StorageBlockEntity::new(StorageKind::Chest);
    // This seed selects the swamp camp from the common chest table.
    chest.extra = Some(Box::new(
        Compound::new()
            .with("LootTable", "minecraft:chests/abandoned_camp_common_chest")
            .with("LootTableSeed", 5_i64),
    ));
    assert!(world.broken_chest(pos, block::CHEST, chest).is_none());
    let mut wait = Wait::new("the map's destination");
    let (at, storage) = loop {
        wait.on_world(&world);
        world.tick();
        if let Some(drop) = world.finish_map_chests(Default::default()).pop() {
            break drop;
        }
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

#[test]
fn explorer_outline_matches_vanilla_before_surveying() {
    let Some(dir) = std::env::var_os("GLOWBERRY_MAP_PROBE") else {
        return;
    };
    let path = Path::new(&dir).join("normal");
    let mut file = read(&path.join("world"), 15).unwrap();
    file.pixels.fill(0);
    file.outline(&glowberry_terrain::Generator::new(42));
    let expected = fs::read(path.join("outline.pixels")).unwrap();
    assert_eq!(
        file.pixels
            .iter()
            .zip(expected.iter())
            .filter(|(a, b)| a != b)
            .count(),
        0
    );
}

#[test]
fn removing_a_frame_during_a_read_cannot_restore_its_marker() {
    let Some(dir) = std::env::var_os("GLOWBERRY_MAP_PROBE") else {
        return;
    };
    let path = Path::new(&dir).join("flat");
    let frame = recorded_frame(&path);
    let id = crate::crafting::maps::id(&frame.item).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    fs::create_dir_all(scratch.path().join(DIRECTORY)).unwrap();
    let name = Path::new(DIRECTORY).join(format!("{id}.dat"));
    fs::copy(path.join("world").join(&name), scratch.path().join(&name)).unwrap();
    let mut world = World::open(&Config {
        world: scratch.path().to_owned(),
        level_type: LevelType::Flat,
        generate_structures: false,
        ..Config::default()
    })
    .unwrap();
    assert!(
        read(scratch.path(), id)
            .unwrap()
            .extra
            .list("frames")
            .is_some_and(|list| !list.is_empty())
    );
    world.maps().display(&frame, std::iter::empty(), 0);
    world.maps().remove_frame(&frame);
    for _ in 0..2 {
        world.flush_save().recv().unwrap();
        world.tick();
    }
    assert!(world.maps().active[&id].file.extra.list("frames").is_none());
    world.shutdown();
    assert!(
        read(scratch.path(), id)
            .unwrap()
            .extra
            .list("frames")
            .is_none()
    );
}
