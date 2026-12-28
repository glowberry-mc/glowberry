//! Structure templates: fixed arrangements of blocks, and the processors
//! that decide which of them a placement keeps.
//!
//! The features image holds the blocks in each template. How vanilla
//! places one was read off `tools/feature-probe place`
//! traces: every block is processed in the file's order, then the survivors
//! are set, then the fluid beside them is woken.

use glowberry_data::{BlockId, BlockState, block::SULFUR_SPIKE};
use serde_json::Value;

use crate::{
    bake::{self, TemplateBlock},
    block::{self, Blocks, Direction},
    decoration::FeatureWorld,
    random::FeatureRandom,
};

/// An entry in the features image, with blocks in their original file order.
#[derive(Clone, Copy, Debug)]
pub struct Template(usize);

impl Template {
    pub fn size(self) -> [u8; 3] {
        bake::template_size(self.0)
    }

    fn blocks(self) -> &'static [TemplateBlock] {
        bake::template_blocks(self.0)
    }
}

/// A weighted choice of prebuilt shapes, as used by sulphur springs.
#[derive(Debug)]
pub struct TemplateFeature {
    choices: Box<[(Template, i32)]>,
    weight: i32,
    loot: Option<Box<str>>,
}

impl TemplateFeature {
    pub fn parse(json: &Value) -> Option<Self> {
        let loot = match json.get("processors") {
            None => None,
            Some(list) => {
                let [processor] = list["processors"].as_array()?.as_slice() else {
                    return None;
                };
                let [rule] = processor["rules"].as_array()?.as_slice() else {
                    return None;
                };
                let input = &rule["input_predicate"];
                let modifier = &rule["block_entity_modifier"];
                if processor["processor_type"] != "minecraft:rule"
                    || input["predicate_type"] != "minecraft:block_match"
                    || input["block"] != "minecraft:suspicious_sand"
                    || rule["output_state"] != input["block"]
                    || rule["location_predicate"]["predicate_type"] != "minecraft:always_true"
                    || rule.get("position_predicate").is_some()
                    || modifier["type"] != "minecraft:append_loot"
                {
                    return None;
                }
                Some(modifier["loot_table"].as_str()?.into())
            }
        };
        let mut weight = 0;
        let choices = json["templates"]
            .as_array()
            .expect("a list of templates")
            .iter()
            .map(|entry| {
                weight += entry["weight"].as_i64().expect("a template weight") as i32;
                let id = entry["data"]["id"].as_str().expect("a template id");
                Some((Template::find(id)?, weight))
            })
            .collect::<Option<_>>()?;
        Some(Self {
            choices,
            weight,
            loot,
        })
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        let pick = random.below(self.weight);
        let template = self.choices[self.choices.partition_point(|&(_, end)| end <= pick)].0;
        let rotation = Rotation::ALL[random.below(4) as usize];
        // Rotate about the middle of the footprint, keeping its bottom at y.
        let size = template.size();
        let [width, _, depth] = size.map(i32::from);
        let [cx, cz] = rotation.turn(size, [width / 2, depth / 2]);
        let position = |[dx, dy, dz]: [u8; 3]| {
            let [rx, rz] = rotation.turn(size, [i32::from(dx), i32::from(dz)]);
            [x + rx - cx, y + i32::from(dy), z + rz - cz]
        };
        random.below(1);
        let blocks = template.blocks();
        for &TemplateBlock {
            position: local,
            state,
            ..
        } in blocks
        {
            let [x, y, z] = position(local);
            if level.bounds().contains(y) {
                let mut state = rotation.state(state);
                if state.get_str("waterlogged") == Some("false") {
                    let old = level.block(x, y, z);
                    if block::is_water(old) && old.data().fluid.is_source() {
                        state = state.with_str("waterlogged", "true").unwrap();
                    }
                }
                level.set_block(x, y, z, state);
                if let Some(loot) = &self.loot
                    && state.block() == glowberry_data::block::SUSPICIOUS_SAND.block()
                {
                    use glowberry_terrain::random::{Legacy, Rng, hash};
                    let seed = Legacy::new(hash::block_seed(x, y, z)).next_long();
                    let data = glowberry_nbt::Compound::new()
                        .with("LootTable", loot.as_ref())
                        .with("LootTableSeed", seed);
                    level.set_block_entity([x, y, z], "minecraft:brushable_block", data);
                }
            }
        }
        for &TemplateBlock {
            position: local,
            state: placed,
            ..
        } in blocks
        {
            let [x, y, z] = position(local);
            let state = level.block(x, y, z);
            if placed.block() == SULFUR_SPIKE.block() && state.block() == placed.block() {
                // The templates use tips for every segment. Resolve the
                // thickness where two of those tips meet in a column.
                update_spike(level, [x, y, z], state);
            }
            let fluid = level.block(x, y, z).data().fluid;
            if !fluid.is_empty() {
                level.schedule_fluid_tick(x, y, z, fluid.kind());
            }
        }
        true
    }
}

fn update_spike(level: &mut impl FeatureWorld, [x, y, z]: [i32; 3], state: BlockState) {
    let facing = state.get_str("vertical_direction").unwrap();
    let dy = if facing == "up" { 1 } else { -1 };
    let ahead = level.block(x, y + dy, z);
    if ahead.block() != state.block() || ahead.get_str("vertical_direction") != Some(facing) {
        return;
    }
    let ahead = level.block(x, y + 2 * dy, z);
    let thickness =
        if ahead.block() == state.block() && ahead.get_str("vertical_direction") == Some(facing) {
            let base = level.block(x, y - dy, z);
            if base.block() == state.block() {
                "middle"
            } else {
                "base"
            }
        } else {
            "frustum"
        };
    level.set_block(x, y, z, state.with_str("thickness", thickness).unwrap());
}

/// Turns about the vertical axis, in the order vanilla picks among them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Rotation {
    pub const ALL: [Self; 4] = [Self::None, Self::Quarter, Self::Half, Self::ThreeQuarters];

    fn swaps_axes(self) -> bool {
        matches!(self, Self::Quarter | Self::ThreeQuarters)
    }

    /// How far a template of `size` reaches along x and z once turned.
    pub fn footprint(self, [x, _, z]: [u8; 3]) -> [i32; 2] {
        let (x, z) = (i32::from(x), i32::from(z));
        if self.swaps_axes() { [z, x] } else { [x, z] }
    }

    /// Where the block at `x`, `z` of a template lands within its footprint.
    fn turn(self, size: [u8; 3], [x, z]: [i32; 2]) -> [i32; 2] {
        let (far_x, far_z) = (i32::from(size[0]) - 1 - x, i32::from(size[2]) - 1 - z);
        match self {
            Self::None => [x, z],
            Self::Quarter => [far_z, x],
            Self::Half => [far_x, far_z],
            Self::ThreeQuarters => [z, far_x],
        }
    }

    /// A state turned with its template. Only an axis turns: the templates
    /// features place hold pillars and plain blocks.
    fn state(self, state: BlockState) -> BlockState {
        let turned = match state.get_str("axis") {
            Some("x") if self.swaps_axes() => "z",
            Some("z") if self.swaps_axes() => "x",
            _ => return state,
        };
        state
            .with_str("axis", turned)
            .expect("a pillar has every axis")
    }
}

/// One step of a processor list. Each block goes through the list in order.
#[derive(Debug)]
pub enum Processor {
    /// Keeps a block with this chance, drawing once for each.
    Rot(f32),
    /// Leaves the world's block alone where it is one of these.
    Protected(Blocks),
    /// Swaps a block for a state, by the first pair that names it.
    Swap(Box<[(BlockId, BlockState)]>),
    /// Kinds the overworld's features don't use. They change nothing.
    Unsupported,
}

impl Processor {
    /// A processor list, as the registry's entry or written inline.
    pub fn parse_list(json: &Value, registry: &Value) -> Box<[Self]> {
        let list = match json {
            Value::String(id) => registry
                .get(id)
                .unwrap_or_else(|| panic!("no processor list {id}")),
            inline => inline,
        };
        list.get("processors")
            .unwrap_or(list)
            .as_array()
            .expect("a list of processors")
            .iter()
            .map(Self::parse)
            .collect()
    }

    fn parse(json: &Value) -> Self {
        match json["processor_type"].as_str().expect("a processor type") {
            "minecraft:block_rot" => {
                Self::Rot(json["integrity"].as_f64().expect("an integrity") as f32)
            }
            "minecraft:protected_blocks" => Self::Protected(Blocks::parse(&json["value"])),
            "minecraft:rule" => json["rules"]
                .as_array()
                .expect("a list of rules")
                .iter()
                .map(|rule| {
                    let input = &rule["input_predicate"];
                    let plain = input["predicate_type"] == "minecraft:block_match"
                        && rule["location_predicate"]["predicate_type"] == "minecraft:always_true"
                        && rule.get("position_predicate").is_none()
                        && rule.get("block_entity_modifier").is_none();
                    plain.then(|| {
                        let from = block::block(input["block"].as_str().expect("a block"));
                        (from, block::state(&rule["output_state"]))
                    })
                })
                .collect::<Option<_>>()
                .map_or(Self::Unsupported, Self::Swap),
            _ => Self::Unsupported,
        }
    }

    /// What becomes of `state`, bound for `pos`: `None` drops the block.
    fn apply(
        &self,
        state: BlockState,
        level: &impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> Option<BlockState> {
        match self {
            Self::Rot(integrity) => (random.next_f32() <= *integrity).then_some(state),
            Self::Protected(blocks) => (!blocks.contains(level.block(x, y, z))).then_some(state),
            Self::Swap(pairs) => Some(
                pairs
                    .iter()
                    .find(|(from, _)| *from == state.block())
                    .map_or(state, |&(_, to)| to),
            ),
            Self::Unsupported => Some(state),
        }
    }
}

impl Template {
    fn find(id: &str) -> Option<Self> {
        bake::template(id).map(Self)
    }

    pub fn get(id: &str) -> Self {
        Self::find(id).unwrap_or_else(|| panic!("no feature template {id}"))
    }

    /// Places the template turned by `rotation`, its lowest corner at
    /// `corner`, keeping the blocks `processors` let through.
    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        rotation: Rotation,
        corner: [i32; 3],
        processors: &[Processor],
    ) {
        // A template can hold several palettes to pick from. These hold
        // one each, and picking it still draws.
        random.below(1);
        let size = self.size();
        let blocks = self.blocks();
        let mut kept = Vec::with_capacity(blocks.len());
        for &TemplateBlock {
            position: at,
            state,
            ..
        } in blocks
        {
            let [x, y, z] = at.map(i32::from);
            let [x, z] = rotation.turn(size, [x, z]);
            let pos = [corner[0] + x, corner[1] + y, corner[2] + z];
            let state = processors.iter().try_fold(state, |state, processor| {
                processor.apply(state, level, random, pos)
            });
            if let Some(state) = state {
                kept.push((pos, rotation.state(state)));
            }
        }
        for &([x, y, z], state) in &kept {
            level.set_block(x, y, z, state);
        }
        // Vanilla then lets every block beside the new ones react to them.
        // Next to pillars and ores only fluid does: a source, or a block
        // holding one, is ticked.
        for &(pos, _) in &kept {
            for direction in Direction::ALL {
                let offset = direction.offset();
                let beside: [i32; 3] = std::array::from_fn(|i| pos[i] + offset[i]);
                if kept.iter().any(|&(other, _)| other == beside) {
                    continue;
                }
                let [x, y, z] = beside;
                let fluid = level.block(x, y, z).data().fluid;
                if fluid.is_source() {
                    level.schedule_fluid_tick(x, y, z, fluid.kind());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Template;

    #[test]
    fn reads_fossil_and_spring_blocks_from_the_features_image() {
        let fossil = Template::get("minecraft:fossil/skull_1");
        assert_eq!(fossil.size(), [6, 5, 7]);
        assert_eq!(fossil.blocks().len(), 86);

        let spring = Template::get("minecraft:spring/sulfur_spring_small_1");
        assert_eq!(spring.size(), [8, 11, 9]);
        assert_eq!(spring.blocks().len(), 583);
    }
}
