//! Area effects run in block entity order. Only the client draws the beam
//! and the conduit eye, from the same blocks it gets in the chunk.
use super::{Game, advancements::Event, effects::Living};
use crate::{
    block_entity::BlockEntityData,
    container::{ContainerKind, StationKind},
    effects::{Effect, EffectId},
    entity::{intersects, mob::block_at, projectile, saved},
    world::{World, chunk::ChunkPos},
};
use glowberry_data::{Aabb, block, tags};
use glowberry_protocol::{
    item::ItemStack,
    packets::{
        block::{BlockPos, Sound},
        play::GameMode,
    },
};

fn valid(level: i32, primary: &str, secondary: Option<&str>) -> bool {
    let required = match primary {
        "minecraft:speed" | "minecraft:haste" => 1,
        "minecraft:resistance" | "minecraft:jump_boost" => 2,
        "minecraft:strength" => 3,
        _ => return false,
    };
    level >= required
        && secondary.is_none_or(|s| level == 4 && (s == primary || s == "minecraft:regeneration"))
}

// A scan sees at most ten blocks per tick. The last completed result stays
// in force while scanning a tall column. Colour filters transmit the beam.
const CLEAR: u16 = 1 << 15;
fn scan(world: &World, pos: BlockPos, previous: u16) -> u16 {
    let Some(chunk) = world.loaded(ChunkPos::of_block(pos)) else {
        return 0;
    };
    let (x, z) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
    let top = chunk.height(0, x, z).min(world.max_y());
    let start = pos.y + i32::from(previous & !CLEAR);
    let end = (start + 9).min(top);
    for y in start..=end {
        let state = chunk.block(x, y, z);
        if state.data().light_block == 15 && state != block::BEDROCK {
            return 0;
        }
    }
    if end == top {
        CLEAR
    } else {
        (previous & CLEAR) | (end + 1 - pos.y) as u16
    }
}

fn pyramid(world: &World, pos: BlockPos) -> i32 {
    for depth in 1..=4 {
        if pos.y - depth < world.min_y() {
            return depth - 1;
        }
        for z in pos.z - depth..=pos.z + depth {
            let mut x = pos.x - depth;
            while x <= pos.x + depth {
                let Some(chunk) = world.loaded(ChunkPos::of_block(BlockPos::new(x, pos.y, z)))
                else {
                    return depth - 1;
                };
                let last = (x | 15).min(pos.x + depth);
                for column in x..=last {
                    let state =
                        chunk.block((column & 15) as usize, pos.y - depth, (z & 15) as usize);
                    if !tags::block::BEACON_BASE_BLOCKS.contains(state.block().0) {
                        return depth - 1;
                    }
                }
                x = last + 1;
            }
        }
    }
    4
}

fn area(pos: BlockPos, radius: f64) -> Aabb {
    let origin = [pos.x, pos.y, pos.z].map(f64::from);
    Aabb {
        min: origin.map(|p| p - radius),
        max: origin.map(|p| p + 1.0 + radius),
    }
}

impl Game {
    fn power_sound(&mut self, pos: BlockPos, name: &str) {
        let centre = [pos.x, pos.y, pos.z].map(|p| f64::from(p) + 0.5);
        self.entity_sound_from(name, centre, 1.0, 1.0, Sound::BLOCKS);
    }

    pub(super) fn select_beacon(&mut self, index: usize, powers: [Option<i32>; 2]) {
        let player = &mut self.players[index];
        let Some(container) = &mut player.open_container else {
            return;
        };
        if player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
            || !container.still_valid(player.position, &self.world)
        {
            return;
        }
        let ContainerKind::Workstation(station) = &mut container.kind else {
            return;
        };
        if station.kind != StationKind::Beacon || station.inputs[0].is_empty() {
            return;
        }
        let pos = station.pos;
        let Some(BlockEntityData::Beacon(data, _)) =
            self.world.block_entity(pos).map(|be| &be.data)
        else {
            return;
        };
        let [primary, secondary] =
            powers.map(|id| EffectId::registry().entries.get(id? as usize).copied());
        let Some(primary) = primary else { return };
        if powers[1].is_some() != secondary.is_some()
            || !valid(data.int("Levels").unwrap_or_default(), primary, secondary)
        {
            return;
        }
        station.inputs[0] = ItemStack::EMPTY;
        let BlockEntityData::Beacon(data, _) = &mut self.world.block_entity_mut(pos).unwrap().data
        else {
            unreachable!()
        };
        data.insert("primary_effect", primary);
        data.remove("secondary_effect");
        if let Some(second) = secondary {
            data.insert("secondary_effect", second);
        }
        self.power_sound(pos, "minecraft:block.beacon.power_select");
        self.send_block_entity(pos);
    }

    pub(super) fn tick_beacon(&mut self, pos: BlockPos) {
        let Some(BlockEntityData::Beacon(data, progress)) =
            self.world.block_entity(pos).map(|be| &be.data)
        else {
            return;
        };
        let previous = progress.get();
        progress.set(scan(&self.world, pos, previous));
        if previous & CLEAR == 0 || self.world.game_time() % 80 != 0 {
            return;
        }
        let old = data.int("Levels").unwrap_or_default();
        let level = pyramid(&self.world, pos);
        let [primary, secondary] = ["primary_effect", "secondary_effect"]
            .map(|key| data.str(key).and_then(EffectId::named));
        if old != level {
            let BlockEntityData::Beacon(data, _) =
                &mut self.world.block_entity_mut(pos).unwrap().data
            else {
                unreachable!()
            };
            data.insert("Levels", level);
        }
        if level == 0 {
            if old > 0 {
                self.power_sound(pos, "minecraft:block.beacon.deactivate");
            }
            return;
        }
        if let Some(primary) = primary {
            let mut region = area(pos, f64::from((level + 1) * 10));
            region.max[1] = f64::from(self.world.max_y()) + 1.0;
            let duration = 180 + 40 * level;
            let amplifier = u8::from(level == 4 && Some(primary) == secondary);
            for i in 0..self.players.len() {
                let p = &self.players[i];
                if p.game_mode == GameMode::Spectator || !intersects(&region, &p.hitbox()) {
                    continue;
                }
                self.add_effect(
                    Living::Player(i),
                    Effect::area(primary, duration, amplifier),
                );
                if level == 4
                    && let Some(second) = secondary
                    && second != primary
                {
                    self.add_effect(Living::Player(i), Effect::area(second, duration, 0));
                }
            }
        }
        self.power_sound(pos, "minecraft:block.beacon.ambient");
        if old == 0 {
            self.power_sound(pos, "minecraft:block.beacon.activate");
            let mut nearby = area(pos, 10.0);
            nearby.min[1] -= 4.0;
            nearby.max[1] += 5.0;
            for i in 0..self.players.len() {
                if intersects(&nearby, &self.players[i].hitbox()) {
                    self.trigger(
                        i,
                        "minecraft:construct_beacon",
                        Event {
                            count: Some(level),
                            ..Default::default()
                        },
                    );
                }
            }
        }
    }
}

fn frame(world: &World, pos: BlockPos) -> i32 {
    let mut count = 0;
    for x in -2i32..=2 {
        for z in -2i32..=2 {
            let at = BlockPos::new(pos.x + x, pos.y, pos.z + z);
            let chunk = world.loaded(ChunkPos::of_block(at));
            for y in -2i32..=2 {
                let inner = x.abs().max(y.abs()).max(z.abs()) <= 1;
                if !inner && x * y * z != 0 {
                    continue;
                }
                let state = chunk
                    .filter(|_| (world.min_y()..=world.max_y()).contains(&(pos.y + y)))
                    .map_or(block::AIR, |c| {
                        c.block((at.x & 15) as usize, pos.y + y, (at.z & 15) as usize)
                    });
                if inner {
                    if !state.data().fluid.is_water() {
                        return 0;
                    }
                } else if tags::block::CONDUIT_EFFECT_BLOCK.contains(state.block().0) {
                    count += 1;
                }
            }
        }
    }
    count
}

fn rain(world: &World, pos: BlockPos) -> bool {
    world.rains_at(pos) && world.precipitation_at(pos) == Some(crate::block::Precipitation::Rain)
}

fn within(origin: BlockPos, point: [f64; 3], radius: i32) -> bool {
    let at = block_at(point);
    let delta = [at.x - origin.x, at.y - origin.y, at.z - origin.z].map(i64::from);
    delta.iter().map(|x| x * x).sum::<i64>() < i64::from(radius * radius)
}

impl Game {
    pub(super) fn tick_conduit(&mut self, pos: BlockPos) {
        let Some(BlockEntityData::Conduit(data, clock)) =
            self.world.block_entity(pos).map(|be| &be.data)
        else {
            return;
        };
        let time = self.world.game_time();
        // Zero denotes an inactive frame. Otherwise count down to the
        // next short ambient sound between structure checks.
        let remaining = clock.get();
        let was_active = remaining != 0;
        let check = time % 40 == 0;
        if !check && !was_active {
            return;
        }
        let target = if check {
            saved::read_uuid(data, "Target")
        } else {
            None
        };
        let count = if check { frame(&self.world, pos) } else { 0 };
        let active = if check { count >= 16 } else { was_active };
        let short = active && remaining <= 1;
        clock.set(if !active {
            0
        } else if short {
            61 + self.rng.below(40) as u16
        } else {
            remaining - 1
        });
        if active != was_active {
            self.power_sound(
                pos,
                if active {
                    "minecraft:block.conduit.activate"
                } else {
                    "minecraft:block.conduit.deactivate"
                },
            );
        }
        if check && active {
            let radius = count / 7 * 16;
            for i in 0..self.players.len() {
                let p = &self.players[i];
                if p.game_mode != GameMode::Spectator
                    && within(pos, p.position, radius)
                    && (projectile::touches_water(&self.world, p.hitbox())
                        || rain(&self.world, block_at(p.position))
                        || rain(&self.world, block_at(p.actor().eye_position())))
                {
                    self.add_effect(
                        Living::Player(i),
                        Effect::area(EffectId::named("minecraft:conduit_power").unwrap(), 260, 0),
                    );
                }
            }
        }
        if check && (count == 42 || target.is_some()) {
            self.hunt(pos, count == 42, target);
        }
        if active && time % 80 == 0 {
            self.power_sound(pos, "minecraft:block.conduit.ambient");
        }
        if short {
            self.power_sound(pos, "minecraft:block.conduit.ambient.short");
        }
    }

    fn hunt(&mut self, pos: BlockPos, hunting: bool, old: Option<u128>) {
        let mut victim = None;
        if hunting {
            let region = area(pos, 8.0);
            let mut candidates = 0;
            self.entities.visit_sections(&region, |slot| {
                if !slot.is_mob() {
                    return;
                }
                let mob = self.entities.mob(slot);
                if mob.health <= 0.0 || !intersects(&region, &mob.bbox()) {
                    return;
                }
                if let Some(uuid) = old {
                    if mob.uuid.as_u128() == uuid && within(pos, mob.pos, 8) {
                        victim = Some(slot);
                    }
                } else if glowberry_data::spawns::category(mob.type_id)
                    == Some(glowberry_data::spawns::Category::Monster)
                    && (projectile::touches_water(&self.world, mob.bbox())
                        || rain(&self.world, block_at(mob.pos)))
                {
                    candidates += 1;
                    if self.rng.below(candidates) == 0 {
                        victim = Some(slot);
                    }
                }
            });
        }
        let target = victim.map(|slot| self.entities.mob(slot).uuid.as_u128());
        if let Some(slot) = victim {
            self.entity_sound_from(
                "minecraft:block.conduit.attack.target",
                self.entities.mob(slot).pos,
                1.0,
                1.0,
                Sound::BLOCKS,
            );
            self.damage_mob(slot, 4.0, "minecraft:magic", None, 0, false);
        }
        if target != old {
            let BlockEntityData::Conduit(data, _) =
                &mut self.world.block_entity_mut(pos).unwrap().data
            else {
                unreachable!()
            };
            if let Some(uuid) = target {
                data.insert("Target", saved::uuid_words(uuid));
            } else {
                data.remove("Target");
            }
            self.send_block_entity(pos);
        }
    }
}

#[cfg(test)]
mod tests;
