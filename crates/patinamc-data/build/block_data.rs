use std::{collections::HashMap, fmt::Write as _, fs, path::Path};

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Extracted {
    states: Vec<State>,
    blocks: Vec<Block>,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    id: u16,
    block: u16,
    dynamic_shape: bool,
    collision: Vec<[f64; 6]>,
    occlusion: Vec<[f64; 6]>,
    light_emission: u8,
    light_block: u8,
    skylight_down: bool,
    air: bool,
    can_occlude: bool,
    blocks_motion: bool,
    leaves: bool,
    ocean_floor: bool,
    motion_blocking: bool,
    motion_blocking_no_leaves: bool,
    fluid: u16,
    fluid_amount: u8,
    fluid_falling: bool,
    fluid_source: bool,
    replaceable: bool,
    random_ticks: bool,
    correct_tool: bool,
    light_occlusion_shape: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Block {
    id: u16,
    name: String,
    destroy_speed: f32,
    explosion_resistance: f32,
    friction: f32,
    speed_factor: f32,
    jump_factor: f32,
    block_entity: i32,
    item: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: u16,
    name: String,
    max_stack_size: u8,
    block: i32,
}

#[derive(Default)]
struct Shapes {
    ids: HashMap<Vec<[u64; 6]>, u16>,
    offsets: Vec<usize>,
    boxes: Vec<[f64; 6]>,
}

impl Shapes {
    fn intern(&mut self, boxes: Vec<[f64; 6]>) -> u16 {
        let key = boxes
            .iter()
            .map(|coords| coords.map(f64::to_bits))
            .collect();
        *self.ids.entry(key).or_insert_with(|| {
            let id = u16::try_from(self.offsets.len()).expect("too many shapes for ShapeId");
            self.offsets.push(self.boxes.len());
            self.boxes.extend(boxes);
            id
        })
    }

    fn write(mut self, out: &mut String) {
        self.offsets.push(self.boxes.len());
        writeln!(out, "static SHAPE_OFFSETS: &[u32] = &{:?};", self.offsets).unwrap();
        out.push_str("static SHAPE_BOXES: &[Aabb] = &[\n");
        for coords in self.boxes {
            writeln!(
                out,
                "Aabb {{ min: {:?}, max: {:?} }},",
                &coords[..3],
                &coords[3..]
            )
            .unwrap();
        }
        out.push_str("];\n");
    }
}

pub fn generate(
    path: &Path,
    components_dir: &Path,
    out_dir: &Path,
    report: &Value,
    registries: &Value,
) {
    println!("cargo:rerun-if-changed={}", path.display());
    println!("cargo:rerun-if-changed={}", components_dir.display());
    let file = fs::File::open(path).unwrap_or_else(|error| {
        panic!(
            "{}: {error}. Run `cargo xtask datagen` to extract block and item data.",
            path.display()
        );
    });
    let mut data: Extracted = serde_json::from_reader(std::io::BufReader::new(file))
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    data.states.sort_unstable_by_key(|state| state.id);
    data.blocks.sort_unstable_by_key(|block| block.id);
    data.items.sort_unstable_by_key(|item| item.id);

    let blocks = registry_entries(registries, "minecraft:block");
    let items = registry_entries(registries, "minecraft:item");
    let fluid_types = registry_entries(registries, "minecraft:fluid");
    let entity_types = registry_entries(registries, "minecraft:block_entity_type");
    assert_eq!(fluid_types["minecraft:empty"]["protocol_id"], 0);
    assert_eq!(report.as_object().unwrap().len(), data.blocks.len());
    assert_eq!(blocks.len(), data.blocks.len());
    assert_eq!(items.len(), data.items.len());

    let mut first_state = 0;
    for (id, block) in data.blocks.iter().enumerate() {
        assert_eq!(usize::from(block.id), id);
        assert_eq!(blocks[&block.name]["protocol_id"], id);
        assert!(usize::from(block.item) < data.items.len());
        assert!(
            block.block_entity == -1
                || (0..entity_types.len() as i32).contains(&block.block_entity)
        );
        // BLOCKS is sorted by first state id. Verify it can also be indexed by BlockId.
        for state in report[&block.name]["states"].as_array().unwrap() {
            let state_id = state["id"].as_u64().unwrap() as usize;
            assert_eq!(
                state_id, first_state,
                "non-contiguous states for {}",
                block.name
            );
            assert_eq!(
                data.states[state_id].block, block.id,
                "block id for {}",
                block.name
            );
            first_state += 1;
        }
    }
    assert_eq!(first_state, data.states.len());

    let mut out = String::from("static STATES: &[BlockStateData] = &[\n");
    let mut shapes = Shapes::default();
    for (id, state) in data.states.into_iter().enumerate() {
        assert_eq!(usize::from(state.id), id);
        assert!(usize::from(state.fluid) < fluid_types.len());
        assert!(state.light_emission <= 15 && state.light_block <= 15);
        let flags = [
            (state.air, "AIR"),
            (state.can_occlude, "OCCLUDES"),
            (state.blocks_motion, "BLOCKS_MOTION"),
            (state.leaves, "LEAVES"),
            (state.replaceable, "REPLACEABLE"),
            (state.random_ticks, "RANDOM_TICKS"),
            (state.correct_tool, "CORRECT_TOOL"),
            (state.skylight_down, "SKYLIGHT_DOWN"),
            (state.dynamic_shape, "DYNAMIC_SHAPE"),
            (state.light_occlusion_shape, "LIGHT_OCCLUSION_SHAPE"),
            (state.ocean_floor, "OCEAN_FLOOR"),
            (state.motion_blocking, "MOTION_BLOCKING"),
            (state.motion_blocking_no_leaves, "MOTION_BLOCKING_NO_LEAVES"),
        ];
        let flags: Vec<_> = flags
            .into_iter()
            .filter_map(|(set, name)| set.then_some(name))
            .collect();
        let flags = if flags.is_empty() {
            "0".to_owned()
        } else {
            flags.join(" | ")
        };
        let collision = shapes.intern(state.collision);
        let occlusion = shapes.intern(state.occlusion);
        writeln!(out,
            "BlockStateData {{ block: BlockId({}), flags: {flags}, light_emission: {}, light_block: {}, fluid: FluidState::new({}, {}, {}, {}), collision: ShapeId({collision}), occlusion: ShapeId({occlusion}) }},",
            state.block, state.light_emission, state.light_block, state.fluid, state.fluid_amount, state.fluid_falling, state.fluid_source,
        ).unwrap();
    }
    out.push_str("];\nstatic BLOCK_DATA: &[BlockData] = &[\n");
    for block in &data.blocks {
        writeln!(out,
            "BlockData {{ destroy_speed: {:?}, explosion_resistance: {:?}, friction: {:?}, speed_factor: {:?}, jump_factor: {:?}, block_entity: {}, item: ItemId({}) }},",
            block.destroy_speed, block.explosion_resistance, block.friction, block.speed_factor,
            block.jump_factor, optional_id(block.block_entity), block.item,
        ).unwrap();
    }
    out.push_str("];\nstatic ITEM_DATA: &[ItemData] = &[\n");
    for (id, item) in data.items.iter().enumerate() {
        assert_eq!(usize::from(item.id), id);
        assert_eq!(items[&item.name]["protocol_id"], id);
        assert!(item.block == -1 || (0..data.blocks.len() as i32).contains(&item.block));
        let defaults = item_defaults(components_dir, &item.name);
        writeln!(
            out,
            "ItemData {{ block: {}, max_stack_size: {}, equipment_slot: {}, creative_breaking: {} }},",
            optional_id(item.block),
            item.max_stack_size,
            defaults.equipment_slot,
            defaults.creative_breaking,
        )
        .unwrap();
    }
    out.push_str("];\n");
    shapes.write(&mut out);
    fs::write(out_dir.join("block_data.rs"), out).unwrap();
}

struct ItemDefaults {
    /// `EquipmentSlot` as a generated expression.
    equipment_slot: &'static str,
    creative_breaking: bool,
}

/// The default components the server needs to judge inventory clicks and
/// creative breaking, from the item components report.
fn item_defaults(dir: &Path, name: &str) -> ItemDefaults {
    let path = dir.join(format!("{}.json", name.strip_prefix("minecraft:").unwrap()));
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let report: Value = serde_json::from_str(&text).unwrap();
    let components = &report["components"];
    let equipment_slot = match components["minecraft:equippable"]["slot"].as_str() {
        None => "None",
        Some("offhand") => "Some(EquipmentSlot::Offhand)",
        Some("feet") => "Some(EquipmentSlot::Feet)",
        Some("legs") => "Some(EquipmentSlot::Legs)",
        Some("chest") => "Some(EquipmentSlot::Chest)",
        Some("head") => "Some(EquipmentSlot::Head)",
        Some("body") => "Some(EquipmentSlot::Body)",
        Some("saddle") => "Some(EquipmentSlot::Saddle)",
        Some(other) => panic!("{name}: unknown equipment slot {other}"),
    };
    let creative_breaking = components["minecraft:tool"]["can_destroy_blocks_in_creative"]
        .as_bool()
        .unwrap_or(true);
    ItemDefaults {
        equipment_slot,
        creative_breaking,
    }
}

fn optional_id(id: i32) -> u16 {
    if id == -1 {
        u16::MAX
    } else {
        let id = u16::try_from(id).unwrap();
        assert_ne!(id, u16::MAX);
        id
    }
}

pub(super) fn registry_entries<'a>(
    registries: &'a Value,
    name: &str,
) -> &'a serde_json::Map<String, Value> {
    registries[name]["entries"].as_object().unwrap()
}
