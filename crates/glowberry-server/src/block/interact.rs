//! What a player's clicks do to blocks: using, placing and breaking.

use glowberry_data::{Aabb, BlockId, BlockState, block, property::Direction};
use glowberry_protocol::{
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::block::{BlockHit, BlockPos, Hand, LevelEvent},
};

use super::{BlockWorld, DirectionExt, ItemPlacement, Placing, level::flags, relative};

/// The player as block logic sees them.
pub struct Actor<'a> {
    pub entity_id: i32,
    /// Feet position.
    pub position: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    /// Holding sneak, which vanilla calls secondary use.
    pub sneaking: bool,
    pub eye_height: f32,
    pub main_hand: &'a ItemStack,
    pub off_hand: &'a ItemStack,
    /// Creative players reach further and break blocks outright.
    pub creative: bool,
    pub hungry: bool,
    /// Survival and creative players may place blocks and retune repeaters;
    /// adventure and spectator players may not.
    pub may_build: bool,
}

impl Actor<'_> {
    pub fn award(&self, level: &mut BlockWorld<'_>, id: u16) {
        level.effects.push(super::Effect::AwardStat {
            entity_id: self.entity_id,
            family: glowberry_data::stat_type::CUSTOM,
            id,
        });
    }

    pub fn used(&self, level: &mut BlockWorld<'_>, item: &ItemStack) {
        level.effects.push(super::Effect::AwardStat {
            entity_id: self.entity_id,
            family: glowberry_data::stat_type::USED,
            id: item.item().0,
        });
    }

    pub fn eye_position(&self) -> [f64; 3] {
        let [x, y, z] = self.position;
        [x, y + f64::from(self.eye_height), z]
    }

    /// Whether the nearest point of the block at `pos` is within reach of the
    /// player's eyes: 4.5 blocks, or 5 in creative, with the extra block of
    /// slack vanilla's server allows.
    pub fn can_reach(&self, pos: BlockPos) -> bool {
        self.within_block_range(pos, 1.0)
    }

    pub(crate) fn within_block_range(&self, pos: BlockPos, slack: f64) -> bool {
        let reach = if self.creative { 5.0 } else { 4.5 } + slack;
        let eye = self.eye_position();
        let min = [pos.x, pos.y, pos.z].map(f64::from);
        let distance_sq: f64 = (0..3)
            .map(|i| (min[i] - eye[i]).max(eye[i] - (min[i] + 1.0)).max(0.0))
            .map(|d| d * d)
            .sum();
        distance_sq < reach * reach
    }
}

pub fn bounding_box(position: [f64; 3], height: f32) -> Aabb {
    let half = f64::from(0.6f32) / 2.0;
    let [x, y, z] = position;
    Aabb {
        min: [x - half, y, z - half],
        max: [x + half, y + f64::from(height), z + half],
    }
}

/// What came of a right click on a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UseResult {
    /// Nothing happened; the client may try using the item in the air.
    Ignored,
    /// The click was refused.
    Refused,
    /// The block reacted to an item.
    Done,
    /// The block handled the click without the item, as doors and levers do.
    DefaultAction,
    /// Keep the actual target. Placing a block can also reshape its support.
    Placed(BlockPos),
    /// Durability cost of a successful use.
    WoreTool(u16),
    /// A block reaction wears the tool without awarding an item use.
    BlockWear(u16),
    /// A survival player used up one of the held items.
    Consumed,
}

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
    if !actor.may_build {
        // Adventure players can only place on blocks an item names; no item
        // names any yet.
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
    if let Some(result) = super::vanilla::use_tool(level, actor, item, hit, state) {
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
            ItemPlacement::None | ItemPlacement::OnWater(_) => UseResult::Ignored,
            _ => UseResult::Refused,
        };
    };
    let result = place_chosen(level, item, placement, pos, state);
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

#[cfg(feature = "block-updates")]
impl BlockWorld<'_> {
    /// The simulator supplies the exact target and block (including wall
    /// variants). A refused click must never redirect to the next position.
    pub(crate) fn place_at(
        &mut self,
        actor: &Actor<'_>,
        pos: BlockPos,
        block: BlockId,
        configure: impl FnOnce(BlockState) -> Option<BlockState>,
    ) -> Option<()> {
        let item = actor.main_hand;
        let placement = match self.rules.item(item.item()) {
            ItemPlacement::None | ItemPlacement::OperatorOnly(_) => return None,
            ItemPlacement::TwoTall(_) => ItemPlacement::TwoTall(block),
            _ => ItemPlacement::Block(block),
        };
        let hit = BlockHit {
            pos,
            face: Direction::Up,
            cursor: [0.5, 0.0, 0.5],
            inside: false,
            world_border: false,
        };
        let (target, chosen) = choose_state(self, actor, item, hit, placement, &[])?;
        if target != pos {
            return None;
        }
        let state = configure(chosen)?;
        if state != chosen && !(self.rules.behaviour(state).supported)(self, pos, state) {
            return None;
        }
        (place_chosen(self, item, placement, pos, state) == UseResult::Placed(pos)).then_some(())
    }
}

/// Complete a placement once the target and its supported state are known.
pub(super) fn place_chosen(
    level: &mut BlockWorld<'_>,
    item: &ItemStack,
    placement: ItemPlacement,
    pos: BlockPos,
    state: BlockState,
) -> UseResult {
    if let ItemPlacement::TwoTall(_) = placement {
        // Make room for the upper half without disturbing the neighbours.
        let above = relative(pos, Direction::Up);
        let room = if level.is_water(above) {
            block::WATER
        } else {
            block::AIR
        };
        level.set_block(above, room, flags::DEFAULT | flags::NO_RESHAPE);
    }
    if !level.set_block(pos, state, flags::DEFAULT) {
        return UseResult::Refused;
    }
    // A neighbour may have broken the new block straight away.
    let placed = level.block(pos);
    if placed.block() == state.block() {
        let placed = apply_block_state_component(level, pos, item, placed);
        (level.rules.behaviour(placed).after_place)(level, pos, placed);
    }
    UseResult::Placed(pos)
}

/// Where the block goes and in what state, or `None` if it can't go anywhere.
fn choose_state(
    level: &BlockWorld<'_>,
    actor: &Actor<'_>,
    item: &ItemStack,
    hit: BlockHit,
    placement: ItemPlacement,
    obstacles: &[Aabb],
) -> Option<(BlockPos, BlockState)> {
    let context = Placing::new(level, actor, item, hit);
    if !context.fits() {
        return None;
    }
    let pos = context.pos();
    let stays = |state: BlockState| (level.rules.behaviour(state).supported)(level, pos, state);
    let state = match placement {
        ItemPlacement::None | ItemPlacement::OnWater(_) => None,
        // Glowberry has no operators yet, so nobody may place these.
        ItemPlacement::OperatorOnly(_) => None,
        ItemPlacement::UprightOrWall {
            upright,
            wall,
            attachment,
        } => upright_or_wall(&context, upright, wall, attachment, stays)
            .filter(|&state| clear_of(state, pos, obstacles)),
        ItemPlacement::Block(block) | ItemPlacement::TwoTall(block) => {
            (level.rules.behaviour(block.default_state()).placement)(&context, block)
                .filter(|&state| stays(state) && clear_of(state, pos, obstacles))
        }
    }?;
    Some((pos, state))
}

/// Picks the upright or the wall form by the directions the player looks
/// along, skipping the one straight away from the upright form's support,
/// and takes the first that can stay.
fn upright_or_wall(
    context: &Placing<'_, '_>,
    upright: BlockId,
    wall: BlockId,
    attachment: Direction,
    stays: impl Fn(BlockState) -> bool,
) -> Option<BlockState> {
    let rules = context.level.rules;
    let on_wall = (rules.behaviour(wall.default_state()).placement)(context, wall);
    context
        .look_order()
        .into_iter()
        .filter(|&direction| direction != attachment.opposite())
        .filter_map(|direction| match direction == attachment {
            true => (rules.behaviour(upright.default_state()).placement)(context, upright),
            false => on_wall,
        })
        .find(|&state| stays(state))
}

/// Whether the block's collision shape at `pos` stays clear of every obstacle.
fn clear_of(state: BlockState, pos: BlockPos, obstacles: &[Aabb]) -> bool {
    let origin = [pos.x, pos.y, pos.z].map(f64::from);
    let overlaps = |b: &Aabb, o: &Aabb| {
        (0..3).all(|i| b.min[i] + origin[i] < o.max[i] && b.max[i] + origin[i] > o.min[i])
    };
    let boxes = state.data().collision.boxes();
    !boxes
        .iter()
        .any(|b| obstacles.iter().any(|o| overlaps(b, o)))
}

/// The stack's `block_state` component overrides properties of the placed
/// block. Unknown properties and values are ignored.
fn apply_block_state_component(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    item: &ItemStack,
    placed: BlockState,
) -> BlockState {
    let kind = ComponentType::from_name("minecraft:block_state");
    let properties = match kind.and_then(|kind| item.patch()?.get(kind)) {
        Some(Some(Component::BlockState(properties))) => properties,
        _ => return placed,
    };
    let modified = properties.iter().fold(placed, |state, property| {
        state
            .with_str(&property.name, &property.value)
            .unwrap_or(state)
    });
    if modified != placed {
        level.set_block(pos, modified, flags::SEND);
    }
    modified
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
    // Command, structure and jigsaw blocks need an operator, and there are none.
    if !can_destroy(actor.main_hand, actor.creative)
        || !actor.creative && state.block().data().destroy_speed < 0.0
        || level.rules.needs_operator(state)
    {
        return None;
    }
    (level.rules.behaviour(state).before_break)(level, pos, state, actor);
    // The breaker's client shows its own effect.
    let id = i32::from(state.id());
    level.level_event(
        predicted.then_some(actor.entity_id),
        LevelEvent::DESTROY_BLOCK,
        pos,
        id,
    );
    let removed = level.clear_block(pos);
    if removed && !actor.creative {
        (level.rules.behaviour(state).after_break)(level, pos, state, actor);
    }
    Some((state, removed))
}
