use crate::{BLOCKS, BlockInfo, BlockState, StaticRegistry};

include!(concat!(env!("OUT_DIR"), "/block_data.rs"));

macro_rules! registry_id {
    ($ty:ident, $registry:literal) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(transparent)]
        pub struct $ty(pub u16);

        impl $ty {
            pub fn from_name(name: &str) -> Option<Self> {
                let registry = StaticRegistry::get($registry).unwrap();
                let id = if name.contains(':') {
                    registry.id_of(name)?
                } else {
                    // The vanilla namespace is implicit in commands and state strings.
                    registry
                        .by_name
                        .binary_search_by(|(entry, _)| {
                            entry
                                .bytes()
                                .cmp(b"minecraft:".iter().copied().chain(name.bytes()))
                        })
                        .ok()
                        .map(|index| registry.by_name[index].1)?
                };
                Some(Self(u16::try_from(id).ok()?))
            }

            pub fn name(self) -> &'static str {
                StaticRegistry::get($registry).unwrap().entries[usize::from(self.0)]
            }
        }
    };
}

registry_id!(BlockId, "minecraft:block");
registry_id!(ItemId, "minecraft:item");
registry_id!(FluidId, "minecraft:fluid");
registry_id!(BlockEntityTypeId, "minecraft:block_entity_type");

impl BlockState {
    pub fn data(self) -> &'static BlockStateData {
        &STATES[usize::from(self.0)]
    }

    pub fn block(self) -> BlockId {
        self.data().block
    }
}

impl BlockId {
    pub fn info(self) -> &'static BlockInfo {
        &BLOCKS[usize::from(self.0)]
    }

    pub fn default_state(self) -> BlockState {
        BlockState(self.info().default_state)
    }

    pub fn data(self) -> &'static BlockData {
        &BLOCK_DATA[usize::from(self.0)]
    }

    /// Vanilla's reverse block-to-item mapping, with the air item for unmapped blocks.
    pub fn as_item(self) -> ItemId {
        self.data().item
    }
}

impl ItemId {
    pub fn data(self) -> &'static ItemData {
        &ITEM_DATA[usize::from(self.0)]
    }

    /// The stack limit with the item's default components.
    pub fn max_stack_size(self) -> u8 {
        self.data().max_stack_size
    }

    pub fn placed_block(self) -> Option<BlockId> {
        let block = self.data().block;
        (block != u16::MAX).then_some(BlockId(block))
    }
}

/// The context-free data for one global block state.
#[derive(Debug)]
#[repr(C)]
pub struct BlockStateData {
    pub block: BlockId,
    flags: u16,
    pub light_emission: u8,
    pub light_block: u8,
    pub fluid: FluidState,
    pub collision: ShapeId,
    pub occlusion: ShapeId,
}

macro_rules! state_flags {
    ($($constant:ident = $bit:literal => $accessor:ident;)*) => {
        $(const $constant: u16 = 1 << $bit;)*

        impl BlockStateData {
            $(pub fn $accessor(&self) -> bool {
                self.flags & $constant != 0
            })*
        }
    };
}

state_flags! {
    AIR = 0 => is_air;
    LEAVES = 3 => is_leaves;
    REPLACEABLE = 4 => is_replaceable;
    OCEAN_FLOOR = 10 => is_ocean_floor;
    MOTION_BLOCKING = 11 => is_motion_blocking;
    MOTION_BLOCKING_NO_LEAVES = 12 => is_motion_blocking_no_leaves;
}

impl BlockStateData {
    pub fn is_world_surface(&self) -> bool {
        !self.is_air()
    }
}

#[derive(Debug)]
#[repr(C)]
pub struct BlockData {
    pub destroy_speed: f32,
    pub explosion_resistance: f32,
    pub friction: f32,
    pub speed_factor: f32,
    pub jump_factor: f32,
    block_entity: u16,
    item: ItemId,
}

impl BlockData {
    pub fn block_entity_type(&self) -> Option<BlockEntityTypeId> {
        (self.block_entity != u16::MAX).then_some(BlockEntityTypeId(self.block_entity))
    }
}

#[derive(Debug)]
#[repr(C)]
pub struct ItemData {
    block: u16,
    pub max_stack_size: u8,
    /// Where the default `equippable` component puts the item, if anywhere.
    pub equipment_slot: Option<EquipmentSlot>,
    /// False for weapons whose default `tool` component stops creative players breaking blocks.
    pub creative_breaking: bool,
}

/// Vanilla's equipment slots other than the main hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EquipmentSlot {
    Offhand,
    Feet,
    Legs,
    Chest,
    Head,
    Body,
    Saddle,
}

/// The fluid registry id, amount, falling flag and source flag in 16 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct FluidState(u16);

impl FluidState {
    const fn new(kind: u16, amount: u16, falling: bool, source: bool) -> Self {
        assert!(kind < 1024 && amount < 16);
        Self(kind | (amount << 10) | ((falling as u16) << 14) | ((source as u16) << 15))
    }

    /// The exact fluid type, including the distinction between still and flowing.
    pub fn kind(self) -> FluidId {
        FluidId(self.0 & 1023)
    }

    pub fn is_empty(self) -> bool {
        self.kind() == FluidId(0)
    }

    pub fn amount(self) -> u8 {
        ((self.0 >> 10) & 15) as u8
    }

    pub fn is_falling(self) -> bool {
        self.0 & (1 << 14) != 0
    }

    pub fn is_source(self) -> bool {
        self.0 & (1 << 15) != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ShapeId(pub u16);

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Aabb {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl ShapeId {
    /// Block-local boxes in vanilla's empty collision context at the origin.
    ///
    pub fn boxes(self) -> &'static [Aabb] {
        let index = usize::from(self.0);
        &SHAPE_BOXES[SHAPE_OFFSETS[index] as usize..SHAPE_OFFSETS[index + 1] as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_state_table_stays_compact() {
        assert_eq!(STATES.len(), crate::BLOCK_STATE_COUNT as usize);
        assert_eq!(size_of_val(STATES), 12 * STATES.len());
    }
}
