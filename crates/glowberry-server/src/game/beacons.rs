//! Area effects run in block entity order. Only the client draws the beam
//! and the conduit eye, from the same blocks it gets in the chunk.
use super::{Game, advancements::Event, effects::Living};
use crate::{
    block_entity::BlockEntityData,
    container::{ContainerKind, StationKind},
    effects::{Effect, EffectId},
    entity::{intersects, mob::block_at, projectile, saved},
    world::{BeaconTick, ConduitTick, World},
};
use glowberry_data::Aabb;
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

/// Whether a beacon of any size can give `effect`.
pub(crate) fn beacon_grants(effect: &str) -> bool {
    let id = match effect.contains(':') {
        true => effect.to_owned(),
        false => format!("minecraft:{effect}"),
    };
    id == "minecraft:regeneration" || valid(4, &id, None)
}

fn area(pos: BlockPos, radius: f64) -> Aabb {
    let origin = [pos.x, pos.y, pos.z].map(f64::from);
    Aabb {
        min: origin.map(|p| p - radius),
        max: origin.map(|p| p + 1.0 + radius),
    }
}

impl Game {
    pub(super) fn power_sound(&mut self, pos: BlockPos, name: &str) {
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
        let Some(BlockEntityData::Beacon(data)) = self.world.block_entity(pos).map(|be| &be.data)
        else {
            return;
        };
        let [primary, secondary] =
            powers.map(|id| EffectId::registry().entries.get(id? as usize).copied());
        let Some(primary) = primary else { return };
        if powers[1].is_some() != secondary.is_some() || !valid(data.level(), primary, secondary) {
            return;
        }
        station.inputs[0] = ItemStack::EMPTY;
        let BlockEntityData::Beacon(data) = &mut self.world.block_entity_mut(pos).unwrap().data
        else {
            unreachable!()
        };
        data.powers = [Some(primary), secondary].map(|name| name.and_then(EffectId::named));
        if let Some(extra) = &mut data.extra {
            extra.remove("primary_effect");
            extra.remove("secondary_effect");
        }
        self.power_sound(pos, "minecraft:block.beacon.power_select");
        self.send_block_entity(pos);
    }

    pub(super) fn tick_beacon(&mut self, pos: BlockPos, tick: BeaconTick) {
        let BeaconTick {
            level,
            old,
            powers: [primary, secondary],
            completed,
        } = tick;
        if level == 0 {
            if completed && old > 0 {
                self.power_sound(pos, "minecraft:block.beacon.deactivate");
            }
            return;
        }
        if let Some(primary) = primary {
            let mut region = area(pos, f64::from((level + 1) * 10));
            region.max[1] += f64::from(self.world.max_y() - self.world.min_y() + 1);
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
        if completed && old == 0 {
            self.power_sound(pos, "minecraft:block.beacon.activate");
            let nearby = Aabb {
                min: [pos.x - 10, pos.y - 9, pos.z - 10].map(f64::from),
                max: [pos.x + 10, pos.y + 5, pos.z + 10].map(f64::from),
            };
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

/// Whether rain rather than snow falls there, in a biome that gets any.
pub(super) fn rain(world: &World, pos: BlockPos) -> bool {
    world.rains_at(pos) && world.precipitation_at(pos) == Some(crate::block::Precipitation::Rain)
}

fn wet(world: &World, bounds: Aabb, feet: [f64; 3], eye_y: f64) -> bool {
    projectile::touches_water(world, bounds)
        || rain(world, block_at(feet))
        || rain(world, block_at([feet[0], eye_y, feet[2]]))
}

fn within(origin: BlockPos, point: [f64; 3], radius: i32) -> bool {
    let at = block_at(point);
    let delta = [at.x - origin.x, at.y - origin.y, at.z - origin.z].map(i64::from);
    delta.iter().map(|x| x * x).sum::<i64>() < i64::from(radius * radius)
}

impl Game {
    pub(super) fn tick_conduit(&mut self, pos: BlockPos, tick: ConduitTick) {
        let ConduitTick {
            active,
            was_active,
            short,
            count,
            target,
        } = tick;
        let time = self.world.game_time();
        let check = time % 40 == 0;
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
                    && wet(
                        &self.world,
                        p.hitbox(),
                        p.position,
                        p.actor().eye_position()[1],
                    )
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
                    && wet(
                        &self.world,
                        mob.bbox(),
                        mob.pos,
                        mob.pos[1] + mob.dimensions()[2],
                    )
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
