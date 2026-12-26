//! What structure, jigsaw and test blocks keep. None holds a secret, so
//! every client is sent all of it, as in vanilla.
//!
//! The defaults, limits and what bad data comes to are from
//! `tools/admin-probe/structure_blocks.py` and `test_instances.py`.

use glowberry_block_updates::block::vanilla::structure::front;
use glowberry_data::{
    BlockState,
    property::{Axis, Direction, ORIENTATION, STRUCTURE_MODE, TEST_BLOCK_MODE, TestBlockAction},
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    codec::valid_identifier,
    packets::block::{BlockPos, SetJigsawBlock, SetStructureBlock, StructureMode, TestStatus},
};
use glowberry_structures::transform::{Mirror, Rotation};

use super::{BlockEntity, BlockEntityData};
use crate::{
    block::DirectionExt,
    game::normalise_id,
    world::chunk::{Chunk, ChunkPos},
};

pub const INSTANCE: &str = "minecraft:test_instance_block";
pub const TEST: &str = "minecraft:test_block";
pub const STRUCTURE: &str = "minecraft:structure_block";
pub const JIGSAW: &str = "minecraft:jigsaw";

/// The longest side the editor and saved data can ask for.
pub const LONGEST: i32 = 48;

/// The id a name comes to, or nothing if it can't be one.
pub fn id(name: &str) -> Option<Box<str>> {
    (!name.is_empty() && valid_identifier(name)).then(|| normalise_id(name).into())
}

pub fn mode_name(mode: StructureMode) -> &'static str {
    match mode {
        StructureMode::Save => "SAVE",
        StructureMode::Load => "LOAD",
        StructureMode::Corner => "CORNER",
        StructureMode::Data => "DATA",
    }
}

/// What the block's state shows it as.
pub fn mode(state: BlockState) -> StructureMode {
    state
        .get(STRUCTURE_MODE)
        .map_or_else(StructureMode::default, |mode| {
            StructureMode::ALL[usize::from(mode as u8)]
        })
}

pub fn with_mode(state: BlockState, mode: StructureMode) -> BlockState {
    state
        .with_str("mode", &mode_name(mode).to_ascii_lowercase())
        .unwrap_or(state)
}

/// The way a jigsaw block faces.
pub fn facing(state: BlockState) -> Option<Direction> {
    state.get(ORIENTATION).map(front)
}

#[derive(Clone, Debug, PartialEq)]
pub struct StructureBlock {
    /// Empty until it has one.
    pub name: Box<str>,
    pub author: Box<str>,
    pub metadata: Box<str>,
    pub mode: StructureMode,
    /// From this block to the area's lowest corner.
    pub offset: [i32; 3],
    pub size: [i32; 3],
    pub mirror: Mirror,
    pub rotation: Rotation,
    pub integrity: f32,
    pub seed: i64,
    pub ignore_entities: bool,
    pub strict: bool,
    pub powered: bool,
    show_air: bool,
    show_bounds: bool,
    components: Option<Box<Compound>>,
}

impl StructureBlock {
    /// One that was just put down without data.
    pub fn new(mode: StructureMode) -> Self {
        Self {
            mode,
            ..Self::load(&Compound::new())
        }
    }

    pub fn load(nbt: &Compound) -> Self {
        let text = |key| Box::from(nbt.str(key).unwrap_or_default());
        let flag = |key, normally| nbt.bool(key).unwrap_or(normally);
        let axes = |keys: [&str; 3], normally: [i32; 3], least| {
            let mut axes = normally;
            for (axis, key) in axes.iter_mut().zip(keys) {
                *axis = nbt.int(key).unwrap_or(*axis).clamp(least, LONGEST);
            }
            axes
        };
        let mode = nbt.str("mode").unwrap_or_default();
        Self {
            name: id(nbt.str("name").unwrap_or_default()).unwrap_or_default(),
            author: text("author"),
            metadata: text("metadata"),
            mode: StructureMode::ALL
                .into_iter()
                .find(|&known| mode_name(known) == mode)
                .unwrap_or(StructureMode::Data),
            offset: axes(["posX", "posY", "posZ"], [0, 1, 0], -LONGEST),
            size: axes(["sizeX", "sizeY", "sizeZ"], [0; 3], 0),
            mirror: nbt
                .str("mirror")
                .and_then(Mirror::from_name)
                .unwrap_or_default(),
            rotation: nbt
                .str("rotation")
                .and_then(Rotation::from_name)
                .unwrap_or_default(),
            integrity: nbt.float("integrity").unwrap_or(1.0),
            seed: nbt.long("seed").unwrap_or(0),
            ignore_entities: flag("ignoreEntities", true),
            strict: flag("strict", false),
            powered: flag("powered", false),
            show_air: flag("showair", false),
            show_bounds: flag("showboundingbox", true),
            components: components(nbt),
        }
    }

    /// What clients are sent, which is all but its place.
    pub fn write(&self, mut nbt: Compound) -> Compound {
        for (key, text) in [
            ("name", &self.name),
            ("author", &self.author),
            ("metadata", &self.metadata),
        ] {
            nbt.insert(key, &**text);
        }
        let keys = ["posX", "posY", "posZ", "sizeX", "sizeY", "sizeZ"];
        for (key, side) in keys.into_iter().zip(self.offset.iter().chain(&self.size)) {
            nbt.insert(key, *side);
        }
        for (key, flag) in [
            ("ignoreEntities", self.ignore_entities),
            ("strict", self.strict),
            ("powered", self.powered),
            ("showair", self.show_air),
            ("showboundingbox", self.show_bounds),
        ] {
            nbt.insert(key, flag);
        }
        nbt.with("mode", mode_name(self.mode))
            .with("mirror", self.mirror.name())
            .with("rotation", self.rotation.name())
            .with("integrity", self.integrity)
            .with("seed", self.seed)
    }

    pub fn save(&self, base: Compound) -> Compound {
        self.write(base.with("components", kept(&self.components)))
    }

    /// Takes what the editor sent. The author and the power stay.
    pub fn edit(&mut self, edit: &SetStructureBlock) {
        self.name = id(&edit.name).unwrap_or_default();
        self.metadata = edit.metadata.as_str().into();
        self.mode = edit.mode;
        self.offset = edit
            .offset
            .map(|side| i32::from(side).clamp(-LONGEST, LONGEST));
        self.size = edit.size.map(|side| i32::from(side).clamp(0, LONGEST));
        self.mirror = [Mirror::None, Mirror::LeftRight, Mirror::FrontBack]
            .get(usize::from(edit.mirror))
            .copied()
            .unwrap_or_default();
        self.rotation = Rotation::ALL[usize::from(edit.rotation) % 4];
        self.integrity = edit.integrity.clamp(0.0, 1.0);
        self.seed = edit.seed;
        self.ignore_entities = edit.ignore_entities;
        self.strict = edit.strict;
        self.show_air = edit.show_air;
        self.show_bounds = edit.show_bounds;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Jigsaw {
    pub name: Box<str>,
    pub target: Box<str>,
    pub pool: Box<str>,
    /// The block it turns into, as written.
    pub final_state: Box<str>,
    /// Whether a piece joined to it can turn. Unknown until the block it
    /// belongs to is.
    pub rollable: Option<bool>,
    pub selection_priority: i32,
    pub placement_priority: i32,
    components: Option<Box<Compound>>,
}

impl Jigsaw {
    const IDS: [&str; 3] = ["name", "target", "pool"];

    /// One that was just put down without data, whichever way it faces.
    pub fn new() -> Self {
        Self {
            rollable: Some(true),
            ..Self::load(&Compound::new())
        }
    }

    pub fn load(nbt: &Compound) -> Self {
        let [name, target, pool] = Self::IDS.map(|key| {
            nbt.str(key)
                .and_then(id)
                .unwrap_or_else(|| "minecraft:empty".into())
        });
        Self {
            name,
            target,
            pool,
            final_state: nbt.str("final_state").unwrap_or("minecraft:air").into(),
            rollable: nbt.str("joint").and_then(joint),
            selection_priority: nbt.int("selection_priority").unwrap_or(0),
            placement_priority: nbt.int("placement_priority").unwrap_or(0),
            components: components(nbt),
        }
    }

    /// What clients are sent, which is all but its place.
    pub fn write(&self, mut nbt: Compound) -> Compound {
        for (key, id) in Self::IDS
            .into_iter()
            .zip([&self.name, &self.target, &self.pool])
        {
            nbt.insert(key, &**id);
        }
        if let Some(rollable) = self.rollable {
            nbt.insert("joint", if rollable { "rollable" } else { "aligned" });
        }
        nbt.with("final_state", &*self.final_state)
            .with("selection_priority", self.selection_priority)
            .with("placement_priority", self.placement_priority)
    }

    pub fn save(&self, base: Compound) -> Compound {
        self.write(base.with("components", kept(&self.components)))
    }

    /// Fills in a joint the data left out: only one that points up or down
    /// lets its pieces turn.
    pub fn settle(&mut self, state: BlockState) {
        self.rollable
            .get_or_insert_with(|| facing(state).is_some_and(|front| front.axis() == Axis::Y));
    }

    /// Takes what the editor sent.
    pub fn edit(&mut self, edit: SetJigsawBlock) {
        // The packet has checked these, and one can be empty.
        self.name = normalise_id(&edit.name).into();
        self.target = normalise_id(&edit.target).into();
        self.pool = normalise_id(&edit.pool).into();
        self.final_state = edit.final_state.into();
        self.rollable = Some(joint(&edit.joint).unwrap_or(false));
        self.selection_priority = edit.selection_priority;
        self.placement_priority = edit.placement_priority;
    }
}

fn joint(name: &str) -> Option<bool> {
    match name {
        "rollable" => Some(true),
        "aligned" => Some(false),
        _ => None,
    }
}

fn components(nbt: &Compound) -> Option<Box<Compound>> {
    let kept = nbt.compound("components")?;
    (!kept.is_empty()).then(|| Box::new(kept.clone()))
}

fn kept(components: &Option<Box<Compound>>) -> Compound {
    components.as_deref().cloned().unwrap_or_default()
}

impl BlockEntity {
    pub fn as_structure(&self) -> Option<&StructureBlock> {
        match &self.data {
            BlockEntityData::Structure(block) => Some(block),
            _ => None,
        }
    }

    pub fn as_jigsaw(&self) -> Option<&Jigsaw> {
        match &self.data {
            BlockEntityData::Jigsaw(block) => Some(block),
            _ => None,
        }
    }
}

impl crate::world::World {
    pub fn structure_block(&self, pos: BlockPos) -> Option<&StructureBlock> {
        self.block_entity(pos)?.as_structure()
    }

    pub fn structure_block_mut(&mut self, pos: BlockPos) -> Option<&mut StructureBlock> {
        self.structure_block(pos)?;
        match &mut self.block_entity_mut(pos)?.data {
            BlockEntityData::Structure(block) => Some(block),
            _ => None,
        }
    }

    /// The structure blocks in a loaded chunk.
    pub fn structure_blocks(
        &self,
        chunk: ChunkPos,
    ) -> impl Iterator<Item = (BlockPos, &StructureBlock)> {
        let entities = self
            .loaded(chunk)
            .into_iter()
            .flat_map(Chunk::block_entities);
        entities
            .filter_map(move |entity| Some((entity.pos.world_pos(chunk), entity.as_structure()?)))
    }

    pub fn jigsaw(&self, pos: BlockPos) -> Option<&Jigsaw> {
        self.block_entity(pos)?.as_jigsaw()
    }

    pub fn jigsaw_mut(&mut self, pos: BlockPos) -> Option<&mut Jigsaw> {
        self.jigsaw(pos)?;
        match &mut self.block_entity_mut(pos)?.data {
            BlockEntityData::Jigsaw(block) => Some(block),
            _ => None,
        }
    }
}

/// Commands and items can give the block a different face from the mode
/// stored here. Only the editor always changes both.
#[derive(Clone, Debug, PartialEq)]
pub struct TestBlock {
    pub mode: TestBlockAction,
    pub message: Box<str>,
    pub powered: bool,
    components: Option<Box<Compound>>,
}

impl TestBlock {
    pub fn new(state: BlockState) -> Self {
        Self {
            mode: state.get(TEST_BLOCK_MODE).unwrap_or(TestBlockAction::Start),
            message: Box::default(),
            powered: false,
            components: None,
        }
    }

    pub fn load(nbt: &Compound) -> Self {
        use TestBlockAction::*;
        Self {
            mode: match nbt.str("mode") {
                Some("start") => Start,
                Some("accept") => Accept,
                Some("log") => Log,
                _ => Fail,
            },
            message: nbt.str("message").unwrap_or_default().into(),
            powered: nbt.bool("powered").unwrap_or(false),
            components: components(nbt),
        }
    }

    pub fn write(&self, base: Compound) -> Compound {
        use TestBlockAction::*;
        let mode = match self.mode {
            Start => "start",
            Log => "log",
            Fail => "fail",
            Accept => "accept",
        };
        base.with("mode", mode)
            .with("message", self.message.as_ref())
            .with("powered", self.powered)
    }

    pub fn save(&self, base: Compound) -> Compound {
        self.write(base.with("components", kept(&self.components)))
    }
}

/// The editor's box starts one block up and one south of this block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Instance {
    pub test: Option<Box<str>>,
    pub size: [i32; 3],
    pub rotation: Rotation,
    pub ignore_entities: bool,
    pub status: TestStatus,
    pub error: Option<Tag>,
    extra: Option<Box<Compound>>,
}

// Instance blocks use different names from structure blocks.
fn instance_rotation(rotation: Rotation) -> &'static str {
    match rotation {
        Rotation::None => "none",
        Rotation::Quarter => "clockwise_90",
        Rotation::Half => "180",
        Rotation::ThreeQuarters => "counterclockwise_90",
    }
}

impl Instance {
    pub fn load(mut nbt: Compound) -> Self {
        let mut data = nbt
            .remove("data")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        let read = || {
            let size = data.int_array("size")?.try_into().ok()?;
            let name = data.str("rotation")?;
            let rotation = Rotation::ALL
                .into_iter()
                .find(|&r| instance_rotation(r) == name)?;
            let status = match data.str("status")? {
                "running" => TestStatus::Running,
                "finished" => TestStatus::Finished,
                "cleared" => TestStatus::Cleared,
                _ => return None,
            };
            Some(Self {
                test: data.str("test").and_then(id),
                size,
                rotation,
                ignore_entities: data.bool("ignore_entities")?,
                status,
                error: data.get("error_message").cloned(),
                extra: None,
            })
        };
        // Vanilla falls back to a blank editor if a required field is invalid.
        let mut block = read().unwrap_or_default();
        for key in ["id", "x", "y", "z", "keepPacked"] {
            nbt.remove(key);
        }
        if nbt.compound("components").is_some_and(Compound::is_empty) {
            nbt.remove("components");
        }
        for key in [
            "test",
            "size",
            "rotation",
            "ignore_entities",
            "status",
            "error_message",
        ] {
            data.remove(key);
        }
        if !data.is_empty() {
            nbt.insert("data", data);
        }
        block.extra = (!nbt.is_empty()).then(|| Box::new(nbt));
        block
    }

    /// Vanilla failure messages nest translations and numeric arguments.
    /// Never forward interactive text, item data or commands to bystanders.
    pub fn safe_message(tag: &Tag) -> bool {
        fn fits(tag: &Tag, depth: u8, left: &mut usize) -> bool {
            if depth > 16 || *left < 16 {
                return false;
            }
            *left -= 16;
            match tag {
                Tag::Int(_) => true,
                Tag::String(s) if s.len() <= *left => {
                    *left -= s.len();
                    true
                }
                Tag::List(parts) => parts.iter().all(|part| fits(part, depth + 1, left)),
                Tag::Compound(fields) => fields.iter().all(|(key, value)| {
                    matches!(key, "" | "translate" | "text" | "with" | "extra")
                        && fits(value, depth + 1, left)
                }),
                _ => false,
            }
        }
        matches!(tag, Tag::String(_) | Tag::Compound(_)) && fits(tag, 0, &mut 4096)
    }

    pub fn write(&self, base: Compound) -> Compound {
        self.fields(base, false)
    }

    fn fields(&self, mut base: Compound, saving: bool) -> Compound {
        let status = match self.status {
            TestStatus::Cleared => "cleared",
            TestStatus::Running => "running",
            TestStatus::Finished => "finished",
        };
        let mut data = base
            .remove("data")
            .and_then(Tag::into_compound)
            .unwrap_or_default()
            .with("size", Tag::int_array(self.size))
            .with("rotation", instance_rotation(self.rotation))
            .with("ignore_entities", self.ignore_entities)
            .with("status", status);
        if let Some(test) = &self.test {
            data.insert("test", test.as_ref());
        }
        if let Some(error) = &self.error
            && (saving || Self::safe_message(error))
        {
            data.insert("error_message", error.clone());
        }
        base.with("data", data)
    }

    pub fn save(&self, mut base: Compound) -> Compound {
        base.insert("components", Compound::new());
        for (key, value) in self.extra.iter().flat_map(|extra| extra.iter()) {
            base.insert(key, value.clone());
        }
        self.fields(base, true)
    }
}

impl crate::world::World {
    pub fn instance(&self, pos: BlockPos) -> Option<&Instance> {
        match &self.block_entity(pos)?.data {
            BlockEntityData::Instance(block) => Some(block),
            _ => None,
        }
    }
}
