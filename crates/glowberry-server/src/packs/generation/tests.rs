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
    for name in ["vines", "glowstone_extra", "delta"] {
        let placement = base
            .json(&format!(
                "data/minecraft/worldgen/placed_feature/{name}.json"
            ))
            .unwrap();
        let path = format!("data/minecraft/worldgen/feature/{name}.json");
        let files = BTreeMap::from([
            (path.as_str(), json!({"type":"minecraft:no_op"})),
            ("data/test/worldgen/placed_feature/copy.json", placement),
        ]);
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
