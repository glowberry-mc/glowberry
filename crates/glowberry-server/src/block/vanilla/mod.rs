//! Vanilla's block families, and the registration that hands them out.
//!
//! Vanilla decides behaviour by Java class. Glowberry has no classes to look at,
//! so [`family`] recognises each family by name and properties, and a test
//! checks the result against the vanilla block probe.

mod amethyst;
mod attached;
mod attachments;
mod cauldron;
pub(crate) mod hive;
pub use cauldron::{CAULDRON, CauldronExchange};
pub(crate) mod composter;
mod connecting;
pub(crate) mod copper;
mod coral;
mod dripstone;
mod end_portal;
mod fire;
pub(crate) mod interactions;
pub(crate) mod lectern;
pub use fire::burning_at;
pub(crate) mod gravity;
pub(crate) mod ice;
mod plants;
pub(crate) use plants::bee_growth;
pub mod portal;
pub(crate) mod rails;
pub(in crate::block) mod redstone;
mod simple;
mod sponge;
mod tall;
mod usable;

use glowberry_data::{
    Aabb, BlockId, BlockState, ItemId, Property, PropertyValue, StaticRegistry, TagKey,
    property::{
        AXIS, DOUBLE_BLOCK_HALF, Direction, FACE, FACING, LAYERS, OPEN, PART, ROTATION, WATERLOGGED,
    },
    tags,
};

use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockHit, BlockPos},
};

use super::{
    Actor, Behaviour, BlockWorld, ItemPlacement, Placing, Rules, UseResult,
    behaviour::SupportShape, level::flags, relative,
};

pub use super::bubble::{BUBBLE_COLUMN, COLUMN_WATER};
pub use attached::*;
#[cfg(test)]
pub(super) use attachments::PORTAL;
pub use connecting::*;
#[cfg(test)]
pub(super) use plants::{BUSH, FLOWER_BED, SAPLING};
pub use portal::NETHER_PORTAL;
pub use rails::RAIL;
pub use simple::*;
pub use tall::*;
pub use usable::{BUTTON, LEVER};

/// Vanilla data the families read, looked up once.
pub struct Vanilla {
    /// Blocks fences, panes and walls ignore even when sturdy.
    pub connection_exceptions: [BlockId; 5],
    pub fire: [BlockId; 2],
    pub game_master: [BlockId; 7],
}

pub fn has(tag: TagKey, state: BlockState) -> bool {
    tag.contains(state.block().0)
}

fn id(name: &str) -> BlockId {
    BlockId::from_name(name).unwrap_or_else(|| panic!("vanilla has {name}"))
}

impl Vanilla {
    fn load() -> Self {
        Self {
            connection_exceptions: [
                "barrier",
                "carved_pumpkin",
                "jack_o_lantern",
                "melon",
                "pumpkin",
            ]
            .map(id),
            fire: ["fire", "soul_fire"].map(id),
            game_master: [
                "command_block",
                "repeating_command_block",
                "chain_command_block",
                "structure_block",
                "jigsaw",
                "test_block",
                "test_instance_block",
            ]
            .map(id),
        }
    }
}

impl Rules {
    /// Every vanilla block and block item, registered the way a mod would
    /// register its own.
    pub fn vanilla() -> Self {
        let blocks = StaticRegistry::get("minecraft:block").expect("block registry");
        let items = StaticRegistry::get("minecraft:item").expect("item registry");
        let mut rules = Rules::new(Vanilla::load(), blocks.entries.len(), items.entries.len());
        for (index, name) in blocks.entries.iter().enumerate() {
            let block = BlockId(index as u16);
            let name = name.strip_prefix("minecraft:").unwrap();
            if let Some(behaviour) = family(name, block) {
                rules.register(block, behaviour);
            }
            if let Some(support) = support(name) {
                rules.set_support(block, support);
            }
            if let Some(solid) = forced_solid(name) {
                rules.set_solid(block, solid);
            }
            usable::register(&mut rules, block, name);
            crate::block_entity::transfer::register_vanilla(&mut rules, block);
        }
        for (tag, drag) in [
            (tags::block::ENABLES_BUBBLE_COLUMN_DRAG_DOWN, true),
            (tags::block::ENABLES_BUBBLE_COLUMN_PUSH_UP, false),
        ] {
            for &block in tag.ids() {
                rules.set_bubble_base(BlockId(block), drag);
            }
        }
        for index in 0..items.entries.len() {
            let item = ItemId(index as u16);
            rules.register_item(item, item_placement(item, blocks.entries.len()));
        }
        rules.register_dispenser(
            ItemId::from_name("minecraft:powder_snow_bucket").unwrap(),
            redstone::dispenser::powder_snow,
        );
        rules.register_container(id("composter"), &composter::CONTAINER);
        cauldron::register_exchanges(&mut rules);
        hive::register(&mut rules);
        rules
    }
}

pub(super) fn use_tool(
    level: &mut BlockWorld<'_>,
    actor: &Actor<'_>,
    item: &ItemStack,
    hit: BlockHit,
    state: BlockState,
) -> Option<UseResult> {
    if item.item().name() == "minecraft:bone_meal" {
        return plants::underwater(level, hit, state);
    }
    interactions::tool(level, actor, item, hit, state)
        .or_else(|| portal::ignite(level, actor, item, hit))
}

/// The vanilla family a block belongs to, from its name and properties.
pub fn family(name: &str, block: BlockId) -> Option<&'static Behaviour> {
    if let Some(behaviour) = redstone::family(name)
        .or_else(|| plants::family(name))
        .or_else(|| attachments::family(name))
    {
        return Some(behaviour);
    }
    let state = block.default_state();
    let ends = |suffix: &str| name.ends_with(suffix);
    Some(match name {
        _ if ends("copper_bulb") => &copper::BULB,
        _ if ends("copper_golem_statue") => &copper::STATUE,
        "creaking_heart" => &HEART,
        "beehive" | "bee_nest" => &hive::HIVE,
        "end_portal_frame" => &end_portal::FRAME,
        "jack_o_lantern" | "carved_pumpkin" => &copper::PUMPKIN,
        "sea_lantern" | "moving_piston" => {
            return None;
        }
        "nether_portal" => &NETHER_PORTAL,
        "flower_pot" => &interactions::POT,
        _ if name.starts_with("potted_") => &interactions::POT,
        "redstone_ore" | "deepslate_redstone_ore" => &interactions::ORE,
        "fire" => &fire::FIRE,
        "lava" => &fire::LAVA,
        "soul_fire" => &fire::SOUL_FIRE,
        "torch" | "soul_torch" | "copper_torch" | "redstone_torch" => &TORCH,
        "cauldron" | "water_cauldron" | "lava_cauldron" | "powder_snow_cauldron" => {
            &super::CAULDRON
        }
        "bubble_column" => &BUBBLE_COLUMN,
        "water" => &COLUMN_WATER,
        "ladder" => &LADDER,
        "snow" => &SNOW_LAYER,
        "ice" => &ice::ICE,
        "frosted_ice" => &ice::FROSTED_ICE,
        "sponge" => &sponge::DRY,
        "wet_sponge" => &sponge::WET,
        "brittle_ice" => &ice::BRITTLE_ICE,
        "ice_crystal" => &ice::ICE_CRYSTAL,
        "anvil" | "chipped_anvil" | "damaged_anvil" => &ANVIL,
        "sand" | "red_sand" | "gravel" | "suspicious_sand" | "suspicious_gravel" => {
            &gravity::GRAVITY
        }
        "dragon_egg" => &gravity::DRAGON_EGG,
        _ if ends("_concrete_powder") => &gravity::CONCRETE_POWDER,
        "campfire" | "soul_campfire" => &CAMPFIRE,
        "hopper" => &HOPPER,
        "composter" => &composter::COMPOSTER,
        "repeater" | "comparator" => &DIODE,
        "rail" | "powered_rail" | "detector_rail" | "activator_rail" => &RAIL,
        "chest" | "trapped_chest" => &CHEST,
        "ender_chest" => &ENDER_CHEST,
        _ if ends("copper_chest") => &CHEST,
        "bell" => &BELL,
        "azalea" | "flowering_azalea" => &AZALEA,
        "wither_rose" => &WITHER_ROSE,
        "candle" => &CANDLE,
        _ if ends("_candle") => &CANDLE,
        "budding_amethyst" => &amethyst::BUDDING,
        "amethyst_cluster" => &AMETHYST,
        _ if ends("_amethyst_bud") => &AMETHYST,
        "podzol" => &SNOWY,
        "lever" => &LEVER,
        "lectern" => &lectern::LECTERN,
        "respawn_anchor" => &usable::ANCHOR,
        "grindstone" => &GRINDSTONE,
        "iron_bars" => &PANE,
        "dispenser" | "dropper" | "piston" | "sticky_piston" | "barrel" => &LOOKING_AWAY,
        "observer" => &LOOKING,
        "end_rod" => &CLICKED_FACE,
        _ if ends("_wall_torch") || name == "wall_torch" => &WALL_TORCH,
        _ if ends("_coral_block") && !name.starts_with("dead_") => &coral::BLOCK,
        _ if ends("_coral_wall_fan") => &CORAL_WALL_FAN,
        _ if ends("_coral_fan") || ends("_coral") && state.get(WATERLOGGED).is_some() => &CORAL,
        _ if ends("_stairs") => &STAIRS,
        _ if ends("_slab") => &SLAB,
        _ if ends("_fence_gate") => &FENCE_GATE,
        _ if ends("_fence") => &FENCE,
        _ if ends("_pane") || ends("_bars") => &PANE,
        _ if ends("_wall_hanging_sign") => &WALL_HANGING_SIGN,
        _ if ends("_hanging_sign") => &CEILING_HANGING_SIGN,
        _ if ends("_wall_sign") => &WALL_SIGN,
        _ if ends("_wall_banner") => &WALL_BANNER,
        _ if ends("_wall_skull") || ends("_wall_head") => &WALL_SKULL,
        _ if ends("_wall") => &WALL,
        _ if ends("_trapdoor") => &TRAPDOOR,
        _ if ends("_door") => &DOOR,
        _ if ends("_sign") => &STANDING_SIGN,
        _ if ends("_banner") => &BANNER,
        _ if ends("_skull") || ends("_head") => &SKULL,
        _ if ends("_button") => &BUTTON,
        _ if ends("_carpet") => &CARPET,
        _ if ends("lantern") => &LANTERN,
        _ if ends("_shulker_box") || name == "shulker_box" => &SHULKER_BOX,
        _ if ends("_bed") && state.get(PART).is_some() => &BED,
        _ if state.get(DOUBLE_BLOCK_HALF).is_some()
            && matches!(
                name,
                "tall_grass"
                    | "large_fern"
                    | "pitcher_plant"
                    | "sunflower"
                    | "lilac"
                    | "rose_bush"
                    | "peony"
            ) =>
        {
            &DOUBLE_PLANT
        }
        _ if ends("_sapling") => &plants::SAPLING,
        _ if is_small_plant(name) => &VEGETATION,
        // Logs, pillars and chains: only an axis, and perhaps water.
        _ if state.get(AXIS).is_some() && only_properties(block, &["axis", "waterlogged"]) => {
            &PILLAR
        }
        // Families not modelled yet fall back on what most of vanilla's
        // directional blocks do: face away from the player.
        _ if state.get(FACE).is_some() => return None,
        _ if state.with(FACING, Direction::Up).is_some() => &LOOKING_AWAY,
        _ if state.get(FACING).is_some() => &HORIZONTAL_AWAY,
        _ if state.get(WATERLOGGED).is_some() => &WATERLOGGABLE,
        _ => return None,
    })
}

/// A box in sixteenths of a block.
fn sixteenths(min: [f64; 3], max: [f64; 3]) -> Aabb {
    Aabb {
        min: min.map(|c| c / 16.0),
        max: max.map(|c| c / 16.0),
    }
}

/// Blocks that hold things up with a shape other than their collision shape.
fn support(name: &str) -> Option<SupportShape> {
    Some(match name {
        "mud" | "soul_sand" => SupportShape::Full,
        // As tall as the layers, though it only collides one layer lower.
        "snow" => SupportShape::Custom(|state| {
            let layers = state.get(LAYERS).unwrap_or(1);
            vec![sixteenths([0.0; 3], [16.0, f64::from(layers) * 2.0, 16.0])]
        }),
        "chorus_flower" => {
            SupportShape::Custom(|_| vec![sixteenths([1.0, 0.0, 1.0], [15.0, 15.0, 15.0])])
        }
        // A closed gate holds things up on top of its raised bar.
        _ if name.ends_with("_fence_gate") => SupportShape::Custom(|state| {
            if state.get(OPEN) == Some(true) {
                return Vec::new();
            }
            let along_x = matches!(state.get(FACING), Some(Direction::North | Direction::South));
            if along_x {
                vec![sixteenths([0.0, 5.0, 6.0], [16.0, 24.0, 10.0])]
            } else {
                vec![sixteenths([6.0, 5.0, 0.0], [10.0, 24.0, 16.0])]
            }
        }),
        _ if name.ends_with("_leaves") => SupportShape::Empty,
        // Hanging signs rest things on their outline: the board, and the
        // beam of a wall hanging sign.
        _ if name.ends_with("_wall_hanging_sign") => SupportShape::Custom(|state| {
            let along_x = matches!(state.get(FACING), Some(Direction::North | Direction::South));
            let (beam, board) = if along_x {
                (
                    ([0.0, 14.0, 6.0], [16.0, 16.0, 10.0]),
                    ([1.0, 0.0, 7.0], [15.0, 10.0, 9.0]),
                )
            } else {
                (
                    ([6.0, 14.0, 0.0], [10.0, 16.0, 16.0]),
                    ([7.0, 0.0, 1.0], [9.0, 10.0, 15.0]),
                )
            };
            vec![sixteenths(beam.0, beam.1), sixteenths(board.0, board.1)]
        }),
        _ if name.ends_with("_hanging_sign") => SupportShape::Custom(|state| {
            // Square on to a side, a board; at an angle, a post.
            let board = match state.get(ROTATION) {
                Some(0 | 8) => ([1.0, 0.0, 7.0], [15.0, 10.0, 9.0]),
                Some(4 | 12) => ([7.0, 0.0, 1.0], [9.0, 10.0, 15.0]),
                _ => ([3.0, 0.0, 3.0], [13.0, 16.0, 13.0]),
            };
            vec![sixteenths(board.0, board.1)]
        }),
        _ => return None,
    })
}

/// Blocks that count as solid, or not, whatever their shape says. Signs and
/// banners care: they stand on anything solid.
fn forced_solid(name: &str) -> Option<bool> {
    let ends = |suffix| name.ends_with(suffix);
    let on = ends("_sign")
        || ends("_banner")
        || ends("_fence_gate")
        || ends("_pressure_plate")
        || ends("_wall")
        || ends("_chain")
        || ends("lantern")
        || ends("lightning_rod")
        || ends("amethyst_cluster")
        || ends("_amethyst_bud")
        || name.starts_with("dead_") && name.contains("_coral")
        || matches!(
            name,
            "bamboo_sapling"
                | "bell"
                | "cake"
                | "cobweb"
                | "conduit"
                | "dried_ghast"
                | "moving_piston"
                | "pointed_dripstone"
                | "sculk_vein"
                | "sulfur_spike"
                | "turtle_egg"
        );
    let off = matches!(
        name,
        "azalea"
            | "big_dripleaf"
            | "chorus_flower"
            | "chorus_plant"
            | "end_rod"
            | "flowering_azalea"
            | "ladder"
            | "scaffolding"
            | "snow"
    );
    match (on, off) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

/// Flowers, grass and bushes: the plain plants,
/// which need a vegetation-supporting block below.
fn is_small_plant(name: &str) -> bool {
    matches!(
        name,
        "dandelion"
            | "golden_dandelion"
            | "torchflower"
            | "poppy"
            | "blue_orchid"
            | "allium"
            | "azure_bluet"
            | "red_tulip"
            | "orange_tulip"
            | "white_tulip"
            | "pink_tulip"
            | "oxeye_daisy"
            | "cornflower"
            | "lily_of_the_valley"
            | "short_grass"
            | "fern"
            | "bush"
            | "firefly_bush"
            | "red_shrub"
    )
}

fn only_properties(block: BlockId, allowed: &[&str]) -> bool {
    let state = block.default_state();
    // Every property a block has can be read back as a string.
    PROPERTY_NAMES
        .iter()
        .filter(|name| state.get_str(name).is_some())
        .all(|name| allowed.contains(name))
}

/// Every property name vanilla blocks use, for `only_properties`.
const PROPERTY_NAMES: &[&str] = &[
    "age",
    "attached",
    "attachment",
    "axis",
    "berries",
    "bites",
    "bloom",
    "bottom",
    "candles",
    "can_summon",
    "charges",
    "conditional",
    "cracked",
    "crafting",
    "creaking_heart_state",
    "delay",
    "disarmed",
    "distance",
    "down",
    "drag",
    "dusted",
    "east",
    "eggs",
    "enabled",
    "extended",
    "eye",
    "face",
    "facing",
    "flower_amount",
    "half",
    "hanging",
    "has_book",
    "has_bottle_0",
    "has_bottle_1",
    "has_bottle_2",
    "has_record",
    "hatch",
    "hinge",
    "honey_level",
    "hydration",
    "in_wall",
    "instrument",
    "inverted",
    "layers",
    "leaves",
    "level",
    "lit",
    "locked",
    "mode",
    "moisture",
    "natural",
    "north",
    "note",
    "occupied",
    "ominous",
    "open",
    "orientation",
    "part",
    "persistent",
    "pickles",
    "potent_sulfur_state",
    "power",
    "powered",
    "rotation",
    "sculk_sensor_phase",
    "segment_amount",
    "shape",
    "short",
    "shrieking",
    "side_chain",
    "signal_fire",
    "slot_0_occupied",
    "slot_1_occupied",
    "slot_2_occupied",
    "slot_3_occupied",
    "slot_4_occupied",
    "slot_5_occupied",
    "snowy",
    "south",
    "stage",
    "thickness",
    "tilt",
    "tip",
    "trial_spawner_state",
    "triggered",
    "type",
    "unstable",
    "up",
    "vault_state",
    "vertical_direction",
    "waterlogged",
    "west",
];

/// How a vanilla item places its block, from the blocks that map back to it.
fn item_placement(item: ItemId, block_count: usize) -> ItemPlacement {
    let Some(block) = item.placed_block() else {
        return ItemPlacement::None;
    };
    let name = block.name().strip_prefix("minecraft:").unwrap();
    match name {
        "command_block"
        | "repeating_command_block"
        | "chain_command_block"
        | "structure_block"
        | "jigsaw"
        | "test_block"
        | "test_instance_block" => {
            return ItemPlacement::OperatorOnly(block);
        }
        // These place on water when used in the air, never against a block.
        "lily_pad" | "frogspawn" => return ItemPlacement::OnWater(block),
        _ => {}
    }
    // A second block that drops this item is the wall form of a standing block.
    let wall = (0..block_count as u16)
        .map(BlockId)
        .find(|&other| other != block && other.name().contains("wall_") && other.as_item() == item);
    if let Some(wall) = wall {
        let attachment = if name.ends_with("_hanging_sign") {
            Direction::Up
        } else {
            Direction::Down
        };
        return ItemPlacement::UprightOrWall {
            upright: block,
            wall,
            attachment,
        };
    }
    if block.default_state().get(DOUBLE_BLOCK_HALF).is_some() && !name.starts_with("pitcher") {
        return ItemPlacement::TwoTall(block);
    }
    ItemPlacement::Block(block)
}

/// Sets a property the block is known to have.
fn set<T: PropertyValue>(state: BlockState, property: Property<T>, value: T) -> BlockState {
    state.with(property, value).unwrap_or(state)
}

/// Sets `waterlogged` from the target position, if the block has it.
fn waterlog(context: &Placing<'_, '_>, state: BlockState) -> BlockState {
    set(state, WATERLOGGED, context.in_water())
}

/// Air if `survives` is false, which breaks the block.
fn unless(survives: bool, state: BlockState) -> BlockState {
    if survives {
        state
    } else {
        glowberry_data::block::AIR
    }
}

/// Iron doors and trapdoors only answer to redstone.
pub(super) fn opens_by_hand(state: BlockState) -> bool {
    !state.block().name().starts_with("minecraft:iron_")
}

/// A mob swings a door open or shut, as villagers do on their way through.
/// Only doors tagged for mobs answer. Returns whether it swung.
pub(crate) fn set_door_open(level: &mut BlockWorld<'_>, pos: BlockPos, open: bool) -> bool {
    let state = level.block(pos);
    if !has(tags::block::MOB_INTERACTABLE_DOORS, state)
        || state.get(OPEN).is_none_or(|was| was == open)
    {
        return false;
    }
    level.set_block(pos, set(state, OPEN, open), flags::SEND);
    let sound = redstone::swing_sound(state, "door", open);
    level.play_sound(None, pos, &sound, 1.0, 1.0);
    true
}

/// Doors and trapdoors swing on a right click, unless they are iron.
pub(super) fn toggle_open(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    actor: &Actor<'_>,
) -> bool {
    let Some(open) = state.get(OPEN).filter(|_| opens_by_hand(state)) else {
        return false;
    };
    // The other half of a door follows through its shape update.
    level.set_block(pos, set(state, OPEN, !open), flags::SEND);
    let kind = if state.block().name().ends_with("_trapdoor") {
        "trapdoor"
    } else {
        "door"
    };
    // The player who swung it hears their own client's sound.
    let sound = redstone::swing_sound(state, kind, !open);
    level.play_sound(Some(actor.entity_id), pos, &sound, 1.0, 1.0);
    true
}

/// Unlike a click, a gust has no player to exclude from sound broadcasts.
pub(crate) fn wind_burst(level: &mut BlockWorld<'_>, pos: BlockPos) {
    use glowberry_data::property::{LIT, POWERED, TallHalf};
    let state = level.block(pos);
    let rules = level.rules;
    if rules.is(state, &BUTTON) {
        usable::press_button(level, pos, state, None);
    } else if rules.is(state, &LEVER) {
        usable::pull_lever(level, pos, state);
    } else if rules.is(state, &BELL) {
        let facing = state.get(FACING).unwrap_or(Direction::North);
        let direction = match facing {
            Direction::South => 3,
            Direction::West => 4,
            Direction::East => 5,
            _ => 2,
        };
        level.queue_block_event(pos, 1, direction);
        level.play_sound(None, pos, "minecraft:block.bell.use", 2.0, 1.0);
    } else if let Some(open) = state.get(OPEN) {
        if !opens_by_hand(state) || state.get(POWERED) == Some(true) {
            return;
        }
        let kind =
            if rules.is(state, &DOOR) && state.get(DOUBLE_BLOCK_HALF) == Some(TallHalf::Lower) {
                "door"
            } else if rules.is(state, &TRAPDOOR) {
                "trapdoor"
            } else if rules.is(state, &FENCE_GATE) {
                "fence_gate"
            } else {
                return;
            };
        level.set_block(pos, set(state, OPEN, !open), flags::SEND);
        level.play_sound(
            None,
            pos,
            &redstone::swing_sound(state, kind, !open),
            1.0,
            1.0,
        );
    } else if state.get(LIT) == Some(true)
        && (has(tags::block::CANDLES, state) || has(tags::block::CANDLE_CAKES, state))
    {
        interactions::snuff(level, pos, state);
    }
}

static HEART: Behaviour = Behaviour {
    comparator_output: |level, pos, _| {
        level
            .world()
            .and_then(|world| world.hearts.iter().find(|heart| heart.pos == pos))
            .map_or(0, |heart| heart.signal)
    },
    ..PILLAR
};
