//! Lets operators place, edit and copy structure blocks and jigsaw blocks.
//! What the blocks then do is in `commands::structures`. Built to
//! `tools/admin-probe/structure_blocks.py`.

use glowberry_data::{BlockId, StaticRegistry};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    item::{Component, ComponentType, CompoundData, EntityData as ItemData},
    packets::block::{JigsawGenerate, SetJigsawBlock, SetStructureBlock, StructureAction},
};

use super::{
    commands::{
        place,
        structures::{self, Task},
    },
    *,
};
use crate::{
    block::relative,
    block_entity::{
        BlockEntityData,
        structure::{Jigsaw, StructureBlock, facing},
    },
};

const DATA: &str = "minecraft:block_entity_data";

fn kind(block: BlockId) -> Option<i32> {
    let name = block.data().block_entity_type()?.name();
    let types = StaticRegistry::get("minecraft:block_entity_type")?;
    types.id_of(name).map(|id| id as i32)
}

impl Game {
    /// Takes an edit from the editor and does what it asks. As in vanilla,
    /// the block can be any distance away, and nobody is told of a refusal.
    pub(super) fn edit_structure_block(&mut self, index: usize, edit: &SetStructureBlock) {
        let pos = edit.pos;
        if !self.is_builder(index) {
            return;
        }
        let Some(block) = self.world.structure_block_mut(pos) else {
            return;
        };
        block.edit(edit);
        let unnamed = block.name.is_empty();
        structures::follow_mode(self, pos);
        if unnamed {
            structures::refuse_name(self, index, pos, &edit.name);
            return;
        }
        match edit.action {
            StructureAction::Update => structures::show(self, pos),
            StructureAction::Save => structures::act(self, index, pos, Task::Save),
            StructureAction::Load => structures::act(self, index, pos, Task::Load),
            StructureAction::Detect => structures::measure(self, index, pos),
        }
    }

    pub(super) fn edit_jigsaw_block(&mut self, index: usize, edit: SetJigsawBlock) {
        let pos = edit.pos;
        if !self.is_builder(index) {
            return;
        }
        if let Some(block) = self.world.jigsaw_mut(pos) {
            block.edit(edit);
            self.edit_blocks(|level| level.sync_block_entity(pos));
        }
    }

    /// Builds what a jigsaw block would grow into, in front of it.
    pub(super) fn generate_jigsaw(&mut self, index: usize, ask: JigsawGenerate) {
        if !self.is_builder(index) {
            return;
        }
        let (Some(jigsaw), Some(front)) = (
            self.world.jigsaw(ask.pos),
            facing(self.world.block(ask.pos)),
        ) else {
            return;
        };
        let (pool, target) = (jigsaw.pool.clone(), jigsaw.target.clone().into());
        let depth = ask.levels.clamp(0, u8::MAX.into()) as u8;
        let pos = relative(ask.pos, front);
        if depth > 0 {
            place::generate(self, index, &pool, target, depth, pos, ask.keep_jigsaws);
        }
    }

    /// Gives a structure or jigsaw block that was just placed what its item
    /// holds. A jigsaw block without any stays as every new one is. Only
    /// operators get as far as placing one.
    pub(super) fn furnish_structure_block(
        &mut self,
        index: usize,
        pos: BlockPos,
        stack: Option<&ItemStack>,
    ) {
        let component = stack.and_then(|stack| crate::enchantments::component(stack, DATA));
        let held = match &component {
            Some(Some(Component::EntityData(held)))
                if Some(held.kind) == kind(self.world.block(pos).block()) =>
            {
                Some(held.data.as_compound())
            }
            _ => None,
        };
        // What the item leaves out is as on any new block.
        let over = |mut nbt: Compound| {
            for (key, value) in held.into_iter().flat_map(Compound::iter) {
                nbt.insert(key, value.clone());
            }
            nbt
        };
        let data = if self.world.structure_block(pos).is_some() {
            let new = StructureBlock::new(Default::default());
            let mut block = StructureBlock::load(&over(new.save(Compound::new())));
            block.author = self.players[index].name.as_str().into();
            BlockEntityData::Structure(Box::new(block))
        } else if self.world.jigsaw(pos).is_some() && held.is_some() {
            let new = Jigsaw::new().save(Compound::new());
            BlockEntityData::Jigsaw(Box::new(Jigsaw::load(&over(new))))
        } else {
            return;
        };
        self.world.set_block_entity(pos, data);
        structures::show(self, pos);
    }

    /// A structure or jigsaw block's item with the block's data on it.
    pub(super) fn copy_structure_block(&self, pos: BlockPos, stack: ItemStack) -> ItemStack {
        let nbt = if let Some(block) = self.world.structure_block(pos) {
            block.write(Compound::new())
        } else if let Some(block) = self.world.jigsaw(pos) {
            block.write(Compound::new())
        } else {
            return stack;
        };
        let Some(kind) = kind(self.world.block(pos).block()) else {
            return stack;
        };
        let data = ItemData {
            kind,
            data: CompoundData::new(nbt),
        };
        stack.with_component(
            ComponentType::from_name(DATA).expect("a known component"),
            Some(Component::EntityData(data)),
        )
    }
}
