//! Using, placing and breaking blocks on behalf of a player.
pub use glowberry_block_updates::block::interact::{
    Actor, UseResult, bounding_box, choose_state, place_chosen,
};

use glowberry_data::{Aabb, BlockState, property::Direction};
use glowberry_protocol::{
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::block::{BlockHit, BlockPos, Hand, LevelEvent},
};

use super::{BlockWorld, ItemPlacement, Placing, relative};

/// A player right clicks a block. `obstacles` are the hitboxes of everyone a
/// new block mustn't overlap, the player's included.
pub fn use_item_on(
    level: &mut BlockWorld<'_>,
    actor: &Actor<'_>,
    item: &ItemStack,
    hand: Hand,
    hit: BlockHit,
    obstacles: &[Aabb],
) -> UseResult {
    // The clicked block reacts first (doors open, chests take the click),
    // unless the player sneaks holding something.
    let holding = !actor.main_hand.is_empty() || !actor.off_hand.is_empty();
    if !(actor.sneaking && holding) {
        let state = level.block(hit.pos);
        if (level.rules.behaviour(state).interact_item)(level, hit, state, actor, hand, item) {
            return UseResult::Done;
        }
        // Only a main-hand click tries the block's default action. An offhand
        // axe can scrape a door or revive a statue without opening or posing it.
        if hand == Hand::Main && (level.rules.interact(state))(level, hit.pos, state, actor) {
            return UseResult::DefaultAction;
        }
    }
    if item.is_empty() {
        return UseResult::Ignored;
    }
    if !actor.may_build
        && !level
            .world()
            .is_some_and(|world| crate::game::adventure::can_place(world, hit.pos, item))
    {
        return UseResult::Ignored;
    }
    let state = level.block(hit.pos);
    if let Some(result) = (level.behaviour(state).use_item)(level, hit.pos, state, item) {
        return result;
    }
    if item.item().name() == "minecraft:potion"
        && hit.face != Direction::Down
        && glowberry_data::tags::block::CONVERTIBLE_TO_MUD.contains(state.block().0)
        && crate::potion::is_water(item)
    {
        actor.used(level, item);
        level.set_block(hit.pos, glowberry_data::block::MUD, super::flags::DEFAULT);
        level.play_sound(None, hit.pos, "minecraft:item.bottle.empty", 1.0, 1.0);
        level.effects.push(super::Effect::ChangeHeldItem {
            entity_id: actor.entity_id,
            hand,
            change: super::HeldItemChange::Exchange {
                result: ItemStack::new(glowberry_data::GLASS_BOTTLE, 1, None),
                duplicate_in_creative: true,
            },
        });
        return UseResult::Done;
    }
    if let Some(result) = super::vanilla::use_tool(level, actor, item, hand, hit, state) {
        return result;
    }
    place(
        level,
        actor,
        item,
        hit,
        obstacles,
        level.rules.item(item.item()),
    )
}

pub fn place_on_water(
    level: &mut BlockWorld<'_>,
    actor: &Actor<'_>,
    item: &ItemStack,
    hit: BlockPos,
    obstacles: &[Aabb],
) -> UseResult {
    let ItemPlacement::OnWater(block) = level.rules.item(item.item()) else {
        return UseResult::Ignored;
    };
    let hit = BlockHit {
        pos: relative(hit, Direction::Up),
        face: Direction::Up,
        cursor: [0.5, 0.0, 0.5],
        inside: false,
        world_border: false,
    };
    if !Placing::new(level, actor, item, hit).into_clicked {
        return UseResult::Refused;
    }
    place(
        level,
        actor,
        item,
        hit,
        obstacles,
        ItemPlacement::Block(block),
    )
}

/// Puts a block item's block in the world, if it fits and can stay there.
fn place(
    level: &mut BlockWorld<'_>,
    actor: &Actor<'_>,
    item: &ItemStack,
    hit: BlockHit,
    obstacles: &[Aabb],
    placement: ItemPlacement,
) -> UseResult {
    let Some((pos, state)) = choose_state(level, actor, item, hit, placement, obstacles) else {
        return match placement {
            ItemPlacement::None | ItemPlacement::Action(_) | ItemPlacement::OnWater(_) => {
                UseResult::Ignored
            }
            _ => UseResult::Refused,
        };
    };
    if item.patch().is_some()
        && state.block().data().block_entity_type().is_some()
        && !super::placed::safe(item)
    {
        return UseResult::Refused;
    }
    let result = place_chosen(level, item, placement, pos, state);
    if matches!(result, UseResult::Placed(_)) {
        level.emit_game_event(pos, glowberry_data::game_event::BLOCK_PLACE, state);
    }
    // Powder snow plays its bucket sound during the inventory exchange.
    // A wet sponge may already be dry by the time placement finishes.
    let group = level.block(pos).block().data().sound_group();
    if matches!(result, UseResult::Placed(_))
        && item.item().name() != "minecraft:powder_snow_bucket"
        && let Some(sound) = group.place_sound
    {
        level.play_sound(
            Some(actor.entity_id),
            pos,
            sound.name(),
            (group.volume + 1.0) * 0.5,
            group.pitch * 0.8,
        );
    }
    result
}

/// Whether a creative player holding `item` breaks blocks at all. Weapons
/// such as swords, tridents and maces turn it off in their `tool` component.
pub fn breaks_in_creative(item: &ItemStack) -> bool {
    if item.is_empty() {
        return true;
    }
    let tool = ComponentType::from_name("minecraft:tool");
    match tool.and_then(|tool| item.patch()?.get(tool)) {
        // Removed from the stack: nothing stops the player.
        Some(None) => true,
        // `can_destroy_blocks_in_creative` is the record's fourth field.
        Some(Some(Component::Other(ComponentValue::Record(fields)))) => {
            !matches!(fields.get(3), Some(ComponentValue::Bool(false)))
        }
        _ => item.item().data().creative_breaking,
    }
}

/// Whether a player holding `item` may break blocks at all. Only creative
/// players are stopped, by weapons.
pub fn can_destroy(item: &ItemStack, creative: bool) -> bool {
    !creative || breaks_in_creative(item)
}

/// A player breaks the block at `pos`. Returns the block that was there and
/// whether it was still there to take away (breaking one half of a door can
/// take the other first), or `None` if the player may not break it, when
/// the caller resends the block so the client puts it back.
pub fn player_break(
    level: &mut BlockWorld<'_>,
    actor: &Actor<'_>,
    pos: BlockPos,
    predicted: bool,
) -> Option<(BlockState, bool)> {
    let state = level.block(pos);
    if !can_destroy(actor.main_hand, actor.creative)
        || !actor.creative && state.block().data().destroy_speed < 0.0
        || !actor.operator && level.rules.needs_operator(state)
    {
        return None;
    }
    (level.rules.behaviour(state).before_break)(level, pos, state, actor);
    let state = if state.block() == glowberry_data::block::DECORATED_POT.block()
        && glowberry_data::tags::item::BREAKS_DECORATED_POTS.contains(actor.main_hand.item().0)
        && !crate::enchantments::list(actor.main_hand, false)
            .iter()
            .any(|e| {
                glowberry_data::tags::enchantment::PREVENTS_DECORATED_POT_SHATTERING
                    .contains(e.id as u32)
            }) {
        state.with(glowberry_data::property::CRACKED, true).unwrap()
    } else {
        state
    };
    // The breaker's client shows its own effect.
    let id = i32::from(state.id());
    level.level_event(
        predicted.then_some(actor.entity_id),
        LevelEvent::DESTROY_BLOCK,
        pos,
        id,
    );
    let removed = level.clear_block(pos);
    if removed {
        level.emit_game_event(pos, glowberry_data::game_event::BLOCK_DESTROY, state);
    }
    if removed && !actor.creative {
        (level.rules.behaviour(state).after_break)(level, pos, state, actor);
    }
    Some((state, removed))
}
