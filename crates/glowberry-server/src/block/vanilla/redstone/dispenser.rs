//! Dispensers and droppers: a rising edge of power, quasi-connectivity
//! included, throws one item out four ticks later.

use glowberry_data::{
    BlockState, SoundEventId,
    property::{Direction, FACING, HONEY_LEVEL},
    tags,
};
use glowberry_protocol::{
    item::{Component, ComponentType, ItemStack},
    packets::block::{BlockPos, Sound},
};

use super::{super::LOOKING_AWAY, simple::prime};
use crate::{
    block::{Behaviour, BlockWorld, DirectionExt, Effect, flags, redstone, relative},
    block_entity::transfer::Container,
    entity::{cart::Kind, projectile::Thrown},
    world::World,
};

/// How long after the signal the item leaves.
const DELAY: u32 = 4;
/// Click, empty click and the puff of smoke from the front.
const CLICK: i32 = 1000;
const CLICK_EMPTY: i32 = 1001;
const SMOKE: i32 = 2000;

pub static DISPENSER: Behaviour = Behaviour {
    neighbour_changed: |level, pos, state| {
        let powered = level.is_powered(pos) || level.is_powered(relative(pos, Direction::Up));
        let triggered = state.get_str("triggered") == Some("true");
        if powered == triggered {
            return;
        }
        if powered {
            level.schedule_tick(pos, DELAY);
        }
        let value = if powered { "true" } else { "false" };
        if let Some(next) = state.with_str("triggered", value) {
            level.set_block(pos, next, flags::SEND);
        }
    },
    scheduled_tick: fire,
    ..LOOKING_AWAY
};

/// What became of an item a dispenser let go of, for the game thread to
/// finish: blocks know nothing of entities.
#[derive(Clone, Debug)]
pub enum Dispense {
    /// Thrown out as an item.
    Drop(ItemStack),
    /// A rail in front or one block below the mouth of the dispenser.
    Cart(BlockPos, ItemStack),
    Release(BlockPos, ItemStack),
    /// Shot as the projectile the item is.
    Shoot(ItemStack),
}

fn fire(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let facing = state.get(FACING).unwrap_or(Direction::North);
    let dropper = state.block().name() == "minecraft:dropper";
    let rules = level.rules;
    let Some(world) = level.world_mut() else {
        return;
    };
    let Some((slot, stack)) = pick(world, pos) else {
        level.level_event(None, CLICK_EMPTY, pos, 0);
        return;
    };
    let one = stack.with_count(1);
    let front = relative(pos, facing);
    if dropper {
        if let Some(target) = Container::at(world, rules, front) {
            target.unpack(world);
            if target.insert(world, facing.opposite(), &one, None) == 1 {
                take(world, pos, slot);
                let (first, second) = target.positions();
                redstone::notify_comparators(level, first);
                if let Some(second) = second {
                    redstone::notify_comparators(level, second);
                }
                redstone::notify_comparators(level, pos);
            }
            return;
        }
        // Keep the item when facing a block entity with unsupported storage.
        if world.block_entity(front).is_some() {
            return;
        }
    }
    let name = one.item().name();
    if !dropper
        && matches!(name, "minecraft:shears" | "minecraft:glass_bottle")
        && harvest(level, pos, facing, slot, &stack)
    {
        return;
    }
    let Some(world) = level.world_mut() else {
        return;
    };
    take(world, pos, slot);
    let kind = Thrown::from_item(one.item());
    let shoot = !dropper
        && (matches!(
            name,
            "minecraft:arrow" | "minecraft:tipped_arrow" | "minecraft:fire_charge"
        ) || kind.is_some_and(|t| t != Thrown::Pearl));
    let launch = if !dropper
        && let Some((_, bucket)) = world.mob_registry().bucket(one.item())
        && super::super::interactions::pour_at(level, front, glowberry_data::block::WATER).is_some()
    {
        let empty = crate::loot::farm_stack("bucket", 1);
        let world = level.world_mut().unwrap();
        let container = Container::at(world, rules, pos).expect("dispenser inventory");
        if stack.count() == 1 {
            container.set(world, slot, empty);
        } else if container.insert(world, facing, &empty, None) == 0 {
            level.effects.push(Effect::Dispense {
                pos,
                facing,
                item: Dispense::Drop(empty),
            });
        }
        level.play_sound(None, front, bucket.empty, 1.0, 1.0);
        if let Some(sound) = SoundEventId::from_name(bucket.release) {
            let rng = &mut level.world_mut().unwrap().rng;
            let pitch = 1.0 + (rng.next_f32() - rng.next_f32()) * 0.2;
            level.emit(Effect::Sound {
                except: None,
                sound: Sound {
                    sound,
                    source: 6,
                    volume: 1.0,
                    pitch,
                    seed: 0,
                    position: [
                        f64::from(front.x) + 0.5,
                        f64::from(front.y),
                        f64::from(front.z) + 0.5,
                    ],
                },
            });
        }
        level.effects.push(Effect::Dispense {
            pos,
            facing,
            item: Dispense::Release(front, one),
        });
        None
    } else if shoot {
        let (sound, volume, pitch) = if name == "minecraft:fire_charge" {
            ("minecraft:item.firecharge.use", 1.0, 1.0)
        } else if kind == Some(Thrown::Wind) {
            (
                "minecraft:entity.wind_charge.throw",
                0.5,
                0.4 / (level.world_mut().unwrap().rng.next_f32() * 0.4 + 0.8),
            )
        } else {
            ("minecraft:block.dispenser.launch", 1.0, 1.2)
        };
        level.effects.push(Effect::Dispense {
            pos,
            facing,
            item: Dispense::Shoot(one),
        });
        // The sound comes from the centre of the front face.
        let step = facing.step();
        Some(Sound {
            sound: SoundEventId::from_name(sound).unwrap(),
            source: Sound::BLOCKS,
            position: std::array::from_fn(|i| {
                f64::from([pos.x, pos.y, pos.z][i]) + 0.5 + 0.5 * f64::from(step[i])
            }),
            volume,
            pitch,
            seed: 0,
        })
    } else {
        let rail = (!dropper && Kind::parse(name).is_some())
            .then(|| {
                if level.block(front).data().is_air() {
                    relative(front, Direction::Down)
                } else {
                    front
                }
            })
            .filter(|&at| crate::block::rails::is_rail(level.block(at)));
        if let Some(at) = rail {
            level.effects.push(Effect::Dispense {
                pos,
                facing,
                item: Dispense::Cart(at, one),
            });
        } else if dropper || name != "minecraft:tnt" || !prime(level, front) {
            level.effects.push(Effect::Dispense {
                pos,
                facing,
                item: Dispense::Drop(one),
            });
        }
        None
    };
    let direction = redstone::POWER_ORDER.iter().position(|&d| d == facing);
    level.level_event(None, SMOKE, pos, direction.unwrap_or(0) as i32);
    if let Some(sound) = launch {
        level.emit(Effect::Sound {
            except: None,
            sound,
        });
    } else {
        level.level_event(None, CLICK, pos, 0);
    }
    redstone::notify_comparators(level, pos);
}

/// Returns false for an ordinary bottle drop. Shears stay in their slot
/// even when there is nothing to shear.
fn harvest(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    facing: Direction,
    slot: usize,
    stack: &ItemStack,
) -> bool {
    let front = relative(pos, facing);
    let state = level.block(front);
    let direction = redstone::POWER_ORDER
        .iter()
        .position(|&d| d == facing)
        .unwrap() as i32;
    let shear = stack.item().name() == "minecraft:shears";
    let sound = if shear {
        if !tags::block::BEEHIVES.contains(state.block().0) || state.get(HONEY_LEVEL) != Some(5) {
            level.level_event(None, CLICK_EMPTY, pos, 0);
            level.level_event(None, SMOKE, pos, direction);
            return true;
        }
        super::super::hive::shear_combs(level, front);
        let world = level.world_mut().unwrap();
        let wear = crate::enchantments::durability(stack, 1, &mut world.rng);
        if wear > 0
            && !stack.has_unit_component("minecraft:unbreakable")
            && let Some(maximum) = stack.integer_component(
                "minecraft:max_damage",
                stack.item().max_damage().map(i32::from),
            )
            && let Some(storage) = world
                .block_entity_mut(pos)
                .and_then(|be| be.as_storage_mut())
        {
            let damage = stack
                .integer_component("minecraft:damage", Some(0))
                .unwrap_or_default()
                .saturating_add(wear);
            storage.items[slot] = if damage >= maximum {
                ItemStack::EMPTY
            } else {
                stack.with_component(
                    ComponentType::from_name("minecraft:damage").unwrap(),
                    Some(Component::Integer(damage)),
                )
            };
        }
        None
    } else {
        let Some(row) = level
            .rules
            .cauldron_exchange(state, stack.item())
            .filter(|_| tags::block::BEEHIVES.contains(state.block().0))
        else {
            return false;
        };
        let honey = row.result.clone();
        let sound = row.sound;
        let rules = level.rules;
        let world = level.world_mut().unwrap();
        let dispenser = Container::at(world, rules, pos).expect("dispenser inventory");
        take(world, pos, slot);
        if stack.count() == 1 {
            dispenser.set(world, slot, honey);
        } else if dispenser.insert(world, facing, &honey, None) == 0 {
            level.effects.push(Effect::Dispense {
                pos,
                facing,
                item: Dispense::Drop(honey),
            });
        }
        Some(sound)
    };
    level.set_block(front, state.with(HONEY_LEVEL, 0).unwrap(), flags::DEFAULT);
    level.level_event(None, SMOKE, pos, direction);
    if let Some(name) = sound {
        let step = facing.step();
        level.emit(Effect::Sound {
            except: None,
            sound: Sound {
                sound: SoundEventId::from_name(name).unwrap(),
                source: Sound::BLOCKS,
                position: std::array::from_fn(|i| {
                    f64::from([pos.x, pos.y, pos.z][i]) + 0.5 + 0.5 * f64::from(step[i])
                }),
                volume: 1.0,
                pitch: 1.0,
                seed: 0,
            },
        });
    } else {
        level.level_event(None, CLICK, pos, 0);
    }
    redstone::notify_comparators(level, pos);
    true
}

/// One of the filled slots, each as likely as the next.
fn pick(world: &mut World, pos: BlockPos) -> Option<(usize, ItemStack)> {
    world.roll_container_loot(pos, 0.0);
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
