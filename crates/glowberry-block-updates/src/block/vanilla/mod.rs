//! Shared placement, support and connection rules for vanilla blocks.
mod attached;
pub use attached::ring_bell;
pub mod attachments;
mod berries;
pub mod command;
pub mod compost;
mod connecting;
mod copper;
mod coral;
mod dragon_egg;
mod dried_ghast;
mod end_portal;
mod family;
pub use family::{Family, family};
pub mod fire;
pub mod frame;
mod ice;
pub mod lectern;
pub mod plants;
mod simple;
mod sniffer_egg;
pub use simple::snow_rests_on;
mod sponge;
pub mod spring;
pub mod structure;
mod tall;
use super::flags;

fn direction_id(direction: Direction) -> u8 {
    crate::DIRECTION_IDS
        .iter()
        .position(|&d| d == direction)
        .unwrap_or(0) as u8
}

pub fn has(tag: glowberry_data::TagKey, state: BlockState) -> bool {
    tag.contains(state.block().0)
}
pub mod gravity;
pub mod rails;
pub mod redstone;
use super::{
    Behaviour, BlockWorld, DirectionExt, HORIZONTAL, Host, ItemAction, ItemPlacement,
    NeighbourChange, Placing, Support, SupportShape, relative, table::Streams,
};
use glowberry_data::{
    Aabb, BlockId, BlockState, ItemId, Property, PropertyValue, block,
    property::{
        DOUBLE_BLOCK_HALF, Direction, FACE, FACING, Face, LAYERS, OPEN, ROTATION, WATERLOGGED,
    },
};
use glowberry_protocol::packets::block::BlockPos;
impl<W: Host> Behaviour<W> {
    pub const LIVE: Self = Self {
        generation: Some(&Self::DEFAULT),
        ..Self::DEFAULT
    };
}
pub fn set<T: PropertyValue>(state: BlockState, property: Property<T>, value: T) -> BlockState {
    state.with(property, value).unwrap_or(state)
}

/// Sets `waterlogged` from the target position, if the block has it.
pub fn waterlog<W: Host>(context: &Placing<'_, '_, W>, state: BlockState) -> BlockState {
    set(state, WATERLOGGED, context.in_water())
}

/// Air if `survives` is false, which breaks the block.
pub fn unless(survives: bool, state: BlockState) -> BlockState {
    if survives {
        state
    } else {
        glowberry_data::block::AIR
    }
}

pub fn survives<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    (level.rules.behaviour(state).supported)(level, pos, state)
}

/// Air when the block can't survive and the update came from `from`, the
/// neighbour it hangs on.
pub fn drop_if_unsupported<W: Host>(
    level: &BlockWorld<'_, W>,
    update: &NeighbourChange,
    from: Direction,
) -> BlockState {
    let keep = update.direction != from || survives(level, update.pos, update.state);
    unless(keep, update.state)
}

/// The first horizontal direction the player looks along whose opposite
/// facing survives: how wall torches, wall signs and the like pick a wall.
pub fn wall_facing<W: Host>(
    context: &Placing<'_, '_, W>,
    state: BlockState,
    accept: impl Fn(Direction, BlockState) -> bool,
) -> Option<BlockState> {
    context
        .look_order()
        .into_iter()
        .filter(|direction| direction.is_horizontal())
        .map(|direction| (direction, set(state, FACING, direction.opposite())))
        .find(|&(direction, state)| accept(direction, state))
        .map(|(_, state)| state)
}

/// The face behind a wall-mounted block: the block it hangs on.
pub fn behind<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
) -> (BlockState, Direction) {
    let facing = state.get(FACING).unwrap_or(Direction::North);
    (level.block(relative(pos, facing.opposite())), facing)
}

impl<W: Host> Behaviour<W> {
    /// Torches: stand on the centre of the block below.
    pub const TORCH: Self = Behaviour {
        supported: |level, pos, _| {
            let below = level.block(relative(pos, Direction::Down));
            level
                .rules
                .face_supports(below, Direction::Up, Support::Centre)
        },
        reshape: |level, update| drop_if_unsupported(level, &update, Direction::Down),
        ..Behaviour::DEFAULT
    };

    /// Wall torches of every kind: against a sturdy wall.
    pub const WALL_TORCH: Self = Behaviour {
        placement: |context, block| {
            wall_facing(context, block.default_state(), |_, state| {
                survives(context.level, context.pos(), state)
            })
        },
        supported: |level, pos, state| {
            let (behind, facing) = behind(level, pos, state);
            level.rules.face_supports(behind, facing, Support::Full)
        },
        reshape: |level, update| {
            let facing = update.state.get(FACING).unwrap_or(Direction::North);
            drop_if_unsupported(level, &update, facing.opposite())
        },
        ..Behaviour::DEFAULT
    };
}

/// The direction from a face-attached block to what holds it up.
pub fn holder_direction(state: BlockState) -> Direction {
    match state.get(FACE) {
        Some(Face::Floor) => Direction::Down,
        Some(Face::Ceiling) => Direction::Up,
        _ => state.get(FACING).unwrap_or(Direction::North).opposite(),
    }
}
/// Buttons, levers and grindstones: the first
/// direction the player looks along where the block survives.
pub fn mounted_placement<W: Host>(
    context: &Placing<'_, '_, W>,
    block: BlockId,
) -> Option<BlockState> {
    let state = block.default_state();
    context
        .look_order()
        .into_iter()
        .map(|direction| match direction {
            Direction::Up | Direction::Down => {
                let face = if direction == Direction::Up {
                    Face::Ceiling
                } else {
                    Face::Floor
                };
                set(set(state, FACE, face), FACING, context.look_horizontal())
            }
            _ => set(set(state, FACE, Face::Wall), FACING, direction.opposite()),
        })
        .find(|&state| survives(context.level, context.pos(), state))
}

impl<W: Host> Behaviour<W> {
    /// Buttons and levers: on the floor, the ceiling or a wall, wherever the
    /// player looks first and something sturdy holds them.
    pub const MOUNTED_BASE: Self = Behaviour {
        placement: mounted_placement,
        supported: |level, pos, state| {
            let towards = holder_direction(state);
            let holder = level.block(relative(pos, towards));
            level
                .rules
                .face_supports(holder, towards.opposite(), Support::Full)
        },
        reshape: |level, update| {
            let towards = holder_direction(update.state);
            drop_if_unsupported(level, &update, towards)
        },
        ..Behaviour::DEFAULT
    };

    /// Dispensers, droppers, pistons and barrels: face the player in 3D.
    pub const LOOKING_AWAY: Self = Behaviour {
        placement: |context, block| {
            let facing = context.look_nearest().opposite();
            Some(waterlog(
                context,
                set(block.default_state(), FACING, facing),
            ))
        },
        ..Behaviour::DEFAULT
    };

    /// Observers: face where the player looks, so its face watches the far side.
    pub const LOOKING: Self = Behaviour {
        placement: |context, block| {
            let facing = context.look_nearest();
            Some(set(block.default_state(), FACING, facing))
        },
        ..Behaviour::DEFAULT
    };

    /// Shulker boxes, end rods and lightning rods: point out of the clicked face.
    /// End rods flip to stack on an end rod that points the same way.
    pub const CLICKED_FACE: Self = Behaviour {
        placement: |context, block| {
            let face = context.face();
            let behind = context.block(relative(context.pos(), face.opposite()));
            let facing = if behind.block() == block
                && behind.get(FACING) == Some(face)
                && block.name() == "minecraft:end_rod"
            {
                face.opposite()
            } else {
                face
            };
            Some(waterlog(
                context,
                set(block.default_state(), FACING, facing),
            ))
        },
        ..Behaviour::DEFAULT
    };
}
/// Whether the block below has a top that rails and repeaters can stand on.
fn firm_below<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> bool {
    let below = level.block(relative(pos, Direction::Down));
    level
        .rules
        .face_supports(below, Direction::Up, Support::Rim)
}

/// Lose the block when what is under it no longer holds it. Vanilla checks
/// on any neighbour's change, not only the block below's.
fn drop_unless_firm<W: Host>(level: &BlockWorld<'_, W>, update: NeighbourChange) -> BlockState {
    unless(firm_below(level, update.pos), update.state)
}

impl<W: Host> Behaviour<W> {
    pub const GENERATION_FIRM: Self = Behaviour {
        reshape: drop_unless_firm,
        ..Behaviour::DEFAULT
    };

    /// Repeaters and comparators face away from the player, on a firm top.
    pub const DIODE: Self = Behaviour {
        placement: |context, block| {
            Some(set(
                block.default_state(),
                FACING,
                context.look_horizontal().opposite(),
            ))
        },
        supported: |level, pos, _| firm_below(level, pos),
        neighbour_changed: |level, pos, _| {
            if !firm_below(level, pos) {
                level.remove_unsupported(pos);
            }
        },
        generation: Some(&Self::GENERATION_FIRM),
        ..Behaviour::DEFAULT
    };
}
pub fn holds<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    towards: Direction,
    support: Support,
) -> bool {
    level.rules.face_supports(
        level.block(relative(pos, towards)),
        towards.opposite(),
        support,
    )
}

pub fn reshape_unsupported<W: Host>(
    level: &BlockWorld<'_, W>,
    change: NeighbourChange,
) -> BlockState {
    unless(survives(level, change.pos, change.state), change.state)
}

pub fn face_name(face: Direction) -> &'static str {
    match face {
        Direction::Down => "down",
        Direction::Up => "up",
        Direction::North => "north",
        Direction::South => "south",
        Direction::West => "west",
        Direction::East => "east",
    }
}
fn reshape_from_below<W: Host>(level: &BlockWorld<'_, W>, change: NeighbourChange) -> BlockState {
    if change.direction == Direction::Down {
        reshape_unsupported(level, change)
    } else {
        change.state
    }
}

impl<W: Host> Behaviour<W> {
    pub const PRESSURE_PLATE: Self = Behaviour {
        supported: |level, pos, _| {
            holds(level, pos, Direction::Down, Support::Rim)
                || holds(level, pos, Direction::Down, Support::Centre)
        },
        reshape: reshape_from_below,
        ..Self::LIVE
    };

    pub const WALL_ATTACHMENT: Self = Behaviour {
        placement: |context, block| {
            context
                .look_order()
                .into_iter()
                .filter(|face| face.is_horizontal())
                .find_map(|face| {
                    let state = set(block.default_state(), FACING, face.opposite());
                    survives(context.level, context.pos(), state).then_some(state)
                })
        },
        supported: |level, pos, state| {
            state
                .get(FACING)
                .is_some_and(|face| holds(level, pos, face.opposite(), Support::Full))
        },
        reshape: |level, change| {
            if change.state.get(FACING) == Some(change.direction.opposite()) {
                reshape_unsupported(level, change)
            } else {
                change.state
            }
        },
        ..Self::LIVE
    };
}
fn tripwire_face(state: BlockState, face: Direction, neighbour: BlockState) -> BlockState {
    let connects = neighbour.block() == block::TRIPWIRE.block()
        || neighbour.block() == block::TRIPWIRE_HOOK.block()
            && neighbour.get(FACING) == Some(face.opposite());
    state
        .with_str(face_name(face), if connects { "true" } else { "false" })
        .unwrap()
}

impl<W: Host> Behaviour<W> {
    pub const TRIPWIRE_SHAPE: Self = Behaviour {
        placement: |context, block| {
            Some(
                HORIZONTAL
                    .into_iter()
                    .fold(block.default_state(), |state, face| {
                        tripwire_face(state, face, context.block(relative(context.pos(), face)))
                    }),
            )
        },
        reshape: |_, change| {
            if change.direction.is_horizontal() {
                tripwire_face(change.state, change.direction, change.neighbour)
            } else {
                change.state
            }
        },
        ..Self::LIVE
    };
}

fn wire_base<W: Host>(level: &BlockWorld<'_, W>, base: BlockState) -> bool {
    base.block() == block::HOPPER.block()
        || level
            .rules
            .face_supports(base, Direction::Up, Support::Full)
}

/// Whether wire reaches out to `side`, which lies `direction` from it.
fn wire_connects(side: BlockState, direction: Direction) -> bool {
    if side.block() == block::REDSTONE_WIRE.block() {
        true
    } else if side.block() == block::REPEATER.block() {
        side.get(FACING)
            .is_some_and(|face| face.axis() == direction.axis())
    } else if side.block() == block::OBSERVER.block() {
        side.get(FACING) == Some(direction)
    } else {
        side.block().data().emits_redstone()
    }
}

fn full_conductor(state: BlockState) -> bool {
    state.data().conducts_redstone()
}

/// The name of a wire's side property.
pub(super) fn face_side(face: Direction) -> &'static str {
    face_name(face)
}

fn wire_side<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, face: Direction) -> &'static str {
    let side = relative(pos, face);
    let neighbour = level.block(side);
    let wire = |at| level.block(at).block() == block::REDSTONE_WIRE.block();
    // The cheapest question first: there is seldom a wire up there.
    if wire(relative(side, Direction::Up))
        && !full_conductor(level.block(relative(pos, Direction::Up)))
        && (wire_base(level, neighbour) || neighbour.block().name().ends_with("_trapdoor"))
    {
        if level
            .rules
            .face_supports(neighbour, face.opposite(), Support::Full)
        {
            "up"
        } else {
            "side"
        }
    } else if wire_connects(neighbour, face)
        || !full_conductor(neighbour) && wire(relative(side, Direction::Down))
    {
        "side"
    } else {
        "none"
    }
}

pub(super) fn wire_shape<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    mut state: BlockState,
    dot: bool,
) -> BlockState {
    let mut sides = HORIZONTAL.map(|face| wire_side(level, pos, face));
    // A wire with no arms stays a dot if manually set to one. A cross or
    // one-ended wire receives the decorative arms on its empty axis.
    let along_z = sides[0] != "none" || sides[2] != "none";
    let along_x = sides[1] != "none" || sides[3] != "none";
    if !dot || along_z || along_x {
        if !along_z {
            for i in [1, 3] {
                if sides[i] == "none" {
                    sides[i] = "side";
                }
            }
        }
        if !along_x {
            for i in [0, 2] {
                if sides[i] == "none" {
                    sides[i] = "side";
                }
            }
        }
    }
    for (face, side) in HORIZONTAL.into_iter().zip(sides) {
        let name = face_name(face);
        if state.get_str(name) != Some(side) {
            state = state.with_str(name, side).unwrap();
        }
    }
    state
}

impl<W: Host> Behaviour<W> {
    pub const WIRE_SHAPE: Self = Behaviour {
        placement: |context, block| {
            Some(wire_shape(
                context.level,
                context.pos(),
                block.default_state(),
                false,
            ))
        },
        supported: |level, pos, _| wire_base(level, level.block(relative(pos, Direction::Down))),
        neighbour_changed: |level, pos, _| {
            if !wire_base(level, level.block(relative(pos, Direction::Down))) {
                level.remove_unsupported(pos);
            }
        },
        reshape: |level, change| {
            match change.direction {
                Direction::Down => return reshape_from_below(level, change),
                Direction::Up => {
                    let dot = HORIZONTAL
                        .into_iter()
                        .all(|face| change.state.get_str(face_name(face)) == Some("none"));
                    return wire_shape(level, change.pos, change.state, dot);
                }
                _ => {}
            }
            let cross = HORIZONTAL
                .into_iter()
                .all(|face| change.state.get_str(face_name(face)) != Some("none"));
            if !cross {
                let name = face_name(change.direction);
                let side = wire_side(level, change.pos, change.direction);
                let was_connected = change.state.get_str(name) != Some("none");
                if was_connected == (side != "none") {
                    return change.state.with_str(name, side).unwrap();
                }
            }
            wire_shape(level, change.pos, change.state, false)
        },
        ..Self::LIVE
    };
}

/// A box in sixteenths of a block.
fn sixteenths(min: [f64; 3], max: [f64; 3]) -> Aabb {
    Aabb {
        min: min.map(|c| c / 16.0),
        max: max.map(|c| c / 16.0),
    }
}

/// Blocks that hold things up with a shape other than their collision shape.
pub fn support(name: &str) -> Option<SupportShape> {
    Some(match name {
        "honey_block" | "mud" | "soul_sand" => SupportShape::Full,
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

pub fn streams(name: &str) -> Streams {
    match name {
        "ice" | "frosted_ice" | "brittle_ice" => Streams::Sheds,
        "cobweb" | "bamboo_sapling" => Streams::Passes,
        _ => Streams::ByShape,
    }
}

/// Soul sand and honey don't slow feet in one of these. A waterlogged block
/// is no help.
pub fn bears_up(name: &str) -> bool {
    matches!(name, "water" | "bubble_column")
}

/// Blocks that count as solid, or not, whatever their shape says. Signs and
/// banners care: they stand on anything solid.
pub fn forced_solid(name: &str) -> Option<bool> {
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

/// Register targeted actions and resolve block items through their block mappings.
pub fn item_placement(item: ItemId, block_count: usize) -> ItemPlacement {
    placement(item, |block| {
        (0..block_count as u16).map(BlockId).find(|&other| {
            other != block && other.name().contains("wall_") && other.as_item() == item
        })
    })
}

/// Keep the first distinct wall form in registry order, as in `item_placement`.
pub(super) fn item_placements(blocks: &[&str], items: &mut [ItemPlacement]) {
    let mut walls = vec![None; items.len()];
    for (index, name) in blocks.iter().enumerate() {
        if name.contains("wall_") {
            let block = BlockId(index as u16);
            let item = block.as_item();
            if item.placed_block() != Some(block) {
                walls[usize::from(item.0)].get_or_insert(block);
            }
        }
    }
    for (index, slot) in items.iter_mut().enumerate() {
        *slot = placement(ItemId(index as u16), |_| walls[index]);
    }
}

fn placement(item: ItemId, wall_for: impl FnOnce(BlockId) -> Option<BlockId>) -> ItemPlacement {
    // These have no component that identifies their action.
    match item.name() {
        "minecraft:knowledge_book" => return ItemPlacement::Action(ItemAction::KnowledgeBook),
        "minecraft:debug_stick" => return ItemPlacement::Action(ItemAction::DebugStick),
        "minecraft:goat_horn" => return ItemPlacement::Action(ItemAction::Horn),
        "minecraft:spyglass" => return ItemPlacement::Action(ItemAction::Spyglass),
        "minecraft:turtle_helmet" => return ItemPlacement::Action(ItemAction::StoreBreath),
        "minecraft:name_tag" => return ItemPlacement::Action(ItemAction::NameTag),
        "minecraft:item_frame" | "minecraft:glow_item_frame" | "minecraft:painting" => {
            return ItemPlacement::Action(ItemAction::Hang);
        }
        "minecraft:end_crystal" => return ItemPlacement::Action(ItemAction::Crystal),
        _ => {}
    }
    if item.default_component("minecraft:cushion/color").is_some() {
        return ItemPlacement::Action(ItemAction::Cushion);
    }
    if item.default_component("minecraft:entity_data").is_some()
        && item
            .default_component("minecraft:dispense_behavior")
            .is_some_and(|v| v == "minecraft:spawn_egg")
    {
        return ItemPlacement::Action(ItemAction::SpawnEgg);
    }
    let Some(block) = item.placed_block() else {
        return ItemPlacement::None;
    };
    let name = block.name().strip_prefix("minecraft:").unwrap();
    match name {
        "golden_dandelion" => return ItemPlacement::BlockAction(block, ItemAction::ToggleGrowth),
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
    if let Some(wall) = wall_for(block) {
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

pub fn schedule_water<W: Host>(level: &mut BlockWorld<'_, W>, change: NeighbourChange) {
    if change.state.get(WATERLOGGED) == Some(true) {
        level.schedule_fluid(change.pos, glowberry_data::FluidId::WATER, 5);
    }
}

#[test]
fn bulk_placements_match_individual_lookups() {
    use glowberry_data::StaticRegistry;

    let blocks = StaticRegistry::get("minecraft:block").unwrap().entries;
    let items = StaticRegistry::get("minecraft:item").unwrap().entries;
    let mut placements = vec![ItemPlacement::None; items.len()];
    item_placements(blocks, &mut placements);
    for (index, actual) in placements.into_iter().enumerate() {
        let expected = item_placement(ItemId(index as u16), blocks.len());
        assert_eq!(actual, expected, "{}", items[index]);
    }
}
