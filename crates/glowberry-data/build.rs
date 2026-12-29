//! Turns the vanilla data generator's output (see `cargo xtask datagen`) into
//! Rust source. Everything generated here is static data, so it lands in the
//! binary's read-only section instead of on the heap.

use std::{
    collections::{BTreeMap, HashMap},
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

#[path = "build/block_data.rs"]
mod block_data;
#[path = "build/cooking_components.rs"]
mod cooking_components;
#[path = "build/enchantments.rs"]
mod enchantments;
#[path = "build/food.rs"]
mod food;
#[path = "build/potions.rs"]
mod potions;
#[path = "build/properties.rs"]
mod properties;
#[path = "src/resource_hash.rs"]
mod resource_hash;
#[path = "build/spawns.rs"]
mod spawns;

fn main() {
    let data_dir = env::var_os("GLOWBERRY_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"));
    let version_path = data_dir.join("version.json");
    println!("cargo:rerun-if-env-changed=GLOWBERRY_DATA_DIR");
    println!("cargo:rerun-if-changed={}", version_path.display());
    if !version_path.exists() {
        panic!(
            "no vanilla data at {}. Run `cargo xtask datagen` first.",
            data_dir.display()
        );
    }

    let mut out = String::new();
    gen_version(&mut out, &read_json(&version_path));
    let mod_ids_path = data_dir.join("compiled-mods.json");
    let mod_ids: Vec<String> = if mod_ids_path.is_file() {
        println!("cargo:rerun-if-changed={}", mod_ids_path.display());
        serde_json::from_value(read_json(&mod_ids_path)).unwrap()
    } else {
        Vec::new()
    };
    writeln!(out, "pub const COMPILED_MOD_IDS: &[&str] = &{mod_ids:?};").unwrap();
    let server_jar = data_dir.join("glowberry/server_jar.json");
    println!("cargo:rerun-if-changed={}", server_jar.display());
    assert!(
        server_jar.is_file(),
        "no server jar pin at {}. Run `cargo xtask datagen` again.",
        server_jar.display()
    );
    gen_server_jar(&mut out, &read_json(&server_jar));
    let packets_path = data_dir.join("reports/packets.json");
    let blocks_path = data_dir.join("reports/blocks.json");
    let registries_path = data_dir.join("reports/registries.json");
    for path in [&packets_path, &blocks_path, &registries_path] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    gen_packets(&mut out, &read_json(&packets_path));
    let pack_report_path = data_dir.join("reports/datapack.json");
    println!("cargo:rerun-if-changed={}", pack_report_path.display());
    gen_packs(
        &mut out,
        &read_json(&pack_report_path),
        &data_dir.join("data"),
    );
    let blocks = read_json(&blocks_path);
    gen_blocks(&mut out, &blocks);

    let static_registries = read_json(&registries_path);
    let mut ids = gen_static_registries(&mut out, &static_registries);
    potions::generate(&mut out, &ids);
    writeln!(
        out,
        "pub const GLASS_BOTTLE: ItemId = ItemId({});",
        ids["minecraft:item"]["minecraft:glass_bottle"]
    )
    .unwrap();
    writeln!(
        out,
        "pub const EFFECT_PARTICLE: i32 = {};",
        ids["minecraft:particle_type"]["minecraft:entity_effect"]
    )
    .unwrap();
    writeln!(
        out,
        "pub const DRAGON_BREATH_PARTICLE: i32 = {};",
        ids["minecraft:particle_type"]["minecraft:dragon_breath"]
    )
    .unwrap();
    let data_root = data_dir.join("data/minecraft");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let synced_path = data_dir.join("glowberry/synced_registries.json");
    println!("cargo:rerun-if-changed={}", synced_path.display());
    assert!(
        synced_path.is_file(),
        "no registry order at {}. Run `cargo xtask datagen` first.",
        synced_path.display()
    );
    let synced: Vec<String> = serde_json::from_value(read_json(&synced_path)).unwrap();
    ids.extend(gen_synced_registries(&mut out, &data_root, &synced));
    out.push_str("#[allow(non_upper_case_globals)] impl DamageKind {\n");
    // Sorted, because the content image's key covers this file.
    let kinds: BTreeMap<_, _> = ids["minecraft:damage_type"].iter().collect();
    for (name, id) in kinds {
        let mut symbol = String::new();
        for part in name.trim_start_matches("minecraft:").split('_') {
            let mut letters = part.chars();
            symbol.extend(letters.next().unwrap().to_uppercase());
            symbol.push_str(letters.as_str());
        }
        writeln!(out, "pub const {symbol}: Self = Self::from_index({id});").unwrap();
    }
    out.push_str("}\n");
    gen_dimension_types(&mut out, &data_root);
    spawns::generate(
        &mut out,
        &data_dir.join("glowberry/entity_categories.json"),
        &ids["minecraft:entity_type"],
    );
    let data = data_dir.join("data");
    println!("cargo:rerun-if-changed={}", data.display());
    gen_tags(&mut out, &data, &ids);
    gen_fluids(&mut out, &ids["minecraft:fluid"]);
    let items = data_dir.join("reports/minecraft/components/item");
    println!("cargo:rerun-if-changed={}", items.display());
    block_data::generate(
        &data_dir.join("glowberry/block_data.json"),
        &items,
        &out_dir,
        &blocks,
        &static_registries,
    );
    enchantments::generate(&out_dir, &items, &static_registries);
    food::generate(&out_dir, &items, &static_registries);
    properties::generate(&out_dir, &blocks, &static_registries);
    cooking_components::generate(&out_dir, &items, &static_registries);
    fs::write(out_dir.join("generated.rs"), out).unwrap();

    // The data image's key includes the baker, layouts and every fact
    // table the baker reads.
    glowberry_bake::build::Fingerprint::new()
        .watch("src/bake.rs")
        .watch("src/bake")
        .watch("src/lib.rs")
        .watch("src/block_data.rs")
        .watch("src/enchantments.rs")
        .watch("src/spawns.rs")
        .generated(&out_dir.join("generated.rs"))
        .generated(&out_dir.join("cooking_components.rs"))
        .emit();
}

fn gen_dimension_types(out: &mut String, root: &Path) {
    for name in ["overworld", "the_nether", "the_end"] {
        let path = root.join(format!("dimension_type/{name}.json"));
        println!("cargo:rerun-if-changed={}", path.display());
        let json = read_json(&path);
        let constant = name.to_ascii_uppercase();
        let default_clock = json.get("default_clock").and_then(Value::as_str);
        writeln!(
            out,
            "pub const {constant}_TYPE: DimensionType = DimensionType {{ min_y: {}, height: {}, \
             has_skylight: {}, coordinate_scale: {:?}, logical_height: {}, has_fixed_time: {}, \
             default_clock: {default_clock:?}, \
             water_evaporates: {}, can_start_raid: {}, snow_golem_melts: {}, fast_lava: {}, infiniburn: tags::block::{} }};",
            json["min_y"].as_i64().unwrap(),
            json["height"].as_i64().unwrap(),
            json["has_skylight"].as_bool().unwrap(),
            json["coordinate_scale"].as_f64().unwrap(),
            json["logical_height"].as_i64().unwrap(),
            json["has_fixed_time"].as_bool().unwrap_or(false),
            json["attributes"]["minecraft:gameplay/water_evaporates"]
                .as_bool()
                .unwrap_or(false),
            json["attributes"]["minecraft:gameplay/can_start_raid"]
                .as_bool()
                .unwrap_or(true),
            json["attributes"]["minecraft:gameplay/snow_golem_melts"]
                .as_bool()
                .unwrap_or(false),
            json["attributes"]["minecraft:gameplay/fast_lava"]
                .as_bool()
                .unwrap_or(false),
            json["infiniburn"]
                .as_str()
                .unwrap()
                .strip_prefix("#minecraft:")
                .unwrap()
                .to_ascii_uppercase(),
        )
        .unwrap();
    }
}

fn item_report(dir: &Path, name: &str) -> Value {
    let path = name.strip_prefix("minecraft:").unwrap();
    read_json(&dir.join(format!("{path}.json")))
}

fn item_reports<'a>(
    dir: &'a Path,
    registries: &'a Value,
) -> impl Iterator<Item = (usize, Value)> + 'a {
    let mut items: Vec<_> = block_data::registry_entries(registries, "minecraft:item")
        .iter()
        .map(|(name, entry)| (entry["protocol_id"].as_u64().unwrap() as usize, name))
        .collect();
    items.sort_unstable_by_key(|&(id, _)| id);
    items
        .into_iter()
        .map(move |(id, name)| (id, item_report(dir, name)))
}

fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// `minecraft:grass_block` becomes `GRASS_BLOCK`.
fn const_name(id: &str) -> String {
    let path = id.strip_prefix("minecraft:").unwrap_or(id);
    let name = path.replace(['/', '.', '-'], "_").to_uppercase();
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{name}")
    } else {
        name
    }
}

/// `2026-12-08T09:53:28+00:00` as Java prints a date.
fn java_date(iso: &str) -> String {
    let (date, time) = iso.split_once('T').expect("an ISO date");
    let time = time.strip_suffix("+00:00").expect("a UTC time");
    let [year, month, day] = date
        .split('-')
        .map(|part| part.parse::<usize>().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    // Sakamoto's day of the week.
    let from = year - usize::from(month < 3);
    let shift = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][month - 1];
    let weekday = (from + from / 4 - from / 100 + from / 400 + shift + day) % 7;
    let weekday = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][weekday];
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][month - 1];
    format!("{weekday} {month} {day:02} {time} GMT {year}")
}

fn gen_version(out: &mut String, version: &Value) {
    let pack = &version["pack_version"];
    writeln!(
        out,
        "/// The Minecraft release this build targets.\n\
         pub const VERSION_NAME: &str = {:?};\n\
         pub const PROTOCOL_VERSION: i32 = {};\n\
         pub const WORLD_VERSION: i32 = {};\n\
         pub const DATA_PACK_VERSION: (u32, u32) = ({}, {});\n\
         pub const RESOURCE_PACK_VERSION: (u32, u32) = ({}, {});\n\
         pub const VERSION_ID: &str = {:?};\n\
         pub const SERIES: &str = {:?};\n\
         pub const BUILD_TIME: &str = {:?};\n\
         pub const STABLE: bool = {};\n",
        version["name"].as_str().unwrap(),
        version["protocol_version"],
        version["world_version"],
        pack["data_major"],
        pack["data_minor"],
        pack["resource_major"],
        pack["resource_minor"],
        version["id"].as_str().unwrap(),
        version["series_id"].as_str().unwrap(),
        java_date(version["build_time"].as_str().unwrap()),
        version["stable"],
    )
    .unwrap();
}

fn gen_server_jar(out: &mut String, jar: &Value) {
    let sha1 = jar["sha1"].as_str().unwrap();
    assert_eq!(sha1.len(), 40, "a server jar's SHA-1 has 40 hex digits");
    let digest: [u8; 20] = std::array::from_fn(|i| {
        u8::from_str_radix(&sha1[i * 2..i * 2 + 2], 16).expect("a server jar's SHA-1 is hex")
    });
    writeln!(
        out,
        "/// Mojang's server jar used to generate the facts in this build.\n\
         pub const SERVER_JAR_URL: &str = {:?};\n\
         pub const SERVER_JAR_SHA1: [u8; 20] = {digest:?};\n\
         pub const SERVER_JAR_SIZE: u64 = {};\n",
        jar["url"].as_str().unwrap(),
        jar["size"].as_u64().unwrap(),
    )
    .unwrap();
}

fn gen_packets(out: &mut String, packets: &Value) {
    out.push_str("/// Packet ids, by connection phase and direction.\npub mod packets {\n");
    for (phase, directions) in packets.as_object().unwrap() {
        writeln!(out, "pub mod {phase} {{").unwrap();
        for (direction, list) in directions.as_object().unwrap() {
            writeln!(out, "pub mod {direction} {{").unwrap();
            for (name, info) in list.as_object().unwrap() {
                writeln!(
                    out,
                    "pub const {}: i32 = {};",
                    const_name(name),
                    info["protocol_id"]
                )
                .unwrap();
            }
            out.push_str("}\n");
        }
        out.push_str("}\n");
    }
    out.push_str("}\n\n");
}

fn gen_blocks(out: &mut String, blocks: &Value) {
    let blocks = blocks.as_object().unwrap();
    let mut infos = Vec::with_capacity(blocks.len());
    let mut state_count = 0;
    for (name, block) in blocks {
        let states = block["states"].as_array().unwrap();
        let ids: Vec<u64> = states.iter().map(|s| s["id"].as_u64().unwrap()).collect();
        let first = *ids.iter().min().unwrap();
        // Vanilla hands out state ids in one contiguous run per block.
        assert_eq!(
            ids.len() as u64,
            ids.iter().max().unwrap() - first + 1,
            "{name}"
        );
        let default = states
            .iter()
            .find(|s| s["default"].as_bool() == Some(true))
            .map_or(first, |s| s["id"].as_u64().unwrap());
        state_count += ids.len();
        infos.push((name.clone(), first, ids.len(), default));
    }
    infos.sort_by_key(|info| info.1);

    writeln!(
        out,
        "/// Number of block states, and so the size of the global palette."
    )
    .unwrap();
    writeln!(out, "pub const BLOCK_STATE_COUNT: u32 = {state_count};\n").unwrap();
    out.push_str("/// Default block state of each vanilla block.\npub mod block {\n");
    for (name, _, _, default) in &infos {
        writeln!(
            out,
            "pub const {}: crate::BlockState = crate::BlockState({default});",
            const_name(name)
        )
        .unwrap();
    }
    out.push_str("}\n\n/// Every vanilla block, ordered by its first state id.\npub static BLOCKS: &[crate::BlockInfo] = &[\n");
    for (name, first, count, default) in &infos {
        writeln!(
            out,
            "crate::BlockInfo {{ name: {name:?}, first_state: {first}, state_count: {count}, default_state: {default} }},"
        )
        .unwrap();
    }
    out.push_str("];\n\n");
    // All eight finishes of a copper block share the same state layout.
    // Check it here so changing finish can preserve the state offset.
    let mut finishes = vec![u8::MAX; infos.len()];
    let mut families = Vec::new();
    for (name, ..) in &infos {
        let Some(base) = name.strip_prefix("minecraft:oxidized_") else {
            continue;
        };
        let mut family = [0u16; 8];
        for (i, member) in family.iter_mut().enumerate() {
            let wax = if i >= 4 { "waxed_" } else { "" };
            let age = ["", "exposed_", "weathered_", "oxidized_"][i % 4];
            let root = if age.is_empty() && base == "copper" {
                "copper_block"
            } else {
                base
            };
            let id = format!("minecraft:{wax}{age}{root}");
            let index = infos
                .iter()
                .position(|b| b.0 == id)
                .unwrap_or_else(|| panic!("missing {id}"));
            let properties = |key: &str| {
                blocks[key]["states"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| &s["properties"])
            };
            assert!(properties(name).eq(properties(&id)), "state layout of {id}");
            finishes[index] = u8::try_from(families.len() * 8 + i).unwrap();
            *member = index as u16;
        }
        families.push(family);
    }
    assert!(families.len() < 32, "reserve 255 for non-copper blocks");
    writeln!(out, "static COPPER_FINISH: &[u8] = &{finishes:?};").unwrap();
    writeln!(out, "static COPPER_BLOCKS: &[[u16; 8]] = &{families:?};").unwrap();
}

/// What a data pack may hold, and a table of the files vanilla's own pack
/// has, so the server can tell an override from an addition. Hashes instead
/// of names: 7,000 names would be 350 KiB and, as `&str`s, as many
/// relocations.
fn gen_packs(out: &mut String, report: &Value, data_root: &Path) {
    let registries = report["registries"].as_object().unwrap();
    let others = report["others"].as_object().unwrap();
    let kinds = |flag: &str| {
        let mut kinds: Vec<&str> = registries
            .iter()
            .chain(others)
            .filter(|(_, info)| info[flag].as_bool() == Some(true))
            .map(|(name, _)| name.strip_prefix("minecraft:").unwrap_or(name))
            .collect();
        kinds.sort_unstable();
        kinds.join("\n")
    };
    writeln!(
        out,
        "static PACK_ELEMENT_KINDS: &str = {:?};\nstatic PACK_TAG_KINDS: &str = {:?};",
        kinds("elements"),
        kinds("tags"),
    )
    .unwrap();

    let mut experiments: Vec<String> = fs::read_dir(data_root.join("minecraft/datapacks"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    experiments.sort_unstable();
    writeln!(
        out,
        "static PACK_EXPERIMENTS: &str = {:?};",
        experiments.join("\n")
    )
    .unwrap();

    let mut files = Vec::new();
    visit_files(data_root, data_root, &mut |path| {
        files.push(path.to_str().unwrap().replace('\\', "/"));
    });
    let mut hashes: Vec<u64> = files
        .iter()
        .filter(|path| {
            let Some((_, relative)) = path.split_once('/') else {
                return false;
            };
            // These are already handled by the pack policy.
            !["datapacks/", "worldgen/", "dimension_type/"]
                .iter()
                .any(|prefix| relative.starts_with(prefix))
        })
        .map(|path| resource_hash::resource_hash(path))
        .collect();
    hashes.sort_unstable();
    let count = hashes.len();
    hashes.dedup();
    assert_eq!(count, hashes.len(), "two baked resources share a hash");
    writeln!(
        out,
        "static BAKED_RESOURCES: [u64; {count}] = {hashes:?};\n"
    )
    .unwrap();
}

fn visit_files(root: &Path, dir: &Path, visit: &mut impl FnMut(&Path)) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            visit_files(root, &path, visit);
        } else {
            visit(path.strip_prefix(root).unwrap());
        }
    }
}

/// Registry name to (entry name to id), for resolving tags.
type IdMaps = HashMap<String, HashMap<String, u32>>;

fn gen_static_registries(out: &mut String, registries: &Value) -> IdMaps {
    let mut maps = IdMaps::new();
    out.push_str("/// Vanilla's built-in registries, with entries indexed by protocol id.\npub static STATIC_REGISTRIES: &[crate::StaticRegistry] = &[\n");
    for (name, registry) in registries.as_object().unwrap() {
        let mut entries: Vec<(&String, u32)> = registry["entries"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(entry, info)| (entry, info["protocol_id"].as_u64().unwrap() as u32))
            .collect();
        entries.sort_by_key(|(_, id)| *id);
        for (index, (entry, id)) in entries.iter().enumerate() {
            assert_eq!(index as u32, *id, "gap in {name} at {entry}");
        }
        let mut by_name: Vec<_> = entries.clone();
        by_name.sort();
        // Typed IDs resolve their registry at compile time. Named arrays keep
        // each codegen unit from emitting its own copy of the relocated slices.
        writeln!(
            out,
            "{{
                static ENTRIES: [&str; {len}] = {:?};
                static BY_NAME: [(&str, u32); {len}] = {:?};
                crate::StaticRegistry {{ name: {name:?}, entries: &ENTRIES, by_name: &BY_NAME }}
            }},",
            entries.iter().map(|(e, _)| e.as_str()).collect::<Vec<_>>(),
            by_name
                .iter()
                .map(|(e, id)| (e.as_str(), *id))
                .collect::<Vec<_>>(),
            len = entries.len(),
        )
        .unwrap();
        maps.insert(
            name.clone(),
            entries.into_iter().map(|(e, id)| (e.clone(), id)).collect(),
        );
    }
    out.push_str("];\n\n");
    for registry in [
        "stat_type",
        "custom_stat",
        "game_event",
        "debug_subscription",
    ] {
        writeln!(out, "pub mod {registry} {{").unwrap();
        let mut entries: Vec<_> = maps[&format!("minecraft:{registry}")].iter().collect();
        entries.sort();
        for (name, id) in entries {
            if let Some(path) = name.strip_prefix("minecraft:") {
                let ty = match registry {
                    "stat_type" => "u8",
                    "debug_subscription" => "i32",
                    _ => "u16",
                };
                writeln!(out, "pub const {}: {ty} = {id};", path.to_ascii_uppercase()).unwrap();
            }
        }
        out.push_str("}\n");
    }
    maps
}

/// The synced registries' entry names. Their contents, as network NBT for
/// clients without vanilla's data pack, are baked into the data image.
fn gen_synced_registries(out: &mut String, data_root: &Path, registries: &[String]) -> IdMaps {
    let mut maps = IdMaps::new();
    out.push_str(
        "/// Data-driven registries sent to the client during configuration, in vanilla's order.\n\
                  /// Entries are sorted, so an entry's id is its index.\n\
                  pub(crate) static SYNCED_REGISTRIES: &[crate::SyncedRegistry] = &[\n",
    );
    for (index, name) in registries.iter().enumerate() {
        let dir = data_root.join(name.strip_prefix("minecraft:").unwrap());
        let mut entries = Vec::new();
        if dir.exists() {
            println!("cargo:rerun-if-changed={}", dir.display());
            collect_json_ids(&dir, "minecraft", &mut entries);
        }
        entries.sort();
        writeln!(
            out,
            "crate::SyncedRegistry {{ name: {name:?}, entries: &{entries:?}, stock: {}, index: {index}, replaced: &[] }},",
            entries.len()
        )
        .unwrap();
        maps.insert(
            name.clone(),
            entries
                .into_iter()
                .enumerate()
                .map(|(i, e)| (e, i as u32))
                .collect(),
        );
    }
    out.push_str("];\n\n");
    maps
}

/// Collects `<namespace>:<relative path>` for every JSON file under `dir`.
fn collect_json_ids(root: &Path, namespace: &str, out: &mut Vec<String>) {
    visit_files(root, root, &mut |path| {
        if path.extension().is_some_and(|e| e == "json") {
            let id = path.with_extension("");
            out.push(format!(
                "{namespace}:{}",
                id.to_str().unwrap().replace('\\', "/")
            ));
        }
    });
}

/// Holder sets use #id. Block predicates also have a bare tag field.
fn generation_tags(value: &Value, found: &mut std::collections::BTreeSet<(String, bool)>) {
    fn visit(value: &Value, parent: &str, found: &mut std::collections::BTreeSet<(String, bool)>) {
        match value {
            Value::Object(fields) => {
                let reader = ["type", "processor_type", "predicate_type"]
                    .iter()
                    .find_map(|key| value[*key].as_str())
                    .unwrap_or(parent);
                for (key, child) in fields {
                    if let Some(name) = child.as_str()
                        && (key == "tag" || name.starts_with('#'))
                    {
                        // Keep order for random_block and any unfamiliar reader.
                        let membership = matches!(
                            (reader, key.as_str()),
                            (
                                "minecraft:matching_block_tag" | "minecraft:tag_match",
                                "tag"
                            ) | ("minecraft:protected_blocks", "value")
                                | ("minecraft:block_rot", "rottable_blocks")
                                | (
                                    "minecraft:vegetation_patch"
                                        | "minecraft:waterlogged_vegetation_patch",
                                    "replaceable"
                                )
                                | (
                                    "minecraft:large_speleothem"
                                        | "minecraft:speleothem"
                                        | "minecraft:speleothem_cluster",
                                    "replaceable_blocks"
                                )
                                | ("minecraft:root_system", "root_replaceable")
                                | ("minecraft:stepped_column_cluster", "cannot_place_on")
                                | ("minecraft:geode", "cannot_replace" | "invalid_blocks")
                                | (
                                    "minecraft:mangrove_root_placer"
                                        | "minecraft:upwards_branching_trunk_placer",
                                    "can_grow_through"
                                )
                        );
                        found.insert((name.trim_start_matches('#').to_owned(), !membership));
                    } else {
                        visit(child, reader, found);
                    }
                }
            }
            Value::Array(items) => {
                for child in items {
                    visit(child, parent, found);
                }
            }
            Value::String(name) if name.starts_with('#') => {
                found.insert((name[1..].to_owned(), true));
            }
            _ => {}
        }
    }
    visit(value, "", found);
}

/// Flattens every tag of every networked registry into id lists. Tags for
/// registries the client never sees (structures, presets, trades) are skipped,
/// as vanilla does.
///
/// Each tag is written twice: in vanilla's order, which the client receives
/// and world generation picks from by index, and sorted, for membership. The
/// two share their ids where the orders agree. Everything sits in one array
/// of `u16` and one string, with offsets, so the tables need no relocations.
fn gen_tags(out: &mut String, data_root: &Path, ids: &IdMaps) {
    let mut raw: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    let namespaces: Vec<_> = fs::read_dir(data_root)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().into_string().unwrap())
        .collect();
    for registry in ids.keys() {
        // Every registry has a table, since a pack can give it its first tag.
        raw.insert(registry.clone(), BTreeMap::new());
        let kind = format!("tags/{}", registry.strip_prefix("minecraft:").unwrap());
        for namespace in &namespaces {
            let dir = data_root.join(namespace).join(&kind);
            if !dir.exists() {
                continue;
            }
            let mut names = Vec::new();
            collect_json_ids(&dir, namespace, &mut names);
            let tags = raw.get_mut(registry).unwrap();
            for name in names {
                let file = dir.join(format!("{}.json", name.split_once(':').unwrap().1));
                tags.insert(name, read_json(&file));
            }
        }
    }

    // The generator also reads tags named in compiled mods' worldgen files.
    let mut referenced = std::collections::BTreeSet::new();
    for namespace in &namespaces {
        let dir = data_root.join(namespace).join("worldgen");
        if dir.is_dir() {
            visit_files(&dir, &dir, &mut |path| {
                if path.extension().is_some_and(|ext| ext == "json") {
                    generation_tags(&read_json(&dir.join(path)), &mut referenced);
                }
            });
        }
    }
    out.push_str(
        "#[cfg(not(target_arch = \"wasm32\"))] const WORLDGEN_TAGS: &[(TagKey, bool)] = &[",
    );
    for (name, ordered) in referenced {
        let name = if name.contains(':') {
            name
        } else {
            format!("minecraft:{name}")
        };
        for registry in ["minecraft:block", "minecraft:fluid"] {
            if raw[registry].contains_key(&name) {
                writeln!(out, "({}, {ordered}),", tag_key(registry, &name)).unwrap();
            }
        }
    }
    out.push_str("];\n");

    let mut members: Vec<u16> = Vec::new();
    let mut names = String::new();
    let mut keys = String::from("/// A key for each vanilla tag, by registry.\npub mod tags {\n");
    assert!(u8::try_from(raw.len()).is_ok(), "too many registries");
    writeln!(
        out,
        "/// Tags with nested tags resolved, by registry and then by name.\nconst TAGS: [crate::RegistryTags; {}] = [",
        raw.len()
    )
    .unwrap();
    for (registry_index, (registry, tags)) in raw.iter().enumerate() {
        let registry_ids = &ids[registry];
        writeln!(
            out,
            "crate::RegistryTags {{ registry: {registry:?}, names: \"\", by_name: &[], members: &TAG_MEMBERS, tags: &["
        )
        .unwrap();
        if tags.is_empty() {
            out.push_str("] },\n");
            continue;
        }
        writeln!(
            keys,
            "pub mod {} {{\nuse crate::TagKey;",
            tag_module(registry)
        )
        .unwrap();
        if registry == "minecraft:block" {
            writeln!(keys, "pub(crate) const REGISTRY: u8 = {registry_index};").unwrap();
        }
        let mut mod_keys = String::new();
        for (index, name) in tags.keys().enumerate() {
            let mut ordered = Vec::new();
            resolve_tag(name, tags, registry_ids, &mut ordered, &mut Vec::new());
            let mut sorted = ordered.clone();
            sorted.sort_unstable();
            let mut push = |ids: &[u32]| {
                let start = members.len();
                members.extend(ids.iter().map(|&id| {
                    u16::try_from(id).unwrap_or_else(|_| panic!("{registry} has too many entries"))
                }));
                start
            };
            let ordered_start = push(&ordered);
            let sorted_start = if sorted == ordered {
                ordered_start
            } else {
                push(&sorted)
            };
            writeln!(
                out,
                "crate::Tag {{ name: {}, name_len: {}, len: {}, ordered: {ordered_start}, sorted: {sorted_start} }},",
                names.len(),
                name.len(),
                ordered.len(),
            )
            .unwrap();
            names.push_str(name);
            assert!(u16::try_from(index).is_ok(), "too many tags in {registry}");
            let (out, constant) = if name.starts_with("minecraft:") {
                (&mut keys, const_name(name))
            } else {
                (&mut mod_keys, mod_tag_const(name))
            };
            writeln!(
                out,
                "pub const {constant}: TagKey = TagKey::new({registry_index}, {index});"
            )
            .unwrap();
        }
        out.push_str("] },\n");
        if !mod_keys.is_empty() {
            writeln!(
                keys,
                "#[allow(dead_code)]\npub(crate) mod compiled {{
use crate::TagKey;
{mod_keys}}}"
            )
            .unwrap();
        }
        keys.push_str("}\n");
    }
    out.push_str("];\n");
    keys.push_str("}\n");
    out.push_str(&keys);
    writeln!(
        out,
        "static TAG_NAMES: &str = {names:?};\nstatic TAG_MEMBERS: [u16; {}] = {members:?};",
        members.len()
    )
    .unwrap();
}

/// The module holding a registry's tag keys: `minecraft:worldgen/biome`
/// becomes `worldgen_biome`.
fn tag_module(registry: &str) -> String {
    const_name(registry).to_lowercase()
}

/// Encode punctuation without conflating distinct resource ids.
fn mod_tag_const(name: &str) -> String {
    let mut constant = String::from("TAG_");
    for byte in name.bytes() {
        write!(constant, "{byte:02X}").unwrap();
    }
    constant
}

/// The path of a generated key, for tables that refer to tags.
fn tag_key(registry: &str, name: &str) -> String {
    let name = name.trim_start_matches('#');
    let module = tag_module(registry);
    let constant = if name.contains(':') && !name.starts_with("minecraft:") {
        format!("compiled::{}", mod_tag_const(name))
    } else {
        const_name(name)
    };
    format!("crate::tags::{module}::{constant}")
}

fn gen_fluids(out: &mut String, ids: &HashMap<String, u32>) {
    out.push_str("impl FluidId {\n");
    for (name, constant) in [("minecraft:empty", "EMPTY"), ("minecraft:water", "WATER")] {
        writeln!(out, "pub const {constant}: Self = Self({});", ids[name]).unwrap();
    }
    out.push_str("}\n");
}

fn resolve_tag(
    name: &str,
    tags: &BTreeMap<String, Value>,
    ids: &HashMap<String, u32>,
    out: &mut Vec<u32>,
    stack: &mut Vec<String>,
) {
    assert!(!stack.iter().any(|s| s == name), "tag cycle through {name}");
    stack.push(name.to_owned());
    for value in tags[name]["values"].as_array().unwrap() {
        let (id, required) = match value {
            Value::String(id) => (id.as_str(), true),
            other => (
                other["id"].as_str().unwrap(),
                other["required"].as_bool().unwrap_or(true),
            ),
        };
        if let Some(tag) = id.strip_prefix('#') {
            if tags.contains_key(tag) {
                resolve_tag(tag, tags, ids, out, stack);
            } else {
                assert!(!required, "{name} needs missing tag {tag}");
            }
        } else if let Some(&entry) = ids.get(id) {
            // Vanilla keeps the first place an entry turns up.
            if !out.contains(&entry) {
                out.push(entry);
            }
        } else {
            assert!(!required, "{name} needs missing entry {id}");
        }
    }
    stack.pop();
}
