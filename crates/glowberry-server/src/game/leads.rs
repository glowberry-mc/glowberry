//! The saved leash belongs to the mob. A knot is a shared, temporary
//! endpoint, rebuilt from the fence coordinates when its chunk arrives.
use super::{BlockPos, Game, GameMode, Hand, Player, encode, play};
use crate::{
    entity::{
        Entities, Slot,
        mob::{Mob, Pursuit, Target},
        riding::{Knot, Lead, LeadTarget},
    },
    loot,
    world::chunk::ChunkPos,
};
use glowberry_data::{EntityTypeId, tags};

fn centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|v| f64::from(v) + 0.5)
}

pub(super) fn knot_position(pos: BlockPos) -> [f64; 3] {
    let [x, y, z] = centre(pos);
    [x, y - 0.125, z]
}

fn squared(delta: [f64; 3]) -> f64 {
    delta.into_iter().map(|d| d * d).sum()
}

fn between(from: [f64; 3], to: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| to[i] - from[i])
}

pub(super) fn within_reach(mut delta: [f64; 3], height_difference: f64, snap: f64) -> bool {
    delta[1] += height_difference * 0.5;
    squared(delta) <= snap * snap
}

pub(super) fn pull(mob: &mut Mob, mut delta: [f64; 3], holder_height: f64) {
    // The elastic force acts at the front of the mob, not at its feet.
    let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
    let [width, height, _] = mob.dimensions();
    delta[0] += width * 0.5 * sin;
    delta[1] += (holder_height - height) * 0.5;
    delta[2] -= width * 0.5 * cos;
    let distance = squared(delta).sqrt();
    let Some(leash) = mob.ty.riding.leash else {
        return;
    };
    if distance > leash.elastic {
        let mut tension = (distance - leash.elastic) * 0.24 / distance;
        delta[1] *= 0.25;
        // It pulls harder on whatever is getting away.
        if (0..3).map(|i| mob.vel[i] * delta[i]).sum::<f64>() < 0. {
            tension /= 0.3;
        }
        for (velocity, axis) in mob.vel.iter_mut().zip(delta) {
            *velocity += axis * tension - *velocity * 0.11;
        }
        mob.fall = 0.;
    }
}

impl Game {
    fn attach(&mut self, slot: Slot, holder: i32, target: LeadTarget) {
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        mob.flags.set_leashed(true);
        if let Some(knot) = self.entities.links.set_lead(Lead {
            mob: id,
            holder,
            unresolved_ticks: 0,
            target,
        }) {
            self.untrack_entities(&[knot]);
        }
        self.send_link(id, holder);
    }

    fn send_link(&self, entity: i32, holder: i32) {
        let packet = encode(&play::SetEntityLink { entity, holder });
        for viewer in &self.players {
            if viewer.tracking.contains(&entity) && knows(&self.entities, viewer, holder) {
                viewer.send_bytes(packet.clone());
            }
        }
    }

    fn detach(&mut self, index: usize, drop: bool) {
        let link = self.entities.links.leads.remove(index);
        if let Some(knot) = self.entities.links.untie(link) {
            self.untrack_entities(&[knot]);
        }
        let Some(slot) = self.entities.by_id(link.mob) else {
            return;
        };
        let mob = self.entities.mob_mut(slot);
        let pos = mob.pos;
        mob.flags.set_leashed(false);
        self.send_link(link.mob, 0);
        if drop
            && self
                .world
                .game_rules()
                .get_bool("minecraft:entity_drops", true)
        {
            self.mob_drop(pos, loot::farm_stack("lead", 1));
        }
    }

    /// Ties a mob to what its data now names, or to nothing. The other end is
    /// looked for on its next tick, as after a load.
    pub(super) fn retie(&mut self, slot: Slot, target: Option<LeadTarget>) {
        let mob = self.entities.mob(slot).id;
        if let Some(index) = self.entities.links.lead(mob) {
            self.detach(index, false);
        }
        if let Some(target) = target {
            self.entities.links.set_lead(Lead {
                mob,
                holder: 0,
                unresolved_ticks: 0,
                target,
            });
        }
    }

    pub(super) fn release_leads(&mut self, id: i32) {
        for i in (0..self.entities.links.leads.len()).rev() {
            let link = self.entities.links.leads[i];
            if link.mob == id || link.holder == id {
                self.detach(i, true);
            }
        }
    }

    pub(super) fn lead_interaction(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let mob = self.entities.mob(slot);
        let p = &self.players[index];
        let held = match hand {
            Hand::Main => p.inventory.main_hand(),
            Hand::Off => p.inventory.off_hand(),
        };
        let creative = p.game_mode == GameMode::Creative;
        let id = p.entity_id;
        let pos = mob.pos;
        if let Some(i) = self.entities.links.lead(mob.id) {
            let shears = held.item().name() == "minecraft:shears";
            if self.entities.links.leads[i].holder == id || shears {
                self.detach(i, !creative);
                self.entity_sound("minecraft:item.lead.untied", pos, 1., 1.);
                let event = glowberry_data::game_event::ENTITY_INTERACT;
                self.world.game_event(&self.rules, event, pos, false, None);
                if shears {
                    self.damage_held_item(index, hand == Hand::Off, 1);
                }
                return true;
            }
            return false;
        }
        if held.item().name() != "minecraft:lead"
            || mob.ty.riding.leash.is_none()
            || mob.ty.riding.leash_when.is_some_and(|when| !when(mob))
            || mob.vehicle != 0
        {
            return false;
        }
        self.attach(slot, id, LeadTarget::Entity(p.uuid));
        self.entity_sound("minecraft:item.lead.tied", pos, 1., 1.);
        if !creative {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        true
    }

    pub(super) fn tie_fence(&mut self, index: usize, pos: BlockPos) -> bool {
        if self.entities.links.leads.is_empty()
            || !tags::block::FENCES.contains(self.world.block(pos).block().0)
        {
            return false;
        }
        let id = self.players[index].entity_id;
        let mut tied = false;
        for i in 0..self.entities.links.leads.len() {
            let link = self.entities.links.leads[i];
            if link.holder == id
                && let Some(slot) = self.entities.by_id(link.mob)
                && let Some(leash) = self.entities.mob(slot).ty.riding.leash
                && squared(between(self.entities.mob(slot).pos, centre(pos))) <= leash.snap.powi(2)
            {
                let knot = self
                    .entities
                    .links
                    .tie(pos, link.mob, &mut self.next_entity_id);
                self.attach(slot, knot, LeadTarget::Fence(pos));
                tied = true;
            }
        }
        if tied {
            self.entity_sound("minecraft:item.lead.tied", knot_position(pos), 1., 1.);
        }
        tied
    }

    pub(super) fn use_knot(&mut self, index: usize, id: i32, attack: bool) -> bool {
        let Some(pos) = self.entities.links.knot(id).map(|k| k.pos) else {
            return false;
        };
        let p = &self.players[index];
        if p.game_mode == GameMode::Spectator
            || p.vitals.is_dead()
            || !p.tracking.contains(&id)
            || !p.actor().can_reach(pos)
            || self.spawn_protects(index, pos)
        {
            return true;
        }
        let owner = p.entity_id;
        let uuid = p.uuid;
        let creative = p.game_mode == GameMode::Creative;
        let cut = attack || p.inventory.main_hand().item().name() == "minecraft:shears";
        if !cut && self.tie_fence(index, pos) {
            return true;
        }
        // Punching removes the knot now. Its animals lose their leads on
        // the next leash tick, with a single sound for the whole group.
        if attack && !creative {
            self.entities.links.remove_knot(id);
            self.untrack_entities(&[id]);
            self.entity_sound("minecraft:item.lead.untied", knot_position(pos), 1., 1.);
            return true;
        }
        let mut changed = false;
        for i in (0..self.entities.links.leads.len()).rev() {
            let link = self.entities.links.leads[i];
            if link.holder != id {
                continue;
            }
            if cut {
                self.detach(i, !creative);
            } else if let Some(slot) = self.entities.by_id(link.mob) {
                self.attach(slot, owner, LeadTarget::Entity(uuid));
            }
            changed = true;
        }
        if changed {
            let sound = if cut {
                "minecraft:item.lead.untied"
            } else {
                "minecraft:item.lead.tied"
            };
            self.entity_sound(sound, knot_position(pos), 1., 1.);
            if cut && !attack {
                self.damage_held_item(index, false, 1);
            }
        }
        true
    }

    fn lead_holder(&self, id: i32) -> Option<([f64; 3], f64)> {
        if let Some(slot) = self.entities.by_id(id) {
            let mob = self.entities.mob(slot);
            return Some((mob.pos, mob.dimensions()[1]));
        }
        self.players
            .iter()
            .find(|p| p.entity_id == id)
            .map(|p| (p.position, 1.8))
    }

    /// Check the lead before movement, including on the first turn after
    /// death. The dropped item joins the next entity pass.
    pub(super) fn tick_lead(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let Some(i) = self.entities.links.lead(mob.id) else {
            return;
        };
        let link = self.entities.links.leads[i];
        if mob.health <= 0. || mob.vehicle != 0 {
            self.detach(i, true);
            return;
        }
        let (holder, pos, height) = match link.target {
            LeadTarget::Fence(pos) => {
                if link.holder != 0 && self.entities.links.knot(link.holder).is_none() {
                    self.detach(i, true);
                    return;
                }
                if !self.world.has_entity_chunk(ChunkPos::of_block(pos)) {
                    return;
                }
                let id = if link.holder == 0 {
                    self.entities
                        .links
                        .tie(pos, link.mob, &mut self.next_entity_id)
                } else {
                    link.holder
                };
                (id, knot_position(pos), 0.)
            }
            LeadTarget::Entity(uuid) => {
                let holder = if link.holder != 0 {
                    Some(link.holder)
                } else {
                    self.players
                        .iter()
                        .find(|p| p.uuid == uuid)
                        .map(|p| p.entity_id)
                        .or_else(|| {
                            self.entities
                                .find_mob_by_uuid(uuid.as_u128())
                                .map(|s| self.entities.mob(s).id)
                        })
                };
                let Some((id, (pos, height))) =
                    holder.and_then(|id| Some((id, self.lead_holder(id)?)))
                else {
                    // Allow time for a neighbouring chunk or a player to return.
                    self.entities.mob_mut(slot).flags.set_leashed(false);
                    let pending = &mut self.entities.links.leads[i];
                    pending.holder = 0;
                    pending.unresolved_ticks += 1;
                    if pending.unresolved_ticks > 100 {
                        self.detach(i, true);
                    }
                    return;
                };
                if let Some(slot) = self.entities.by_id(id)
                    && self.entities.mob(slot).health <= 0.
                {
                    self.detach(i, true);
                    return;
                }
                (id, pos, height)
            }
        };
        if holder != link.holder {
            self.entities.mob_mut(slot).flags.set_leashed(true);
            self.entities.links.leads[i].holder = holder;
            self.entities.links.leads[i].unresolved_ticks = 0;
            self.send_link(link.mob, holder);
        }
        let mob = self.entities.mob_mut(slot);
        let delta = between(mob.pos, pos);
        let Some(leash) = mob.ty.riding.leash else {
            return;
        };
        if !within_reach(delta, height - mob.dimensions()[1], leash.snap) {
            self.entity_sound("minecraft:item.lead.break", pos, 1., 1.);
            self.detach(i, true);
        } else if !mob.no_ai && squared(delta) > (leash.elastic - 1.).powi(2) {
            pull(mob, delta, height);
        }
    }

    /// Where a mob's lead is held, once it is.
    pub(super) fn lead_post(&self, slot: Slot) -> Option<[f64; 3]> {
        let mob = self.entities.mob(slot);
        let lead = self.entities.links.lead(mob.id)?;
        let link = self.entities.links.leads[lead];
        match link.target {
            LeadTarget::Fence(pos) => Some(knot_position(pos)),
            LeadTarget::Entity(_) => Some(self.lead_holder(link.holder)?.0),
        }
    }

    pub(super) fn lead_target(&self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if !mob.flags.leashed() || mob.no_ai {
            return None;
        }
        let link = self.entities.links.leads[self.entities.links.lead(mob.id)?];
        if link.holder == 0 {
            return None;
        }
        let feet = match link.target {
            LeadTarget::Fence(pos) => knot_position(pos),
            LeadTarget::Entity(_) => self.lead_holder(link.holder)?.0,
        };
        let pursuit = if squared(between(mob.pos, feet)) > mob.ty.riding.leash?.elastic.powi(2) {
            Pursuit::Hold
        } else {
            Pursuit::Visit {
                speed: 1.,
                close: 2.,
            }
        };
        Some(Target {
            feet,
            eyes: None,
            pursuit: Some(pursuit),
        })
    }

    // A shared knot checks its support after the mobs tick. Its leads
    // come off on their next tick, just as when a player punches it.
    pub(super) fn tick_knots(&mut self) {
        for i in (0..self.entities.links.knots().len()).rev() {
            let knot = &mut self.entities.links.knots_mut()[i];
            let (id, pos) = (knot.id, knot.pos);
            if !self.world.has_entity_chunk(ChunkPos::of_block(pos)) {
                continue;
            }
            // A restored knot can start without a fence. Once supported,
            // breaking its fence removes it without another grace period.
            if tags::block::FENCES.contains(self.world.block(pos).block().0) {
                knot.support_grace = 0;
            } else if knot.support_grace <= 1 {
                self.entities.links.remove_knot(id);
                self.untrack_entities(&[id]);
            } else {
                knot.support_grace -= 1;
            }
        }
    }

    pub(super) fn sync_knots(&mut self) {
        for knot in self.entities.links.knots() {
            let mut packet = None;
            for player in &mut self.players {
                if !player.tracking.contains(&knot.id)
                    && knot_visible(knot, player)
                    && player.out.can_send_bulk()
                {
                    player.tracking.insert(knot.id);
                    let body = packet.get_or_insert_with(|| {
                        encode(&play::AddEntity {
                            entity_id: knot.id,
                            uuid: knot.uuid,
                            kind: i32::from(
                                EntityTypeId::from_name("minecraft:leash_knot").unwrap().0,
                            ),
                            position: knot_position(knot.pos),
                            yaw: 0.,
                            pitch: 0.,
                            head_yaw: 0.,
                            data: 0,
                            velocity: [0.; 3],
                        })
                    });
                    player.send_bytes(body.clone());
                    for &entity in &knot.mobs {
                        if player.tracking.contains(&entity) {
                            player.send(&play::SetEntityLink {
                                entity,
                                holder: knot.id,
                            });
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn knot_visible(knot: &Knot, player: &Player) -> bool {
    player.chunks.sent.contains(&ChunkPos::of_block(knot.pos))
        && squared(between(player.position, centre(knot.pos))) <= 64. * 64.
}

fn knows(entities: &Entities, p: &Player, id: i32) -> bool {
    p.tracking.contains(&id)
        || match entities.by_id(id) {
            // A marker is named to everyone, as nobody is ever shown one.
            Some(slot) => slot.pool() == crate::entity::PROPS && entities.prop(slot).is_marker(),
            None => entities.links.knot(id).is_none(),
        }
}

/// Either end can enter view first, even on different ticks when the
/// connection's bulk queue fills up.
pub(super) fn pair_links(entities: &Entities, p: &Player, id: i32) {
    for lead in &entities.links.leads {
        if (lead.mob == id || lead.holder == id)
            && lead.holder != 0
            && p.tracking.contains(&lead.mob)
            && knows(entities, p, lead.holder)
        {
            p.send(&play::SetEntityLink {
                entity: lead.mob,
                holder: lead.holder,
            });
        }
    }
    let parent = entities.by_id(id).and_then(|slot| entities.parent(slot));
    for vehicle in [Some(id), parent].into_iter().flatten() {
        if !p.tracking.contains(&vehicle) {
            continue;
        }
        let passengers: smallvec::SmallVec<[_; 2]> = entities
            .links
            .riders(vehicle)
            .filter(|&child| knows(entities, p, child))
            .collect();
        if !passengers.is_empty() {
            p.send(&play::SetPassengers {
                vehicle,
                passengers: &passengers,
            });
        }
    }
}
