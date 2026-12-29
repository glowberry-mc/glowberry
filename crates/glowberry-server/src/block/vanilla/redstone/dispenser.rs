//! Dispensers and droppers: a rising edge of power, quasi-connectivity
//! included, throws one item out four ticks later.

use glowberry_data::{
    BlockState, SoundEventId, block,
    property::{Direction, FACING, HONEY_LEVEL, LIT},
    tags,
};
use glowberry_protocol::{
    item::{Component, ComponentType, ItemStack},
    packets::block::{BlockHit, BlockPos, Sound},
};

use super::{
    super::{
        hive,
        interactions::{Bucket, lightable, pick_up, pour_at, transform_block},
        plants, usable,
    },
    prime,
};
use crate::{
    block::{BlockWorld, DirectionExt, Effect, flags, redstone, relative},
    block_entity::transfer::Container,
    entity::{boat, cart::Kind, projectile::Thrown},
    world::World,
};

/// Click, empty click and the puff of smoke from the front.
const CLICK: i32 = 1000;
const CLICK_EMPTY: i32 = 1001;
const SMOKE: i32 = 2000;

/// What became of an item a dispenser let go of, for the game thread to
/// finish: blocks know nothing of entities.
#[derive(Clone, Debug)]
pub enum Dispense {
    /// Thrown out as an item.
    Drop(ItemStack),
    /// A dropper facing no block inventory checks for a vehicle before ejecting.
    TryVehicle(usize, ItemStack),
    /// A completed recipe, including crafts inserted directly into storage.
    Crafted(&'static str, Box<[ItemStack]>),
    /// A crafter checks vehicles only in the absence of a block inventory.
    Craft {
        stack: ItemStack,
        try_vehicle: bool,
    },
    /// A rail in front or one block below the mouth of the dispenser.
    Cart(BlockPos, ItemStack),
    Release(BlockPos, ItemStack),
    Stand(BlockPos, ItemStack),
    /// Shot as the projectile the item is.
    Shoot(ItemStack),
    Boat(boat::Kind, [f64; 3], ItemStack),
    Target(Target, usize, ItemStack, usize),
    Finish(usize, Completion),
}

/// These block changes already succeeded. Apply their effects (bee exits
/// or golem construction) before updating the slot and playing feedback.
#[derive(Clone, Debug)]
pub enum Completion {
    Placed,
    Shears(ItemStack),
    Bottle(i32, ItemStack),
}

mod registry;
use registry::Action;
pub(crate) use registry::{Launch, launch};

#[derive(Clone, Copy, Debug)]
pub enum Target {
    EquipChest,
    Equip,
    Shear,
    /// A mob with a shell to brush.
    Brush,
    Spawn,
    /// A mob that takes in whole blocks.
    Swallow,
    /// A mob with a fuse, before the block itself is lit.
    Ignite,
}

/// A registered handler receives one item and returns its replacement.
/// Returning None continues with the item's configured actions.
pub type Handler = fn(&mut BlockWorld<'_>, BlockPos, Direction, &ItemStack) -> Option<ItemStack>;

#[derive(Clone, Copy)]
pub(crate) struct Pulse {
    pub pos: BlockPos,
    pub facing: Direction,
    pub slot: usize,
}

enum Feedback {
    Click,
    Full,
    Face(&'static str, f32, f32),
    Ignite,
}

/// Powder snow is placed as a block. It never enters the fluid tick queue.
pub(in crate::block::vanilla) fn powder_snow(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    facing: Direction,
    _: &ItemStack,
) -> Option<ItemStack> {
    let at = relative(pos, facing);
    if !level.block(at).data().is_replaceable()
        || !level.set_block(at, block::POWDER_SNOW, flags::DEFAULT)
    {
        return None;
    }
    level.emit_machine_event(at, glowberry_data::game_event::FLUID_PLACE);
    level.play_sound(None, at, "minecraft:item.bucket.empty_powder_snow", 1., 1.);
    Some(crate::loot::farm_stack("bucket", 1))
}

pub(crate) fn fire(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let Some(world) = level.world_mut() else {
        return;
    };
    let Some((slot, stack)) = pick(world, pos) else {
        level.level_event(None, CLICK_EMPTY, pos, 0);
        level.emit_game_event(pos, glowberry_data::game_event::BLOCK_ACTIVATE, state);
        return;
    };
    let facing = state.get(FACING).unwrap_or(Direction::North);
    let pulse = Pulse { pos, facing, slot };
    if state.block() == block::DROPPER.block() {
        let one = stack.with_count(1);
        if !pulse.insert(level, &one) {
            pulse.release(level, Dispense::TryVehicle(slot, one));
        }
        return;
    }
    let handlers = &level.rules.dispensers;
    if crate::enchantments::component(&stack, "minecraft:dispense_behavior").is_none()
        && let Ok(i) = handlers.binary_search_by_key(&stack.item().0, |(id, _)| id.0)
        && let Some(result) = handlers[i].1(level, pos, facing, &stack.with_count(1))
    {
        return pulse.exchange(level, stack.count(), result, Feedback::Click);
    }
    pulse.run(level, &stack, 0);
}

impl Pulse {
    fn release(self, level: &mut BlockWorld<'_>, item: Dispense) {
        level.effects.push(Effect::Dispense {
            pos: self.pos,
            facing: self.facing,
            item,
        });
    }

    fn insert(self, level: &mut BlockWorld<'_>, one: &ItemStack) -> bool {
        let front = relative(self.pos, self.facing);
        let rules = level.rules;
        let world = level.world_mut().unwrap();
        let Some(target) = Container::at(world, rules, front) else {
            return false;
        };
        let ready = target.unpack(world);
        let face = self.facing.opposite();
        let accepted = if !ready {
            false
        } else if let Some(push) = target.rules.push_one {
            push(level, front, face, one)
        } else {
            target.insert(world, face, one, None) == 1
        };
        if accepted {
            take(level.world_mut().unwrap(), self.pos, self.slot);
            let (first, second) = target.positions();
            crate::block::display::changed(level, first);
            if let Some(second) = second {
                redstone::notify_comparators(level, second);
            }
            redstone::notify_comparators(level, self.pos);
        }
        true
    }

    pub(crate) fn transferred(self, level: &mut BlockWorld<'_>) {
        take(level.world_mut().unwrap(), self.pos, self.slot);
        redstone::notify_comparators(level, self.pos);
    }

    pub(crate) fn drop(self, level: &mut BlockWorld<'_>, stack: &ItemStack) {
        self.release(level, Dispense::Drop(stack.with_count(1)));
        self.consume(level, Feedback::Click);
    }

    fn consume(self, level: &mut BlockWorld<'_>, feedback: Feedback) {
        take(level.world_mut().unwrap(), self.pos, self.slot);
        self.finish(level, feedback);
    }

    fn exchange(
        self,
        level: &mut BlockWorld<'_>,
        count: i32,
        result: ItemStack,
        feedback: Feedback,
    ) {
        let rules = level.rules;
        let world = level.world_mut().unwrap();
        let container = Container::at(world, rules, self.pos).expect("dispenser inventory");
        if count == 1 {
            container.set(world, self.slot, result);
        } else {
            take(world, self.pos, self.slot);
            if !result.is_empty() && container.insert(world, self.facing, &result, None) == 0 {
                self.release(level, Dispense::Drop(result));
                level.level_event(None, CLICK, self.pos, 0);
                self.smoke(level);
            }
        }
        self.finish(level, feedback);
    }

    fn wear(self, level: &mut BlockWorld<'_>, stack: &ItemStack, damage: u16, feedback: Feedback) {
        let world = level.world_mut().unwrap();
        if !stack.has_unit_component("minecraft:unbreakable")
            && let Some(max) = stack.integer_component(
                "minecraft:max_damage",
                stack.item().max_damage().map(i32::from),
            )
        {
            let cost = crate::enchantments::durability(stack, damage, &mut world.rng);
            if cost > 0 {
                let damage = stack
                    .integer_component("minecraft:damage", Some(0))
                    .unwrap_or_default()
                    .saturating_add(cost);
                let result = if damage >= max {
                    stack.with_count(stack.count() - 1)
                } else {
                    stack.with_component(
                        ComponentType::from_name("minecraft:damage").unwrap(),
                        Some(Component::Integer(damage)),
                    )
                };
                world
                    .block_entity_mut(self.pos)
                    .unwrap()
                    .as_storage_mut()
                    .unwrap()
                    .items[self.slot] = result;
            }
        }
        self.finish(level, feedback);
    }

    fn smoke(self, level: &mut BlockWorld<'_>) {
        let face = redstone::POWER_ORDER
            .iter()
            .position(|&d| d == self.facing)
            .unwrap();
        level.level_event(None, SMOKE, self.pos, face as i32);
    }

    fn finish(self, level: &mut BlockWorld<'_>, feedback: Feedback) {
        let pos = self.pos;
        self.smoke(level);
        match feedback {
            Feedback::Click => level.level_event(None, CLICK, pos, 0),
            Feedback::Full => level.level_event(None, CLICK_EMPTY, pos, 0),
            Feedback::Ignite => {
                let pitch = 0.8 + 0.4 * level.world_mut().unwrap().rng.next_f32();
                level.play_sound(
                    None,
                    relative(pos, self.facing),
                    "minecraft:item.flintandsteel.use",
                    1.,
                    pitch,
                );
            }
            Feedback::Face(name, volume, pitch) => {
                let step = self.facing.step();
                let point = std::array::from_fn(|i| {
                    f64::from([pos.x, pos.y, pos.z][i]) + 0.5 + 0.5 * f64::from(step[i])
                });
                level.play_sound_at(
                    None,
                    point,
                    SoundEventId::from_name(name).unwrap(),
                    Sound::BLOCKS,
                    volume,
                    pitch,
                );
            }
        }
        redstone::notify_comparators(level, pos);
    }

    pub(crate) fn complete(self, level: &mut BlockWorld<'_>, pending: Completion) {
        match pending {
            Completion::Placed => self.consume(level, Feedback::Click),
            Completion::Shears(stack) => self.wear(level, &stack, 1, Feedback::Click),
            Completion::Bottle(count, result) => {
                level.emit_machine_event(self.pos, glowberry_data::game_event::FLUID_PICKUP);
                self.exchange(
                    level,
                    count,
                    result,
                    Feedback::Face("minecraft:item.bottle.fill", 1., 1.),
                );
            }
        }
    }

    pub(crate) fn resume(
        self,
        level: &mut BlockWorld<'_>,
        stack: &ItemStack,
        target: Target,
        next: usize,
        success: bool,
    ) {
        if !success {
            if !matches!(target, Target::Ignite) || !self.ignite(level, stack) {
                self.run(level, stack, next);
            }
        } else if matches!(target, Target::Ignite) {
            self.wear(level, stack, 1, Feedback::Ignite);
        } else if matches!(target, Target::Shear) {
            self.wear(level, stack, 1, Feedback::Click);
        } else if matches!(target, Target::Brush) {
            self.wear(level, stack, 16, Feedback::Click);
        } else {
            if matches!(target, Target::Spawn) {
                level.emit_machine_event(self.pos, glowberry_data::game_event::ENTITY_PLACE);
            }
            self.consume(level, Feedback::Click);
        }
    }

    /// Lights the block in front. Returns whether there was anything to light.
    fn ignite(self, level: &mut BlockWorld<'_>, stack: &ItemStack) -> bool {
        let front = relative(self.pos, self.facing);
        let state = level.block(front);
        if state.block() == block::TNT.block() {
            if !prime(level, front, None) {
                return false;
            }
            level.set_block(front, block::AIR, flags::DEFAULT);
        } else if lightable(state) {
            level.set_block(front, state.with(LIT, true).unwrap(), flags::DEFAULT);
            level.emit_game_event(front, glowberry_data::game_event::BLOCK_CHANGE, state);
        } else if state.data().is_air()
            && let Some(fire) = super::super::portal::ignition_state(level, front)
        {
            if !level.set_block(front, fire, flags::DEFAULT) {
                return false;
            }
            level.emit_machine_event(front, glowberry_data::game_event::BLOCK_PLACE);
        } else {
            return false;
        }
        self.wear(level, stack, 1, Feedback::Ignite);
        true
    }

    fn run(self, level: &mut BlockWorld<'_>, stack: &ItemStack, start: usize) {
        let Self { pos, facing, .. } = self;
        let front = relative(pos, facing);
        let state = level.block(front);
        let one = stack.with_count(1);
        let below = relative(front, Direction::Down);
        for (i, action) in registry::actions(stack).enumerate().skip(start) {
            let target = |level: &mut BlockWorld<'_>, kind| {
                self.release(
                    level,
                    Dispense::Target(kind, self.slot, stack.clone(), i + 1),
                )
            };
            match action {
                Action::Insert => {
                    if self.insert(level, &one) {
                        return;
                    } else {
                        continue;
                    }
                }
                Action::Drop => return self.drop(level, stack),
                Action::Shoot(config) => {
                    if !tags::item::ARROWS.contains(one.item().0)
                        && !matches!(
                            one.item().name(),
                            "minecraft:fire_charge" | "minecraft:firework_rocket"
                        )
                        && Thrown::from_item(one.item()).is_none()
                    {
                        continue;
                    }
                    let feedback = registry::sound(config, &mut level.world_mut().unwrap().rng);
                    self.release(level, Dispense::Shoot(one));
                    return self.consume(level, feedback);
                }
                Action::Cart => {
                    let rail = if state.data().is_air() { below } else { front };
                    if Kind::parse(one.item().name()).is_none()
                        || !crate::block::rails::is_rail(level.block(rail))
                    {
                        continue;
                    }
                    self.release(level, Dispense::Cart(rail, one));
                }
                Action::Boat => {
                    let Some(kind) = boat::Kind::parse(one.item().name()) else {
                        continue;
                    };
                    let rise = if level.is_water(front) {
                        1.
                    } else if state.data().is_air() && level.is_water(below) {
                        0.
                    } else {
                        continue;
                    };
                    let step = facing.step();
                    let mut at = std::array::from_fn(|i| {
                        f64::from([pos.x, pos.y, pos.z][i]) + 0.5 + 1.25 * f64::from(step[i])
                    });
                    at[1] += rise;
                    self.release(level, Dispense::Boat(kind, at, one));
                }
                Action::Stand => self.release(level, Dispense::Stand(front, one)),
                Action::Spawn => return target(level, Target::Spawn),
                Action::Tnt => {
                    if !prime(level, front, None) {
                        continue;
                    }
                }
                Action::Scoop => {
                    let Some((result, sound)) = pick_up(level, front) else {
                        continue;
                    };
                    level.emit_machine_event(front, glowberry_data::game_event::FLUID_PICKUP);
                    level.play_sound(None, front, sound, 1., 1.);
                    return self.exchange(level, stack.count(), result, Feedback::Click);
                }
                Action::Pour => {
                    let Some(bucket) =
                        Bucket::from_item(one.item(), level.world().unwrap().mob_registry())
                    else {
                        continue;
                    };
                    if pour_at(level, front, bucket, None).is_none() {
                        continue;
                    }
                    if matches!(bucket, Bucket::Animal(_)) {
                        self.release(level, Dispense::Release(front, one));
                    }
                    return self.exchange(
                        level,
                        stack.count(),
                        crate::loot::farm_stack("bucket", 1),
                        Feedback::Click,
                    );
                }
                Action::Bottle => {
                    if tags::block::BEEHIVES.contains(state.block().0)
                        && let Some(row) = level.rules.cauldron_exchange(state, one.item())
                    {
                        let result = row.result.clone();
                        hive::harvest(level, front, row.next, None, false);
                        return self.release(
                            level,
                            Dispense::Finish(self.slot, Completion::Bottle(stack.count(), result)),
                        );
                    }
                    if !level.is_water(front) {
                        continue;
                    }
                    return self.complete(
                        level,
                        Completion::Bottle(stack.count(), crate::potion::water_bottle()),
                    );
                }
                Action::Mud => {
                    if !tags::block::CONVERTIBLE_TO_MUD.contains(state.block().0)
                        || !crate::potion::is_water(stack)
                    {
                        continue;
                    }
                    level.play_sound(None, pos, "minecraft:item.bottle.empty", 1., 1.);
                    level.set_block(front, block::MUD, flags::DEFAULT);
                    return self.exchange(
                        level,
                        stack.count(),
                        crate::loot::farm_stack("glass_bottle", 1),
                        Feedback::Click,
                    );
                }
                Action::Shear => {
                    if !tags::block::BEEHIVES.contains(state.block().0)
                        || state.get(HONEY_LEVEL) != Some(5)
                    {
                        return target(level, Target::Shear);
                    }
                    hive::shear_combs(level, front);
                    level.emit_game_event(front, glowberry_data::game_event::SHEAR, state);
                    hive::harvest(
                        level,
                        front,
                        state.with(HONEY_LEVEL, 0).unwrap(),
                        None,
                        true,
                    );
                    return self.release(
                        level,
                        Dispense::Finish(self.slot, Completion::Shears(stack.clone())),
                    );
                }
                Action::Grow => {
                    let hit = BlockHit {
                        pos,
                        face: facing,
                        cursor: [0.5; 3],
                        inside: false,
                        world_border: false,
                    };
                    let result = (level.behaviour(state).use_item)(level, front, state, &one)
                        .or_else(|| plants::underwater(level, hit, level.block(pos)));
                    if !matches!(result, Some(crate::block::UseResult::Consumed)) {
                        continue;
                    }
                }
                Action::Brush => return target(level, Target::Brush),
                Action::EquipChest => return target(level, Target::EquipChest),
                Action::Equip => return target(level, Target::Equip),
                Action::Wither => {
                    use crate::block::{HORIZONTAL, wither};
                    let turns = HORIZONTAL.iter().position(|&d| d == facing).unwrap_or(0);
                    let skull = block::WITHER_SKELETON_SKULL
                        .with(glowberry_data::property::ROTATION, turns as u8 * 4)
                        .unwrap();
                    if !state.data().is_air()
                        || level
                            .world()
                            .and_then(|world| wither::find(world, front, wither::Check::Base))
                            .is_none()
                        || !level.set_block(front, skull, flags::DEFAULT)
                    {
                        continue;
                    }
                    level.effects.push(Effect::BuildWither { pos: front });
                    return self.release(level, Dispense::Finish(self.slot, Completion::Placed));
                }
                Action::Pumpkin => {
                    if !state.data().is_air()
                        || !tags::block::COPPER.contains(level.block(below).block().0)
                    {
                        continue;
                    }
                    if !level.set_block(front, block::CARVED_PUMPKIN, flags::DEFAULT) {
                        continue;
                    }
                    return self.release(level, Dispense::Finish(self.slot, Completion::Placed));
                }
                Action::Place => {
                    if one.patch().is_some() && !crate::block::placed::safe(&one) {
                        return self.finish(level, Feedback::Full);
                    }
                    let min = [front.x, front.y, front.z].map(f64::from);
                    let area = glowberry_data::Aabb {
                        min,
                        max: min.map(|v| v + 1.),
                    };
                    if !state.data().is_replaceable()
                        || level.entities_in(&area, crate::block::Felt::Living) > 0
                    {
                        continue;
                    }
                    let crate::block::ItemPlacement::Block(id) = level.rules.item(one.item())
                    else {
                        continue;
                    };
                    let face = if level.block(below).data().is_air() {
                        facing
                    } else {
                        Direction::Up
                    };
                    let placed = id
                        .default_state()
                        .with(FACING, face)
                        .unwrap_or(id.default_state());
                    let result = crate::block::interact::place_chosen(
                        level,
                        &one,
                        level.rules.item(one.item()),
                        front,
                        placed,
                    );
                    if !matches!(result, crate::block::UseResult::Placed(_)) {
                        continue;
                    }
                    if let Some(kind) = crate::block_entity::StorageKind::for_block(id) {
                        let data = if one.patch().is_some() {
                            crate::block::placed::Placement::Storage(kind)
                                .read(placed, front, &one, false)
                        } else {
                            None
                        };
                        level.world_mut().unwrap().set_block_entity(
                            front,
                            data.unwrap_or_else(|| {
                                crate::block_entity::BlockEntityData::Storage(
                                    crate::block_entity::StorageBlockEntity::new(kind),
                                )
                            }),
                        );
                        // The box went down before it had its items.
                        redstone::notify_comparators(level, front);
                    }
                    let group = level.block(front).block().data().sound_group();
                    if let Some(sound) = group.place_sound {
                        level.play_sound(
                            None,
                            front,
                            sound.name(),
                            (group.volume + 1.) * 0.5,
                            group.pitch * 0.8,
                        );
                    }
                }
                Action::Ignite => return target(level, Target::Ignite),
                Action::Swallow => return target(level, Target::Swallow),
                Action::Transform(id) => {
                    let hit = BlockHit {
                        pos: front,
                        face: facing.opposite(),
                        cursor: [0.5; 3],
                        inside: false,
                        world_border: false,
                    };
                    match transform_block(level, None, &one, hit, state, id, false) {
                        Some(crate::block::UseResult::WoreTool(cost)) => {
                            return self.wear(level, stack, cost, Feedback::Click);
                        }
                        Some(crate::block::UseResult::Consumed) => {}
                        Some(_) => return self.finish(level, Feedback::Click),
                        None => continue,
                    }
                }
                Action::Charge => {
                    if state.block() != block::RESPAWN_ANCHOR.block() {
                        continue;
                    }
                    if !usable::charge(level, front, state) {
                        return self.finish(level, Feedback::Full);
                    }
                }
            }
            return self.consume(level, Feedback::Click);
        }
        level.level_event(None, CLICK_EMPTY, pos, 0);
        self.smoke(level);
        // Even an unchanged stack is written back after the last failed action.
        redstone::notify_comparators(level, pos);
    }
}

/// One of the filled slots, each as likely as the next.
fn pick(world: &mut World, pos: BlockPos) -> Option<(usize, ItemStack)> {
    if !world.roll_container_loot(pos, 0.0, None, Default::default()) {
        return None;
    }
    let storage = world.block_entity(pos)?.as_storage()?;
    let slots = &storage.items[..storage.kind.slots()];
    let filled = slots.iter().filter(|stack| !stack.is_empty()).count() as u32;
    if filled == 0 {
        return None;
    }
    let choice = world.rng.below(filled) as usize;
    let storage = world.block_entity(pos)?.as_storage()?;
    storage.items[..storage.kind.slots()]
        .iter()
        .enumerate()
        .filter(|(_, stack)| !stack.is_empty())
        .nth(choice)
        .map(|(slot, stack)| (slot, stack.clone()))
}

fn take(world: &mut World, pos: BlockPos, slot: usize) {
    if let Some(storage) = world
        .block_entity_mut(pos)
        .and_then(|entity| entity.as_storage_mut())
    {
        let stack = &storage.items[slot];
        storage.items[slot] = stack.with_count(stack.count() - 1);
    }
}

/// Where a dispensed item or projectile starts: just outside the front.
pub fn dispense_slot(pos: BlockPos, facing: Direction) -> [f64; 3] {
    let step = facing.step();
    std::array::from_fn(|axis| {
        f64::from([pos.x, pos.y, pos.z][axis]) + 0.5 + 0.7 * f64::from(step[axis])
    })
}
