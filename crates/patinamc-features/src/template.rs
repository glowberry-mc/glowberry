//! Structure templates: fixed arrangements of blocks, and the processors
//! that decide which of them a placement keeps.
//!
//! `cargo xtask datagen` copies the templates out of the server jar and the
//! build script turns them into static tables, so none of them is on the
//! heap. How vanilla places one was read off `tools/feature-probe place`
//! traces: every block is processed in the file's order, then the survivors
//! are set, then the fluid beside them is woken.

use patinamc_data::{BlockId, BlockState};
use serde_json::Value;

use crate::{
    block::{self, Blocks, Direction},
    random::FeatureRandom,
};

/// A template's blocks in the order its file lists them. Space the file
/// leaves out is left as the world has it.
#[derive(Debug)]
pub struct Template {
    pub size: [u8; 3],
    pub blocks: &'static [([u8; 3], BlockState)],
}

include!(concat!(env!("OUT_DIR"), "/templates.rs"));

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
    pub fn get(id: &str) -> &'static Self {
        TEMPLATES
            .iter()
            .find(|(name, _)| *name == id)
            .map(|(_, template)| template)
            .unwrap_or_else(|| panic!("no structure template {id}. Rerun `cargo xtask datagen`."))
    }

    /// Places the template turned by `rotation`, its lowest corner at
    /// `corner`, keeping the blocks `processors` let through.
    pub fn place(
        &self,
        random: &mut FeatureRandom,
        rotation: Rotation,
        corner: [i32; 3],
        processors: &[Processor],
    ) {
        // A template can hold several palettes to pick from. These hold
        // one each, and picking it still draws.
        random.below(1);
        let mut kept = Vec::with_capacity(self.blocks.len());
        for &(at, state) in self.blocks {
            let [x, y, z] = at.map(i32::from);
            let [x, z] = rotation.turn(self.size, [x, z]);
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
