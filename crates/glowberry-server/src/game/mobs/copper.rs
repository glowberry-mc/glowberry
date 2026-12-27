//! Construction, sorting and the last weathering step all run on the
//! game thread. There is no chest index or background inventory scan.

use super::{Game, Mob, Pursuit, Slot, Target, distance_squared};
use crate::{
    block::{DirectionExt, copper, flags, horizontal_facing, relative},
    block_entity::{BlockEntityData, StorageKind, transfer::Container},
    container::is_chest_blocked_by,
    entity::mob::{
        block_at,
        vanilla::copper::{AGES, Job, NAME, WAXED},
        villager::Place,
    },
    inventory::{max_size, same_kind},
    world::{MenuBlock, World},
};
use glowberry_data::{
    BlockState, block,
    property::{COPPER_GOLEM_POSE, CopperGolemPose, Direction, FACING, WATERLOGGED},
    tags,
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::{BlockPos, Hand},
        play,
    },
};
use glowberry_terrain::random::Rng as _;
use std::sync::Arc;

fn centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5)
}

fn source(state: BlockState) -> bool {
    tags::block::COPPER_CHESTS.contains(state.block().0)
}

fn destination(state: BlockState) -> bool {
    state.block() == block::CHEST.block() || state.block() == block::TRAPPED_CHEST.block()
}

fn hand_full(mob: &Mob) -> bool {
    mob.extra
        .as_ref()
        .and_then(|n| n.compound("equipment"))
        .is_some_and(|e| e.contains("mainhand"))
}

fn can_deposit(world: &World, chest: Container, stack: &ItemStack) -> bool {
    let mut matching = false;
    let mut room = false;
    let mut empty = true;
    for &slot in chest.slots(Direction::Up) {
        let current = chest.get(world, slot);
        if current.is_empty() {
            room = true;
            continue;
        }
        empty = false;
        if current.item() == stack.item() {
            matching = true;
            room |= same_kind(current, stack) && current.count() < max_size(stack);
        }
    }
    empty || (matching && room)
}

fn first_stack(world: &World, chest: Container) -> Option<usize> {
    chest
        .slots(Direction::Up)
        .iter()
        .copied()
        .find(|&i| !chest.get(world, i).is_empty())
}

fn clear(world: &World, chest: Container) -> bool {
    let (first, second) = chest.positions();
    std::iter::once(first).chain(second).all(|p| {
        !is_chest_blocked_by(world.block(relative(p, Direction::Up)))
            && !world
                .block_entity(p)
                .and_then(|be| be.metadata())
                .is_some_and(|n| n.contains("lock"))
    })
}

// Rank the sides from the starting block. On a diagonal the path takes
// the first step towards the chest in ground neighbour order (N, E, S, W).
// The remaining offset therefore favours E, N, W, S on a tie.
fn chest_sides(pos: BlockPos, from: BlockPos) -> [Direction; 4] {
    use Direction::{East, North, South, West};
    let mut sides = [East, North, West, South];
    sides.sort_by_key(|side| {
        let [x, _, z] = side.step();
        x * (pos.x - from.x) + z * (pos.z - from.z)
    });
    sides
}

fn chest_in_reach(world: &World, mob: &Mob, pos: BlockPos) -> bool {
    let [x, y, z] = mob.pos;
    let from = block_at([x, y + 0.5, z]);
    if from.x.abs_diff(pos.x) > 2 || from.z.abs_diff(pos.z) > 2 {
        return false;
    }
    let body = mob.bbox();
    let origin = [pos.x, pos.y, pos.z].map(f64::from);
    if body.max[1] + 0.5 <= origin[1] {
        return false;
    }
    // Direct reach extends half a block past the golem on every axis.
    let boxes = world.block(pos).data().collision.boxes();
    if boxes.iter().any(|shape| {
        (0..3).all(|i| {
            body.max[i] + 0.5 > origin[i] + shape.min[i]
                && body.min[i] - 0.5 < origin[i] + shape.max[i]
        })
    }) {
        return true;
    }

    // A path can also finish beside a chest or its support. A higher
    // approach leads onto the lid instead of ending alongside it.
    if !mob.on_ground || from.y > pos.y {
        return false;
    }
    let base = BlockPos { y: from.y, ..pos };
    if base != pos && world.block(base).data().is_air() {
        return false;
    }
    let end = relative(base, chest_sides(pos, from)[0]);
    mob.at_waypoint(mob.ty.navigation.waypoint(world, mob, end))
}

impl Game {
    pub(in crate::game) fn build_copper_golem(&mut self, pos: BlockPos) {
        let base = self.world.block(pos);
        let top = relative(pos, Direction::Up);
        let mut tag = Compound::new().with("PersistenceRequired", true);
        let [x, _, z] = centre(pos);
        let (replace, y) = if base.block() == block::COPPER_GOLEM_STATUE.block() {
            if let Some(name) = self
                .world
                .block_entity(pos)
                .and_then(|be| be.metadata())
                .and_then(|n| n.compound("components"))
                .and_then(|c| c.get("minecraft:custom_name"))
            {
                tag.insert("CustomName", name.clone());
            }
            let yaw = match base.get(FACING).unwrap() {
                Direction::North => 180.,
                Direction::East => -90.,
                Direction::West => 90.,
                _ => 0.,
            };
            tag.insert("Rotation", vec![Tag::Float(yaw), Tag::Float(0.)]);
            (
                if base.get(WATERLOGGED) == Some(true) {
                    block::WATER
                } else {
                    block::AIR
                },
                f64::from(pos.y),
            )
        } else if let Some(chest) = copper::constructed_chest(base, self.world.block(top)) {
            tag.insert(
                "weather_state",
                AGES[usize::from(base.copper_finish().unwrap() % 4)],
            );
            (chest, f64::from(pos.y) + 1.05)
        } else {
            return;
        };
        let Ok(golem) = self.summon(NAME, [x, y, z], tag) else {
            return;
        };
        let mut level = blocks!(self);
        if source(replace) {
            for at in [top, pos] {
                let state = level.block(at);
                level.set_block(at, block::AIR, flags::DEFAULT);
                level.level_event(
                    None,
                    glowberry_protocol::packets::block::LevelEvent::DESTROY_BLOCK,
                    at,
                    i32::from(state.id()),
                );
            }
        }
        level.set_block(pos, replace, flags::DEFAULT);
        level.play_sound_at(
            None,
            [x, y, z],
            glowberry_data::SoundEventId::from_name("minecraft:entity.copper_golem.spawn").unwrap(),
            6,
            1.,
            1.,
        );
        let effects = level.effects;
        self.apply_effects(effects);
        if source(replace) {
            self.summon_criteria(golem);
        }
    }

    /// The deadline is absolute level time. A waxed golem has no clock,
    /// and a fully oxidised one rolls for a statue even with AI disabled.
    pub(super) fn weather_golem(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        if mob.health <= 0. || mob.no_ai || mob.vehicle != 0 {
            self.stop_sorting(slot);
        }
        let mob = self.entities.mob_mut(slot);
        let deadline = mob.golem().next;
        if deadline == WAXED || mob.health <= 0. {
            return false;
        }
        let now = self.world.game_time();
        if mob.state[0] < 3 {
            if now < deadline {
                return false;
            }
            if deadline != -1 {
                mob.state[0] += 1;
                mob.sync.dirty = true;
            }
            mob.golem_mut().next = if mob.state[0] == 3 {
                0
            } else {
                // An unloaded golem keeps its old deadline, so an overdue
                // stage can catch up on the next tick after loading.
                let start = if deadline == -1 { now } else { deadline };
                start + 504_000 + i64::from(self.world.block_random.next_int_below(48_001))
            };
            return false;
        }
        let at = block_at(mob.pos);
        if self.world.block_random.next_float() >= 0.0058
            || !mob.on_ground
            || mob.vehicle != 0
            || !self.world.block(at).data().is_replaceable()
        {
            return false;
        }
        let facing = horizontal_facing(mob.yaw);
        let pose = [
            CopperGolemPose::Standing,
            CopperGolemPose::Sitting,
            CopperGolemPose::Running,
            CopperGolemPose::Star,
        ][self.rng.below(4) as usize];
        let statue = block::OXIDIZED_COPPER_GOLEM_STATUE
            .with(FACING, facing)
            .unwrap()
            .with(COPPER_GOLEM_POSE, pose)
            .unwrap()
            .with(WATERLOGGED, self.world.block(at).data().fluid.is_water())
            .unwrap();
        let id = mob.id;
        let name = mob
            .extra
            .as_ref()
            .and_then(|n| n.get("CustomName"))
            .cloned();
        let held = mob.equipment("mainhand");
        self.stop_sorting(slot);
        let mut level = blocks!(self);
        if !level.set_block(at, statue, flags::DEFAULT) {
            return false;
        }
        level.play_sound(
            None,
            at,
            "minecraft:entity.copper_golem_become_statue",
            1.,
            1.,
        );
        let effects = level.effects;
        self.apply_effects(effects);
        if let Some(name) = name {
            self.name_statue(at, name);
        }
        if !held.is_empty() {
            self.mob_drop(centre(at), held);
        }
        let riders = self
            .entities
            .links
            .riders(id)
            .collect::<smallvec::SmallVec<[_; 2]>>();
        for rider in riders {
            self.unseat(rider);
        }
        self.release_leads(id);
        self.entities.mob_mut(slot).death_ticks = 20;
        true
    }

    pub(in crate::game) fn name_statue(&mut self, pos: BlockPos, name: Tag) {
        let nbt = Compound::new()
            .with("id", "minecraft:copper_golem_statue")
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z)
            .with(
                "components",
                Compound::new().with("minecraft:custom_name", name),
            );
        self.world
            .set_block_entity(pos, BlockEntityData::Unmodelled(Box::new(nbt)));
    }

    pub(super) fn take_from_golem(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let mob = self.entities.mob(slot);
        if mob.type_id.name() != NAME || !hand_full(mob) {
            return false;
        }
        let inventory = &self.players[index].inventory;
        let tool = if hand == Hand::Main {
            inventory.main_hand()
        } else {
            inventory.off_hand()
        };
        if !tool.is_empty() {
            return false;
        }
        let pos = mob.pos;
        let held = mob.equipment("mainhand");
        self.stop_sorting(slot);
        self.golem_hand(slot, ItemStack::EMPTY);
        self.entities.mob_mut(slot).golem_mut().job = Job::Search(1);
        self.mob_drop(pos, held);
        true
    }

    fn golem_hand(&mut self, slot: Slot, stack: ItemStack) {
        let old = self.entities.mob(slot).equipment("mainhand");
        self.gear_event(slot, &old, &stack);
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        let extra = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
        for (key, value) in [
            ("equipment", stack.to_nbt(|_| {}).map(Tag::compound)),
            (
                "drop_chances",
                (!stack.is_empty()).then_some(Tag::Float(2.0)),
            ),
        ] {
            if extra.compound(key).is_none() && value.is_some() {
                extra.insert(key, Compound::new());
            }
            if let Some(data) = extra.compound_mut(key) {
                if let Some(value) = value {
                    data.insert("mainhand", value);
                } else {
                    data.remove("mainhand");
                }
                if data.is_empty() {
                    extra.remove(key);
                }
            }
        }
        mob.golem_mut().visited.clear();
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(0, stack)],
            }),
        );
    }

    fn transfer_golem(&mut self, slot: Slot, chest: Container) {
        let mob = self.entities.mob(slot);
        if !hand_full(mob) {
            let Some(i) = first_stack(&self.world, chest) else {
                return;
            };
            let stack = chest.get(&self.world, i);
            let n = stack.count().min(16);
            let held = stack.with_count(n);
            let left = stack.with_count(stack.count() - n);
            if !chest.set(&mut self.world, i, left) {
                return;
            }
            self.golem_hand(slot, held);
        } else {
            let held = mob.equipment("mainhand");
            if !can_deposit(&self.world, chest, &held) {
                return;
            }
            let taken = chest.insert(&mut self.world, Direction::Up, &held, None);
            if taken == 0 {
                return;
            }
            self.golem_hand(slot, held.with_count(held.count() - taken));
        }
        chest.changed(&mut self.world);
    }

    pub(in crate::game) fn close_golem_chest(
        &mut self,
        first: MenuBlock,
        second: Option<MenuBlock>,
    ) {
        let first = self.world.open_inventories.close(first);
        let second = second.and_then(|p| self.world.open_inventories.close(p));
        if let Some(pos) = first.or(second)
            && let Some(kind) = StorageKind::for_block(self.world.block(pos).block())
        {
            self.change_viewers(kind, pos, first.and(second), false);
        }
    }

    fn stop_sorting(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        mob.sync.dirty |= mob.state[1] != 0;
        mob.state[1] = 0;
        let job = std::mem::replace(&mut mob.golem_mut().job, Job::Search(0));
        if let Job::Open { first, second, .. } = job {
            self.close_golem_chest(first, second);
        }
    }

    fn next_chest(&self, slot: Slot) -> Option<BlockPos> {
        let mob = self.entities.mob(slot);
        let here = block_at(mob.pos);
        let matches = if hand_full(mob) { destination } else { source };
        let world = &self.world;
        let seen = &mob.golem().visited;
        let dimension = world.dimension() as u8;
        let rules = &self.rules;
        super::nearest(world, here, [32, 8], matches, |p| {
            if seen.contains(&Place { dimension, pos: p }) {
                return None;
            }
            let chest = Container::at(world, rules, p)?;
            if !clear(world, chest) {
                return None;
            }
            Some(distance_squared(centre(p), mob.pos))
        })
    }

    // Projecting a chest onto the ground can target the roof above its lid.
    // Search for a standing place beside the nearest candidate first.
    fn approach_chest(&mut self, slot: Slot, pos: BlockPos) -> Option<Direction> {
        let mob = self.entities.mob(slot);
        chest_sides(pos, block_at(mob.pos))
            .into_iter()
            .find(|&side| {
                let at = relative(pos, side);
                self.world.block(at).data().is_air()
                    && self.pathfinder.can_reach_place(&self.world, mob, at)
            })
    }

    fn remember_chest(&mut self, slot: Slot, pos: BlockPos) {
        let dimension = self.world.dimension() as u8;
        let data = self.entities.mob_mut(slot).golem_mut();
        if data.visited.len() >= 10 {
            data.visited.clear();
        }
        data.visited.push(Place { dimension, pos });
        data.ttl = 6000;
    }

    pub(super) fn golem_goal(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.health <= 0. || mob.no_ai || mob.vehicle != 0 {
            return None;
        }
        let ticks = mob.ticks;
        let golem = mob.golem_mut();
        if golem.ttl > 0 {
            golem.ttl -= 1;
            if golem.ttl == 0 {
                golem.visited.clear();
            }
        }
        if ticks == 0 {
            golem.job = Job::Search(60 + self.rng.below(41) as u16);
        }
        let job = golem.job;
        let (pos, remaining) = match job {
            Job::Search(n) if n > 0 => {
                golem.job = Job::Search(n - 1);
                return None;
            }
            Job::Search(_) => {
                let Some(next) = self.next_chest(slot) else {
                    let data = self.entities.mob_mut(slot).golem_mut();
                    data.job = Job::Search(140);
                    data.ttl = data.ttl.min(140);
                    return None;
                };
                // Reaching the far corner on flat ground takes over 500 ticks.
                (next, 600)
            }
            Job::Walk { pos, remaining, .. } => (pos, remaining),
            Job::Open {
                first, remaining, ..
            } => (first.pos, u16::from(remaining)),
        };
        let mob = self.entities.mob(slot);
        let carrying = hand_full(mob);
        let state = self.world.block(pos);
        let chest = Container::at(&self.world, &self.rules, pos).filter(|c| {
            (if carrying {
                destination(state)
            } else {
                source(state)
            }) && clear(&self.world, *c)
        });
        let Some(chest) = chest else {
            self.stop_sorting(slot);
            return None;
        };
        let mut target = Target {
            feet: centre(pos),
            eyes: None,
            pursuit: Some(Pursuit::Hold),
        };
        let (primary, secondary) = chest.positions();
        let near = std::iter::once(primary)
            .chain(secondary)
            .any(|at| chest_in_reach(&self.world, mob, at));
        if let Job::Open { first, second, .. } = job {
            let open = &self.world.open_inventories;
            if !near
                || !open.contains(first)
                || second.is_some_and(|s| !open.contains(s))
                || chest.positions() != (first.pos, second.map(|s| s.pos))
            {
                self.stop_sorting(slot);
                return None;
            }
            if remaining == 1 {
                self.transfer_golem(slot, chest);
                self.stop_sorting(slot);
                self.entities.mob_mut(slot).golem_mut().job = Job::Search(1);
            } else {
                self.entities.mob_mut(slot).golem_mut().job = Job::Open {
                    first,
                    second,
                    remaining: remaining as u8 - 1,
                };
            }
        } else if near {
            if !chest.unpack(&mut self.world) {
                self.remember_chest(slot, pos);
                self.stop_sorting(slot);
                return None;
            }
            let first = self.world.open_inventories.open(primary);
            let second = secondary.map(|pos| self.world.open_inventories.open(pos));
            let kind = StorageKind::for_block(state.block()).unwrap();
            self.change_viewers(kind, primary, secondary, true);
            self.remember_chest(slot, pos);
            let mob = self.entities.mob_mut(slot);
            mob.golem_mut().job = Job::Open {
                first,
                second,
                remaining: 59,
            };
            let (action, sound) = if carrying {
                if can_deposit(&self.world, chest, &mob.equipment("mainhand")) {
                    (3, "minecraft:entity.copper_golem.item_drop")
                } else {
                    (4, "minecraft:entity.copper_golem.item_no_drop")
                }
            } else if first_stack(&self.world, chest).is_some() {
                (1, "minecraft:entity.copper_golem.no_item_get")
            } else {
                (2, "minecraft:entity.copper_golem.no_item_no_get")
            };
            mob.state[1] = action;
            mob.sync.dirty = true;
            if !mob.flags.silent() {
                let pos = mob.pos;
                self.entity_sound_from(sound, pos, 1., 1., 6);
            }
        } else if remaining > 0 {
            let side = match job {
                Job::Walk { side, .. } => side,
                _ => self.approach_chest(slot, pos),
            };
            self.entities.mob_mut(slot).golem_mut().job = Job::Walk {
                pos,
                side,
                remaining: remaining - 1,
            };
            target.feet = centre(side.map_or(pos, |s| relative(pos, s)));
            target.feet[1] -= 0.5;
            target.pursuit = Some(Pursuit::Visit {
                speed: 1.,
                close: 0.5,
            });
        } else {
            self.remember_chest(slot, pos);
            self.stop_sorting(slot);
            return None;
        }
        Some(target)
    }
}

#[cfg(test)]
mod tests;
