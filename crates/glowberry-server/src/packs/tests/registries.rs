//! Each set of registry ids belongs to one process, as on a dedicated server.
use super::*;
use glowberry_data::{SyncedRegistry, registries::is_open};
use glowberry_nbt::{Limits, Tag, read_network_slice};
use glowberry_protocol::{
    Clientbound, Reader,
    packets::config::{KnownPack, RegistryData, SelectKnownPacks},
};

fn copy(from: &Path, to: &Path) {
    if from.is_file() {
        fs::copy(from, to).unwrap();
    } else {
        fs::create_dir_all(to).unwrap();
        for entry in from.read_dir().unwrap() {
            let entry = entry.unwrap();
            copy(&entry.path(), &to.join(entry.file_name()));
        }
    }
}

fn entries(r: &mut Reader) -> Vec<(String, Option<Tag>)> {
    let mut result = Vec::new();
    for _ in 0..r.varint().unwrap() {
        let name = r.string(32767).unwrap().to_owned();
        let tag = r.bool().unwrap().then(|| {
            let mut rest = r.bytes(r.remaining()).unwrap();
            let value = read_network_slice(&mut rest, Limits::network()).unwrap();
            *r = Reader::new(rest);
            value
        });
        result.push((name, tag));
    }
    assert_eq!(r.remaining(), 0);
    result
}

fn wire(folder: &Path, rows: &str) {
    let mut full = false;
    let mut checked = 0;
    for row in rows.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        let file = || fs::read(folder.join("blobs").join(fields[2])).unwrap();
        let mut bytes = bytes::BytesMut::new();
        match fields[..] {
            ["client", known] => full = known == "none",
            ["sent", "select_known_packs", ..] => {
                SelectKnownPacks(&[KnownPack::vanilla_core()]).write(&mut bytes);
                assert_eq!(bytes[..], file());
            }
            ["sent", "registry_data", ..] => {
                let recorded = file();
                let mut theirs = Reader::new(&recorded);
                let name = theirs.string(32767).unwrap();
                if !is_open(name.trim_start_matches("minecraft:")) {
                    continue;
                }
                let registry = SyncedRegistry::get(name).unwrap();
                RegistryData {
                    registry,
                    with_contents: full,
                }
                .write(&mut bytes);
                let mut ours = Reader::new(&bytes);
                assert_eq!(ours.string(32767).unwrap(), name);
                let ours = entries(&mut ours);
                let theirs = entries(&mut theirs);
                assert_eq!(ours.len(), theirs.len(), "{name}");
                // Vanilla sorts all names together. Glowberry preserves baked ids.
                let by_name: BTreeMap<_, _> = theirs.into_iter().collect();
                for (key, tag) in ours {
                    assert_eq!(tag, by_name[&key], "{name} {key}, full {full}");
                }
                checked += 1;
            }
            _ => {}
        }
    }
    assert_eq!(
        checked,
        glowberry_data::registries::open_kinds().count() * 2
    );
}

fn cases(folder: PathBuf, mode: &str, include: impl Fn(&str) -> bool) {
    const CASE: &str = "GLOWBERRY_REGISTRY_CASE";
    let trace = fs::read_to_string(folder.join(format!("{mode}.tsv"))).unwrap();
    let mut count = 0;
    for rows in trace.split("case\t").skip(1) {
        let name = rows.lines().next().unwrap();
        if !include(name) {
            continue;
        }
        count += 1;
        let Ok(selected) = std::env::var(CASE) else {
            child(CASE, name);
            continue;
        };
        if selected != name {
            continue;
        }
        let server = Server::new(name);
        let packs = folder.join("packs").join(name);
        let to = server.0.join("world/datapacks");
        if packs.exists() {
            copy(&packs, &to);
        }
        // The all-kinds pack also tags a timeline, outside the open registries.
        if name == "one" {
            fs::remove_file(to.join("a/data/minecraft/tags/timeline/universal.json")).unwrap();
        }
        let mut config = server.config();
        config.inline_io = true;
        let opened = World::open(&config);
        if rows.lines().any(|row| row == "opened\tTrue") {
            let world = opened.unwrap_or_else(|e| panic!("{name}: {e}"));
            if mode == "wire" {
                wire(&folder, rows);
            }
            world.shutdown();
        } else {
            assert!(opened.is_err(), "{name} should fail");
        }
    }
    assert!(count > 0);
}

#[test]
fn registry_wire() {
    if let Some(dir) = std::env::var_os("GLOWBERRY_REGISTRY_TRACE") {
        cases(PathBuf::from(dir).join("wire"), "wire", |_| true);
    }
}

#[test]
fn registry_broken_references() {
    if let Some(dir) = std::env::var_os("GLOWBERRY_PACK_BROKEN_TRACE") {
        cases(dir.into(), "broken", |name| {
            matches!(
                name,
                "damage_tag_missing" | "pot_empty" | "timeline_clock" | "table_enchantment"
            )
        });
    }
}

fn fixture(dir: &Path) {
    let pack = dir.join("datapacks/extra");
    Server::write(
        &pack,
        &[
            (
                "data/test/tags/damage_type/hot.json",
                r#"{"values":["test:first"]}"#,
            ),
            (
                "data/minecraft/tags/enchantment/in_enchanting_table.json",
                r#"{"values":["test:first"]}"#,
            ),
        ],
    );
    let source = PathBuf::from(std::env::var_os("GLOWBERRY_DATA_DIR").unwrap());
    for kind in glowberry_data::registries::open_kinds() {
        let registry = SyncedRegistry::get(&format!("minecraft:{kind}")).unwrap();
        let first = registry.entries[0];
        let stock = glowberry_bake::resource_path(kind, first);
        let path = pack.join(format!("data/test/{kind}/first.json"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(source.join(stock), path).unwrap();
    }
}

fn open_world(dir: &Path) -> World {
    World::open(&Config {
        world: dir.into(),
        level_type: LevelType::Flat,
        inline_io: true,
        seed: Some(42),
        ..Config::default()
    })
    .unwrap()
}

#[test]
fn extra_entries_reach_their_tables_and_both_clients() {
    if !alone() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    let world = open_world(dir.path());
    for kind in glowberry_data::registries::open_kinds() {
        let registry = SyncedRegistry::get(&format!("minecraft:{kind}")).unwrap();
        let id = registry.id_of("test:first").unwrap() as usize;
        assert_eq!(id + 1, registry.entries.len());
        assert!(!registry.is_vanilla(id));
        assert_eq!(registry.entry_nbt(id), registry.entry_nbt(0), "{kind}");
        for with_contents in [true, false] {
            let mut bytes = bytes::BytesMut::new();
            RegistryData {
                registry,
                with_contents,
            }
            .write(&mut bytes);
            let mut r = Reader::new(&bytes);
            assert_eq!(r.string(32767).unwrap(), registry.name);
            let values = entries(&mut r);
            assert_eq!(values[0].1.is_some(), with_contents);
            assert!(values[id].1.is_some(), "{kind}");
        }
        // These components persist names but are sent as numeric holders.
        let component = match kind {
            "jukebox_song" => Some("jukebox_playable".to_owned()),
            "trim_material" => Some("provides_trim_material".to_owned()),
            "damage_type" | "instrument" => Some(kind.to_owned()),
            _ => kind
                .strip_suffix("_sound_variant")
                .map(|name| format!("{name}/sound_variant"))
                .or_else(|| {
                    kind.strip_suffix("_variant")
                        .map(|name| format!("{name}/variant"))
                }),
        };
        if let Some(component) = component {
            use glowberry_nbt::Compound;
            let key = format!("minecraft:{component}");
            let data = Compound::new()
                .with("id", "minecraft:stick")
                .with("components", Compound::new().with(&*key, "test:first"));
            let stack = glowberry_protocol::item::ItemStack::from_nbt(&data).unwrap();
            let ty = glowberry_protocol::item::ComponentType::from_name(&key).unwrap();
            assert!(stack.patch().unwrap().get(ty).flatten().is_some(), "{key}");
            let saved = stack.to_nbt(|_| panic!("lost {key}")).unwrap();
            assert_eq!(
                saved.compound("components").unwrap().str(&key),
                Some("test:first")
            );
            if kind == "jukebox_song" {
                assert_eq!(
                    crate::block_entity::display::song(&stack).unwrap().id,
                    id as i32
                );
            }
        }
        match kind {
            "damage_type" => {
                let damage = glowberry_data::DamageKind::named("test:first").unwrap();
                assert_eq!(damage.registry_name(), "test:first");
                assert!(
                    damage.has(glowberry_data::TagKey::lookup(registry.name, "test:hot").unwrap())
                );
                assert_eq!(
                    damage.death_message().0,
                    glowberry_data::DamageKind::named(registry.entries[0])
                        .unwrap()
                        .death_message()
                        .0
                );
                assert!(damage.exhaustion().is_finite());
                assert!(!damage.player_hurt_sound().is_empty());
            }
            "enchantment" => {
                assert_eq!(
                    glowberry_data::enchantments::definition(id as i32)
                        .unwrap()
                        .name,
                    "test:first"
                );
                assert!(glowberry_data::enchantments::table_order().contains(&(id as u16)));
            }
            "painting_variant" => assert_eq!(
                crate::entity::painting::Variant::named("test:first")
                    .unwrap()
                    .id,
                id as u16
            ),
            kind if kind.ends_with("_sound_variant") => {
                assert!(
                    SyncedRegistry::voice(registry.name, id as u8, false, "hurt_sound").is_some(),
                    "{kind}"
                );
            }
            _ => {}
        }
    }
    world.shutdown();
}

#[test]
fn missing_entries_survive_saving_and_return_with_the_pack() {
    use crate::entity::saved::{self, StoredEntity};
    use glowberry_nbt::Compound;
    use glowberry_protocol::item::ItemStack;
    const ROOT: &str = "GLOWBERRY_REGISTRY_SAVE";
    let Some(path) = std::env::var_os(ROOT) else {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture(root);
        let run = || child(ROOT, root.to_str().unwrap());
        run();
        fs::rename(root.join("datapacks/extra"), root.join("away")).unwrap();
        run();
        fs::rename(root.join("away"), root.join("datapacks/extra")).unwrap();
        run();
        return;
    };
    let root = PathBuf::from(path);
    let present = !root.join("away").exists();
    let world = open_world(&root);
    let mobs = world.mob_registry();
    let save = |path: &Path, nbt| {
        fs::write(
            path,
            glowberry_nbt::to_disk_bytes("", &Tag::compound(nbt)).unwrap(),
        )
        .unwrap()
    };
    let load = |path: &Path| {
        glowberry_nbt::read_disk_compound(&fs::read(path).unwrap()[..], Limits::network()).unwrap()
    };
    for kind in ["minecraft:pig", "minecraft:painting"] {
        let path = root.join(kind);
        let entity = if path.exists() {
            StoredEntity::read_counting(load(&path), mobs, &mut Default::default()).unwrap()
        } else {
            let mut data = Compound::new().with("variant", "test:first");
            saved::summoned(kind, [0., 0., 0.], 1, &mut data, mobs).unwrap()
        };
        if kind == "minecraft:painting" {
            // Without its pack it shows the first painting and keeps its name.
            let StoredEntity::Painting(painting) = &entity else {
                panic!("a painting is always loaded");
            };
            let fallback = crate::entity::painting::Variant::first();
            assert_eq!(painting.variant.id == fallback.id, !present);
        }
        let nbt = entity.into_nbt().unwrap();
        assert_eq!(nbt.str("variant"), Some("test:first"));
        save(&path, nbt);
    }
    let path = root.join("sword");
    let nbt = if path.exists() {
        load(&path)
    } else {
        Compound::new().with("id", "minecraft:diamond_sword").with(
            "components",
            Compound::new().with(
                "minecraft:enchantments",
                Compound::new().with("test:first", 2),
            ),
        )
    };
    let sword = ItemStack::from_nbt(&nbt).unwrap();
    assert_eq!(
        crate::enchantments::list(&sword, false).len(),
        usize::from(present)
    );
    let nbt = sword.to_nbt(|_| panic!("lost a component")).unwrap();
    assert_eq!(
        nbt.compound("components")
            .unwrap()
            .compound("minecraft:enchantments")
            .unwrap()
            .int("test:first"),
        Some(2)
    );
    save(&path, nbt);
    world.shutdown();
}

#[test]
fn game_tests_from_packs_reach_the_editor_without_network_ids() {
    if !alone() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    Server::write(
        &dir.path().join("datapacks/tests"),
        &[
            (
                "data/probe/test_environment/calm.json",
                r#"{"type":"minecraft:all_of","definitions":[]}"#,
            ),
            (
                "data/probe/test_instance/wait.json",
                r#"{
                "type":"minecraft:block_based","structure":"probe:wait",
                "environment":"probe:calm","max_ticks":40,"setup_ticks":1,"required":true
            }"#,
            ),
        ],
    );
    let world = open_world(dir.path());
    let test = glowberry_data::test_info("probe:wait").unwrap();
    assert_eq!(test.structure, "probe:wait");
    assert_eq!(test.environment, "probe:calm");
    assert_eq!((test.setup, test.limit, test.required), (1, 40, true));
    assert_eq!(test.function, None);
    assert!(glowberry_data::test_info("minecraft:always_pass").is_some());
    world.shutdown();
}

#[test]
fn pack_level_uses_its_own_type_and_folder() {
    use crate::world::{Dimension, chunk::ChunkPos};
    use glowberry_data::block;
    if !alone() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = PathBuf::from(std::env::var_os("GLOWBERRY_DATA_DIR").unwrap());
    let mut kind: serde_json::Value = serde_json::from_slice(
        &fs::read(source.join("data/minecraft/dimension_type/overworld.json")).unwrap(),
    )
    .unwrap();
    kind["min_y"] = (-32).into();
    kind["height"] = 128.into();
    kind["logical_height"] = 128.into();
    kind["coordinate_scale"] = 2.0.into();
    // Vanilla's own file has 0.0 here.
    kind["ambient_light"] = 0.into();
    let level = r#"{"type":"test:short","generator":{"type":"minecraft:flat","settings":{
        "biome":"minecraft:plains","structure_overrides":[],
        "layers":[{"block":"minecraft:stone","height":2}]}}}"#;
    Server::write(
        &dir.path().join("datapacks/test"),
        &[
            ("data/test/dimension_type/short.json", &kind.to_string()),
            ("data/test/dimension/deep/one.json", level),
        ],
    );
    kind["min_y"] = 0.into();
    kind["height"] = 16.into();
    kind["logical_height"] = 0.into();
    let meadow =
        fs::read_to_string(source.join("data/minecraft/worldgen/biome/meadow.json")).unwrap();
    let decorated = level
        .replace("minecraft:plains", "test:meadow")
        .replace("test:short", "test:tiny")
        .replace(r#""structure_overrides":[]"#, r#""features":true"#);
    Server::write(
        &dir.path().join("datapacks/tiny"),
        &[
            ("data/test/dimension_type/tiny.json", &kind.to_string()),
            ("data/test/dimension/tiny.json", &decorated),
            ("data/test/worldgen/biome/meadow.json", &meadow),
        ],
    );
    let mut world = open_world(dir.path());
    let dim = Dimension::from_id("test:deep/one").unwrap();
    assert_eq!(dim.coordinate_scale(), 2.);
    let registry = SyncedRegistry::get("minecraft:dimension_type").unwrap();
    assert_eq!(registry.entries[dim.type_id() as usize], "test:short");
    assert!(
        glowberry_anvil::gen_settings::WorldGenSettings::read(dir.path())
            .unwrap()
            .unwrap()
            .dimension(dim.id())
            .is_none()
    );
    let mut extra = world.open_dimension(dim);
    world.hand_over(&mut extra);
    let pos = ChunkPos { x: 0, z: 0 };
    extra.chunk(pos);
    extra.wait_for_chunks();
    let chunk = extra.loaded(pos).unwrap();
    assert_eq!((chunk.min_y(), chunk.max_y()), (-32, 96));
    assert_eq!(chunk.block(0, -32, 0), block::STONE);
    assert_eq!(chunk.block(0, -30, 0), block::AIR);
    extra.hand_over(&mut world);
    extra.shutdown();
    let mut tiny = world.open_dimension(Dimension::from_id("test:tiny").unwrap());
    world.hand_over(&mut tiny);
    tiny.chunk(pos);
    tiny.wait_for_chunks();
    assert_eq!(tiny.loaded(pos).unwrap().max_y(), 16);
    let registry = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let id = registry.id_of("test:meadow").unwrap() as usize;
    assert!(!registry.is_vanilla(id));
    assert_eq!(
        registry.entry_nbt(id),
        registry.entry_nbt(registry.id_of("minecraft:meadow").unwrap() as usize)
    );
    assert_eq!(tiny.loaded(pos).unwrap().biome(0, 0, 0), id as u16);
    tiny.hand_over(&mut world);
    tiny.shutdown();
    world.shutdown();
    assert!(
        dir.path()
            .join("dimensions/test/deep/one/region/r.0.0.mca")
            .exists()
    );
}

#[test]
fn pack_enchantment_values() {
    use crate::{
        enchantments::{self, ANY, Context},
        rng::Rng,
    };
    use glowberry_data::{ItemId, enchantments::ValueKind};
    use glowberry_protocol::item::{Enchantment, ItemStack};

    if !alone() {
        return;
    }
    let server = Server::new("enchantment-values");
    server.pack(
        "world/datapacks/values",
        &[(
            "data/test/enchantment/values.json",
            include_str!("../../../../../tools/enchantment-probe/values.json"),
        )],
    );
    let _world = open_world(&server.config().world);
    let id = SyncedRegistry::get("minecraft:enchantment")
        .unwrap()
        .id_of("test:values")
        .unwrap() as i32;
    let sword = ItemStack::new(ItemId::from_name("diamond_sword").unwrap(), 1, None);
    let check = |level, draws: &str, expected: f32| {
        let stack = enchantments::with_list(&sword, false, &[Enchantment { id, level }]);
        // The two games use different generators. Match the recorded decisions
        // and check the next draw so a skipped or repeated roll cannot hide.
        let (mut rng, mut after) = (0..10_000)
            .find_map(|seed| {
                let rng = Rng::seeded(seed);
                let mut after = rng.clone();
                draws
                    .bytes()
                    .all(|bit| (after.next_f32() < 0.5) == (bit == b'1'))
                    .then_some((rng, after))
            })
            .unwrap();
        let result = enchantments::modify(
            &stack,
            ANY,
            ValueKind::ItemDamage,
            2.,
            Context::default(),
            Some(&mut rng),
        );
        assert_eq!(result, expected, "level {level}, draws {draws}");
        assert_eq!(rng.next_u64(), after.next_u64(), "draws {draws}");
    };
    // The empty group still rolls. Only the second draw gates all three operations.
    check(1, "10", 1.);
    check(1, "01011001", 1.5);
    check(3, "01011001", 24.);
    if let Some(file) = std::env::var_os("GLOWBERRY_ENCHANTMENT_VALUES") {
        let trace = fs::read_to_string(file).unwrap();
        assert_eq!(trace.lines().count(), 48);
        for row in trace.lines() {
            let mut fields = row.split('\t');
            let level = fields.next().unwrap().parse().unwrap();
            let draws = fields.nth(1).unwrap();
            check(level, draws, fields.next().unwrap().parse().unwrap());
        }
    }
}

#[test]
fn pack_enchantment_actions() {
    use crate::{enchantments, rng::Rng};
    use glowberry_data::ItemId;
    use glowberry_protocol::item::{Component, ComponentType, Enchantment, ItemStack};

    if !alone() {
        return;
    }
    let server = Server::new("enchantment-actions");
    server.pack(
        "world/datapacks/actions",
        &[(
            "data/test/enchantment/actions.json",
            include_str!("../../../../../tools/enchantment-probe/actions.json"),
        )],
    );
    let _world = open_world(&server.config().world);
    let id = SyncedRegistry::get("minecraft:enchantment")
        .unwrap()
        .id_of("test:actions")
        .unwrap() as i32;
    let bow = ItemStack::new(ItemId::from_name("bow").unwrap(), 1, None);
    let bow = enchantments::with_list(&bow, false, &[Enchantment { id, level: 1 }]);
    let kind = ComponentType::from_name("minecraft:damage").unwrap();
    let mut trace = String::new();
    for (damage, expected) in [(0, 3), (1, 8), (2, 3)] {
        let stack = bow.with_component(kind, Some(Component::Integer(damage)));
        let fire = enchantments::projectile_fire_ticks(&stack);
        let wear = enchantments::durability(&stack, 3, &mut Rng::seeded(7));
        assert_eq!((fire, wear), (80, expected));
        trace.push_str(&format!("{damage}\t{fire}\t{wear}.0\n"));
    }
    if let Some(file) = std::env::var_os("GLOWBERRY_ENCHANTMENT_ACTIONS") {
        assert_eq!(trace, fs::read_to_string(file).unwrap());
    }
}
