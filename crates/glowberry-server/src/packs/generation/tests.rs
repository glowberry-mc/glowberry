use super::*;
use crate::packs::tests::Server;
use serde_json::json;

#[test]
fn across_packs_and_stock() {
    let server = Server::new("generation-links");
    let base = crate::content::generation_source().unwrap();
    let mut biome = base
        .json("data/minecraft/worldgen/biome/plains.json")
        .unwrap();
    biome["features"][10] = json!(["minecraft:freeze_top_layer", "test:first", "test:second"]);
    let first = biome.to_string();
    biome["features"][10] = json!(["minecraft:freeze_top_layer", "test:second", "test:first"]);
    let placement = r#"{"feature":"test:block","placement":[]}"#;
    server.pack(
        "world/datapacks/a",
        &[
            ("data/test/worldgen/biome/a.json", &first),
            (
                "data/test/worldgen/feature/block.json",
                r#"{"type":"minecraft:no_op"}"#,
            ),
            ("data/test/worldgen/placed_feature/first.json", placement),
            ("data/test/worldgen/placed_feature/second.json", placement),
        ],
    );
    server.pack(
        "world/datapacks/b",
        &[("data/test/worldgen/biome/b.json", &biome.to_string())],
    );
    let error = server.open(None).unwrap_err();
    for part in ["file/b", "worldgen/biome/b.json", "features", "cycle"] {
        assert!(error.contains(part), "{error}");
    }
}

#[test]
fn copied_placements_cannot_bypass_modifier_checks() {
    let base = crate::content::generation_source().unwrap();
    for name in ["vines", "ore_gold", "glowstone_extra", "delta"] {
        let placement = base
            .json(&format!(
                "data/minecraft/worldgen/placed_feature/{name}.json"
            ))
            .unwrap();
        let path = resource_path("worldgen/feature", placement["feature"].as_str().unwrap());
        let files = BTreeMap::from([
            (path.as_str(), json!({"type":"minecraft:no_op"})),
            ("data/test/worldgen/placed_feature/copy.json", placement),
        ]);
        // Vines use the supported absolute uniform range. The others
        // require a trapezoid, a count provider or a layer traversal.
        if name == "vines" {
            check(&*base, &files).unwrap();
            continue;
        }
        let (file, why) = check(&*base, &files).unwrap_err();
        assert!(
            file.ends_with("copy.json") && why.contains("placement["),
            "{file}: {why}"
        );
    }
}

#[test]
fn reference_packs() {
    let base = crate::content::generation_source().unwrap();
    let mut files = BTreeMap::new();
    for (from, to) in [
        (
            "feature/ice_cave_ore_iron_small",
            "feature/ice_cave_ore_iron",
        ),
        (
            "placed_feature/acacia_checked",
            "placed_feature/pine_checked",
        ),
        ("carver/cave_extra_underground", "carver/cave"),
        ("structure/shipwreck_beached", "structure/shipwreck_beached"),
        ("structure_set/jungle_temples", "structure_set/swamp_huts"),
        ("template_pool/empty", "template_pool/trail_ruins/roads"),
        ("processor_list/empty", "processor_list/high_wall"),
        ("biome/plains", "biome/plains"),
    ] {
        let v = base
            .json(&format!("data/minecraft/worldgen/{from}.json"))
            .unwrap();
        files.insert(format!("data/minecraft/worldgen/{to}.json"), v);
    }
    files
        .get_mut("data/minecraft/worldgen/biome/plains.json")
        .unwrap()["temperature"] = json!(0.125);
    files
        .get_mut("data/minecraft/worldgen/structure/shipwreck_beached.json")
        .unwrap()["is_beached"] = json!(false);
    check(
        &*base,
        &files.iter().map(|(p, v)| (p.as_str(), v.clone())).collect(),
    )
    .unwrap();
}

#[test]
fn reject_bad_ranges_and_dangling_references() {
    for n in [json!(0), json!(-1), json!(257), json!(1.5), json!(1e100)] {
        let value =
            json!({"feature":"test:oak","placement":[{"type":"minecraft:count","count":n}]});
        assert!(
            decode("placed_feature", &value, &BTreeSet::new())
                .err()
                .unwrap()
                .contains("count")
        );
    }
    let files = BTreeMap::from([(
        "data/test/worldgen/placed_feature/oak.json",
        json!({"feature":"test:missing","placement":[]}),
    )]);
    let base = crate::content::generation_source().unwrap();
    let (_, error) = check(&*base, &files).unwrap_err();
    assert!(
        error.contains("feature: unknown reference data/test/worldgen/feature/missing.json"),
        "{error}"
    );
}

#[test]
fn incompatible_decoration_orders() {
    let mut order = Order::default();
    order
        .add(&json!({"features":[["test:a","test:b"]]}))
        .unwrap();
    order
        .add(&json!({"features":[[],["test:b","test:a"]]}))
        .unwrap();
    order.check().unwrap();
    order
        .add(&json!({"features":[["test:b","test:a"]]}))
        .unwrap();
    assert!(order.check().unwrap_err().contains("features[0]"));
}

#[test]
fn graph_limits_include_repeated_and_cached_paths() {
    let mut graph = Graph::new();
    for n in 0..=MAX_DEPTH {
        let mut node = Node::default();
        if n != 0 {
            node.edges.push(("feature".into(), (n - 1).to_string()));
        }
        graph.insert(n.to_string(), node);
    }
    let mut done = BTreeMap::new();
    for path in graph
        .keys()
        .filter(|p| p.parse::<usize>().unwrap() < MAX_DEPTH)
    {
        measure(path, &graph, &mut vec![], &mut done).unwrap();
    }
    let path = MAX_DEPTH.to_string();
    assert!(
        measure(&path, &graph, &mut vec![], &mut done)
            .err()
            .unwrap()
            .contains("depth")
    );
    for node in graph.values_mut() {
        node.repeats = 256;
    }
    assert!(
        measure("2", &graph, &mut vec![], &mut BTreeMap::new())
            .err()
            .unwrap()
            .contains("work")
    );
}

#[test]
fn decoration_reaches_existing_bakers() {
    use crate::world::World;
    if !crate::packs::tests::alone() {
        return;
    }
    let server = Server::new("decoration-bake");
    let base = crate::content::generation_source().unwrap();
    let mut biome = base
        .json("data/minecraft/worldgen/biome/plains.json")
        .unwrap();
    biome["features"][10]
        .as_array_mut()
        .unwrap()
        .push(json!("test:marker"));
    let structure = base
        .json("data/minecraft/worldgen/structure/jungle_pyramid.json")
        .unwrap();
    server.pack("world/datapacks/extra",&[
        ("data/minecraft/worldgen/biome/plains.json",&biome.to_string()),
        ("data/test/worldgen/feature/marker.json",r#"{"type":"minecraft:simple_block","to_place":{"id":"minecraft:gold_block"}}"#),
        ("data/test/worldgen/placed_feature/marker.json",r#"{"feature":"test:marker","placement":[]}"#),
        ("data/test/worldgen/structure/temple.json",&structure.to_string()),
        ("data/test/worldgen/structure_set/temples.json",r#"{"structures":[{"structure":"test:temple","weight":1}],"placement":{"type":"minecraft:random_spread","spacing":32,"separation":8,"salt":12}}"#),
    ]);
    let world = World::open(&server.config()).unwrap();
    assert!(glowberry_structures::is_set("test:temples"));
    assert!(
        glowberry_features::Worldgen::load()
            .configured_feature("test:marker")
            .is_built()
    );
    world.shutdown();
}

#[test]
fn graph_agrees_with_explicit_expansion() {
    // A row is a definition, with its repeat count and two optional
    // dependencies. A removed row can leave a dangling reference.
    crate::checks::compare(
        0..256,
        |rng| {
            let len = 2 + rng.below(20);
            (0..len)
                .map(|_| {
                    let repeats = [1, 2, 16, 256][rng.below(4) as usize];
                    let links = (0..rng.below(3))
                        .map(|_| rng.below(len + 1) as usize)
                        .collect::<Vec<_>>();
                    (repeats, links)
                })
                .collect()
        },
        |(_, edges)| vec![(1, edges.clone()), (1, vec![])],
        |rows| {
            let graph = rows
                .iter()
                .enumerate()
                .map(|(i, (repeats, edges))| {
                    (
                        i.to_string(),
                        Node {
                            repeats: *repeats,
                            edges: edges
                                .iter()
                                .map(|to| ("feature".into(), to.to_string()))
                                .collect(),
                        },
                    )
                })
                .collect::<Graph>();
            let mut done = BTreeMap::new();
            for root in 0..rows.len() {
                let key = graph.get_key_value(&root.to_string()).unwrap().0;
                let actual = measure(key, &graph, &mut Vec::new(), &mut done)
                    .ok()
                    .map(|s| (s.depth, s.work));
                let expected = (|| {
                    let mut pending = vec![(root, 1, 1usize)];
                    let (mut depth, mut work) = (0, 0usize);
                    while let Some((at, d, copies)) = pending.pop() {
                        let (repeats, edges) = rows.get(at)?;
                        work += copies;
                        if work > MAX_WORK || d > MAX_DEPTH {
                            return None;
                        }
                        depth = depth.max(d);
                        for &to in edges {
                            pending.push((to, d + 1, copies * repeats))
                        }
                    }
                    Some((depth, work))
                })();
                if expected != actual {
                    return Err(format!(
                        "root {root}: expected {expected:?}, got {actual:?}"
                    ));
                }
            }
            Ok(())
        },
    );
}

#[test]
fn density_limits_apply_before_baking() {
    let server = Server::new("terrain-limits");
    let folder = "world/datapacks/rock";
    let path = "data/test/worldgen/density_function/root.json";
    let mut wide = json!(1);
    for _ in 0..8 {
        wide = json!({"type":"minecraft:add","left":wide,"right":wide});
    }
    for (body, why) in [
        (json!("test:root"), "cycle"),
        (json!({"type":"minecraft:abs","input":"test:gone"}), "input"),
        (json!({"type":"minecraft:upscale","input":1}), "cell_size"),
        (wide, "expanded work"),
    ] {
        server.pack(folder, &[(path, &body.to_string())]);
        let error = server.open(None).unwrap_err();
        assert!(
            error.contains("file/rock") && error.contains(path) && error.contains(why),
            "{error}"
        );
        std::fs::remove_file(server.0.join(folder).join(path)).unwrap();
    }
    server.pack(
        folder,
        &[(
            "data/test/worldgen/noise/bad.json",
            r#"{"base_octave":-5,"base_amplitude":1,"octave_count":32}"#,
        )],
    );
    assert!(server.open(None).unwrap_err().contains("octave_count"));
}

#[test]
fn pack_surface_matches_harness() {
    let Some(root) = std::env::var_os("GLOWBERRY_PACK_TERRAIN_REF").map(std::path::PathBuf::from)
    else {
        return;
    };
    if !crate::packs::tests::alone() {
        return;
    }
    let server = Server::new("terrain-ref");
    let rows = std::fs::read_to_string(root.join("raw/overrides.tsv")).unwrap();
    for row in rows.lines() {
        let mut fields = row.split('\t');
        let path = resource_path(fields.next().unwrap(), fields.next().unwrap());
        let body = std::fs::read_to_string(root.join("input").join(&path)).unwrap();
        server.pack("world/datapacks/terrain", &[(&path, &body)]);
    }
    let world = crate::world::World::open(&server.config()).unwrap();
    let chunk = glowberry_terrain::Generator::new(42).generate(0, 0);
    let bytes = std::fs::read(root.join("raw/chunk_42_0_0.bin")).unwrap();
    let values = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_be_bytes)
        .collect::<Vec<_>>();
    let names = std::fs::read_to_string(root.join("raw/biomes.txt")).unwrap();
    let names = names.lines().collect::<Vec<_>>();
    let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let start = 384 * 4 + 384 * 256 + 256;
    for (i, section) in chunk.sections.iter().enumerate() {
        for (j, &id) in section.biomes.iter().enumerate() {
            assert_eq!(
                registry.entries[id as usize],
                names[values[i * 64 + j] as usize]
            );
        }
        for (j, &block) in section.blocks.iter().enumerate() {
            assert_eq!(
                block,
                values[start + 4096 * i + j],
                "section {i}, block {j}"
            );
        }
    }
    world.shutdown();
}

#[test]
fn bound_ore_and_weighted_placements() {
    let base = crate::content::generation_source().unwrap();
    let mut ore = base
        .json("data/minecraft/worldgen/feature/ore_coal.json")
        .unwrap();
    let stock = BTreeSet::from([schema::fixed_fields("feature", &ore)]);
    ore["size"] = json!(65);
    assert!(
        schema::decode("feature", &ore, &stock)
            .err()
            .unwrap()
            .contains("size")
    );
    let mut grid = base
        .json("data/minecraft/worldgen/structure_set/swamp_huts.json")
        .unwrap();
    grid["structures"]
        .as_array_mut()
        .unwrap()
        .push(json!({"structure":"minecraft:jungle_pyramid","weight":0}));
    assert!(
        schema::decode("structure_set", &grid, &stock)
            .err()
            .unwrap()
            .contains("structures[1].weight")
    );
    let placed = json!({"feature":"test:ore","placement":[{"type":"minecraft:height_range","height":{"type":"minecraft:uniform","min_inclusive":{"absolute":30},"max_inclusive":{"absolute":10}}}]});
    assert!(
        schema::decode("placed_feature", &placed, &stock)
            .err()
            .unwrap()
            .contains("placement[0].height")
    );
}

#[test]
fn check_custom_sources_before_registry_install() {
    if !crate::packs::tests::alone() {
        return;
    }
    let server = Server::new("source-before-registry");
    let path = "data/test/dimension/invalid.json";
    let biome = crate::content::generation_source()
        .unwrap()
        .json("data/minecraft/worldgen/biome/plains.json")
        .unwrap();
    let level = json!({"type":"minecraft:the_nether","generator":{"type":"minecraft:noise","settings":"minecraft:overworld","biome_source":{"type":"minecraft:checkerboard","biomes":["test:unpublished"]}}});
    server.pack(
        "world/datapacks/tiles",
        &[
            (path, &level.to_string()),
            (
                "data/test/worldgen/biome/unpublished.json",
                &biome.to_string(),
            ),
        ],
    );
    let mut baked = false;
    let error = crate::world::World::open_with_content(
        &server.config(),
        crate::entity::mob::MobRegistry::vanilla(),
        &server.0.join("mods"),
        |_| {
            baked = true;
            Err("unexpected image bake".into())
        },
    )
    .err()
    .unwrap();
    let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    assert!(
        !baked && registry.id_of("test:unpublished").is_none(),
        "{error}"
    );
    for field in ["file/tiles", path, "height"] {
        assert!(error.contains(field), "{error}")
    }
    assert!(!server.0.join("world/level.dat").exists());
}

#[test]
fn material_cannot_be_a_cave_or_aquifer_state() {
    let base = crate::content::generation_source().unwrap();
    let mut settings = base
        .json("data/minecraft/worldgen/noise_settings/overworld.json")
        .unwrap();
    let path = "data/test/worldgen/noise_settings/bad.json";
    for id in [
        "air",
        "cave_air",
        "void_air",
        "water",
        "lava",
        "kelp",
        "bubble_column",
        "sea_pickle",
        "chest",
    ] {
        settings["material_rule"] =
            json!({"type":"minecraft:block","result_state":format!("minecraft:{id}")});
        let (_, error) =
            terrain::check(&*base, &BTreeMap::from([(path, settings.clone())])).unwrap_err();
        assert!(
            error.contains("material_rule: result_state") && error.contains(id),
            "{error}"
        );
    }
}
