//! Server callbacks for the shared vanilla block families.

mod amethyst;
mod attached;
mod attachments;
mod cauldron;
pub(crate) mod hive;
pub use cauldron::{CAULDRON, CauldronExchange};
pub(crate) mod composter;

pub(crate) mod copper;

pub(crate) mod display;
mod dripstone;
pub(crate) mod egg;
mod end_portal;
mod fire;
pub(crate) mod interactions;
pub(crate) mod lectern;
pub use fire::burning_at;
pub(crate) mod brushable;
pub(crate) mod ice;
pub(crate) mod placed;
mod plants;
#[cfg(test)]
pub(crate) use plants::grow_test_tree;
pub(crate) use plants::{
    bee_growth,
    berries::{bush_berries, strip_berries},
};
pub mod portal;
pub(crate) use glowberry_block_updates::block::vanilla::rails;
pub(in crate::block) mod redstone;
mod simple;

mod tall;
mod usable;
pub(crate) mod wither;

use glowberry_data::{
    BlockId, BlockState, ItemId, StaticRegistry,
    property::{DOUBLE_BLOCK_HALF, OPEN},
    tags,
};

use glowberry_protocol::{
    item::{ItemStack, dye_id},
    packets::block::{BlockHit, BlockPos, Hand},
};

use super::{
    Actor, Behaviour, BlockWorld, ItemPlacement, LandingRule, Placing, Rules, UseResult,
    level::flags, relative,
};

pub use glowberry_block_updates::block::vanilla::{Family, has, snow_rests_on};
use simple::VEGETATION;

/// Both smoke and drips test the central four pixels of the column.
fn blocks_centre(pos: BlockPos, state: BlockState) -> bool {
    let cell = [pos.x, pos.y, pos.z];
    let origin = state.data().shape_origin(cell);
    state.data().collision.boxes().iter().any(|bounds| {
        bounds.min[1] < 1.
            && bounds.max[1] > 0.
            && [0, 2].into_iter().all(|axis| {
                let centre = f64::from(cell[axis]) + 0.5;
                bounds.min[axis] + origin[axis] < centre + 0.125
                    && bounds.max[axis] + origin[axis] > centre - 0.125
            })
    })
}

static WITHER_ROSE: Behaviour = Behaviour {
    interior_effect: Some(|_| {
        Some(crate::block::InsideEffect {
            shape: glowberry_data::Aabb {
                min: [0.; 3],
                max: [1.; 3],
            },
            action: crate::block::InsideAction::Wither,
        })
    }),
    family: Family::WitherRose,
    use_item: plants::feed_plant,
    ..Behaviour::WITHER_ROSE
};
fn id(name: &str) -> BlockId {
    BlockId::from_name(name).unwrap()
}
impl Rules {
    pub(crate) fn for_world(wires: bool) -> Self {
        let mut rules = Self::vanilla();
        if wires {
            rules.enable_experimental_redstone();
        }
        rules
    }

    /// Every vanilla block and block item, registered the way a mod would
    /// register its own.
    pub fn vanilla() -> Self {
        let blocks = StaticRegistry::get("minecraft:block").expect("block registry");
        let mut rules = Rules::new();
        rules.placement = StaticRegistry::get("minecraft:block_entity_type")
            .unwrap()
            .entries
            .iter()
            .map(|name| placed::Placement::vanilla(name))
            .collect();
        rules.register_vanilla_vibrations();
        for (index, name) in blocks.entries.iter().enumerate() {
            let block = BlockId(index as u16);
            let name = name.strip_prefix("minecraft:").unwrap();
            match name {
                "suspicious_sand" | "suspicious_gravel" => {
                    rules.register(block, &brushable::SUSPICIOUS)
                }
                "wither_skeleton_skull" => rules.register(block, &wither::HEAD),
                "wither_skeleton_wall_skull" => rules.register(block, &wither::WALL),
                "decorated_pot" => rules.register(block, &display::POT),
                "jukebox" => rules.register(block, &display::JUKEBOX),
                "chiseled_bookshelf" => rules.register(block, &display::BOOKS),
                _ if name.ends_with("_shelf") => rules.register(block, &display::SHELF),
                "moving_piston" => rules.register(block, &simple::MOVING_PISTON),
                "wither_rose" => rules.register(block, &WITHER_ROSE),
                "hay_block" => rules.register_landing(block, LandingRule::Cushioned),
                "sweet_berry_bush" => rules.register_landing(block, LandingRule::Bush),
                "cobweb" => rules.register_landing(block, LandingRule::Web),
                "honey_block" => rules.register_landing(block, LandingRule::Sticky),
                "powder_snow" => {
                    rules.register(block, &ice::POWDER_SNOW);
                    rules.register_landing(block, LandingRule::Powder);
                }
                "slime_block" => rules.register_landing(block, LandingRule::Slime),
                _ if name.strip_suffix("_bed").and_then(dye_id).is_some() => {
                    rules.register_landing(block, LandingRule::Bed)
                }
                _ => {}
            }
            if let Some(range) = mined_experience(name) {
                rules.register_experience(
                    block,
                    super::MiningExperience {
                        range,
                        affected_by_enchantments: name != "spawner",
                    },
                );
            }
            usable::register(&mut rules, block, name);
            crate::block_entity::transfer::register_vanilla(&mut rules, block);
        }
        rules.register_dispenser(
            ItemId::from_name("minecraft:powder_snow_bucket").unwrap(),
            redstone::dispenser::powder_snow,
        );
        rules.register_container(id("composter"), &composter::CONTAINER);
        rules.register_catalyst(id("sculk_catalyst"));
        rules.register_spring(id("potent_sulfur"));
        cauldron::register_exchanges(&mut rules);
        hive::register(&mut rules);
        rules
    }
}

fn mined_experience(name: &str) -> Option<[u8; 2]> {
    Some(match name.strip_prefix("deepslate_").unwrap_or(name) {
        "coal_ore" => [0, 2],
        "nether_gold_ore" => [0, 1],
        "lapis_ore" | "nether_quartz_ore" => [2, 5],
        "diamond_ore" | "emerald_ore" => [3, 7],
        "redstone_ore" => [1, 5],
        "sculk" => [1, 1],
        "spawner" => [15, 43],
        "sculk_catalyst" | "sculk_sensor" | "calibrated_sculk_sensor" | "sculk_shrieker" => [5, 5],
        _ => return None,
    })
}

pub(super) fn use_tool(
    level: &mut BlockWorld<'_>,
    actor: &Actor<'_>,
    item: &ItemStack,
    hand: Hand,
    hit: BlockHit,
    state: BlockState,
) -> Option<UseResult> {
    if item.item().name() == "minecraft:bone_meal" {
        return plants::underwater(level, hit, state);
    }
    interactions::tool(level, actor, item, hand, hit, state)
        .or_else(|| portal::ignite(level, actor, item, hit))
}

/// Add game-specific item, inventory and growth hooks to the shared families.
pub(super) fn extend(family: Family) -> &'static Behaviour {
    match family {
        Family::Anchor => &usable::ANCHOR,
        Family::Azalea => &simple::AZALEA,
        Family::Bamboo => &plants::columns::BAMBOO,
        Family::BambooSapling => &plants::columns::BAMBOO_SAPLING,
        Family::BigDripleaf => &plants::BIG_DRIPLEAF,
        Family::BigDripleafStem => &plants::BIG_DRIPLEAF_STEM,
        Family::Budding => &amethyst::BUDDING,
        Family::Bush => &plants::berries::BUSH,
        Family::Cactus => &plants::columns::CACTUS,
        Family::Cake => &attachments::CAKE,
        Family::Campfire => &simple::CAMPFIRE,
        Family::Candle => &simple::CANDLE,
        Family::Cauldron => &CAULDRON,
        Family::CaveVines => &plants::berries::VINE,
        Family::CaveVinesBody => &plants::berries::VINE_BODY,
        Family::CeilingHangingSign => &attached::CEILING_HANGING_SIGN,
        Family::ChorusFlower => &plants::chorus::FLOWER,
        Family::Cocoa => &plants::COCOA,
        Family::Composter => &composter::COMPOSTER,
        Family::Crop => &plants::CROP,
        Family::DoublePlant => &tall::DOUBLE_PLANT,
        Family::DryGrass => &plants::DRY_GRASS,
        Family::Eyeblossom => &plants::blossom::FLOWER,
        Family::TurtleEgg => &egg::EGG,
        Family::Farmland => &attachments::FARMLAND,
        Family::FlowerBed => &plants::FLOWER_BED,
        Family::Fire => &fire::FIRE,
        Family::Frame => &end_portal::FRAME,
        Family::FrostedIce => &ice::FROSTED_ICE,
        Family::Fungus => &plants::FUNGUS,
        Family::GlowLichen => &plants::faces::GLOW_LICHEN,
        Family::Ground => &plants::surface::GROUND,
        Family::HangingMoss => &plants::faces::HANGING_MOSS,
        Family::Heart => &HEART,
        Family::Hive => &hive::HIVE,
        Family::Hopper => &simple::HOPPER,
        Family::Ice => &ice::ICE,
        Family::Icicle => &attachments::ICICLE,
        Family::Kelp => &plants::columns::KELP,
        Family::KelpBody => &plants::columns::KELP_BODY,
        Family::Lava => &fire::LAVA,
        Family::Leaves => &attachments::LEAVES,
        Family::Lectern => &lectern::LECTERN,
        Family::MangroveLeaves => &attachments::MANGROVE_LEAVES,
        Family::MangrovePropagule => &plants::MANGROVE_PROPAGULE,
        Family::Mushroom => &plants::MUSHROOM,
        Family::NetherStem => &plants::columns::NETHER_STEM,
        Family::NetherTip => &plants::columns::NETHER_TIP,
        Family::NetherWart => &plants::NETHER_WART,
        Family::Nylium => &plants::surface::NYLIUM,
        Family::Ore => &interactions::ORE,
        Family::PaleMossCarpet => &plants::PALE_MOSS_CARPET,
        Family::PitcherCrop => &plants::PITCHER_CROP,
        Family::PointedDripstone => &attachments::POINTED_DRIPSTONE,
        Family::Spike => &attachments::SPIKE,
        Family::Pot => &interactions::POT,
        Family::PottedBlossom => &plants::blossom::POTTED,
        Family::Pumpkin => &copper::PUMPKIN,
        Family::Sapling => &plants::trees::SAPLING,
        Family::Seagrass => &plants::SEAGRASS,
        Family::SeaPickle => &plants::SEA_PICKLE,
        Family::ShelfMushroom => &attachments::SHELF_MUSHROOM,
        Family::SmallDripleaf => &plants::SMALL_DRIPLEAF,
        Family::SnowLayer => &simple::SNOW_LAYER,
        Family::StandingSign => &attached::STANDING_SIGN,
        Family::Stem => &plants::STEM,
        Family::SugarCane => &plants::columns::SUGAR_CANE,
        Family::Turf => &plants::surface::TURF,
        Family::Vegetation => &simple::VEGETATION,
        Family::Vine => &plants::faces::VINE,
        Family::WallHangingSign => &attached::WALL_HANGING_SIGN,
        Family::WallSign => &attached::WALL_SIGN,
        _ => family.behaviour(),
    }
}
use glowberry_block_updates::block::vanilla::set;
pub(super) use redstone::doors::opens_by_hand;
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

/// Unlike a click, a gust has no player to exclude from sound broadcasts.
pub(crate) fn wind_burst(level: &mut BlockWorld<'_>, pos: BlockPos) {
    use glowberry_data::property::{LIT, POWERED, TallHalf};
    let state = level.block(pos);
    let rules = level.rules;
    if rules.behaviour(state).press_ticks > 0 {
        // Neither the charge nor its shooter counts as the presser.
        let before = level
            .world_mut()
            .map(|world| world.blame(Default::default()));
        usable::press_button(level, pos, state, None);
        if let (Some(world), Some(before)) = (level.world_mut(), before) {
            world.blame(before);
        }
    } else if rules.behaviour(state).family == Family::Lever {
        usable::pull_lever(level, pos, state);
    } else if rules.behaviour(state).family == Family::Bell {
        glowberry_block_updates::block::vanilla::ring_bell(level, pos, state);
        level.emit_machine_event(pos, glowberry_data::game_event::BLOCK_CHANGE);
    } else if let Some(open) = state.get(OPEN) {
        if !opens_by_hand(state) || state.get(POWERED) == Some(true) {
            return;
        }
        let kind = if rules.behaviour(state).family == Family::Door
            && state.get(DOUBLE_BLOCK_HALF) == Some(TallHalf::Lower)
        {
            "door"
        } else if rules.behaviour(state).family == Family::Trapdoor {
            "trapdoor"
        } else if rules.behaviour(state).family == Family::FenceGate {
            "fence_gate"
        } else {
            return;
        };
        level.set_block(pos, set(state, OPEN, !open), flags::SEND);
        level.emit_machine_event(pos, redstone::swing_event(!open));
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
        interactions::snuff(level, pos, state, false);
    }
}

static HEART: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Heart,
    comparator_output: |level, pos, _, _| {
        level
            .world()
            .and_then(|world| world.hearts.iter().find(|heart| heart.pos == pos))
            .map_or(0, |heart| heart.signal)
    },
    ..Behaviour::PILLAR
};

/// Whether a projectile may break a block, checking the shooter's permissions
/// and `minecraft:projectiles_can_break_blocks`.
pub(in crate::block::vanilla) fn projectile_may_break(
    level: &BlockWorld<'_>,
    hit: crate::block::ProjectileHit,
) -> bool {
    hit.may_break
        && level.world().is_none_or(|w| {
            w.game_rules()
                .get_bool("minecraft:projectiles_can_break_blocks", true)
        })
}

/// Breaks a block struck by a projectile when allowed, dropping its loot with
/// an entity breaker so tables requiring `entity_properties` (e.g. chorus
/// flowers) drop their item. Says whether it broke.
pub(in crate::block::vanilla) fn break_by_projectile(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    hit: crate::block::ProjectileHit,
) -> bool {
    if !projectile_may_break(level, hit) {
        return false;
    }
    level.level_event(
        None,
        glowberry_protocol::packets::block::LevelEvent::DESTROY_BLOCK,
        pos,
        i32::from(state.id()),
    );
    level
        .effects
        .push(crate::block::Effect::EntityDrops { pos, state });
    level.clear_block(pos);
    true
}
