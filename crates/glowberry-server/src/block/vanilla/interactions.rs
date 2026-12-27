//! Block clicks happen before the tool gets a turn. A secondary click
//! with either hand occupied goes straight to the tool.

use glowberry_data::{
    BlockId, BlockState, ItemId, SoundEventId, SyncedRegistry, block,
    property::{AGE, BITES, Direction, FACING, LIT, WATERLOGGED},
    recipes::{CookingKind, find_cooking_recipe},
    tags, transform,
};
use glowberry_protocol::{
    item::{Component, ComponentValue, ItemStack},
    packets::block::{BlockHit, BlockPos, Hand, LevelEvent, Sound},
};
use smallvec::SmallVec;

use super::{Actor, Behaviour, BlockWorld, ItemPlacement, UseResult, flags, has, relative, set};
use crate::game::tables::Stage;
use crate::{
    block::{DirectionExt, Effect, HeldItemChange, horizontal_facing},
    block_entity::BlockEntityData,
    entity::mob::{MobRegistry, vanilla::aquatic},
};

fn consume(level: &mut BlockWorld<'_>, actor: &Actor<'_>, hand: Hand, item: &ItemStack) {
    if !actor.creative {
        level.effects.push(Effect::ChangeHeldItem {
            entity_id: actor.entity_id,
            hand,
            change: HeldItemChange::Replace(item.with_count(item.count() - 1)),
        });
    }
}

pub(super) fn cake(
    level: &mut BlockWorld<'_>,
    hit: BlockHit,
    state: BlockState,
    actor: &Actor<'_>,
    hand: Hand,
    item: &ItemStack,
) -> bool {
    let pos = hit.pos;
    let bites = state.get(BITES);
    if bites == Some(0)
        && tags::item::CANDLES.contains(item.item().0)
        && let Some(cake) = BlockId::from_name(&format!("{}_cake", item.item().name()))
    {
        level.play_sound(
            Some(actor.entity_id),
            pos,
            "minecraft:block.cake.add_candle",
            1.0,
            1.0,
        );
        actor.used(level, item);
        level.set_block(pos, cake.default_state(), flags::DEFAULT);
        level.emit_game_event(
            pos,
            glowberry_data::game_event::BLOCK_CHANGE,
            cake.default_state(),
        );
        consume(level, actor, hand, item);
        return true;
    }
    if bites.is_none() {
        if matches!(
            item.item().name(),
            "minecraft:flint_and_steel" | "minecraft:fire_charge"
        ) {
            return false;
        }
        if item.is_empty()
            && actor.may_build
            && hit.cursor[1] > 0.5
            && snuff(level, pos, state, true)
        {
            return true;
        }
    }
    if hand != Hand::Main || !(actor.hungry || actor.creative) {
        return false;
    }
    level.effects.push(Effect::EatCake {
        entity_id: actor.entity_id,
    });
    let next = match bites {
        Some(6) => block::AIR,
        n => set(block::CAKE, BITES, n.unwrap_or(0) + 1),
    };
    level.emit_game_event(pos, glowberry_data::game_event::EAT, state);
    level.set_block(pos, next, flags::DEFAULT);
    if next == block::AIR {
        level.emit_game_event(pos, glowberry_data::game_event::BLOCK_DESTROY, state);
    }
    if bites.is_none() {
        level.effects.push(Effect::Drops { pos, state });
    }
    true
}

pub use glowberry_block_updates::block::fluid::{snuff, waterlog};
pub(crate) fn lightable(state: BlockState) -> bool {
    state.get(LIT) == Some(false)
        && state.get(WATERLOGGED) != Some(true)
        && (has(tags::block::CANDLES, state)
            || has(tags::block::CANDLE_CAKES, state)
            || has(tags::block::CAMPFIRES, state))
}

/// A splash or a shovel puts out a fire without filling the block.
pub(crate) fn douse(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, by_hand: bool) {
    if !has(tags::block::CAMPFIRES, state) {
        snuff(level, pos, state, by_hand);
        return;
    }
    level.level_event(None, 1009, pos, 0);
    level.set_block(pos, set(state, LIT, false), flags::DEFAULT);
    let event = glowberry_data::game_event::BLOCK_CHANGE;
    if by_hand {
        level.emit_game_event(pos, event, state);
    } else {
        level.emit_machine_event(pos, event);
    }
}

pub(super) fn cook(
    level: &mut BlockWorld<'_>,
    hit: BlockHit,
    state: BlockState,
    actor: &Actor<'_>,
    hand: Hand,
    item: &ItemStack,
) -> bool {
    if item.is_empty() {
        return false;
    }
    let Some(recipe) = find_cooking_recipe(CookingKind::Campfire, item.item()) else {
        return false;
    };
    let Some(world) = level.world_mut() else {
        return false;
    };
    let pos = hit.pos;
    let free = match world.block_entity(pos).map(|be| &be.data) {
        Some(BlockEntityData::Campfire(fire)) => fire.items.iter().position(ItemStack::is_empty),
        // Older saves can lack the block entity. Register its ticker on first use.
        None => {
            world.set_block_entity(pos, BlockEntityData::Campfire(Box::default()));
            Some(0)
        }
        Some(_) => return false,
    };
    // A full fire still takes a food click, so the player doesn't eat it.
    if let Some(slot) = free {
        let BlockEntityData::Campfire(fire) = &mut world.block_entity_mut(pos).unwrap().data else {
            unreachable!()
        };
        fire.insert(slot, item, recipe);
        actor.award(level, glowberry_data::custom_stat::INTERACT_WITH_CAMPFIRE);
        level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, state);
        level.sync_block_entity(pos);
        consume(level, actor, hand, item);
    }
    true
}

fn plant_name(name: &str) -> &str {
    match name {
        "azalea_bush" => "azalea",
        "flowering_azalea_bush" => "flowering_azalea",
        other => other,
    }
}

pub(super) static POT: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Pot,
    interact_item: |level, hit, state, actor, hand, item| {
        let held = item.item().name().trim_start_matches("minecraft:");
        let plant = tags::block::FLOWER_POTS
            .ids()
            .iter()
            .map(|&id| BlockId(id))
            .find(|pot| {
                pot.name()
                    .strip_prefix("minecraft:potted_")
                    .is_some_and(|n| plant_name(n) == held)
            });
        let empty = state == block::FLOWER_POT;
        if let Some(plant) = plant {
            if empty {
                actor.award(level, glowberry_data::custom_stat::POT_FLOWER);
                level.set_block(hit.pos, plant.default_state(), flags::DEFAULT);
                consume(level, actor, hand, item);
                level.emit_game_event(
                    hit.pos,
                    glowberry_data::game_event::BLOCK_CHANGE,
                    plant.default_state(),
                );
            }
        } else if !empty
            && hand == Hand::Main
            && let Some(name) = state.block().name().strip_prefix("minecraft:potted_")
            && let Some(plant) = ItemId::from_name(plant_name(name))
        {
            level.set_block(hit.pos, block::FLOWER_POT, flags::DEFAULT);
            level.emit_game_event(
                hit.pos,
                glowberry_data::game_event::BLOCK_CHANGE,
                block::FLOWER_POT,
            );
            level.effects.push(Effect::ChangeHeldItem {
                entity_id: actor.entity_id,
                hand,
                change: HeldItemChange::Give(ItemStack::new(plant, 1, None)),
            });
        }
        true
    },
    ..Behaviour::DEFAULT
};

pub(crate) fn light_ore(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    if state.get(LIT) == Some(false) {
        level.set_block(pos, set(state, LIT, true), flags::DEFAULT);
    }
}

pub(crate) static ORE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Ore,
    attack: light_ore,
    interact_item: |level, hit, state, actor, _, item| {
        light_ore(level, hit.pos, state);
        // A block item can still be placed against the ore.
        matches!(
            level.rules.item(item.item()),
            ItemPlacement::None | ItemPlacement::Action(_)
        ) || !super::Placing::new(level, actor, item, hit).fits()
    },
    random_tick: |level, pos, state, _| {
        level.set_block(pos, set(state, LIT, false), flags::DEFAULT);
    },
    ..Behaviour::DEFAULT
};

/// Honeycomb has no default component. Its built-in use plays the wax
/// sound after each event, while component uses play once before the events.
pub(super) fn transform_block(
    level: &mut BlockWorld<'_>,
    actor: Option<&Actor<'_>>,
    item: &ItemStack,
    hit: BlockHit,
    state: BlockState,
    id: u32,
    honeycomb: bool,
) -> Option<UseResult> {
    let pos = hit.pos;
    let action = transform::find(id, state, hit.face, || {
        level.block(relative(pos, Direction::Up))
    })?;
    let next = if action.reshape {
        level.shaped_by_neighbours(pos, action.state)
    } else {
        action.state
    };
    if !action.loot.is_empty() {
        for stack in harvested(level, pos, item, action.loot) {
            level.effects.push(Effect::FaceDrop {
                pos,
                facing: hit.face,
                stack,
            });
        }
    }
    level.set_block(pos, next, flags::DEFAULT);
    level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, next);
    let except = actor.map(|a| a.entity_id);
    if !honeycomb {
        level.play_sound(except, pos, action.sound.name(), 1.0, 1.0);
    }
    let partner = if action.pair {
        let (right, left) = crate::container::resolve_chest_pair(pos, |at| level.block(at));
        left.map(|left| if pos == right { left } else { right })
    } else {
        None
    };
    for at in std::iter::once(pos).chain(partner) {
        if action.event != 0 {
            level.level_event(except, action.event.into(), at, 0);
        }
        if honeycomb {
            level.play_sound(except, pos, action.sound.name(), 1.0, 1.0);
        }
    }
    let damageable = item
        .integer_component(
            "minecraft:max_damage",
            item.item().max_damage().map(i32::from),
        )
        .is_some();
    Some(if damageable {
        UseResult::WoreTool(action.damage)
    } else if action.consume {
        UseResult::Consumed
    } else {
        UseResult::WoreTool(0)
    })
}

fn transformer(item: &ItemStack) -> Option<(u32, bool)> {
    if item.item().name() == "minecraft:honeycomb" {
        return Some((
            SyncedRegistry::get(transform::KEY)?.id_of("minecraft:honeycomb")?,
            true,
        ));
    }
    match crate::enchantments::component(item, transform::KEY) {
        Some(Some(Component::Other(ComponentValue::VarInt(id)))) => {
            Some(((*id).try_into().ok()?, false))
        }
        Some(_) => None,
        None => Some((transform::default_id(item.item())?, false)),
    }
}

pub(super) fn tool(
    level: &mut BlockWorld<'_>,
    actor: &Actor<'_>,
    item: &ItemStack,
    hand: Hand,
    hit: BlockHit,
    state: BlockState,
) -> Option<UseResult> {
    let pos = hit.pos;
    // These are block reactions, independent of the tool's transformer.
    if !actor.sneaking {
        if state.get(LIT) == Some(true)
            && has(tags::block::CAMPFIRES, state)
            && tags::item::SHOVELS.contains(item.item().0)
        {
            douse(level, pos, state, true);
            return Some(UseResult::BlockWear(1));
        }
        if state.block() == block::COPPER_GOLEM_STATUE.block()
            && tags::item::AXES.contains(item.item().0)
        {
            level.effects.push(Effect::CopperGolem { pos });
            return Some(UseResult::BlockWear(1));
        }
    }
    if let Some((id, honeycomb)) = transformer(item)
        && (honeycomb
            || hand == Hand::Off
            || actor.sneaking
            || !crate::game::can_block(actor.off_hand))
        && let Some(result) = transform_block(level, Some(actor), item, hit, state, id, honeycomb)
    {
        return Some(result);
    }
    if item.item().name() == "minecraft:shears" {
        if state == block::PUMPKIN && !actor.sneaking {
            let facing = if hit.face.is_horizontal() {
                hit.face
            } else {
                horizontal_facing(actor.yaw).opposite()
            };
            level.play_sound(None, pos, "minecraft:block.pumpkin.carve", 1.0, 1.0);
            for stack in harvested(level, pos, item, "minecraft:carve/pumpkin") {
                level
                    .effects
                    .push(Effect::CarvedDrop { pos, facing, stack });
            }
            level.set_block(
                pos,
                set(block::CARVED_PUMPKIN, FACING, facing),
                flags::DEFAULT,
            );
            level.emit_game_event(pos, glowberry_data::game_event::SHEAR, state);
        } else if matches!(
            state.block().name(),
            "minecraft:kelp"
                | "minecraft:twisting_vines"
                | "minecraft:weeping_vines"
                | "minecraft:cave_vines"
        ) && state.get(AGE)? < 25
        {
            level.play_sound(
                Some(actor.entity_id),
                pos,
                "minecraft:block.growing_plant.crop",
                1.0,
                1.0,
            );
            let cut = set(state, AGE, 25);
            level.set_block(pos, cut, flags::DEFAULT);
            level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, cut);
        } else {
            return None;
        }
        return Some(UseResult::WoreTool(1));
    }
    None
}

/// Roll the interaction table against the original block, before the
/// harvested state replaces it. Keep the two berry pools separate.
pub(super) fn harvest(level: &mut BlockWorld<'_>, pos: BlockPos, tool: &ItemStack, table: &str) {
    let stacks = harvested(level, pos, tool, table);
    level.effects.extend(
        stacks
            .into_iter()
            .map(|stack| Effect::DropItem { pos, stack }),
    );
}

/// The same roll, for whoever has a use for it other than dropping it.
pub(super) fn harvested(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    tool: &ItemStack,
    table: &str,
) -> SmallVec<[ItemStack; 2]> {
    let state = level.block(pos);
    let Some(world) = level.world_mut() else {
        return SmallVec::new();
    };
    if !world.game_rules().get_bool("minecraft:block_drops", true) {
        return SmallVec::new();
    }
    let mut rng = crate::loot::Draw::new(world, table);
    let stacks = crate::loot::interaction_drops(
        table,
        &crate::loot::Breaking {
            state,
            pos,
            tool,
            metadata: None,
            breaker: true,
            luck: 0.0,
            explosion_radius: None,
            block_at: &|at| world.block(at),
            stage: Stage::block(world, None),
        },
        &mut rng,
    );
    rng.commit(world, table);
    stacks
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bucket {
    Empty,
    Water,
    Lava,
    Animal(&'static aquatic::Bucket),
}

impl Bucket {
    pub(crate) fn from_item(item: ItemId, mobs: &MobRegistry) -> Option<Self> {
        Some(match item.name() {
            "minecraft:bucket" => Self::Empty,
            "minecraft:water_bucket" => Self::Water,
            "minecraft:lava_bucket" => Self::Lava,
            _ => Self::Animal(mobs.bucket(item)?.1),
        })
    }
}

pub(crate) fn pick_up(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
) -> Option<(ItemStack, &'static str)> {
    let state = level.block(pos);
    let powder_snow = state == block::POWDER_SNOW;
    let dry = state
        .with(WATERLOGGED, false)
        .filter(|&after| after != state);
    let water_source = state == block::WATER || crate::block::bubble::drag(state).is_some();
    let (item, sound) = if water_source || dry.is_some() {
        ("minecraft:water_bucket", "minecraft:item.bucket.fill")
    } else if state == block::LAVA {
        ("minecraft:lava_bucket", "minecraft:item.bucket.fill_lava")
    } else if powder_snow {
        (
            "minecraft:powder_snow_bucket",
            "minecraft:item.bucket.fill_powder_snow",
        )
    } else {
        return None;
    };
    if !level.set_block(pos, dry.unwrap_or(block::AIR), flags::DEFAULT) {
        return None;
    }
    if powder_snow {
        level.level_event(None, LevelEvent::DESTROY_BLOCK, pos, i32::from(state.id()));
    } else if let Some(dry) = dry
        && !(level.rules.behaviour(dry).supported)(level, pos, dry)
    {
        level.set_block(pos, block::AIR, flags::DEFAULT);
        level.level_event(None, LevelEvent::DESTROY_BLOCK, pos, i32::from(dry.id()));
        level.effects.push(Effect::Drops { pos, state: dry });
    }
    Some((
        ItemStack::new(ItemId::from_name(item).unwrap(), 1, None),
        sound,
    ))
}

/// A blocked pour keeps its contents. Evaporation still empties the bucket
/// and releases any animal at the chosen position.
pub(crate) fn pour_at(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    bucket: Bucket,
    except: Option<i32>,
) -> Option<BlockPos> {
    const NEUTRAL: i32 = 6;
    if let Bucket::Animal(kind) = bucket
        && !kind.wet
    {
        if level.block(pos) == block::VOID_AIR {
            return None;
        }
        level.emit_game_event(
            pos,
            glowberry_data::game_event::ENTITY_PLACE,
            level.block(pos),
        );
        if let Some(sound) = SoundEventId::from_name(kind.empty) {
            let centre = [pos.x, pos.y, pos.z].map(|v| f64::from(v) + 0.5);
            level.play_sound_at(except, centre, sound, NEUTRAL, 1., 1.);
        }
        return Some(pos);
    }
    let (source, empty) = match bucket {
        Bucket::Water => (block::WATER, "minecraft:item.bucket.empty"),
        Bucket::Lava => (block::LAVA, "minecraft:item.bucket.empty_lava"),
        Bucket::Animal(kind) => (block::WATER, kind.empty),
        Bucket::Empty => return None,
    };
    let old = level.block(pos);
    if old == block::VOID_AIR {
        return None;
    }
    let wet = (source == block::WATER)
        .then(|| old.with(WATERLOGGED, true))
        .flatten();
    if wet.is_none()
        && !old.data().is_air()
        && !old.data().is_replaceable()
        && level.rules.counts_as_solid(old)
    {
        return None;
    }
    let evaporates = source == block::WATER && level.blocks().water_evaporates();
    if evaporates {
        use glowberry_terrain::random::Rng as _;
        let pitch = level
            .block_random()
            .map_or(2.6, |rng| 2.6 + (rng.next_float() - rng.next_float()) * 0.8);
        level.play_sound(except, pos, "minecraft:block.fire.extinguish", 0.5, pitch);
        level.effects.push(Effect::Evaporation(pos));
    } else {
        if let Some(next) = wet {
            if old != next {
                waterlog(level, pos, next);
            }
        } else if old != source {
            replace_with_fluid(level, pos, old, source)?;
        }
        let category = if matches!(bucket, Bucket::Animal(_)) {
            NEUTRAL
        } else {
            Sound::BLOCKS
        };
        let sound = SoundEventId::from_name(empty).expect("registered bucket sound");
        let centre = [pos.x, pos.y, pos.z].map(|v| f64::from(v) + 0.5);
        level.play_sound_at(except, centre, sound, category, 1., 1.);
    }
    if let Bucket::Animal(kind) = bucket {
        let name = if evaporates {
            kind.dry_release
        } else {
            kind.release
        };
        if let Some(sound) = SoundEventId::from_name(name) {
            // Ambient pitch belongs to the animal, independent of block ticks.
            let mut rng = crate::rng::new();
            let pitch = 1. + (rng.next_f32() - rng.next_f32()) * 0.2;
            let feet = [
                f64::from(pos.x) + 0.5,
                f64::from(pos.y),
                f64::from(pos.z) + 0.5,
            ];
            level.play_sound_at(None, feet, sound, NEUTRAL, 1., pitch);
        }
    }
    level.emit_game_event(
        pos,
        glowberry_data::game_event::FLUID_PLACE,
        level.block(pos),
    );
    Some(pos)
}

fn replace_with_fluid(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    old: BlockState,
    source: BlockState,
) -> Option<()> {
    if !old.data().is_air() && old.data().fluid.is_empty() {
        level.effects.push(Effect::Drops { pos, state: old });
        if !level.rules.is_fire(old) {
            level.level_event(
                None,
                glowberry_protocol::packets::block::LevelEvent::DESTROY_BLOCK,
                pos,
                i32::from(old.id()),
            );
        }
        level.set_block(pos, block::AIR, flags::DEFAULT);
    }
    level.set_block(pos, source, flags::DEFAULT).then_some(())
}
