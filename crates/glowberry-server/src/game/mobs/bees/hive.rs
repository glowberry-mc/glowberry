//! Bees change owner at the boundary between the entity and block entity
//! phases. A bee entering now has already spent one tick inside by the save.

use super::*;
use crate::block::DirectionExt;
use crate::{
    block::{BlockWorld, flags, relative},
    block_entity::BlockEntityData,
};
use glowberry_data::property::{Direction, FACING, HONEY_LEVEL};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::ItemStack;
use glowberry_protocol::packets::play::GameMode;

pub(in crate::game) fn hive_data(pos: BlockPos) -> Compound {
    Compound::new()
        .with("id", "minecraft:beehive")
        .with("x", pos.x)
        .with("y", pos.y)
        .with("z", pos.z)
}

pub(super) fn occupants(world: &World, pos: BlockPos) -> &[Tag] {
    world
        .block_entity(pos)
        .and_then(|be| be.metadata())
        .and_then(|data| data.list("bees"))
        .unwrap_or_default()
}

fn flight_blocked(world: &World, pos: BlockPos, hive: BlockState) -> bool {
    let entrance = relative(pos, hive.get(FACING).unwrap_or(Direction::North));
    !world.block(entrance).data().collision.boxes().is_empty()
}

pub(super) fn shelter(world: &World) -> bool {
    world.rain_falling()
        || (!world.dimension().has_fixed_time()
            && (12542..23460).contains(&world.day_time().rem_euclid(24000)))
}

enum Exit {
    Normal,
    Harvest(usize),
    Smoked,
}

fn ready(tag: &Tag) -> bool {
    tag.as_compound().is_some_and(|entry| {
        entry.int("ticks_in_hive").unwrap_or(0) > entry.int("min_ticks_in_hive").unwrap_or(600)
    })
}

impl Game {
    pub(super) fn enter_hive(&mut self, slot: Slot, pos: BlockPos) -> bool {
        if !is_hive(self.world.block(pos)) || occupants(&self.world, pos).len() >= 3 {
            return false;
        }
        let mob = self.entities.mob_mut(slot);
        let nectar = bee::has(mob, bee::NECTAR);
        let flower = bee::flower(mob);
        let mut entity = StoredEntity::Mob(mob.save_snapshot())
            .into_nbt()
            .expect("live bee");
        // The hive owns position and time. A new UUID is assigned on exit.
        for key in [
            "UUID",
            "Pos",
            "Motion",
            "Rotation",
            "OnGround",
            "Air",
            "Fire",
            "fall_distance",
            "NoGravity",
            "PortalCooldown",
            "HurtTime",
            "DeathTime",
            "CanPickUpLoot",
            "Brain",
            "LeftHanded",
            "FallFlying",
            "CannotEnterHiveTicks",
            "CropsGrownSincePollination",
            "TicksSincePollination",
            "hive_pos",
            "leash",
        ] {
            entity.remove(key);
        }
        let occupant = Compound::new()
            .with("entity_data", entity)
            .with("min_ticks_in_hive", if nectar { 2400 } else { 600 })
            .with("ticks_in_hive", 0);
        if self.world.block_entity(pos).is_none() {
            self.world
                .set_block_entity(pos, BlockEntityData::Unmodelled(Box::new(hive_data(pos))));
        }
        let Some(be) = self.world.block_entity_mut(pos) else {
            return false;
        };
        let BlockEntityData::Unmodelled(data) = &mut be.data else {
            return false;
        };
        let mut list = match data.remove("bees") {
            Some(Tag::List(items)) => items.into_vec(),
            _ => Vec::new(),
        };
        list.push(Tag::compound(occupant));
        data.insert("bees", list);
        if let Some(flower) = flower
            && (!data.contains("flower_pos") || self.rng.below(2) == 0)
        {
            data.insert("flower_pos", bee::coordinates(flower));
        }
        mob.death_ticks = 20;
        self.hive_sound(pos, "minecraft:block.beehive.enter");
        true
    }

    fn hive_sound(&mut self, pos: BlockPos, sound: &str) {
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        level.play_sound(None, pos, sound, 1.0, 1.0);
        let effects = level.effects;
        self.apply_effects(effects);
    }

    pub(in crate::game) fn tick_hives(&mut self) {
        let stay = shelter(&self.world);
        let mut positions: SmallVec<[_; 8]> = self.world.occupied_hives().collect();
        positions.sort_unstable_by_key(|pos| pos.packed());
        for pos in positions {
            let hive = self.world.block(pos);
            if !is_hive(hive) {
                continue;
            }
            // Test every clock before advancing any of them. Neighbours in
            // the list can be exactly one tick apart.
            if !stay
                && occupants(&self.world, pos).iter().any(ready)
                && !flight_blocked(&self.world, pos, hive)
            {
                self.release_bees(pos, Exit::Normal);
            }
            let Some(be) = self.world.block_entity_mut(pos) else {
                continue;
            };
            let BlockEntityData::Unmodelled(data) = &mut be.data else {
                continue;
            };
            if let Some(Tag::List(bees)) = data.get_mut("bees") {
                for entry in bees.iter_mut().filter_map(Tag::as_compound_mut) {
                    if let Some(Tag::Int(elapsed)) = entry.get_mut("ticks_in_hive") {
                        *elapsed = elapsed.saturating_add(1);
                    } else {
                        entry.insert("ticks_in_hive", 1);
                    }
                }
            }
        }
    }

    fn release_bees(&mut self, pos: BlockPos, exit: Exit) {
        let hive = self.world.block(pos);
        let Some(be) = self.world.block_entity_mut(pos) else {
            return;
        };
        let BlockEntityData::Unmodelled(data) = &mut be.data else {
            return;
        };
        let flower = data.get("flower_pos").and_then(bee::position);
        let Some(Tag::List(list)) = data.get_mut("bees") else {
            return;
        };
        let mut pending = std::mem::take(list).into_vec();
        pending.retain(|tag| {
            (matches!(exit, Exit::Normal) && !ready(tag))
                || !self.release_bee(pos, hive, flower, tag, &exit)
        });
        if let Some(be) = self.world.block_entity_mut(pos)
            && let BlockEntityData::Unmodelled(data) = &mut be.data
            && let Some(Tag::List(list)) = data.get_mut("bees")
        {
            *list = pending.into_boxed_slice();
        }
    }

    /// Forced exits ignore the clock and entrance. Only a normal exit
    /// deposits nectar. Keep unreadable occupants in their slots.
    fn release_bee(
        &mut self,
        pos: BlockPos,
        hive: BlockState,
        flower: Option<BlockPos>,
        tag: &Tag,
        exit: &Exit,
    ) -> bool {
        let blocked = flight_blocked(&self.world, pos, hive);
        let Some(entry) = tag.as_compound() else {
            return false;
        };
        let elapsed = entry.int("ticks_in_hive").unwrap_or(0);
        let Some(entity) = entry.compound("entity_data") else {
            return false;
        };
        if entity.str("id") != Some(bee::NAME) {
            return false;
        }
        let mut entity = entity.clone();
        entity.remove("UUID");
        entity.insert("hive_pos", bee::coordinates(pos));
        entity.insert("NoGravity", true);
        if let Some(flower) = flower
            && !entity.contains("flower_pos")
            && self.rng.next_f32() < 0.9
        {
            entity.insert("flower_pos", bee::coordinates(flower));
        }
        let age = entity.int("Age").unwrap_or(0);
        let spent = elapsed.max(0);
        entity.insert("Age", age - age.signum() * spent.min(age.saturating_abs()));
        entity.insert(
            "InLove",
            entity
                .int("InLove")
                .unwrap_or(0)
                .saturating_sub(spent)
                .max(0),
        );
        let size = if age < 0 { 0.5 } else { 1.0 };
        let direction = hive.get(FACING).unwrap_or(Direction::North);
        let offset = if blocked {
            0.0
        } else {
            0.55 + size * f64::from(0.55_f32) * 0.5
        };
        let [dx, _, dz] = direction.step().map(f64::from);
        let [x, y, z] = centre(pos);
        let origin = [x + dx * offset, y - 0.25 * size, z + dz * offset];
        let deposit = matches!(exit, Exit::Normal) && entity.bool("HasNectar") == Some(true);
        if deposit {
            entity.insert("HasNectar", false);
        }
        let Ok(slot) = self.summon(bee::NAME, origin, entity) else {
            return false;
        };
        if deposit {
            let state = self.world.block(pos);
            if let Some(amount) = state.get(HONEY_LEVEL).filter(|&n| n < 5) {
                let increment = if self.rng.below(100) == 0 && amount < 4 {
                    2
                } else {
                    1
                };
                let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                level.set_block(
                    pos,
                    state.with(HONEY_LEVEL, amount + increment).unwrap(),
                    flags::DEFAULT,
                );
                let effects = level.effects;
                self.apply_effects(effects);
            }
        }
        match exit {
            Exit::Harvest(index) => self.anger_bee(slot, *index),
            Exit::Smoked => {
                let mob = self.entities.mob_mut(slot);
                let mut flight = Flight::of(mob);
                flight.excluded = 400;
                flight.store(mob);
            }
            Exit::Normal => {}
        }
        self.hive_sound(pos, "minecraft:block.beehive.exit");
        true
    }

    pub(in crate::game) fn disturb_hive(&mut self, pos: BlockPos, index: usize) {
        if occupants(&self.world, pos).is_empty() {
            return;
        }
        self.anger_bees(centre(pos), index, 8.0);
        self.release_bees(pos, Exit::Harvest(index));
    }

    pub(in crate::game) fn break_hive(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        index: usize,
        tool: &ItemStack,
        mut data: Compound,
    ) -> Option<ItemStack> {
        let creative = self.players[index].game_mode == GameMode::Creative;
        let honey = state.get_str("honey_level").unwrap_or("0");
        let occupied = data.list("bees").is_some_and(|list| !list.is_empty());
        if creative || crate::loot::enchantment_level(tool, "minecraft:silk_touch") > 0 {
            if creative && !occupied && honey == "0" {
                return None;
            }
            let mut components = Compound::new().with(
                "minecraft:block_state",
                Compound::new().with("honey_level", honey),
            );
            if occupied && let Some(bees) = data.remove("bees") {
                components.insert("minecraft:bees", bees);
            }
            return ItemStack::from_nbt(
                &Compound::new()
                    .with("id", state.block().name())
                    .with("components", components),
            )
            .ok();
        }
        if let Some(bees) = data.list("bees") {
            let level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
            let exit = if crate::block::hive::smoked(&level, pos) {
                Exit::Smoked
            } else {
                Exit::Harvest(index)
            };
            let flower = data.get("flower_pos").and_then(bee::position);
            for tag in bees {
                self.release_bee(pos, state, flower, tag, &exit);
            }
        }
        // Breaking a smoked nest still angers nearby bees, including those
        // just evicted. Smoke also delays their return by 400 ticks.
        self.anger_bees(centre(pos), index, 8.0);
        None
    }
}
