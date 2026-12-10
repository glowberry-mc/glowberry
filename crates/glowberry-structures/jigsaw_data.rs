//! Bakes the pool registry and template connectors used by jigsaw starts.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    path::Path,
};

use glowberry_nbt::Compound;
use serde_json::Value;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Element {
    asset: String,
    processors: String,
    projection: String,
    kind: String,
    children: Vec<Self>,
}

impl Element {
    fn read(json: &Value) -> Self {
        let read = |key: &str| json[key].as_str().unwrap_or_default().to_owned();
        let kind = read("element_type");
        let asset = match kind.as_str() {
            "minecraft:legacy_single_pool_element" | "minecraft:single_pool_element" => {
                read("location")
            }
            "minecraft:feature_pool_element" => read("feature"),
            "minecraft:empty_pool_element" | "minecraft:list_pool_element" => String::new(),
            _ => panic!("unknown jigsaw pool element {kind}"),
        };
        let processors = read("processors");
        if matches!(
            kind.as_str(),
            "minecraft:legacy_single_pool_element" | "minecraft:single_pool_element"
        ) && processors.is_empty()
        {
            assert_eq!(json["processors"]["processors"], serde_json::json!([]));
        }
        Self {
            asset,
            processors,
            projection: read("projection"),
            kind,
            children: json["elements"]
                .as_array()
                .map_or_else(Vec::new, |entries| entries.iter().map(Self::read).collect()),
        }
    }

    fn insert_into<'a>(&'a self, all: &mut BTreeSet<&'a Self>) {
        all.insert(self);
        for child in &self.children {
            child.insert_into(all);
        }
    }

    fn rust(&self, indices: &BTreeMap<&Self, usize>) -> String {
        let children: Vec<_> = self.children.iter().map(|child| indices[child]).collect();
        format!(
            "Element {{ asset: {:?}, processors: {:?}, projection: {:?}, kind: {:?}, children: &{children:?} }}",
            self.asset, self.processors, self.projection, self.kind
        )
    }
}

pub fn pools(worldgen: &Path, blocks: &Value) -> String {
    let root = worldgen.join("template_pool");
    let mut pools = BTreeMap::new();
    for name in [
        "abandoned_camp",
        "bastion",
        "village",
        "pillager_outpost",
        "trail_ruins",
        "ancient_city",
        "trial_chambers",
    ] {
        let dir = root.join(name);
        println!("cargo:rerun-if-changed={}", dir.display());
        collect(&dir, &format!("{name}/"), &mut pools);
    }
    pools.insert(
        "minecraft:empty".into(),
        ("minecraft:empty".into(), Vec::new()),
    );

    let mut elements = BTreeSet::new();
    for element in pools
        .values()
        .flat_map(|(_, entries)| entries.iter().map(|(element, _)| element))
    {
        element.insert_into(&mut elements);
    }
    let indices: BTreeMap<_, _> = elements
        .into_iter()
        .enumerate()
        .map(|(index, element)| (element, index))
        .collect();

    let mut output = String::from("static ELEMENTS: &[Element] = &[\n");
    for element in indices.keys() {
        writeln!(output, "    {},", element.rust(&indices)).unwrap();
    }
    output.push_str("];\nstatic POOLS: &[(&str, Pool)] = &[\n");
    for (name, (fallback, entries)) in &pools {
        assert!(
            pools.contains_key(fallback),
            "unknown fallback pool {fallback}"
        );
        let entries: Vec<_> = entries
            .iter()
            .map(|(element, weight)| (indices[element], weight))
            .collect();
        writeln!(
            output,
            "    ({name:?}, Pool {{ fallback: {fallback:?}, entries: &{entries:?} }}),"
        )
        .unwrap();
    }
    output.push_str("];\n");
    let names: BTreeSet<_> = indices
        .keys()
        .map(|element| element.processors.as_str())
        .filter(|name| !name.is_empty())
        .collect();
    output.push_str("static PROCESSORS: &[(&str, &[Processor])] = &[\n");
    for name in names {
        let stem = name.strip_prefix("minecraft:").unwrap();
        let path = worldgen.join("processor_list").join(format!("{stem}.json"));
        println!("cargo:rerun-if-changed={}", path.display());
        let data: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        writeln!(output, "    ({name:?}, &[").unwrap();
        for processor in data["processors"].as_array().unwrap() {
            match processor["processor_type"].as_str().unwrap() {
                "minecraft:block_rot" => {
                    let integrity = processor["integrity"].as_f64().unwrap() as f32;
                    let filter = processor["rottable_blocks"].as_str().map_or_else(
                        || "None".into(),
                        |tag| {
                            let tag = tag.strip_prefix('#').expect("a block tag");
                            format!("Some({})", super::tag_key("block", tag))
                        },
                    );
                    writeln!(
                        output,
                        "        Processor::Loss {{ integrity: {integrity:?}, filter: {filter} }},"
                    )
                    .unwrap();
                }
                "minecraft:protected_blocks" => {
                    let tag = processor["value"]
                        .as_str()
                        .and_then(|tag| tag.strip_prefix('#'))
                        .unwrap();
                    writeln!(
                        output,
                        "        Processor::Protected({}),",
                        super::tag_key("block", tag)
                    )
                    .unwrap();
                }
                "minecraft:rule" => {
                    output.push_str("        Processor::Rules(&[\n");
                    for entry in processor["rules"].as_array().unwrap() {
                        writeln!(output, "            {},", rule(blocks, entry)).unwrap();
                    }
                    output.push_str("        ]),\n");
                }
                "minecraft:capped" => {
                    let delegate = &processor["delegate"];
                    let [entry] = delegate["rules"].as_array().unwrap().as_slice() else {
                        panic!("expected one capped rule in {name}");
                    };
                    assert_eq!(delegate["processor_type"], "minecraft:rule");
                    let modifier = &entry["block_entity_modifier"];
                    assert_eq!(modifier["type"], "minecraft:append_loot");
                    writeln!(
                        output,
                        "        Processor::Capped {{ rule: {}, limit: {}, loot: {} }},",
                        rule(blocks, entry),
                        processor["limit"],
                        modifier["loot_table"]
                    )
                    .unwrap();
                }
                other => panic!("unknown jigsaw processor {other} in {name}"),
            }
        }
        output.push_str("    ]),\n");
    }
    output.push_str("];\n");
    output
}

pub fn aliases(json: &Value) -> String {
    let mut code = String::from("&[");
    for binding in json.as_array().into_iter().flatten() {
        let choice = |maps: &str, weight: &Value| {
            format!("crate::pieces::jigsaw::AliasChoice {{ maps: &[{maps}], weight: {weight} }},")
        };
        code.push_str("&[");
        match binding["type"].as_str().unwrap() {
            "minecraft:random" => {
                for entry in binding["targets"].as_array().unwrap() {
                    let map = format!("({}, {})", binding["alias"], entry["data"]);
                    code.push_str(&choice(&map, &entry["weight"]));
                }
            }
            "minecraft:random_group" => {
                for entry in binding["groups"].as_array().unwrap() {
                    let maps: Vec<_> = entry["data"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|map| {
                            assert_eq!(map["type"], "minecraft:direct");
                            format!("({}, {})", map["alias"], map["target"])
                        })
                        .collect();
                    code.push_str(&choice(&maps.join(", "), &entry["weight"]));
                }
            }
            other => panic!("unknown jigsaw pool alias {other}"),
        }
        code.push_str("],");
    }
    code.push(']');
    code
}

fn rule(blocks: &Value, value: &Value) -> String {
    let fade = match value.get("position_predicate") {
        None => "None".to_owned(),
        Some(fade) => {
            assert_eq!(fade["predicate_type"], "minecraft:axis_aligned_linear_pos");
            // Unset, the fade runs up the y axis from no chance at all.
            assert!(fade.get("axis").is_none() && fade.get("min_dist").is_none());
            assert!(fade.get("min_chance").is_none());
            format!(
                "Some(Fade {{ far: {}, most: {:?} }})",
                fade["max_dist"],
                fade["max_chance"].as_f64().unwrap() as f32
            )
        }
    };
    format!(
        "Rule {{ input: {}, location: {}, fade: {fade}, output: BlockState({}) }}",
        pattern(blocks, &value["input_predicate"]),
        pattern(blocks, &value["location_predicate"]),
        processor_state(blocks, &value["output_state"])
    )
}

fn processor_state(blocks: &Value, value: &Value) -> u64 {
    let name = value.as_str().or_else(|| value["id"].as_str()).unwrap();
    let properties = value.get("properties").and_then(Value::as_object);
    blocks[name]["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|state| {
            properties.map_or_else(
                || state["default"] == true,
                |wanted| {
                    wanted
                        .iter()
                        .all(|(key, value)| state["properties"][key] == *value)
                },
            )
        })
        .unwrap_or_else(|| panic!("unknown state {value}"))
        .get("id")
        .unwrap()
        .as_u64()
        .unwrap()
}

fn pattern(blocks: &Value, value: &Value) -> String {
    match value["predicate_type"].as_str().unwrap() {
        "minecraft:always_true" => "Pattern::Any".into(),
        "minecraft:block_match" => format!(
            "Pattern::Block(BlockState({}))",
            processor_state(blocks, &value["block"])
        ),
        "minecraft:random_block_match" => format!(
            "Pattern::Chance(BlockState({}), {:?})",
            processor_state(blocks, &value["block"]),
            value["probability"].as_f64().unwrap() as f32
        ),
        "minecraft:blockstate_match" => format!(
            "Pattern::State(BlockState({}))",
            processor_state(blocks, &value["block_state"])
        ),
        "minecraft:tag_match" => format!(
            "Pattern::Tag({})",
            super::tag_key("block", value["tag"].as_str().expect("a block tag"))
        ),
        other => panic!("unknown jigsaw processor predicate {other}"),
    }
}

type Pools = BTreeMap<String, (String, Vec<(Element, u16)>)>;

fn collect(path: &Path, prefix: &str, into: &mut Pools) {
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap();
        if path.is_dir() {
            collect(&path, &format!("{prefix}{name}/"), into);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            let data: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            let entries = data["elements"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| {
                    let weight = u16::try_from(entry["weight"].as_u64().unwrap()).unwrap();
                    (Element::read(&entry["element"]), weight)
                })
                .collect();
            let fallback = data["fallback"].as_str().unwrap().to_owned();
            into.insert(format!("minecraft:{prefix}{name}"), (fallback, entries));
        }
    }
}

pub fn connectors(root: &Compound, palette: &[&Compound]) -> String {
    let mut code = String::new();
    for block in root.compound_list("blocks").expect("a template's blocks") {
        let state = palette[block.int("state").unwrap() as usize];
        if state.str("Name").or_else(|| state.str("id")) != Some("minecraft:jigsaw") {
            continue;
        }
        let orientation = state
            .compound("Properties")
            .or_else(|| state.compound("properties"))
            .and_then(|properties| properties.str("orientation"))
            .expect("a jigsaw's orientation");
        let (front, up) = orientation.split_once('_').unwrap();
        let direction = |name: &str| match name {
            "north" => "North",
            "east" => "East",
            "south" => "South",
            "west" => "West",
            "up" => "Up",
            "down" => "Down",
            _ => panic!("unknown direction {name}"),
        };
        let tag = block.compound("nbt").expect("a jigsaw's data");
        let name = tag.str("name").expect("a jigsaw's name");
        let target = tag.str("target").expect("a jigsaw's target name");
        let pool = tag.str("pool").expect("a jigsaw's pool");
        let rollable = tag
            .str("joint")
            .map_or(matches!(front, "up" | "down"), |joint| joint == "rollable");
        let position: Vec<_> = block.int_list("pos").unwrap().collect();
        writeln!(
            code,
            "Connector {{ position: {position:?}, front: Direction::{}, up: Direction::{}, name: {name:?}, target: {target:?}, pool: {pool:?}, rollable: {rollable}, selection: {}, placement: {} }},",
            direction(front), direction(up), tag.int("selection_priority").unwrap_or_default(), tag.int("placement_priority").unwrap_or_default()
        )
        .unwrap();
    }
    code
}
