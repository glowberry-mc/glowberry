//! The saved leash belongs to the mob. A knot is a shared, temporary
//! endpoint, rebuilt from the fence coordinates when its chunk arrives.
use super::{BlockPos, Game, GameMode, Hand, Player, encode, play};
use crate::{
    entity::{
        Entities, Slot,
        mob::{Pursuit, Target, block_at},
        physics,
        riding::{Knot, Lead, LeadTarget, Post},
    },
    loot,
    world::chunk::ChunkPos,
};
use glowberry_data::{EntityTypeId, game_event, tags};
use smallvec::SmallVec;

/// A taut lead slows what it pulls and swings it round.
const TAUT_DRAG: f64 = 0.89;
const SPIN_DRAG: f64 = 0.91;
/// How hard a lead pulls for each block it is stretched, and how much harder
/// while what it pulls is still getting away.
const STRENGTH: f64 = 0.24;
const PARTING: f64 = 10. / 3.;
const SWING: f64 = 125. / 3.;

fn centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|v| f64::from(v) + 0.5)
}

pub(super) use crate::entity::riding::knot_position;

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

/// What a taut lead does to whatever it pulls.
#[derive(Default)]
pub(super) struct Tug {
    pub force: [f64; 3],
    pub twist: f64,
    pub taut: bool,
}

/// One rope runs from the front of what it pulls to the middle of the holder.
/// Four run between matching corners and share the work.
pub(super) fn pull(
    towed: &Post,
    velocity: [f64; 3],
    holder: &Post,
    elastic: f64,
    by_four: bool,
) -> Tug {
    let turned = |post: &Post, [side, ahead]: [f64; 2]| {
        let (sin, cos) = f64::from(post.yaw).to_radians().sin_cos();
        let half = post.width * 0.5;
        [
            half * (side * cos - ahead * sin),
            half * (side * sin + ahead * cos),
        ]
    };
    let corners = [[1., 1.], [-1., 1.], [-1., -1.], [1., -1.]];
    let ropes: SmallVec<[_; 4]> = if by_four {
        corners
            .map(|corner| (turned(towed, corner), turned(holder, corner)))
            .into()
    } else {
        SmallVec::from_iter([(turned(towed, [0., 1.]), [0.; 2])])
    };
    let mut span = between(towed.pos, holder.pos);
    span[1] += (holder.height - towed.height) * 0.5;
    let mut tug = Tug::default();
    let strength = STRENGTH / ropes.len() as f64;
    for (from, to) in ropes {
        let rope = [
            span[0] + to[0] - from[0],
            span[1],
            span[2] + to[1] - from[1],
        ];
        let length = squared(rope).sqrt();
        if length <= elastic {
            continue;
        }
        let tension = strength * (length - elastic) / length;
        tug.twist += tension * (from[1] * rope[0] - from[0] * rope[2]);
        let parting = rope.iter().zip(velocity).map(|(r, v)| r * v).sum::<f64>() < 0.;
        let tension = tension * if parting { PARTING } else { 1. };
        let force = [rope[0], rope[1] * 0.25, rope[2]].map(|r| r * tension);
        tug.force = std::array::from_fn(|i| tug.force[i] + force[i]);
        tug.taut = true;
    }
    tug
}

impl Game {
    fn attach(&mut self, slot: Slot, holder: i32, target: LeadTarget) {
        let id = self.entities.identity(slot).0;
        self.show_leashed(slot, true);
        if let Some(knot) = self.entities.links.set_lead(Lead {
            mob: id,
            holder,
            unresolved_ticks: 0,
            target,
            spin: 0.,
        }) {
            self.untrack_entities(&[knot]);
        }
        self.send_link(id, holder);
    }

    /// Mobs behave differently on a lead. Boats don't care.
    fn show_leashed(&mut self, slot: Slot, attached: bool) {
        if slot.is_mob() {
            self.entities.mob_mut(slot).flags.set_leashed(attached);
        }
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
        if matches!(link.target, LeadTarget::Fence(_)) {
            self.remove_empty_knot(link.holder);
        }
        let Some(slot) = self.entities.by_id(link.mob) else {
            return;
        };
        let pos = self.entities.identity(slot).2;
        self.show_leashed(slot, false);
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

    /// Ties a mob or a boat to what its data now names, or to nothing. The other end is
    /// looked for on its next tick, as after a load.
    pub(super) fn retie(&mut self, slot: Slot, target: Option<LeadTarget>) {
        let mob = self.entities.identity(slot).0;
        if let Some(index) = self.entities.links.lead(mob) {
            self.detach(index, false);
        }
        if let Some(target) = target {
            self.entities.links.set_lead(Lead {
                mob,
                holder: 0,
                unresolved_ticks: 0,
                target,
                spin: 0.,
            });
        }
    }

    /// Drops the lead it is on, then any it holds.
    pub(super) fn release_leads(&mut self, id: i32) {
        self.drop_leads(id, true);
    }

    fn drop_leads(&mut self, id: i32, drop: bool) {
        if let Some(i) = self.entities.links.lead(id) {
            self.detach(i, drop);
        }
        for i in (0..self.entities.links.leads.len()).rev() {
            if self.entities.links.leads[i].holder == id {
                self.detach(i, drop);
            }
        }
    }

    pub(super) fn lead_interaction(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let p = &self.players[index];
        let held = match hand {
            Hand::Main => p.inventory.main_hand(),
            Hand::Off => p.inventory.off_hand(),
        };
        let creative = p.game_mode == GameMode::Creative;
        let (owner, cause, sneaking) = (p.entity_id, p.cause(), p.sneaking);
        let target = LeadTarget::Entity(p.uuid);
        let (id, uuid, pos) = self.entities.identity(slot);
        let links = &self.entities.links;
        let middle = centre(block_at(pos));
        if held.item().name() == "minecraft:shears" && links.leashed(id) {
            self.drop_leads(id, !creative);
            self.world
                .caused_event(&self.rules, game_event::SHEAR, pos, false, cause);
            let player = play::SoundSource::Players as i32;
            self.entity_sound_from("minecraft:item.shears.snip", middle, 1., 1., player);
            self.damage_held_item(index, hand == Hand::Off, 1);
            return true;
        }
        if sneaking && self.hand_over(owner, id, uuid::Uuid::from_u128(uuid)) {
            self.world
                .caused_event(&self.rules, game_event::ENTITY_ACTION, middle, false, cause);
            self.entity_sound("minecraft:item.lead.tied", pos, 1., 1.);
            return true;
        }
        if let Some(i) = self.entities.links.lead(id) {
            if self.entities.links.leads[i].holder != owner {
                return false;
            }
            self.detach(i, !creative);
            self.entity_sound("minecraft:item.lead.untied", pos, 1., 1.);
            self.world
                .game_event(&self.rules, game_event::ENTITY_INTERACT, pos, false, None);
            return true;
        }
        let held = match hand {
            Hand::Main => self.players[index].inventory.main_hand(),
            Hand::Off => self.players[index].inventory.off_hand(),
        };
        let unwilling = slot.is_mob() && {
            let mob = self.entities.mob(slot);
            mob.ty.riding.leash_when.is_some_and(|when| !when(mob))
        };
        if held.item().name() != "minecraft:lead"
            || self.entities.leash(slot).is_none()
            || unwilling
            || self.entities.parent(slot).is_some()
        {
            return false;
        }
        self.attach(slot, owner, target);
        self.entity_sound("minecraft:item.lead.tied", pos, 1., 1.);
        if !creative {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        true
    }

    /// Ties everything `from` leads to `to` instead, apart from `to` itself.
    fn hand_over(&mut self, from: i32, to: i32, uuid: uuid::Uuid) -> bool {
        let mut moved = false;
        for i in 0..self.entities.links.leads.len() {
            let link = self.entities.links.leads[i];
            if link.holder == from
                && link.mob != to
                && let Some(slot) = self.entities.by_id(link.mob)
            {
                self.attach(slot, to, LeadTarget::Entity(uuid));
                moved = true;
            }
        }
        moved
    }

    // A command can put a tagged knot on a fence before the first lead.
    // Keep it in its own pool so selectors and tracking retain its identity.
    fn fence_holder(&mut self, pos: BlockPos, mob: i32) -> i32 {
        let at = knot_position(pos);
        let mut found = None;
        self.entities
            .visit_sections(&glowberry_data::Aabb { min: at, max: at }, |slot| {
                if self.entities.is_knot(slot) && !self.entities.removed(slot) {
                    let prop = self.entities.prop(slot);
                    if prop.pos == at {
                        found = Some(prop.id);
                    }
                }
            });
        found.unwrap_or_else(|| self.entities.links.tie(pos, mob, &mut self.next_entity_id))
    }

    fn summoned_knot(&self, id: i32) -> Option<Slot> {
        self.entities
            .by_id(id)
            .filter(|&s| self.entities.is_knot(s) && !self.entities.removed(s))
    }

    fn remove_empty_knot(&mut self, id: i32) {
        if let Some(slot) = self.summoned_knot(id)
            && !self.entities.links.leashed(id)
        {
            self.end_prop(slot);
            self.untrack_entities(&[id]);
        }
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
                && let Some(leash) = self.entities.leash(slot)
                && squared(between(self.entities.identity(slot).2, centre(pos)))
                    <= leash.snap.powi(2)
            {
                let knot = self.fence_holder(pos, link.mob);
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
        let p = &self.players[index];
        let pos = if let Some(slot) = self.summoned_knot(id) {
            let prop = self.entities.prop(slot);
            let reachable = if attack {
                p.attack_reaches(prop.bounds())
            } else {
                p.reaches(prop.bounds())
            };
            if !reachable {
                return true;
            }
            block_at(prop.pos)
        } else if let Some(knot) = self.entities.links.knot(id) {
            if !p.actor().can_reach(knot.pos) {
                return true;
            }
            knot.pos
        } else {
            return false;
        };
        if p.game_mode == GameMode::Spectator
            || p.vitals.is_dead()
            || !p.tracking.contains(&id)
            || self.spawn_protects(index, pos)
        {
            return true;
        }
        let owner = p.entity_id;
        let uuid = p.uuid;
        let creative = p.game_mode == GameMode::Creative;
        let cut = attack || p.inventory.main_hand().item().name() == "minecraft:shears";
        if !cut && (self.tie_fence(index, pos) || self.players[index].sneaking) {
            return true;
        }
        // Punching removes the knot now. Its animals lose their leads on
        // the next leash tick, with a single sound for the whole group.
        if attack && (!creative || !self.entities.links.leashed(id)) {
            return self.break_knot(id);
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
            self.remove_empty_knot(id);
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

    /// Takes a knot off its fence. Returns whether there was one.
    pub(super) fn break_knot(&mut self, id: i32) -> bool {
        let pos = if let Some(knot) = self.entities.links.knot(id) {
            let pos = knot.pos;
            self.entities.links.remove_knot(id);
            pos
        } else if let Some(slot) = self.entities.by_id(id)
            && self.entities.is_knot(slot)
            && !self.entities.removed(slot)
        {
            let pos = block_at(self.entities.prop(slot).pos);
            self.unseat(id);
            self.entities.discard(slot);
            pos
        } else {
            return false;
        };
        self.untrack_entities(&[id]);
        self.entity_sound("minecraft:item.lead.untied", knot_position(pos), 1., 1.);
        true
    }

    fn lead_holder(&self, id: i32) -> Option<Post> {
        if let Some(slot) = self.entities.by_id(id) {
            return self.entities.post(slot);
        }
        self.players
            .iter()
            .find(|p| p.entity_id == id)
            .map(|p| Post::at(p.position, 1.8))
    }

    /// Check the lead before movement, including on the first turn after
    /// death. The dropped item joins the next entity pass.
    pub(super) fn tick_lead(&mut self, slot: Slot) {
        let Some(i) = self.entities.links.lead(self.entities.identity(slot).0) else {
            return;
        };
        let link = self.entities.links.leads[i];
        let gone = |entities: &Entities, slot: Slot| {
            entities.removed(slot) || slot.is_mob() && entities.mob(slot).health <= 0.
        };
        if gone(&self.entities, slot) || self.entities.parent(slot).is_some() {
            self.detach(i, true);
            return;
        }
        let (holder, post) = match link.target {
            LeadTarget::Fence(mut pos) => {
                if let Some(slot) = self.summoned_knot(link.holder) {
                    pos = block_at(self.entities.prop(slot).pos);
                    self.entities.links.leads[i].target = LeadTarget::Fence(pos);
                } else if link.holder != 0 && self.entities.links.knot(link.holder).is_none() {
                    self.detach(i, true);
                    return;
                }
                if !self.world.has_entity_chunk(ChunkPos::of_block(pos)) {
                    return;
                }
                let id = if link.holder == 0 {
                    self.fence_holder(pos, link.mob)
                } else {
                    link.holder
                };
                (id, Post::at(knot_position(pos), 0.))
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
                                .find_led(uuid.as_u128())
                                .map(|s| self.entities.identity(s).0)
                        })
                };
                let Some((id, post)) = holder.and_then(|id| Some((id, self.lead_holder(id)?)))
                else {
                    // Allow time for a neighbouring chunk or a player to return.
                    self.show_leashed(slot, false);
                    let pending = &mut self.entities.links.leads[i];
                    pending.holder = 0;
                    pending.unresolved_ticks += 1;
                    if pending.unresolved_ticks > 100 {
                        self.detach(i, true);
                    }
                    return;
                };
                if self
                    .entities
                    .by_id(id)
                    .is_some_and(|slot| gone(&self.entities, slot))
                {
                    self.detach(i, true);
                    return;
                }
                (id, post)
            }
        };
        if holder != link.holder {
            self.show_leashed(slot, true);
            self.entities.links.leads[i].holder = holder;
            self.entities.links.leads[i].unresolved_ticks = 0;
            self.send_link(link.mob, holder);
        }
        let (Some(towed), Some(leash)) = (self.entities.post(slot), self.entities.leash(slot))
        else {
            return;
        };
        let mut by_four = false;
        // The holder of a lead just found again shows its ropes a tick later.
        let found = holder != link.holder;
        if leash.by_four
            && let Some(slot) = self.entities.by_id(holder).filter(|slot| slot.is_mob())
            && let mob = self.entities.mob_mut(slot)
            && let Some(haul) = mob.ty.hooks.tows_by_four
        {
            if !found {
                haul(mob);
            }
            by_four = true;
        }
        let delta = between(towed.pos, post.pos);
        if !within_reach(delta, post.height - towed.height, leash.snap) {
            self.entity_sound("minecraft:item.lead.break", post.pos, 1., 1.);
            self.detach(i, true);
            return;
        }
        if slot.is_mob() && self.entities.mob(slot).no_ai {
            return;
        }
        let (velocity, grounded) = if slot.is_mob() {
            let mob = self.entities.mob(slot);
            (mob.vel, mob.on_ground)
        } else {
            let boat = self.entities.boat(slot);
            (boat.velocity, boat.on_ground)
        };
        let tug = pull(&towed, velocity, &post, leash.elastic, by_four);
        // What lies on the ground is soon done turning.
        let body = self.entities.bounds(slot).filter(|_| grounded);
        let grip = body.map_or(1., |body| {
            let under = physics::footing(&self.world, &body, None, physics::REACH);
            f64::from(under.block().data().friction)
        });
        let spin = &mut self.entities.links.leads[i].spin;
        *spin = *spin * SPIN_DRAG * grip - tug.twist * SWING;
        if spin.abs() < 1e-5 {
            *spin = 0.;
        }
        let turn = *spin as f32;
        let (velocity, yaw) = if slot.is_mob() {
            let mob = self.entities.mob_mut(slot);
            if tug.taut {
                mob.fall = 0.;
            }
            (&mut mob.vel, &mut mob.yaw)
        } else {
            let boat = self.entities.boat_mut(slot);
            if tug.taut {
                boat.fall = 0.;
            }
            (&mut boat.velocity, &mut boat.rotation[0])
        };
        *yaw += turn;
        if tug.taut {
            *velocity = std::array::from_fn(|i| velocity[i] * TAUT_DRAG + tug.force[i]);
        }
    }

    /// Where a mob's lead is held, once it is.
    pub(super) fn lead_post(&self, slot: Slot) -> Option<[f64; 3]> {
        let mob = self.entities.mob(slot);
        let lead = self.entities.links.lead(mob.id)?;
        let link = self.entities.links.leads[lead];
        match link.target {
            LeadTarget::Fence(pos) => Some(knot_position(pos)),
            LeadTarget::Entity(_) => Some(self.lead_holder(link.holder)?.pos),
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
            LeadTarget::Entity(_) => self.lead_holder(link.holder)?.pos,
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

    pub(super) fn sync_knots(&mut self, percentage: u16) {
        for knot in self.entities.links.knots() {
            let mut packet = None;
            for player in &mut self.players {
                if !player.tracking.contains(&knot.id)
                    && knot_visible(knot, player, percentage)
                    && player.out.can_send_bulk()
                    && !player.body_gone()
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
                    let mut links = SmallVec::<[_; 2]>::new();
                    for &entity in &knot.mobs {
                        if player.tracking.contains(&entity) {
                            links.push(encode(&play::SetEntityLink {
                                entity,
                                holder: knot.id,
                            }));
                        }
                    }
                    player.out.bundle(std::slice::from_ref(body), &links);
                }
            }
        }
    }
}

pub(super) fn knot_visible(knot: &Knot, player: &Player, percentage: u16) -> bool {
    player.chunks.sent.contains(&ChunkPos::of_block(knot.pos))
        && super::items::in_range(player, centre(knot.pos), 160., percentage)
}

pub(super) fn knows(entities: &Entities, p: &Player, id: i32) -> bool {
    p.tracking.contains(&id)
        || match entities.by_id(id) {
            // A marker is named to everyone, as nobody is ever shown one.
            Some(slot) => slot.pool() == crate::entity::PROPS && entities.prop(slot).is_marker(),
            None => id == 0 || id == p.entity_id || p.peers.contains(&id),
        }
}

/// Either end can enter view first. When a player leaves view, clear their
/// links on any mount or leashed mob the viewer still knows.
pub(super) fn pair_links(entities: &Entities, p: &Player, id: i32) {
    for packet in link_packets(entities, p, id) {
        p.send_bytes(packet);
    }
}

pub(super) fn link_packets(
    entities: &Entities,
    p: &Player,
    id: i32,
) -> SmallVec<[bytes::Bytes; 2]> {
    let mut packets = SmallVec::new();
    let leaving = !p.tracking.contains(&id) && !p.peers.contains(&id);
    for lead in &entities.links.leads {
        if (lead.mob == id || lead.holder == id)
            && lead.holder != 0
            && p.tracking.contains(&lead.mob)
            && (leaving || knows(entities, p, lead.holder))
        {
            packets.push(encode(&play::SetEntityLink {
                entity: lead.mob,
                holder: if leaving { 0 } else { lead.holder },
            }));
        }
    }
    let parent = match entities.by_id(id) {
        Some(slot) => entities.parent(slot),
        None => entities.links.vehicle(id),
    };
    for vehicle in [Some(id), parent].into_iter().flatten() {
        if leaving && !p.tracking.contains(&vehicle) {
            continue;
        }
        // Pairing includes the full seat list at both ends, even if the
        // other spawn follows in the next bundle.
        let passengers: smallvec::SmallVec<[_; 2]> = entities
            .links
            .riders(vehicle)
            .filter(|&child| !leaving || knows(entities, p, child))
            .collect();
        if leaving || !passengers.is_empty() {
            packets.push(encode(&play::SetPassengers {
                vehicle,
                passengers: &passengers,
            }));
        }
    }
    packets
}
