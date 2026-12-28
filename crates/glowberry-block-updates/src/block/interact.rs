use super::Host;
use glowberry_data::{Aabb, BlockId, BlockState, block, property::Direction};
use glowberry_protocol::{
    item::{Component, ComponentType, ItemStack},
    packets::block::{BlockHit, BlockPos},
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
    /// Blocks between the eyes and a block they can work.
    pub reach: f64,
    pub hungry: bool,
    /// Survival and creative players may place blocks and retune repeaters;
    /// adventure and spectator players may not.
    pub may_build: bool,
    /// Alive, allowed to build and not waiting on a teleport.
    pub can_edit: bool,
    /// May place, break and open command blocks and their like: in creative
    /// with permission level 2.
    pub operator: bool,
    /// Whether the client reads filtered sign text.
    pub text_filtering: bool,
}

impl Actor<'_> {
    pub fn award<W: Host>(&self, level: &mut BlockWorld<'_, W>, id: u16) {
        level.effects.push(super::Effect::AwardStat {
            entity_id: self.entity_id,
            family: glowberry_data::stat_type::CUSTOM,
            id,
        });
    }

    pub fn used<W: Host>(&self, level: &mut BlockWorld<'_, W>, item: &ItemStack) {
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
    /// player's eyes, with the extra block of slack vanilla's server allows.
    pub fn can_reach(&self, pos: BlockPos) -> bool {
        self.within_block_range(pos, 1.0)
    }

    pub fn within_block_range(&self, pos: BlockPos, slack: f64) -> bool {
        let reach = self.reach + slack;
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

impl<W: Host> BlockWorld<'_, W> {
    /// The simulator supplies the exact target and block (including wall
    /// variants). A refused click must never redirect to the next position.
    pub fn place_at(
        &mut self,
        actor: &Actor<'_>,
        pos: BlockPos,
        block: BlockId,
        configure: impl FnOnce(BlockState) -> Option<BlockState>,
    ) -> Option<()> {
        let item = actor.main_hand;
        let placement = match self.rules.item(item.item()) {
            ItemPlacement::None | ItemPlacement::Action(_) | ItemPlacement::OperatorOnly(_) => {
                return None;
            }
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
pub fn place_chosen<W: Host>(
    level: &mut BlockWorld<'_, W>,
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
pub fn choose_state<W: Host>(
    level: &BlockWorld<'_, W>,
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
        ItemPlacement::None | ItemPlacement::Action(_) | ItemPlacement::OnWater(_) => None,
        ItemPlacement::OperatorOnly(_) if !actor.operator => None,
        ItemPlacement::UprightOrWall {
            upright,
            wall,
            attachment,
        } => upright_or_wall(&context, upright, wall, attachment, stays)
            .filter(|&state| clear_of(state, pos, obstacles)),
        ItemPlacement::Block(block)
        | ItemPlacement::BlockAction(block, _)
        | ItemPlacement::TwoTall(block)
        | ItemPlacement::OperatorOnly(block) => {
            let behaviour = level.rules.behaviour(block.default_state());
            (behaviour.placement)(&context, block).filter(|&state| {
                stays(state)
                    && (behaviour.place_through_entities || clear_of(state, pos, obstacles))
            })
        }
    }?;
    Some((pos, state))
}

/// Picks the upright or the wall form by the directions the player looks
/// along, skipping the one straight away from the upright form's support,
/// and takes the first that can stay.
fn upright_or_wall<W: Host>(
    context: &Placing<'_, '_, W>,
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
    let origin = state.data().shape_origin([pos.x, pos.y, pos.z]);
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
fn apply_block_state_component<W: Host>(
    level: &mut BlockWorld<'_, W>,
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

pub fn builder(pos: BlockPos, hand: &ItemStack) -> Actor<'_> {
    static EMPTY: ItemStack = ItemStack::EMPTY;
    Actor {
        entity_id: 0,
        position: [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        ],
        yaw: 0.0,
        pitch: 0.0,
        sneaking: false,
        eye_height: 1.62,
        main_hand: hand,
        off_hand: &EMPTY,
        creative: true,
        reach: 5.0,
        hungry: false,
        may_build: true,
        can_edit: true,
        operator: false,
        text_filtering: false,
    }
}

impl<W: Host> BlockWorld<'_, W> {
    /// The redstone probe and the standalone simulator both use an empty hand.
    pub fn use_empty_hand(&mut self, pos: BlockPos) {
        let hand = ItemStack::EMPTY;
        let actor = builder(pos, &hand);
        let state = self.block(pos);
        (self.rules.interact(state))(self, pos, state, &actor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_offsets_change_whether_a_stalk_fits_beside_a_player() {
        for (x, z, clear) in [(0, 0, false), (7, 9, false), (-8, 3, true)] {
            let player = bounding_box([f64::from(x) + 0.2, 100., f64::from(z) + 0.5], 1.8);
            assert_eq!(
                clear_of(block::BAMBOO, BlockPos::new(x, 100, z), &[player]),
                clear
            );
        }
    }

    #[test]
    fn column_offsets_for_placement_match_vanilla() {
        let Some(file) = std::env::var_os("GLOWBERRY_OFFSET_TRACE") else {
            return;
        };
        let mut checked = 0;
        let mut pos = BlockPos::new(0, 100, 0);
        let mut state = block::AIR;
        for line in std::fs::read_to_string(file).unwrap().lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            match fields.as_slice() {
                ["block", name, x, z] => {
                    state = name.parse().unwrap();
                    pos = BlockPos::new(x.parse().unwrap(), 100, z.parse().unwrap());
                }
                ["point", u, clear, _] => {
                    let player = bounding_box(
                        [
                            f64::from(pos.x) + u.parse::<f64>().unwrap() - 0.3,
                            100.,
                            f64::from(pos.z) + 0.5,
                        ],
                        1.8,
                    );
                    assert_eq!(
                        clear_of(state, pos, &[player]),
                        *clear == "true",
                        "{state:?} {pos:?} {line}"
                    );
                    checked += 1;
                }
                _ => {}
            }
        }
        assert_eq!(checked, 125);
    }
}
