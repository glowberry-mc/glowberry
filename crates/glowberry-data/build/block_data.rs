use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs,
    path::Path,
};

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Extracted {
    states: Vec<State>,
    blocks: Vec<Block>,
    items: Vec<Item>,
    sound_groups: Vec<SoundGroup>,
    instruments: Vec<Instrument>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SoundGroup {
    volume: f32,
    pitch: f32,
    break_sound: Option<u16>,
    step_sound: Option<u16>,
    place_sound: Option<u16>,
    hit_sound: Option<u16>,
    fall_sound: Option<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    id: u16,
    block: u16,
    dynamic_shape: bool,
    collision: Vec<[f64; 6]>,
    occlusion: Vec<[f64; 6]>,
    outline: Vec<[f64; 6]>,
    light_emission: u8,
    light_block: u8,
    skylight_down: bool,
    map_colour: u8,
    sturdy_top: bool,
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
    land_passable: bool,
    solid: bool,
    conductor: bool,
    signal_source: bool,
    analog_output: bool,
    push_reaction: u8,
    instrument: u8,
    spawn_ground: bool,
    spawn_space: bool,
    spawn_column_blocked: bool,
    suffocating: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Instrument {
    name: String,
    sound: u16,
    tunable: bool,
    works_above: bool,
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
    sound_group: u8,
    encouragement: u8,
    flammability: u8,
    lava_fuel: bool,
    horizontal_offset: f64,
    offsets_collision: bool,
    offsets_outline: bool,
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
    let file = fs::File::open(path).unwrap_or_else(|error| {
        panic!(
            "{}: {error}. Run `cargo xtask datagen` to extract block and item data.",
            path.display()
        );
    });
    let mut data: Extracted = serde_json::from_reader(std::io::BufReader::new(file))
        .unwrap_or_else(|error| panic!("{}: {error}. Run `cargo xtask datagen`.", path.display()));
    data.states.sort_unstable_by_key(|state| state.id);
    data.blocks.sort_unstable_by_key(|block| block.id);
    data.items.sort_unstable_by_key(|item| item.id);

    let blocks = registry_entries(registries, "minecraft:block");
    let items = registry_entries(registries, "minecraft:item");
    let fluid_types = registry_entries(registries, "minecraft:fluid");
    let entity_types = registry_entries(registries, "minecraft:block_entity_type");
    let sound_events = registry_entries(registries, "minecraft:sound_event");
    assert_eq!(report.as_object().unwrap().len(), data.blocks.len());
    assert_eq!(blocks.len(), data.blocks.len());
    assert_eq!(items.len(), data.items.len());
    assert!(data.sound_groups.len() <= usize::from(u8::MAX));
    for group in &data.sound_groups {
        for id in [
            group.break_sound,
            group.step_sound,
            group.place_sound,
            group.hit_sound,
            group.fall_sound,
        ]
        .into_iter()
        .flatten()
        {
            assert!(usize::from(id) < sound_events.len());
        }
    }

    let mut first_state = 0;
    for (id, block) in data.blocks.iter().enumerate() {
        assert_eq!(usize::from(block.id), id);
        assert_eq!(blocks[&block.name]["protocol_id"], id);
        assert!(usize::from(block.item) < data.items.len());
        assert!(usize::from(block.sound_group) < data.sound_groups.len());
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
    // Facts every state of a block shares go in the block's row instead.
    let mut block_redstone: Vec<Option<(u8, u8)>> = vec![None; data.blocks.len()];
    let mut spawn_space = vec![0_u64; data.states.len().div_ceil(64)];
    let mut spawn_column_blocked = spawn_space.clone();
    let mut spawn_ground = spawn_space.clone();
    let mut colours = Vec::with_capacity(data.states.len());
    let mut suffocating = spawn_space.clone();
    let mut outlines = Vec::new();
    for (id, state) in data.states.into_iter().enumerate() {
        assert_eq!(usize::from(state.id), id);
        assert!(usize::from(state.fluid) < fluid_types.len());
        assert!(state.light_emission <= 15 && state.light_block <= 15);
        spawn_space[id / 64] |= u64::from(state.spawn_space) << (id % 64);
        spawn_column_blocked[id / 64] |= u64::from(state.spawn_column_blocked) << (id % 64);
        spawn_ground[id / 64] |= u64::from(state.spawn_ground) << (id % 64);
        assert!(state.map_colour < 64);
        colours.push(state.map_colour | u8::from(state.sturdy_top) << 6);
        suffocating[id / 64] |= u64::from(state.suffocating) << (id % 64);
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
            (state.land_passable, "LAND_PASSABLE"),
            (state.solid, "SOLID"),
            (state.conductor, "REDSTONE_CONDUCTOR"),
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
        outlines.push(shapes.intern(state.outline));
        assert!(state.push_reaction < 8 && usize::from(state.instrument) < data.instruments.len());
        let redstone = u8::from(state.signal_source)
            | u8::from(state.analog_output) << 1
            | state.push_reaction << 2;
        let shared =
            block_redstone[usize::from(state.block)].get_or_insert((redstone, state.instrument));
        assert_eq!(
            *shared,
            (redstone, state.instrument),
            "block {} varies by state",
            state.block
        );
        writeln!(out,
            "BlockStateData {{ block: BlockId({}), flags: {flags}, light_emission: {}, light_block: {}, fluid: FluidState::new({}, {}, {}, {}), collision: ShapeId({collision}), occlusion: ShapeId({occlusion}) }},",
            state.block, state.light_emission, state.light_block, state.fluid, state.fluid_amount, state.fluid_falling, state.fluid_source,
        ).unwrap();
    }
    out.push_str("];\n");
    writeln!(out, "static OUTLINES: &[u16] = &{outlines:?};").unwrap();
    writeln!(out, "static MAP_COLOURS: &[u8] = &{colours:?};").unwrap();
    writeln!(out, "static SUFFOCATING: &[u64] = &{suffocating:?};").unwrap();
    writeln!(out, "static SPAWN_SPACE: &[u64] = &{spawn_space:?};").unwrap();
    writeln!(out, "static SPAWN_GROUND: &[u64] = &{spawn_ground:?};").unwrap();
    writeln!(
        out,
        "static SPAWN_COLUMN_BLOCKED: &[u64] = &{spawn_column_blocked:?};"
    )
    .unwrap();
    out.push_str("static SOUND_GROUPS: &[SoundGroup] = &[\n");
    for group in &data.sound_groups {
        writeln!(
            out,
            "SoundGroup {{ volume: {:?}, pitch: {:?}, break_sound: {}, step_sound: {}, place_sound: {}, hit_sound: {}, fall_sound: {} }},",
            group.volume,
            group.pitch,
            optional_sound(group.break_sound),
            optional_sound(group.step_sound),
            optional_sound(group.place_sound),
            optional_sound(group.hit_sound),
            optional_sound(group.fall_sound),
        )
        .unwrap();
    }
    out.push_str("];\nstatic INSTRUMENTS: &[Instrument] = &[\n");
    for instrument in &data.instruments {
        writeln!(
            out,
            "Instrument {{ name: {:?}, sound: SoundEventId({}), tunable: {}, works_above: {} }},",
            instrument.name, instrument.sound, instrument.tunable, instrument.works_above,
        )
        .unwrap();
    }
    // Keep one byte per block, outside the hot state table.
    let mut limits = Vec::new();
    let mut offsets = Vec::new();
    for block in &data.blocks {
        let limit = |moves| if moves { block.horizontal_offset } else { 0.0 };
        let pair = (limit(block.offsets_collision), limit(block.offsets_outline));
        let id = limits.iter().position(|&v| v == pair).unwrap_or_else(|| {
            limits.push(pair);
            limits.len() - 1
        });
        offsets.push(u8::try_from(id).expect("too many distinct block offsets"));
    }
    writeln!(out, "];\nstatic COLUMN_OFFSETS: &[u8] = &{offsets:?};").unwrap();
    out.push_str("static OFFSET_LIMITS: &[OffsetLimits] = &[\n");
    for (collision, outline) in limits {
        writeln!(
            out,
            "OffsetLimits {{ collision: {collision:?}, outline: {outline:?} }},"
        )
        .unwrap();
    }
    out.push_str("];\nstatic BLOCK_DATA: &[BlockData] = &[\n");
    // One index in the spare byte of each block row.
    let mut fuels = Vec::new();
    for (block, redstone) in data.blocks.iter().zip(block_redstone) {
        let (redstone, instrument) = redstone.expect("every block has a state");
        let fuel = (block.encouragement, block.flammability, block.lava_fuel);
        let index = fuels.iter().position(|&v| v == fuel).unwrap_or_else(|| {
            fuels.push(fuel);
            fuels.len() - 1
        });
        writeln!(out,
            "BlockData {{ destroy_speed: {:?}, explosion_resistance: {:?}, friction: {:?}, speed_factor: {:?}, jump_factor: {:?}, block_entity: {}, item: ItemId({}), sound_group: SoundGroupId({}), redstone: {redstone}, instrument: {instrument}, fuel: {index} }},",
            block.destroy_speed, block.explosion_resistance, block.friction, block.speed_factor,
            block.jump_factor, optional_id(block.block_entity), block.item, block.sound_group,
        ).unwrap();
    }
    out.push_str("];\nstatic FUELS: &[FireProperties] = &[\n");
    for (encouragement, flammability, lava_fuel) in fuels {
        writeln!(out, "FireProperties {{ encouragement: {encouragement}, flammability: {flammability}, lava_fuel: {lava_fuel} }},").unwrap();
    }
    let mut tools = ToolTables::default();
    let mut melee = Vec::new();
    let mut resistance = Vec::new();
    let mut shields = Vec::new();
    let mut spears = Vec::new();
    let mut armour = Vec::new();
    let mut villager_food = Vec::new();
    let mut damage_tags = Vec::new();
    let mut visibility = Vec::new();
    let mobs = registry_entries(registries, "minecraft:entity_type");
    let mut name_keys = String::new();
    let mut name_offsets = vec![0u32];
    // Intern defaults and whole sets of defaults. Registry ids and offsets
    // keep the loader from having to relocate a pointer for every entry.
    let components = registry_entries(registries, "minecraft:data_component_type");
    let mut value_ids = BTreeMap::new();
    let mut values = Vec::new();
    let mut json = String::new();
    let mut row_ids = BTreeMap::new();
    let mut rows = Vec::new();
    let mut offsets = vec![0u32];
    let mut item_rows = Vec::new();
    out.push_str("];\nstatic ITEM_DATA: &[ItemData] = &[\n");
    for (id, item) in data.items.iter().enumerate() {
        assert_eq!(usize::from(item.id), id);
        assert_eq!(items[&item.name]["protocol_id"], id);
        assert!(item.block == -1 || (0..data.blocks.len() as i32).contains(&item.block));
        let defaults = item_defaults(components_dir, &item.name, blocks, &mut tools);
        let parts = &defaults.components;
        if let Some(rule) = parts.get("minecraft:mob_visibility") {
            let targets = &rule["targeting_entity_types"];
            let scale = rule["visibility"].as_f64().unwrap() as f32;
            for target in targets
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(targets))
            {
                let mob = mobs[target.as_str().unwrap()]["protocol_id"]
                    .as_u64()
                    .unwrap();
                visibility.push((item.id, mob, scale));
            }
        }
        if let Some(tag) = parts
            .get("minecraft:damage_resistant")
            .and_then(|value| value["types"].as_str())
            .and_then(|tag| tag.strip_prefix('#'))
        {
            let key = super::tag_key("minecraft:damage_type", tag);
            damage_tags.push(format!("({id}, {key})"));
        }
        for modifier in parts["minecraft:attribute_modifiers"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if modifier["type"] == "minecraft:knockback_resistance" {
                assert_eq!(modifier["operation"], "add_value");
                resistance.push((id, modifier["amount"].as_f64().unwrap() as f32));
            }
        }
        if let Some(block) = parts.get("minecraft:blocks_attacks") {
            shields.push(format!("({id}, {})", blocking(block)));
        }
        if let Some(jab) = parts.get("minecraft:piercing_weapon") {
            let charge = &parts["minecraft:kinetic_weapon"];
            let range = &parts["minecraft:attack_range"];
            let condition = |key: &str, speed: &str| {
                let gate = &charge[key];
                format!(
                    "({},{:?})",
                    gate["max_duration_ticks"],
                    gate[speed].as_f64().unwrap()
                )
            };
            assert_eq!(range["min_reach"], range["min_creative_reach"]);
            assert_eq!(parts["minecraft:damage_type"], "minecraft:spear");
            assert_eq!(parts["minecraft:minimum_attack_charge"].as_f64(), Some(1.));
            spears.push(format!("({id}, Spear {{ mob_factor: {:?}, duration: {}, min: {:?}, max: {:?}, creative: {:?}, margin: {:?}, delay: {}, contact_cooldown: {}, damage: {}, knockback: {}, dismount: {}, multiplier: {:?}, jab_sound: {}, charge_sound: {}, hit_sound: {} }})",
                range["mob_factor"].as_f64().unwrap(), parts["minecraft:attack_animation"]["duration"], range["min_reach"].as_f64().unwrap(), range["max_reach"].as_f64().unwrap(),
                range["max_creative_reach"].as_f64().unwrap(), range["hitbox_margin"].as_f64().unwrap(),
                charge["delay_ticks"], charge["contact_cooldown_ticks"].as_u64().unwrap_or(10),
                condition("damage_conditions", "min_relative_speed"), condition("knockback_conditions", "min_speed"),
                condition("dismount_conditions", "min_speed"), charge["damage_multiplier"].as_f64().unwrap() as f32,
                jab["sound"], charge["sound"], jab["hit_sound"]));
        }
        let mut row = Vec::new();
        for (key, value) in defaults.components {
            if matches!(key.as_str(), "minecraft:item_name" | "minecraft:item_model") {
                continue;
            }
            let component = components[&key]["protocol_id"].as_u64().unwrap();
            let index = value_ids
                .entry((component, value.to_string()))
                .or_insert_with_key(|&(id, ref text)| {
                    let index = u16::try_from(values.len()).unwrap();
                    let start = json.len();
                    json.push_str(text);
                    values.push((id, start, json.len()));
                    index
                });
            row.push(*index);
        }
        let index = row_ids.entry(row).or_insert_with_key(|row| {
            let index = u16::try_from(offsets.len() - 1).unwrap();
            rows.extend_from_slice(row);
            offsets.push(u32::try_from(rows.len()).unwrap());
            index
        });
        item_rows.push(*index);
        name_keys.push_str(&defaults.name_key);
        name_offsets.push(name_keys.len() as u32);
        if defaults.melee != (1.0, 4.0, 0, 0) {
            melee.push((id, defaults.melee));
        }
        if defaults.armour != (0.0, 0.0) {
            armour.push((id, defaults.armour));
        }
        if let Some(nutrition) = defaults.villager_food {
            villager_food.push((id, nutrition));
        }
        writeln!(
            out,
            "ItemData {{ block: {}, max_damage: {}, max_stack_size: {}, equipment_slot: {}, creative_breaking: {}, tool: {} }},",
            optional_id(item.block),
            defaults.max_damage,
            item.max_stack_size,
            defaults.equipment_slot,
            defaults.creative_breaking,
            defaults.tool,
        )
        .unwrap();
    }
    out.push_str("];\n");
    writeln!(
        out,
        "static MOB_VISIBILITY: &[(u16, u16, f32)] = &{visibility:?};"
    )
    .unwrap();
    writeln!(out, "const COMPONENT_JSON: &str = {json:?};").unwrap();
    writeln!(
        out,
        "static COMPONENT_VALUES: [(u32, u32, u32); {}] = {values:?};",
        values.len()
    )
    .unwrap();
    writeln!(
        out,
        "static COMPONENT_SETS: [u16; {}] = {rows:?};",
        rows.len()
    )
    .unwrap();
    writeln!(
        out,
        "static COMPONENT_SET_OFFSETS: [u32; {}] = {offsets:?};",
        offsets.len()
    )
    .unwrap();
    writeln!(
        out,
        "static ITEM_COMPONENT_SETS: [u16; {}] = {item_rows:?};",
        item_rows.len()
    )
    .unwrap();
    writeln!(
        out,
        "static ITEM_DAMAGE_TAGS: &[(u16, crate::TagKey)] = &[{}];",
        damage_tags.join(",")
    )
    .unwrap();
    writeln!(out, "static ITEM_NAME_KEYS: &str = {name_keys:?};").unwrap();
    writeln!(out, "static ITEM_NAME_OFFSETS: &[u32] = &{name_offsets:?};").unwrap();
    writeln!(
        out,
        "static ITEM_KNOCKBACK_RESISTANCE: &[(u16, f32)] = &{resistance:?};"
    )
    .unwrap();
    writeln!(
        out,
        "static BLOCKING: &[(u16, Blocking)] = &[{}];",
        shields.join(",")
    )
    .unwrap();
    writeln!(
        out,
        "static SPEARS: &[(u16, Spear)] = &[{}];",
        spears.join(",")
    )
    .unwrap();
    out.push_str("static ITEM_MELEE: &[(u16, MeleeData)] = &[\n");
    for (id, (damage, speed, durability, disable_ticks)) in melee {
        writeln!(out, "({id}, MeleeData {{ damage: {damage:?}, speed: {speed:?}, durability: {durability}, disable_ticks: {disable_ticks} }}),").unwrap();
    }
    out.push_str("];\n");
    out.push_str("static ITEM_ARMOUR: &[(u16, [f32; 2])] = &[\n");
    for (id, (points, toughness)) in armour {
        writeln!(out, "({id}, [{points:?}, {toughness:?}]),").unwrap();
    }
    out.push_str("];\n");
    writeln!(
        out,
        "static ITEM_VILLAGER_FOOD: &[(u16, i32)] = &{villager_food:?};"
    )
    .unwrap();
    tools.write(&mut out);
    shapes.write(&mut out);
    fs::write(out_dir.join("block_data.rs"), out).unwrap();
}

#[derive(Default)]
struct ToolTables {
    block_set_ids: HashMap<Vec<u16>, usize>,
    block_sets: Vec<Vec<u16>>,
    tools: Vec<GeneratedTool>,
}

enum GeneratedToolBlocks {
    Tag(String),
    Single(u16),
    Set(usize),
}

struct GeneratedToolRule {
    blocks: GeneratedToolBlocks,
    speed: Option<f32>,
    correct_for_drops: Option<bool>,
}

struct GeneratedTool {
    rules: Vec<GeneratedToolRule>,
    default_mining_speed: f32,
    damage_per_block: u16,
    wear_except_fire: bool,
}

impl ToolTables {
    fn intern_blocks(&mut self, mut ids: Vec<u16>) -> GeneratedToolBlocks {
        ids.sort_unstable();
        ids.dedup();
        if ids.len() == 1 {
            return GeneratedToolBlocks::Single(ids[0]);
        }
        let set_id = *self.block_set_ids.entry(ids.clone()).or_insert_with(|| {
            let id = self.block_sets.len();
            self.block_sets.push(ids);
            id
        });
        GeneratedToolBlocks::Set(set_id)
    }

    fn push_tool(
        &mut self,
        rules: Vec<GeneratedToolRule>,
        default_mining_speed: f32,
        damage_per_block: u16,
        wear_except_fire: bool,
    ) -> u8 {
        let index = u8::try_from(self.tools.len()).expect("too many tools for u8 index");
        assert_ne!(index, u8::MAX, "tool table collided with sentinel");
        self.tools.push(GeneratedTool {
            rules,
            default_mining_speed,
            damage_per_block,
            wear_except_fire,
        });
        index
    }

    fn write(self, out: &mut String) {
        for (i, set) in self.block_sets.into_iter().enumerate() {
            write!(out, "static TOOL_BLOCK_SET_{i}: &[BlockId] = &[").unwrap();
            for id in set {
                write!(out, "BlockId({id}),").unwrap();
            }
            out.push_str("];\n");
        }
        out.push_str("static TOOL_DATA: &[ToolData] = &[\n");
        for tool in self.tools {
            out.push_str("ToolData { rules: &[");
            for rule in tool.rules {
                let blocks = match rule.blocks {
                    GeneratedToolBlocks::Tag(key) => format!("ToolBlocks::Tag({key})"),
                    GeneratedToolBlocks::Single(id) => format!("ToolBlocks::Single(BlockId({id}))"),
                    GeneratedToolBlocks::Set(set_id) => {
                        format!("ToolBlocks::List(TOOL_BLOCK_SET_{set_id})")
                    }
                };
                write!(
                    out,
                    "ToolRule {{ blocks: {blocks}, speed: {:?}, correct_for_drops: {:?} }},",
                    rule.speed, rule.correct_for_drops,
                )
                .unwrap();
            }
            writeln!(
                out,
                "], default_mining_speed: {:?}, damage_per_block: {}, wear_except_fire: {} }},",
                tool.default_mining_speed, tool.damage_per_block, tool.wear_except_fire,
            )
            .unwrap();
        }
        out.push_str("];\n");
    }
}

struct ItemDefaults {
    components: serde_json::Map<String, Value>,
    name_key: String,
    /// `EquipmentSlot` as a generated expression.
    equipment_slot: &'static str,
    creative_breaking: bool,
    max_damage: u16,
    tool: u8,
    melee: (f64, f64, u8, u16),
    armour: (f32, f32),
    villager_food: Option<i32>,
}

/// The default components the server needs to judge inventory clicks,
/// creative breaking and survival mining, from the item components report.
fn item_defaults(
    dir: &Path,
    name: &str,
    blocks: &serde_json::Map<String, Value>,
    tools: &mut ToolTables,
) -> ItemDefaults {
    let report = super::item_report(dir, name);
    let components = &report["components"];
    let equipment_slot = match components["minecraft:equippable"]["slot"].as_str() {
        None => "None",
        Some("mainhand") => "Some(EquipmentSlot::Mainhand)",
        Some("offhand") => "Some(EquipmentSlot::Offhand)",
        Some("feet") => "Some(EquipmentSlot::Feet)",
        Some("legs") => "Some(EquipmentSlot::Legs)",
        Some("chest") => "Some(EquipmentSlot::Chest)",
        Some("head") => "Some(EquipmentSlot::Head)",
        Some("body") => "Some(EquipmentSlot::Body)",
        Some("saddle") => "Some(EquipmentSlot::Saddle)",
        Some(other) => panic!("{name}: unknown equipment slot {other}"),
    };
    let max_damage = components
        .get("minecraft:max_damage")
        .map(|v| u16::try_from(v.as_u64().unwrap()).unwrap())
        .unwrap_or(0);
    let mut creative_breaking = true;
    let mut tool = u8::MAX;
    if let Some(tool_obj) = components.get("minecraft:tool").and_then(Value::as_object) {
        creative_breaking = tool_obj
            .get("can_destroy_blocks_in_creative")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let default_mining_speed = tool_obj
            .get("default_mining_speed")
            .and_then(Value::as_f64)
            .unwrap_or(1.0) as f32;
        let damage_per_block = tool_obj
            .get("damage_per_block")
            .and_then(Value::as_u64)
            .map(|v| u16::try_from(v).unwrap())
            .unwrap_or(1);
        let mut rules = Vec::new();
        for rule in tool_obj["rules"].as_array().unwrap() {
            let blocks_spec = match &rule["blocks"] {
                Value::String(spec) => {
                    if let Some(tag) = spec.strip_prefix('#') {
                        GeneratedToolBlocks::Tag(super::tag_key("minecraft:block", tag))
                    } else {
                        let id = blocks
                            .get(spec)
                            .unwrap_or_else(|| panic!("{name}: missing block {spec}"))
                            ["protocol_id"]
                            .as_u64()
                            .unwrap();
                        GeneratedToolBlocks::Single(u16::try_from(id).unwrap())
                    }
                }
                Value::Array(list) => {
                    let ids = list
                        .iter()
                        .map(|entry| {
                            let spec = entry.as_str().unwrap();
                            let id = blocks
                                .get(spec)
                                .unwrap_or_else(|| panic!("{name}: missing block {spec}"))
                                ["protocol_id"]
                                .as_u64()
                                .unwrap();
                            u16::try_from(id).unwrap()
                        })
                        .collect();
                    tools.intern_blocks(ids)
                }
                other => panic!("{name}: unexpected tool blocks spec {other}"),
            };
            let speed = rule.get("speed").and_then(Value::as_f64).map(|v| v as f32);
            let correct_for_drops = rule.get("correct_for_drops").and_then(Value::as_bool);
            rules.push(GeneratedToolRule {
                blocks: blocks_spec,
                speed,
                correct_for_drops,
            });
        }
        tool = tools.push_tool(
            rules,
            default_mining_speed,
            damage_per_block,
            name == "minecraft:shears",
        );
    }
    let (mut damage, mut speed) = (1.0, 4.0);
    let (mut points, mut toughness) = (0.0, 0.0);
    for modifier in components["minecraft:attribute_modifiers"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let attribute = modifier["type"].as_str();
        if matches!(
            attribute,
            Some("minecraft:armor" | "minecraft:armor_toughness")
        ) {
            let slot = components["minecraft:equippable"]["slot"].as_str();
            assert_eq!(modifier["slot"].as_str(), slot);
            assert_eq!(modifier["operation"], "add_value");
            let amount = modifier["amount"].as_f64().unwrap() as f32;
            if attribute == Some("minecraft:armor") {
                points += amount;
            } else {
                toughness += amount;
            }
            continue;
        }
        let value = match attribute {
            Some("minecraft:attack_damage") => &mut damage,
            Some("minecraft:attack_speed") => &mut speed,
            _ => continue,
        };
        assert_eq!(modifier["slot"], "mainhand");
        assert_eq!(modifier["operation"], "add_value");
        *value += modifier["amount"].as_f64().unwrap();
    }
    let durability = components.get("minecraft:weapon").map_or(0, |weapon| {
        weapon["item_damage_per_attack"].as_u64().unwrap_or(1) as u8
    });
    let melee = (
        damage,
        speed,
        durability,
        (components["minecraft:weapon"]["disable_blocking_for_seconds"]
            .as_f64()
            .unwrap_or(0.0)
            * 20.0)
            .round() as u16,
    );
    assert_eq!(components["minecraft:item_model"], name);
    ItemDefaults {
        components: components.as_object().unwrap().clone(),
        name_key: components["minecraft:item_name"]["translate"]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: missing item name translation"))
            .to_owned(),
        equipment_slot,
        creative_breaking,
        max_damage,
        tool,
        melee,
        armour: (points, toughness),
        villager_food: components["minecraft:villager_food"]["nutrition"]
            .as_i64()
            .map(|nutrition| i32::try_from(nutrition).expect("villager food nutrition")),
    }
}

fn blocking(block: &Value) -> String {
    let wear = &block["item_damage"];
    let reductions = match block.get("damage_reductions") {
        None => {
            vec!["DamageReduction { angle: 90.0, base: 0.0, factor: 1.0, types: None }".to_owned()]
        }
        Some(rules) => rules
            .as_array()
            .unwrap()
            .iter()
            .map(|rule| {
                let types = rule.get("type").map_or_else(
                    || "None".to_owned(),
                    |value| format!("Some(&{:?})", damage_types(value)),
                );
                format!(
                    "DamageReduction {{ angle: {:?}, base: {:?}, factor: {:?}, types: {types} }}",
                    rule["horizontal_blocking_angle"].as_f64().unwrap_or(90.0),
                    rule["base"].as_f64().unwrap(),
                    rule["factor"].as_f64().unwrap()
                )
            })
            .collect(),
    };
    format!(
        "Blocking {{ delay: {}, disable_scale: {:?}, reductions: &[{}], bypass: &{:?},
        threshold: {:?}, base: {:?}, factor: {:?}, sound: {:?}, disabled_sound: {:?} }}",
        (block["block_delay_seconds"].as_f64().unwrap_or(0.0) * 20.0).round() as u16,
        block["disable_cooldown_scale"].as_f64().unwrap_or(1.0),
        reductions.join(","),
        damage_types(&block["bypassed_by"]),
        wear["threshold"].as_f64().unwrap_or(1.0),
        wear["base"].as_f64().unwrap_or(0.0),
        wear["factor"].as_f64().unwrap_or(1.0),
        block["block_sound"].as_str(),
        block["disabled_sound"].as_str()
    )
}

fn damage_types(value: &Value) -> Vec<&str> {
    match value {
        Value::Null => Vec::new(),
        Value::String(name) => vec![name],
        Value::Array(names) => names.iter().map(|name| name.as_str().unwrap()).collect(),
        _ => panic!("invalid damage types: {value}"),
    }
}

fn optional_sound(id: Option<u16>) -> String {
    match id {
        Some(id) => format!("Some(SoundEventId({id}))"),
        None => "None".into(),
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
