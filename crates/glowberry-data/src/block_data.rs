use crate::{BLOCKS, BlockInfo, BlockState, StaticRegistry};

include!(concat!(env!("OUT_DIR"), "/block_data.rs"));

impl BlockState {
    /// Index within a copper family. The four bare stages come first,
    /// followed by the four waxed ones in the same order.
    pub fn copper_finish(self) -> Option<u8> {
        let id = crate::COPPER_FINISH[self.block().0 as usize];
        (id != u8::MAX).then_some(id % 8)
    }

    pub fn with_copper_finish(self, finish: u8) -> Option<Self> {
        let id = crate::COPPER_FINISH[self.block().0 as usize];
        if id == u8::MAX {
            return None;
        }
        let family = crate::COPPER_BLOCKS.get(usize::from(id / 8))?;
        let block = BlockId(*family.get(usize::from(finish))?);
        let offset = self.0 - self.block().info().first_state;
        Some(Self(block.info().first_state + offset))
    }

    pub fn from_id(id: u16) -> Option<Self> {
        (usize::from(id) < STATES.len()).then_some(Self(id))
    }
}

// Resolve typed IDs against the generated table at compile time. String
// equality isn't const, so compare the full registry names byte by byte.
const fn fixed_registry(name: &str) -> &'static StaticRegistry {
    let mut registries = crate::STATIC_REGISTRIES;
    while let [registry, rest @ ..] = registries {
        registries = rest;
        let candidate = registry.name.as_bytes();
        if candidate.len() != name.len() {
            continue;
        }
        let mut i = 0;
        while i < candidate.len() && candidate[i] == name.as_bytes()[i] {
            i += 1;
        }
        if i == candidate.len() {
            return registry;
        }
    }
    panic!("missing built-in registry")
}

macro_rules! registry_id {
    ($ty:ident, $registry:literal) => {
        #[derive(
            Clone,
            Copy,
            Debug,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            bytemuck::Pod,
            bytemuck::Zeroable,
        )]
        #[repr(transparent)]
        pub struct $ty(pub u16);

        impl $ty {
            const REGISTRY: &'static StaticRegistry = fixed_registry($registry);

            pub fn from_name(name: &str) -> Option<Self> {
                let registry = Self::REGISTRY;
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
                Self::REGISTRY.entries[usize::from(self.0)]
            }
        }
    };
}

registry_id!(BlockId, "minecraft:block");
registry_id!(ItemId, "minecraft:item");
registry_id!(EntityTypeId, "minecraft:entity_type");
registry_id!(FluidId, "minecraft:fluid");
registry_id!(BlockEntityTypeId, "minecraft:block_entity_type");
registry_id!(SoundEventId, "minecraft:sound_event");

impl BlockState {
    /// The usual ground-spawn rule for the feet and head blocks. Types can allow extra states.
    pub fn allows_spawn_inside(self) -> bool {
        let id = usize::from(self.0);
        let baked = SPAWN_SPACE[id / 64] & (1 << (id % 64)) != 0;
        if std::ptr::eq(crate::generation::current(), &crate::generation::BAKED) {
            return baked;
        }
        // The stock exclusion masks the dry, non-signalling rail states.
        // Waterlogged rails and signal sources still fail the other checks.
        let block = self.block();
        let tag = crate::tags::block::PREVENT_MOB_SPAWNING_INSIDE;
        !tag.contains(block.0)
            && (baked
                || crate::generation::BAKED.ids(tag).contains(&block.0)
                    && self.data().fluid.is_empty()
                    && !block.data().emits_redstone())
    }

    /// Whether a mob may stand on this block when it spawns. A bitset rather
    /// than a state flag, since the flag word is full.
    pub fn is_spawn_ground(self) -> bool {
        let id = usize::from(self.0);
        SPAWN_GROUND[id / 64] & (1 << (id % 64)) != 0
    }

    pub fn blocks_spawn_column(self) -> bool {
        let id = usize::from(self.0);
        SPAWN_COLUMN_BLOCKED[id / 64] & (1 << (id % 64)) != 0
    }

    /// Whether this state can suffocate an entity inside its collision shape.
    pub fn can_suffocate(self) -> bool {
        let id = usize::from(self.0);
        SUFFOCATING[id / 64] & (1 << (id % 64)) != 0
    }

    /// What a player points at, which isn't always what stops them. It has a
    /// table of its own because little needs it.
    pub fn outline(self) -> ShapeId {
        ShapeId(OUTLINES[usize::from(self.0)])
    }

    /// The top face hides fluid in the same cell when it supports a full block.
    pub fn map_colour(self) -> u8 {
        let entry = MAP_COLOURS[usize::from(self.0)];
        if entry & 64 == 0 && !self.data().fluid.is_empty() {
            if self.data().fluid.is_water() { 12 } else { 4 }
        } else {
            entry & 63
        }
    }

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

    /// True if breaking this block without an appropriate tool yields no drops
    /// and mines at the slower penalty rate.
    pub fn needs_harvest_tool(self) -> bool {
        self.default_state().data().needs_harvest_tool()
    }
}

impl ItemId {
    pub const COUNT: usize = ITEM_DATA.len();

    /// The default `item_name` component. Some placeable items have their own name.
    pub fn translation_key(self) -> &'static str {
        let index = usize::from(self.0);
        &ITEM_NAME_KEYS[ITEM_NAME_OFFSETS[index] as usize..ITEM_NAME_OFFSETS[index + 1] as usize]
    }

    pub fn data(self) -> &'static ItemData {
        &ITEM_DATA[usize::from(self.0)]
    }

    /// Decodes just the requested default for an item predicate. The two
    /// item-specific names already have their own tables.
    pub fn default_component(self, key: &str) -> Option<serde_json::Value> {
        match key {
            "minecraft:item_model" => Some(self.name().into()),
            "minecraft:item_name" => Some(serde_json::json!({"translate": self.translation_key()})),
            _ => {
                let id = StaticRegistry::get("minecraft:data_component_type")?.id_of(key)?;
                let row = usize::from(ITEM_COMPONENT_SETS[usize::from(self.0)]);
                let start = COMPONENT_SET_OFFSETS[row] as usize;
                let end = COMPONENT_SET_OFFSETS[row + 1] as usize;
                COMPONENT_SETS[start..end].iter().find_map(|&index| {
                    let (component, start, end) = COMPONENT_VALUES[usize::from(index)];
                    (id == component).then(|| {
                        let value = &COMPONENT_JSON[start as usize..end as usize];
                        serde_json::from_str(value).expect("generated item component")
                    })
                })
            }
        }
    }

    /// The stack limit with the item's default components.
    pub fn max_stack_size(self) -> u8 {
        self.data().max_stack_size
    }

    /// Nutrition from the default `villager_food` component, if present.
    pub fn villager_food(self) -> Option<i32> {
        let index = ITEM_VILLAGER_FOOD
            .binary_search_by_key(&self.0, |&(id, _)| id)
            .ok()?;
        Some(ITEM_VILLAGER_FOOD[index].1)
    }

    pub fn knockback_resistance(self) -> f32 {
        ITEM_KNOCKBACK_RESISTANCE
            .iter()
            .find(|(id, _)| *id == self.0)
            .map_or(0., |(_, amount)| *amount)
    }

    pub fn blocking(self) -> Option<&'static Blocking> {
        BLOCKING
            .iter()
            .find(|(id, _)| *id == self.0)
            .map(|(_, data)| data)
    }

    pub fn spear(self) -> Option<&'static Spear> {
        let index = SPEARS.binary_search_by_key(&self.0, |&(id, _)| id).ok()?;
        Some(&SPEARS[index].1)
    }

    /// Attack attributes with this item in the main hand.
    pub fn melee(self) -> MeleeData {
        ITEM_MELEE
            .binary_search_by_key(&self.0, |&(id, _)| id)
            .map_or(
                MeleeData {
                    damage: 1.0,
                    speed: 4.0,
                    durability: 0,
                    disable_ticks: 0,
                },
                |index| ITEM_MELEE[index].1,
            )
    }

    /// Armour points and toughness with this item in its equipment slot.
    pub fn armour(self) -> [f32; 2] {
        ITEM_ARMOUR
            .binary_search_by_key(&self.0, |&(id, _)| id)
            .map_or([0.0; 2], |index| ITEM_ARMOUR[index].1)
    }

    /// Maximum durability from the default `max_damage` component, if any.
    pub fn max_damage(self) -> Option<u16> {
        self.data().max_damage()
    }

    /// Default `tool` component data, if the item is a tool or weapon.
    pub fn tool(self) -> Option<&'static ToolData> {
        self.data().tool()
    }

    /// Only a handful of items change detection range by default.
    pub fn mob_visibility(self, observer: EntityTypeId) -> Option<f32> {
        MOB_VISIBILITY
            .iter()
            .find_map(|&(item, mob, scale)| (item == self.0 && mob == observer.0).then_some(scale))
    }

    pub fn damage_resistance(self) -> Option<crate::TagKey> {
        let index = ITEM_DAMAGE_TAGS
            .binary_search_by_key(&self.0, |entry| entry.0)
            .ok()?;
        Some(ITEM_DAMAGE_TAGS[index].1)
    }

    /// The block this item places. Other blocks may map back to the same item.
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

/// What a piston does to a block in its way, in vanilla's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PistonResponse {
    /// Pushed, and pulled by a sticky piston.
    Normal,
    /// Pushed, but never pulled.
    PushOnly,
    /// Breaks.
    Destroy,
    /// Stops the piston.
    Block,
    /// Moves as normal; only entities treat it differently.
    IgnoreEntity,
}

/// What a note block sounds like over, or under, some block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Instrument {
    /// The value of the note block's `instrument` property.
    pub name: &'static str,
    pub sound: SoundEventId,
    /// Whether the note changes the pitch.
    pub tunable: bool,
    /// Mob heads work from on top of the note block, not under it.
    pub works_above: bool,
}

impl Instrument {
    /// The instrument a note block's `instrument` property names.
    pub fn from_name(name: &str) -> Option<&'static Self> {
        INSTRUMENTS
            .iter()
            .find(|instrument| instrument.name == name)
    }
}

impl BlockData {
    /// Whether the block can power its neighbours of its own accord.
    pub fn emits_redstone(&self) -> bool {
        self.redstone & 1 != 0
    }

    /// Whether a comparator reads a signal from the block.
    pub fn has_analog_output(&self) -> bool {
        self.redstone & 2 != 0
    }

    pub fn piston_response(&self) -> PistonResponse {
        match self.redstone >> 2 {
            0 => PistonResponse::Normal,
            1 => PistonResponse::PushOnly,
            2 => PistonResponse::Destroy,
            3 => PistonResponse::Block,
            _ => PistonResponse::IgnoreEntity,
        }
    }

    /// The instrument a note block next to this block plays.
    pub fn instrument(&self) -> &'static Instrument {
        &INSTRUMENTS[usize::from(self.instrument)]
    }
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
    OCCLUDES = 1 => has_occlusion;
    BLOCKS_MOTION = 2 => stops_movement;
    LEAVES = 3 => is_leaves;
    REPLACEABLE = 4 => is_replaceable;
    RANDOM_TICKS = 5 => takes_random_ticks;
    CORRECT_TOOL = 6 => needs_harvest_tool;
    SKYLIGHT_DOWN = 7 => passes_skylight_below;
    DYNAMIC_SHAPE = 8 => collision_depends_on_context;
    LIGHT_OCCLUSION_SHAPE = 9 => uses_light_face_shape;
    OCEAN_FLOOR = 10 => is_ocean_floor;
    MOTION_BLOCKING = 11 => is_motion_blocking;
    MOTION_BLOCKING_NO_LEAVES = 12 => is_motion_blocking_no_leaves;
    LAND_PASSABLE = 13 => is_land_passable;
    SOLID = 14 => is_solid;
    REDSTONE_CONDUCTOR = 15 => conducts_redstone;
}

/// The per-block seed positional legacy randoms and some features use.
pub fn block_seed(x: i32, y: i32, z: i32) -> i64 {
    // The x term multiplies in 32 bits before widening.
    let mixed = i64::from(x.wrapping_mul(3_129_871))
        ^ i64::from(z).wrapping_mul(116_129_781)
        ^ i64::from(y);
    mixed
        .wrapping_mul(mixed)
        .wrapping_mul(42_317_861)
        .wrapping_add(mixed.wrapping_mul(11))
        >> 16
}

struct OffsetLimits {
    collision: f64,
    outline: f64,
}

impl BlockStateData {
    fn offsets(&self) -> &'static OffsetLimits {
        &OFFSET_LIMITS[usize::from(COLUMN_OFFSETS[usize::from(self.block.0)])]
    }

    /// Selection uses the outline where a column shift moves it independently
    /// of the collision boxes.
    pub fn shifted_outline_origin(&self, cell: [i32; 3]) -> Option<[f64; 3]> {
        if !self.collision_depends_on_context() {
            return None;
        }
        let limit = self.offsets().outline;
        if limit == 0. {
            return None;
        }
        let mut origin = cell.map(f64::from);
        Self::shift_shape(cell, &mut origin, limit);
        Some(origin)
    }

    /// World origin for boxes baked at (0, 0), where both shifts are minimal.
    #[inline]
    pub fn shape_origin(&self, cell: [i32; 3]) -> [f64; 3] {
        let mut origin = cell.map(f64::from);
        if self.collision_depends_on_context() {
            Self::shift_shape(cell, &mut origin, self.offsets().collision);
        }
        origin
    }

    /// Resolve both the origin and the boxes with one dynamic shape check.
    #[inline]
    pub fn collision_at(
        &self,
        cell: [i32; 3],
        contextual: impl FnOnce() -> &'static [Aabb],
    ) -> ([f64; 3], &'static [Aabb]) {
        let mut origin = cell.map(f64::from);
        if self.collision_depends_on_context() {
            Self::shift_shape(cell, &mut origin, self.offsets().collision);
            (origin, contextual())
        } else {
            (origin, self.collision.boxes())
        }
    }

    fn shift_shape([x, _, z]: [i32; 3], origin: &mut [f64; 3], limit: f64) {
        if limit == 0. {
            return;
        }
        let seed = block_seed(x, 0, z);
        let shift = |bits: i64| {
            let offset = (f64::from((bits & 15) as f32 / 15.) - 0.5) * 0.5;
            offset.clamp(-limit, limit) + limit
        };
        origin[0] += shift(seed);
        origin[2] += shift(seed >> 8);
    }

    pub fn is_world_surface(&self) -> bool {
        !self.is_air()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct SoundGroupId(pub u8);

impl SoundGroupId {
    pub fn group(self) -> &'static SoundGroup {
        &SOUND_GROUPS[usize::from(self.0)]
    }
}

/// Sound events and base volume/pitch shared by blocks of the same material.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct SoundGroup {
    pub volume: f32,
    pub pitch: f32,
    pub break_sound: Option<SoundEventId>,
    pub step_sound: Option<SoundEventId>,
    pub place_sound: Option<SoundEventId>,
    pub hit_sound: Option<SoundEventId>,
    pub fall_sound: Option<SoundEventId>,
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
    sound_group: SoundGroupId,
    /// Signal source and analogue output bits, then the piston push reaction.
    redstone: u8,
    instrument: u8,
    fuel: u8,
}

/// Spread to adjacent air, consumption by fire and ignition by lava are
/// independent registrations. Lava can still throw sparks above a wet
/// block, but the block itself neither feeds nor catches fire.
#[derive(Clone, Copy, Debug, Default)]
pub struct FireProperties {
    pub encouragement: u8,
    pub flammability: u8,
    pub lava_fuel: bool,
}

impl BlockState {
    pub fn fire_properties(self) -> FireProperties {
        let mut fuel = FUELS[usize::from(self.block().data().fuel)];
        if self.data().fluid.is_water() {
            fuel.encouragement = 0;
            fuel.flammability = 0;
        }
        fuel
    }
}

impl BlockData {
    pub fn block_entity_type(&self) -> Option<BlockEntityTypeId> {
        (self.block_entity != u16::MAX).then_some(BlockEntityTypeId(self.block_entity))
    }

    pub fn sound_group(&self) -> &'static SoundGroup {
        self.sound_group.group()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MeleeData {
    pub damage: f64,
    pub speed: f64,
    pub durability: u8,
    pub disable_ticks: u16,
}

#[derive(Debug)]
pub struct DamageReduction {
    pub angle: f32,
    pub base: f32,
    pub factor: f32,
    pub types: Option<&'static [&'static str]>,
}

#[derive(Debug)]
pub struct Blocking {
    pub delay: u16,
    pub disable_scale: f32,
    pub reductions: &'static [DamageReduction],
    pub bypass: &'static [&'static str],
    pub threshold: f32,
    pub base: f32,
    pub factor: f32,
    pub sound: Option<&'static str>,
    pub disabled_sound: Option<&'static str>,
}

#[derive(Debug)]
pub struct Spear {
    pub mob_factor: f64,
    pub duration: i32,
    pub min: f64,
    pub max: f64,
    pub creative: f64,
    pub margin: f64,
    pub delay: u16,
    pub contact_cooldown: u16,
    /// Each condition gives the last active tick and minimum speed in blocks per second.
    pub damage: (u16, f64),
    pub knockback: (u16, f64),
    pub dismount: (u16, f64),
    pub multiplier: f32,
    pub jab_sound: &'static str,
    pub charge_sound: &'static str,
    pub hit_sound: &'static str,
}

#[derive(Debug)]
#[repr(C)]
pub struct ItemData {
    block: u16,
    max_damage: u16,
    pub max_stack_size: u8,
    /// Where the default `equippable` component puts the item, if anywhere.
    pub equipment_slot: Option<EquipmentSlot>,
    /// False for weapons whose default `tool` component stops creative players breaking blocks.
    pub creative_breaking: bool,
    tool: u8,
}

impl ItemData {
    /// Maximum durability from the default `max_damage` component, if any.
    pub fn max_damage(&self) -> Option<u16> {
        (self.max_damage != 0).then_some(self.max_damage)
    }

    /// Default `tool` component data, if the item has one.
    pub fn tool(&self) -> Option<&'static ToolData> {
        (self.tool != u8::MAX).then(|| &TOOL_DATA[usize::from(self.tool)])
    }
}

/// The blocks matched by one [`ToolRule`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolBlocks {
    Single(BlockId),
    Tag(crate::TagKey),
    /// Sorted explicit list of block ids.
    List(&'static [BlockId]),
}

impl ToolBlocks {
    pub fn contains(self, block: BlockId) -> bool {
        match self {
            Self::Single(id) => id == block,
            Self::Tag(key) => key.contains(block.0),
            Self::List(ids) => ids.binary_search(&block).is_ok(),
        }
    }
}

/// One rule inside an item's `minecraft:tool` component.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolRule {
    pub blocks: ToolBlocks,
    pub speed: Option<f32>,
    pub correct_for_drops: Option<bool>,
}

/// Default `minecraft:tool` component for an item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolData {
    pub rules: &'static [ToolRule],
    pub default_mining_speed: f32,
    pub damage_per_block: u16,
    pub wear_except_fire: bool,
}

impl ToolData {
    /// Mining speed for `block`: the first matching rule with a speed wins,
    /// falling back to `default_mining_speed`.
    pub fn mining_speed(&self, block: BlockId) -> f32 {
        for rule in self.rules {
            if let Some(speed) = rule.speed
                && rule.blocks.contains(block)
            {
                return speed;
            }
        }
        self.default_mining_speed
    }

    /// Whether this tool harvests drops from `block`: the first matching rule
    /// that specifies `correct_for_drops` wins, defaulting to false.
    pub fn can_harvest(&self, block: BlockId) -> bool {
        for rule in self.rules {
            if let Some(correct) = rule.correct_for_drops
                && rule.blocks.contains(block)
            {
                return correct;
            }
        }
        false
    }
}

/// Vanilla's equipment slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EquipmentSlot {
    Mainhand,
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

    /// The registered fluid id. Older versions have distinct ids for flowing fluids.
    pub fn kind(self) -> FluidId {
        FluidId(self.0 & 1023)
    }

    pub fn is_empty(self) -> bool {
        self.kind() == FluidId::EMPTY
    }

    pub fn is_water(self) -> bool {
        crate::tags::fluid::WATER.contains(self.kind().0)
    }

    pub fn is_lava(self) -> bool {
        crate::tags::fluid::LAVA.contains(self.kind().0)
    }

    /// Whether two states hold the same fluid, regardless of flow.
    pub fn is_same_kind(self, other: Self) -> bool {
        self.kind() == other.kind()
            || self.is_water() && other.is_water()
            || self.is_lava() && other.is_lava()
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
    /// Check `BlockStateData::collision_depends_on_context` before using this for collision.
    pub fn boxes(self) -> &'static [Aabb] {
        let index = usize::from(self.0);
        &SHAPE_BOXES[SHAPE_OFFSETS[index] as usize..SHAPE_OFFSETS[index + 1] as usize]
    }
}

#[cfg(test)]
const _: () = {
    assert!(STATES.len() == crate::BLOCK_STATE_COUNT as usize);
    assert!(size_of::<BlockStateData>() <= 12);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_ids_match_every_registry_entry() {
        macro_rules! check {
            ($ty:ident, $name:literal) => {
                let registry = StaticRegistry::get($name).unwrap();
                for (index, &name) in registry.entries.iter().enumerate() {
                    let id = $ty(u16::try_from(index).unwrap());
                    assert_eq!(id.name(), name);
                    assert_eq!($ty::from_name(name), Some(id));
                    if let Some(path) = name.strip_prefix("minecraft:") {
                        assert_eq!($ty::from_name(path), Some(id));
                    }
                }
            };
        }
        check!(BlockId, "minecraft:block");
        check!(ItemId, "minecraft:item");
        check!(EntityTypeId, "minecraft:entity_type");
        check!(FluidId, "minecraft:fluid");
        check!(BlockEntityTypeId, "minecraft:block_entity_type");
        check!(SoundEventId, "minecraft:sound_event");
        assert_eq!(EntityTypeId::from_name("other:villager"), None);
    }
}
