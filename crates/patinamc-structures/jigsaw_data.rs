//! Bakes the pool registry and template connectors used by jigsaw starts.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    path::Path,
};

use patinamc_nbt::Compound;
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
            "minecraft:legacy_single_pool_element" => read("location"),
            "minecraft:feature_pool_element" => read("feature"),
            "minecraft:empty_pool_element" | "minecraft:list_pool_element" => String::new(),
            _ => panic!("unknown jigsaw pool element {kind}"),
        };
        let processors = read("processors");
        if kind == "minecraft:legacy_single_pool_element" && processors.is_empty() {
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
    for name in ["village", "pillager_outpost"] {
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
    output.push_str("static PROCESSORS: &[(&str, Processor)] = &[\n");
    for name in names {
        let stem = name.strip_prefix("minecraft:").unwrap();
        let path = worldgen.join("processor_list").join(format!("{stem}.json"));
        println!("cargo:rerun-if-changed={}", path.display());
        let data: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        let [processor] = data["processors"].as_array().unwrap().as_slice() else {
            panic!("expected one processor in {name}");
        };
        if processor["processor_type"] == "minecraft:block_rot" {
            let integrity = processor["integrity"].as_f64().unwrap() as f32;
            writeln!(output, "    ({name:?}, Processor::Loss({integrity:?})),").unwrap();
            continue;
        }
        assert_eq!(processor["processor_type"], "minecraft:rule");
        writeln!(output, "    ({name:?}, Processor::Rules(&[").unwrap();
        for rule in processor["rules"].as_array().unwrap() {
            writeln!(
                output,
                "        Rule {{ input: {}, location: {}, output: BlockState({}) }},",
                pattern(blocks, &rule["input_predicate"]),
                pattern(blocks, &rule["location_predicate"]),
                processor_state(blocks, &rule["output_state"])
            )
            .unwrap();
        }
        output.push_str("    ])),\n");
    }
    output.push_str("];\n");
    output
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
        "minecraft:tag_match" => format!("Pattern::Tag({})", value["tag"]),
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
