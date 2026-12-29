//! Mount interactions share the passenger tree, animal goals and menu click path.
use super::*;
use crate::container::{OpenContainer, StorageSource};
use crate::entity::mob::block_at;
use std::sync::Arc;
use vanilla::mounts::{self, Kind, Menu};

impl Game {
    pub(in crate::game) fn open_ridden_inventory(&mut self, index: usize) {
        let id = self.players[index].controls.vehicle;
        if let Some(slot) = self.entities.by_id(id).filter(|s| s.is_mob()) {
            self.open_mount(index, slot);
        } else {
            self.open_ridden_boat(index);
        }
    }

    pub(in crate::game) fn open_mount(&mut self, index: usize, slot: Slot) {
        let mob = self.entities.mob(slot);
        let rideable = mob.ty.hooks.mount.is_some() || mob.ty.riding.swims();
        if !rideable || !mounts::tame(mob) || mob.age < 0 || mob.health <= 0. {
            return;
        }
        let menu = Menu::read(mob);
        let source = StorageSource::Vehicle {
            id: mob.id,
            opened_at: block_at(mob.pos),
        };
        self.close_open_container(index, false);
        let player = &mut self.players[index];
        player.next_container_id = player.next_container_id % 100 + 1;
        player.open_container = Some(OpenContainer::open_storage_menu(
            player.next_container_id,
            crate::block_entity::StorageKind::Chest,
            (source, None),
            crate::game::commands::entity_display_name(self.world.board(), &self.entities, slot),
            &player.inventory,
            &menu,
            &mut Player::sink(&player.out),
        ));
    }

    /// What goes on by way of the menu is heard twice, and what comes off once.
    pub(in crate::game) fn mount_menu_events(&mut self, slot: Slot, before: [ItemStack; 2]) {
        for (old, name) in before.iter().zip(["saddle", "body"]) {
            let stack = self.entities.mob(slot).equipment(name);
            for _ in 0..if stack.is_empty() { 1 } else { 2 } {
                self.gear_event(slot, old, &stack);
            }
        }
    }

    pub(in crate::game) fn sync_mount_equipment(&self, slot: Slot) {
        let mob = self.entities.mob(slot);
        self.broadcast_entity(
            mob.id,
            encode(&play::SetEquipment {
                entity_id: mob.id,
                slots: &[(6, mob.equipment("body")), (7, mob.equipment("saddle"))],
            }),
        );
    }

    pub(super) fn body_equipped(
        &mut self,
        slot: Slot,
        stack: ItemStack,
        sound: Option<glowberry_data::SoundEventId>,
    ) {
        let mob = self.entities.mob(slot);
        let id = mob.id;
        if let Some(sound) = sound.filter(|_| !mob.flags.silent()) {
            self.entity_sound(sound.name(), mob.pos, 1., 1.);
        }
        self.gear_event(slot, &ItemStack::EMPTY, &stack);
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(6, stack)],
            }),
        );
    }

    pub(in crate::game) fn fit_pack_chest(&mut self, slot: Slot, source: i32) -> bool {
        let mob = self.entities.mob(slot);
        let Some(sound) = mob.ty.hooks.mount.and_then(Kind::chest_sound) else {
            return false;
        };
        if !mounts::tame(mob) || mounts::columns(mob) != 0 {
            return false;
        }
        let id = mob.id;
        // Adding columns changes every player slot number in this menu.
        for i in 0..self.players.len() {
            if self.players[i]
                .open_container
                .as_ref()
                .and_then(OpenContainer::vehicle_id)
                == Some(id)
            {
                self.close_open_container(i, true);
            }
        }
        let mob = self.entities.mob_mut(slot);
        Arc::make_mut(mob.extra.get_or_insert_with(Default::default)).insert("ChestedHorse", true);
        mob.sync.dirty = true;
        if !mob.flags.silent() {
            let pos = mob.pos;
            self.entity_sound_from(sound, pos, 1., 1., source);
        }
        true
    }

    /// Hands a click to a mount. `None` leaves it to the rest, and otherwise
    /// it says whether the click did anything.
    pub(super) fn use_mount(
        &mut self,
        index: usize,
        slot: Slot,
        hand: Hand,
        held: &ItemStack,
    ) -> Option<bool> {
        let mob = self.entities.mob(slot);
        let Some(kind) = mob.ty.hooks.mount else {
            let swims = mob.ty.riding.swims();
            return (swims && self.use_swimming_mount(index, slot, hand, held)).then_some(true);
        };
        let player = &self.players[index];
        let id = mob.id;
        let tame = mounts::tame(mob);
        let gear = crate::inventory::equipment_slot(held);
        let saddle = gear == Some(glowberry_data::EquipmentSlot::Saddle);
        let chest = mounts::pack_item(held.item());
        let fitting = saddle || chest || gear == Some(glowberry_data::EquipmentSlot::Body);
        let full = self.entities.links.riders(id).count() > usize::from(kind.camel());
        if !tame && kind == Kind::Skeleton || full && fitting || saddle && tame && mob.age < 0 {
            // Only the item's own interaction remains when the mount declines the click.
            return Some(self.saddle_by_hand(index, slot, hand));
        }
        if kind == Kind::Trader && mob.flags.leashed() && !tame {
            return Some(false);
        }
        if player.sneaking && tame && mob.age >= 0 {
            self.open_mount(index, slot);
            return Some(true);
        }
        let creative = player.game_mode == GameMode::Creative;
        if mob.ty.is_food(held.item()) {
            let love =
                tame && kind.breeding_food(held.item()) && mob.age == 0 && mob.goals.in_love() <= 0;
            let (heal, growth, temper) = kind.meal(held.item());
            let mob = self.entities.mob_mut(slot);
            if mob.health >= mob.max_health()
                && !mob.can_grow()
                && !love
                && (tame || temper == 0 || u32::from(mob.state[0]) >= kind.max_temper())
            {
                return Some(false);
            }
            mob.health = (mob.health + heal).min(mob.max_health());
            if mob.can_grow() {
                mob.set_age((mob.age + growth * 20).min(0));
            }
            mob.state[0] = (mob.state[0] + temper).min(kind.max_temper() as u8);
            if !kind.llama() {
                let pos = mob.pos;
                self.mob_event(slot, glowberry_data::game_event::EAT, pos);
            }
            if love {
                self.feed_mob(index, slot, hand == Hand::Off, held.item());
                return Some(true);
            }
            self.broadcast_entity(id, metadata(self.entities.mob(slot), false));
        } else if !tame && !held.is_empty() {
            // It shies away from the hand, and that is heard.
            return Some(true);
        } else if chest && kind.pack() && mounts::columns(mob) == 0 {
            if !self.fit_pack_chest(slot, 6) {
                return Some(false);
            }
        } else if mob.age < 0 {
            return Some(false);
        } else if tame
            && !held.is_empty()
            && gear == Some(glowberry_data::EquipmentSlot::Body)
            && let Some(gear) = crate::inventory::equipment::wearable(held, mob.type_id)
            && mob.equipment("body").is_empty()
        {
            let stack = held.with_count(1);
            self.entities.mob_mut(slot).equip_loot("body", &stack);
            self.body_equipped(slot, stack, gear.sound);
        } else {
            if tame && self.riding_interaction(index, slot, hand) {
                return Some(true);
            }
            let player = &self.players[index];
            if player.sneaking
                || player.sleep.bed.is_some()
                || player.controls.vehicle == id
                || full
            {
                return Some(false);
            }
            self.climb_aboard(index, id);
            return Some(true);
        }
        if !creative {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        Some(true)
    }

    fn camel_poses(&mut self, slot: Slot, sit: bool) {
        let now = self.world.game_time().max(1);
        let mob = self.entities.mob_mut(slot);
        Arc::make_mut(mob.extra.get_or_insert_with(Default::default))
            .insert("LastPoseTick", if sit { -now } else { now });
        mob.reset_navigation();
        let pos = mob.pos;
        self.mob_event(slot, glowberry_data::game_event::ENTITY_ACTION, pos);
    }

    /// A hurt camel is on its feet before anybody hears of it.
    pub(crate) fn camel_stung(&mut self, slot: Slot, _: DamageKind) {
        if mounts::sitting(self.entities.mob(slot)) {
            self.camel_poses(slot, false);
            self.entities.mob_mut(slot).sync.dirty = true;
        }
    }

    pub(crate) fn advance_rear(&mut self, slot: Slot) {
        mounts::advance_rear(self.entities.mob_mut(slot));
    }

    pub(in crate::game) fn tick_mount(&mut self, slot: Slot, kind: Kind) {
        let mob = self.entities.mob(slot);
        if mob.health <= 0. {
            return;
        }
        let id = mob.id;
        let rider = self.entities.links.riders(id).next();
        let player = rider.and_then(|r| self.players.iter().position(|p| p.entity_id == r));
        if kind.camel() {
            let stand = player.is_some_and(|i| self.players[i].controls.input.0 & 1 != 0)
                || mob.hurt_ticks > 0
                || mob.flags.leashed();
            let now = self.world.game_time().max(1);
            let sitting = mounts::sitting(mob);
            // Idle recordings have a hard 400 tick minimum between changes.
            let elapsed = now.saturating_sub(mounts::pose(mob).saturating_abs());
            let change = sitting && stand
                || !mob.no_ai
                    && (rider.is_none() || mob.equipment("saddle").is_empty())
                    && !stand
                    && mob.on_ground
                    && elapsed >= 400
                    && self.rng.below(if sitting { 75 } else { 112 }) == 0;
            let mob = self.entities.mob_mut(slot);
            mob.state[2] = mob.state[2].saturating_sub(1);
            if change {
                self.camel_poses(slot, !sitting);
            }
            let mob = self.entities.mob(slot);
            if change || matches!(mob.state[2], 54 | 45) {
                let packet = metadata(mob, false);
                self.broadcast_entity(id, packet);
            }
            return;
        }
        if kind.llama() && !mob.no_ai {
            self.tick_spit(slot);
        }
        let mob = self.entities.mob(slot);
        if mounts::tame(mob) || kind == Kind::Skeleton {
            return;
        }
        if kind == Kind::Horse && player.is_none() && !mob.no_ai {
            // A mob rider can come off on the first turn and the next two goal updates.
            // A failed ride never adds temper unless the rider was a player.
            let mob = self.entities.mob_mut(slot);
            let Some(rider) = rider else {
                mob.state[2] = 0;
                return;
            };
            let turn = mob.state[2];
            if turn >= 5 {
                return;
            }
            mob.state[2] += 1;
            if (turn == 0 || mob.goal_update()) && self.rng.below(50) == 0 {
                mounts::rear(mob);
                mob.state[2] = 0;
                self.get_off(rider);
                self.broadcast_entity(
                    id,
                    encode(&play::EntityEvent {
                        entity_id: id,
                        event: 6,
                    }),
                );
            }
            return;
        }
        if kind == Kind::Trader && rider.is_none() {
            let delay = if let Some(i) = self.entities.links.lead(id) {
                let holder = self.entities.links.leads[i].holder;
                let Some(trader) = self
                    .entities
                    .by_id(holder)
                    .filter(|s| s.is_mob())
                    .map(|s| self.entities.mob(s))
                else {
                    return;
                };
                if trader.type_id.name() != mounts::WANDERER {
                    return;
                }
                trader
                    .extra
                    .as_ref()
                    .and_then(|n| n.int("DespawnDelay"))
                    .unwrap_or(0)
            } else {
                mob.extra
                    .as_ref()
                    .and_then(|n| n.int("DespawnDelay"))
                    .unwrap_or(47999)
            };
            let mob = self.entities.mob_mut(slot);
            if delay <= 1 {
                mob.death_ticks = 20;
                return;
            }
            Arc::make_mut(mob.extra.get_or_insert_with(Default::default))
                .insert("DespawnDelay", delay - 1);
        }
        if !self.entities.mob(slot).no_ai
            && let Some(index) = player
            && self.rng.below(50) == 0
        {
            let mob = self.entities.mob_mut(slot);
            let success = self.rng.below(kind.max_temper()) < u32::from(mob.state[0]);
            if success {
                vanilla::companions::tame(mob, self.players[index].uuid);
                Arc::make_mut(mob.extra.get_or_insert_with(Default::default)).insert("Tame", true);
                let packet = metadata(mob, false);
                self.broadcast_entity(id, packet);
                self.trigger(
                    index,
                    "minecraft:tame_animal",
                    crate::game::advancements::Event {
                        mob: Some(slot),
                        ..Default::default()
                    },
                );
            } else {
                mob.state[0] = (mob.state[0] + 5).min(kind.max_temper() as u8);
                if kind == Kind::Horse {
                    mounts::rear(mob);
                }
                self.dismount(index);
            }
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: if success { 7 } else { 6 },
                }),
            );
        }
    }
}

impl Game {
    fn caravan_depth(&self, mut slot: Slot) -> Option<u8> {
        for depth in 0..8 {
            let mob = self.entities.mob(slot);
            if mob.health <= 0. || !mob.ty.hooks.mount.is_some_and(Kind::llama) {
                return None;
            }
            if mob.flags.leashed() {
                return Some(depth);
            }
            if mob.state[2] != 0 {
                return None;
            }
            slot = self
                .entities
                .by_id(mob.goal_target)
                .filter(|s| s.is_mob())?;
        }
        None
    }
    pub(super) fn mount_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let Some(kind) = mob.ty.hooks.mount else {
            return target;
        };
        if mounts::sitting(mob) {
            return Some(Target {
                feet: mob.pos,
                eyes: None,
                pursuit: Some(Pursuit::Hold),
            });
        }
        // Idle camels do not pitch towards every passer-by. Horses glance
        // occasionally. Temptation and other pursuits keep their own target.
        if kind == Kind::Camel {
            return target.filter(|t| t.pursuit.is_some());
        }
        if kind.equine() && !mob.no_ai {
            if target.is_some_and(|t| t.pursuit.is_some()) {
                vanilla::feud::set_glance(self.entities.mob_mut(slot), 0);
                return target;
            }
            let following_food = mob.following_food();
            let mut left = vanilla::feud::glance(mob);
            if target.is_none() || self.has_passengers(mob.id) {
                left = 0;
            } else if mob.goal_update() {
                left = self.glances(slot, 6., left);
            }
            let mob = self.entities.mob_mut(slot);
            if following_food && left == 0 {
                mob.pitch = 0.;
            }
            vanilla::feud::set_glance(mob, left);
            return target.filter(|_| left != 0);
        }
        if !kind.llama() || mob.no_ai || mob.age < 0 || mob.goals.in_love() > 0 {
            return target;
        }
        if mob.state[2] != 0 {
            return target;
        }
        if mob.flags.leashed() {
            self.entities.mob_mut(slot).goal_target = 0;
            return target;
        }
        let mut head = self.entities.by_id(mob.goal_target).filter(|s| {
            s.is_mob()
                && self.caravan_depth(*s).is_some()
                && distance_squared(mob.pos, self.entities.mob(*s).pos) < 676.
        });
        if head.is_none() && mob.goal_update() {
            let mut nearest = 100.;
            let mut area = mob.bbox();
            for (i, r) in [9., 4., 9.].into_iter().enumerate() {
                area.min[i] -= r;
                area.max[i] += r;
            }
            self.entities.visit_sections(&area, |s| {
                if s == slot || !s.is_mob() || self.caravan_depth(s).is_none_or(|d| d >= 7) {
                    return;
                }
                let other = self.entities.mob(s);
                let d = distance_squared(mob.pos, other.pos);
                if d < 4.
                    || d >= nearest
                    || self
                        .nearby_companion(other.pos, 26., |tail| {
                            tail.ty.hooks.mount.is_some_and(Kind::llama)
                                && tail.state[2] == 0
                                && tail.goal_target == other.id
                        })
                        .is_some()
                {
                    return;
                }
                nearest = d;
                head = Some(s);
            });
        }
        let Some(head) = head else {
            self.entities.mob_mut(slot).goal_target = 0;
            return target;
        };
        let other = self.entities.mob(head);
        let (id, feet) = (other.id, other.pos);
        self.entities.mob_mut(slot).goal_target = id;
        Some(Target {
            feet,
            eyes: None,
            pursuit: Some(Pursuit::Visit {
                speed: 2.1,
                close: 2.,
            }),
        })
    }

    pub(super) fn defend_caravan(&mut self, slot: Slot, attacker: i32) {
        let mob = self.entities.mob(slot);
        if mob.ty.hooks.mount.is_some_and(Kind::llama) {
            self.aim_spit(slot, attacker, false);
        } else if mob.type_id.name() == mounts::WANDERER {
            let id = mob.id;
            for i in 0..self.entities.links.leads.len() {
                let lead = &self.entities.links.leads[i];
                if lead.holder == id
                    && let Some(s) = self.entities.by_id(lead.mob).filter(|s| s.is_mob())
                    && self.entities.mob(s).ty.hooks.mount == Some(Kind::Trader)
                {
                    self.aim_spit(s, attacker, true);
                }
            }
        }
    }

    // A llama retaliates once. A wolf or a threat to its trader stays a target.
    // While the shot timer runs, goal_target names the victim instead of a caravan head.
    fn aim_spit(&mut self, slot: Slot, target: i32, repeat: bool) {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.id == target {
            return;
        }
        mob.goal_target = target;
        if mob.state[2] == 0 {
            mob.state[2] = 40;
        }
        mob.state[3] = u8::from(repeat);
    }

    fn tick_spit(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.state[2] == 0 {
            if mob.goal_update()
                && self.rng.below(10) == 0
                && let Some(wolf) = self.nearby_companion(mob.pos, 4., |m| {
                    m.ty.hooks.companion() == Some(vanilla::companions::Companion::Wolf)
                        && vanilla::companions::owner(m).is_none()
                        && hostile::sees(mob, hostile::mob_eyes(m), &self.world)
                })
            {
                self.aim_spit(slot, self.entities.mob(wolf).id, true);
            }
            return;
        }
        let target = mob.goal_target;
        let victim = if let Some(s) = self.entities.by_id(target).filter(|s| s.is_mob()) {
            let m = self.entities.mob(s);
            (m.health > 0.).then(|| (m.pos, hostile::mob_eyes(m)))
        } else {
            self.players
                .iter()
                .find(|p| p.entity_id == target && hostile::attackable(p))
                .map(|p| (p.position, p.actor().eye_position()))
        };
        let Some((at, eyes)) = victim.filter(|(at, _)| distance_squared(mob.pos, *at) <= 400.)
        else {
            let mob = self.entities.mob_mut(slot);
            mob.goal_target = 0;
            mob.state[2] = 0;
            return;
        };
        if mob.state[2] > 1 {
            self.entities.mob_mut(slot).state[2] -= 1;
            return;
        }
        if !hostile::sees(mob, eyes, &self.world) {
            return;
        }
        let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
        let [x, y, z] = mob.pos;
        let pos = [
            x - sin * (mob.ty.width + 1.) * 0.5,
            y + mob.dimensions()[2] - 0.1,
            z + cos * (mob.ty.width + 1.) * 0.5,
        ];
        let mut dir = std::array::from_fn(|i| at[i] - pos[i]);
        dir[1] += 0.6 + dir[0].hypot(dir[2]) * 0.2;
        let mut ball =
            crate::entity::fireball::Fireball::new(crate::host::uuid().as_u128(), pos, dir);
        ball.id = self.next_entity_id;
        self.next_entity_id += 1;
        ball.owner = mob.uuid.as_u128();
        ball.owner_id = mob.id;
        ball.throw(projectile::Thrown::Spit);
        ball.velocity = projectile::launch(dir, 1.5, 10., &mut self.rng);
        ball.rotation = projectile::angles(ball.velocity);
        let mob = self.entities.mob_mut(slot);
        mob.state[2] = if mob.state[3] != 0 {
            40
        } else {
            mob.goal_target = 0;
            0
        };
        self.entities.add_fireball(ball);
    }
}
