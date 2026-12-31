//! Player controls, positioning and the two ways mounts move. A controlling
//! client reports vehicle movement. Clients without vehicle physics can also
//! drive from their look direction and input on the game thread.
use super::{BlockPos, Game, GameMode, Hand, Player, encode, play, respawn, survival::Stance};
use crate::entity::{
    BOATS, CARTS, Entities, Slot, boat,
    current::Immersion,
    item::BLOCK_DROP_DELAY,
    mob::{
        Hazard, Mob, Pursuit, Target, block_at,
        vanilla::{Boost, happy_ghast, mounts, nautilus::Reins},
    },
    physics,
    riding::{Drive, Exit, Steering, Vehicle, put_on_saddle},
    saved::{EntityTree, read_uuid, uuid_words},
};
use crate::host::Instant;
use crate::inventory;
use crate::vitals::Landing;
use crate::world::vibrations::Cause;
use glowberry_data::{ItemId, game_event, tags};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    item::{Component, ComponentType, ItemStack},
    packets::block::PlayerInput,
};
use smallvec::SmallVec;

#[derive(Default)]
pub(super) struct Controls {
    pub input: PlayerInput,
    pub paddles: [bool; 2],
    /// A new driver has yet to send either steering input or a position.
    pub awaiting_drive: bool,
    pub vehicle: i32,
    jump: Option<u8>,
    pub reported: bool,
}

impl Controls {
    pub(super) fn stop_driving(&mut self) {
        *self = Self {
            vehicle: self.vehicle,
            awaiting_drive: true,
            ..Self::default()
        };
    }
}

impl Entities {
    /// Seat keys are local to a level. Only the original id belongs on the wire.
    pub(super) fn passenger_packet<'a>(
        &self,
        seat: i32,
        passengers: &'a [i32],
    ) -> Option<play::SetPassengers<'a>> {
        let vehicle = if seat < 0 {
            let part = self.seat_slot(seat)?;
            let crate::entity::prop::Kind::Part { network_id, .. } = self.prop(part).kind else {
                return None;
            };
            network_id
        } else {
            seat
        };
        Some(play::SetPassengers {
            vehicle,
            passengers,
        })
    }
}

fn steering(mob: &Mob) -> Option<&'static Steering> {
    Some(&mob.ty.riding.saddle.as_ref()?.steering)
}

pub(super) fn controls(player: &Player, mob: &Mob) -> bool {
    if mob.health <= 0. || mob.vehicle != 0 {
        return false;
    }
    match steering(mob) {
        Some(Steering::Soar) => happy_ghast::harnessed(mob) && !happy_ghast::still(mob),
        _ if mob.equipment("saddle").is_empty() => false,
        Some(Steering::Jump | Steering::Swim) => mounts::tame(mob) && !mounts::sitting(mob),
        Some(Steering::Stick { item, .. }) => {
            [player.inventory.main_hand(), player.inventory.off_hand()]
                .iter()
                .any(|s| s.item().name() == *item)
        }
        None => false,
    }
}

pub(super) fn boost_duration(mob: &Mob) -> Option<i32> {
    let Steering::Stick { .. } = steering(mob)? else {
        return None;
    };
    Some(Boost::get(mob).total.unwrap_or_default())
}

fn steering_speed(mob: &mut Mob) -> f32 {
    let Some(Steering::Stick { scale, .. }) = steering(mob) else {
        return mob.speed() as f32;
    };
    let base = mob.speed() as f32 * scale(mob);
    let mut boost = Boost::get(mob);
    let Some(total) = boost.total else {
        return base;
    };
    let ended = boost.elapsed > total;
    boost.elapsed = boost.elapsed.wrapping_add(1);
    if ended {
        boost.total = None;
        mob.sync.mark_boost_changed();
    }
    boost.set(mob);
    if ended || total == 0 {
        return base;
    }
    let elapsed = boost.elapsed;
    // The measured curve is rounded to the nearest of 65536 angular
    // steps and includes one tick just beyond the half turn.
    let step = (f64::from(elapsed) * 32768. / f64::from(total)).round();
    base * (1. + 1.15 * (step * std::f64::consts::PI / 32768.).sin() as f32)
}

/// It flies where the rider looks. Backing up is half as fast and the jump key
/// lifts it.
fn soar(mob: &mut Mob, player: &Player) {
    let key = |mask| f64::from(u8::from(player.controls.input.0 & mask != 0));
    let mut ahead = key(1) - key(2);
    if ahead < 0. {
        ahead *= 0.5;
    }
    let aside = key(4) - key(8);
    let (climb, level) = f64::from(player.pitch).to_radians().sin_cos();
    let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
    let ahead_level = ahead * level;
    let speed = 0.325
        * mob
            .registered_attribute("minecraft:flying_speed")
            .unwrap_or_default();
    mob.vel[0] += speed * (aside * cos - ahead_level * sin);
    mob.vel[1] += speed * (key(16) * 0.5 - ahead * climb);
    mob.vel[2] += speed * (aside * sin + ahead_level * cos);
}

fn jump_power(charge: u8) -> f64 {
    if charge >= 90 {
        1.
    } else {
        0.4 + f64::from(charge) / 225.
    }
}

fn jump_velocity(mob: &Mob, power: f64) -> f64 {
    power
        * mob.attribute(
            "minecraft:jump_strength",
            mob.ty.hooks.mount.map_or(0.7, mounts::Kind::jump),
        )
}

pub(super) fn contact_push(from: [f64; 3], to: [f64; 3]) -> Option<[f64; 2]> {
    super::push::push_delta(from, to)
}

impl Player {
    /// The client moved its vehicle, so the server no longer drives it.
    /// Steering one counts as being there, sitting in one doesn't.
    pub(super) fn reported_vehicle(&mut self, delta: [f64; 3]) {
        self.controls.awaiting_drive = false;
        self.controls.reported = true;
        if delta != [0.; 3] {
            self.last_active = Instant::now();
        }
    }
}

impl Game {
    pub(super) fn reachable_vehicle(&self, index: usize, id: i32, attack: bool) -> Option<Slot> {
        let player = &self.players[index];
        let slot = self.entities.by_id(id)?;
        if !matches!(slot.pool(), CARTS | BOATS)
            || self.entities.removed(slot)
            || !player.tracking.contains(&id)
            || player.vitals.is_dead()
        {
            return None;
        }
        let bounds = self.entities.bounds(slot)?;
        let reaches = if attack {
            player.attack_reaches(bounds)
        } else {
            player.reaches(bounds)
        };
        reaches.then_some(slot)
    }

    pub(super) fn eject_vehicle(&mut self, id: i32) {
        let riders: SmallVec<[_; 2]> = self.entities.links.riders(id).collect();
        let floor = self
            .entities
            .by_id(id)
            .map(|slot| self.entities.identity(slot).2[1]);
        for rider in riders {
            if let Some(index) = self.players.iter().position(|p| p.entity_id == rider) {
                self.dismount(index);
            } else {
                self.unseat(rider);
                // It ends up no lower than what it sat in.
                let rider = self.entities.by_id(rider).filter(|slot| slot.is_mob());
                if let (Some(rider), Some(floor)) = (rider, floor) {
                    let mob = self.entities.mob_mut(rider);
                    let before = mob.pos;
                    mob.pos[1] = before[1].max(floor);
                    self.entities.refile(rider, before);
                }
            }
        }
    }

    /// Creative breaks and /kill release the inventory without the vehicle item.
    pub(super) fn destroy_vehicle(&mut self, slot: Slot, drop_vehicle: bool) {
        if self.entities.removed(slot) {
            return;
        }
        let (id, _, pos) = self.entities.identity(slot);
        if slot.pool() == BOATS {
            self.entities.boat_mut(slot).removed = true;
        } else {
            self.entities.cart_mut(slot).removed = true;
        }
        self.eject_vehicle(id);
        self.release_leads(id);
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:entity_drops", true)
        {
            return;
        }
        let ready = self.unpack_vehicle(slot, None);
        debug_assert!(ready, "one that is gone falls back on vanilla's table");
        if let Some(items) = self.entities.cargo_mut(slot).items.take() {
            for mut stack in items.into_vec().into_iter().filter(|s| !s.is_empty()) {
                // Pieces of one slot share an origin but scatter independently.
                let offset = pos.map(|v| v + self.rng.next_f64() * 0.75);
                let origin = [offset[0] - 0.375, offset[1], offset[2] - 0.375];
                while !stack.is_empty() {
                    let part = inventory::take(&mut stack, self.rng.between(10, 30) as i32);
                    let velocity = [0., 0.2, 0.]
                        .map(|v| v + 0.11485 * (self.rng.next_f64() - self.rng.next_f64()));
                    self.spawn_item(origin, velocity, part, BLOCK_DROP_DELAY, None);
                }
            }
        }
        if drop_vehicle {
            let (kind, name) = self.entities.description(slot);
            let drop = if slot.pool() == BOATS {
                kind
            } else {
                self.entities.cart(slot).kind.drop_name()
            };
            let item = ItemId::from_name(drop).unwrap();
            let mut stack = ItemStack::new(item, 1, None);
            if let Some(name) = name {
                stack = stack.with_component(
                    ComponentType::from_name("minecraft:custom_name").unwrap(),
                    Some(Component::Text(name.clone())),
                );
            }
            self.mob_drop(pos, stack);
        }
    }

    pub(super) fn install_tree(&mut self, tree: EntityTree, id: i32) -> Slot {
        let root = self.install_entity(tree.entity, id);
        self.install_passengers(root, tree.passengers, true);
        root
    }

    pub(super) fn install_passengers(
        &mut self,
        parent: Slot,
        passengers: Vec<EntityTree>,
        position: bool,
    ) {
        for child in passengers {
            let id = self.next_entity_id;
            self.next_entity_id += 1;
            let slot = self.install_entity(child.entity, id);
            // An empty item vanishes at summon, leaving its riders behind.
            if !self.entities.removed(parent) {
                if position {
                    self.entities.mount(parent, slot);
                } else {
                    self.entities.link_rider(parent, slot);
                }
            }
            self.install_passengers(slot, child.passengers, position);
        }
    }

    /// Cuts the armour, harness or saddle off a mob nobody is riding. A pet
    /// only lets its owner near.
    pub(super) fn shear_gear(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let player = &self.players[index];
        let mob = self.entities.mob(slot);
        let tool = match hand {
            Hand::Main => player.inventory.main_hand(),
            Hand::Off => player.inventory.off_hand(),
        };
        let (id, pos, silent) = (mob.id, mob.pos, mob.flags.silent());
        if player.sneaking
            || tool.item().name() != "minecraft:shears"
            || self.entities.links.riders(id).next().is_some()
            || mob.ty.hooks.companion().is_some()
                && crate::entity::mob::vanilla::companions::owner(mob) != Some(player.uuid)
        {
            return false;
        }
        for (slot_name, wire) in [("body", 6), ("saddle", 7)] {
            let stack = mob.equipment(slot_name);
            let Some(sound) = crate::inventory::equipment::wearable(&stack, mob.type_id)
                .and_then(|gear| gear.shear)
            else {
                continue;
            };
            let cause = player.cause();
            let mob = self.entities.mob_mut(slot);
            mob.unequip(slot_name);
            self.damage_held_item(index, hand == Hand::Off, 1);
            self.trigger(
                index,
                "minecraft:player_sheared_equipment",
                super::advancements::Event {
                    mob: Some(slot),
                    item: Some(&stack),
                    ..Default::default()
                },
            );
            self.mob_drop(pos, stack.clone());
            self.gear_event(slot, &stack, &ItemStack::EMPTY);
            self.world
                .caused_event(&self.rules, game_event::SHEAR, pos, false, cause);
            self.broadcast_entity(
                id,
                encode(&play::SetEquipment {
                    entity_id: id,
                    slots: &[(wire, ItemStack::EMPTY)],
                }),
            );
            self.finish_gear_edit(super::effects::Living::Mob(slot));
            if !silent {
                self.entity_sound(sound.name(), pos, 1., 1.);
            }
            return true;
        }
        false
    }

    /// A click that seats a player in a boat or cart counts as an interaction.
    pub(super) fn board_vehicle(&mut self, index: usize, slot: Slot, hand: Hand) {
        let id = self.entities.identity(slot).0;
        self.climb_aboard(index, id);
        let player = &self.players[index];
        let held = player
            .inventory
            .slot(super::bows::hand_slot(player, hand))
            .clone();
        self.trigger(
            index,
            "minecraft:player_interacted_with_entity",
            super::advancements::Event {
                item: Some(&held),
                mob: Some(slot),
                ..Default::default()
            },
        );
    }

    /// Takes a seat, leaving any other first.
    pub(super) fn climb_aboard(&mut self, index: usize, id: i32) {
        self.dismount(index);
        self.entities.links.remember_seats(id);
        self.board_player(index, id);
        if let Some(Vehicle::Mob(slot)) = self.vehicle(index) {
            let mob = self.entities.mob(slot);
            let player = &mut self.players[index];
            // Even without control yet. Taming or a stick can give it mid-ride.
            player.controls.awaiting_drive = true;
            if mob.ty.hooks.mount.is_some() {
                [player.yaw, player.pitch] = [mob.yaw, mob.pitch];
            }
        }
        let player = &mut self.players[index];
        player.last_tick_position = player.position;
        player.known_movement = [0.; 3];
        player.vitals.fall_distance = 0.;
        player.send_teleport(player.position, [0.; 2], KEEP_ANGLES);
        self.show_seats(id, &self.players[index..=index]);
    }

    pub(super) fn riding_interaction(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let ty = self.entities.mob(slot).ty;
        if ty.riding.soars() {
            return false;
        }
        let player = &self.players[index];
        let mob = self.entities.mob(slot);
        let tool = match hand {
            Hand::Main => player.inventory.main_hand(),
            Hand::Off => player.inventory.off_hand(),
        };
        let id = mob.id;
        let occupied = self.entities.links.riders(id).next().is_some();
        let Some(rules) = &mob.ty.riding.saddle else {
            return false;
        };
        let horse = matches!(rules.steering, Steering::Jump | Steering::Swim);
        if mob.age < 0 || horse && !mounts::tame(mob) {
            return false;
        }
        let bare = mob.equipment("saddle").is_empty();
        let can_board = !occupied
            && !player.sneaking
            && player.sleep.bed.is_none()
            && (horse || !bare)
            && !mob.ty.is_food(tool.item());
        if bare
            && inventory::equipment_slot(tool) == Some(glowberry_data::EquipmentSlot::Saddle)
            && self.saddle_by_hand(index, slot, hand)
        {
            return true;
        }
        if !can_board {
            return false;
        }
        self.climb_aboard(index, id);
        true
    }

    pub(super) fn saddle_by_hand(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let player = &self.players[index];
        let tool = player.inventory.slot(super::bows::hand_slot(player, hand));
        let mob = self.entities.mob_mut(slot);
        let Some(rules) = &mob.ty.riding.saddle else {
            return false;
        };
        if !inventory::equipment::wearable(tool, mob.type_id)
            .is_some_and(|gear| gear.equip_on_interact)
        {
            return false;
        }
        let Some(stack) = put_on_saddle(mob, tool) else {
            return false;
        };
        let (id, pos, silent) = (mob.id, mob.pos, mob.flags.silent());
        if self.players[index].game_mode != GameMode::Creative {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        if !silent {
            self.entity_sound(rules.sound, pos, 1., 1.);
        }
        self.gear_event(slot, &ItemStack::EMPTY, &stack);
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(7, stack)],
            }),
        );
        true
    }

    pub(super) fn board_player(&mut self, index: usize, id: i32) {
        let player = &mut self.players[index];
        // The first player goes ahead of anything else already aboard.
        let first = self
            .entities
            .links
            .riders(id)
            .next()
            .is_some_and(|r| self.entities.by_id(r).is_some());
        let mount = self.entities.by_id(id).expect("supported mount");
        self.entities
            .links
            .board(mount, id, player.entity_id, first);
        player.controls.vehicle = id;
        player.controls.reported = false;
        player.controls.awaiting_drive = mount.pool() == BOATS;
        let vehicle = Vehicle::of(mount).expect("supported mount");
        self.world.caused_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_MOUNT,
            self.entities.identity(vehicle.slot()).2,
            false,
            self.players[index].cause(),
        );
        self.position_player(index, vehicle);
        self.manned(vehicle.slot(), true);
        self.trigger(index, "minecraft:started_riding", Default::default());
    }

    /// Tells a mount that its first rider got on or its last one off.
    fn manned(&mut self, slot: Slot, aboard: bool) {
        if slot.is_mob()
            && let mob = self.entities.mob(slot)
            && let Some(ridden) = mob.ty.hooks.ridden
            && self.entities.links.riders(mob.id).count() == usize::from(aboard)
        {
            ridden(self, slot, aboard);
        }
    }

    fn vehicle(&self, index: usize) -> Option<Vehicle> {
        let id = self.players[index].controls.vehicle;
        if id == 0 {
            return None;
        }
        self.entities.by_id(id).and_then(Vehicle::of)
    }

    /// Only the sole player in a tree can take it out of the entity chunk.
    /// Keep an unrecognised RootVehicle intact in the original player file.
    pub(super) fn player_tree(entities: &Entities, player: &Player) -> Option<Slot> {
        if player.controls.vehicle == 0 || player.data.as_ref()?.data.contains("RootVehicle") {
            return None;
        }
        let seat = entities.by_id(player.controls.vehicle)?;
        let root = entities.root(seat);
        if entities.rides_part(root) {
            return None;
        }
        // A pearl and its passengers belong to the thrower, never the rider.
        if root.pool() == crate::entity::PEARLS && entities.fireball(root).player_pearl {
            return None;
        }
        (Vehicle::of(seat)?.alive(entities) && entities.player_count(root) == 1).then_some(root)
    }

    /// The tree a player rides in `entities`, as their file keeps it.
    pub(super) fn save_vehicle(entities: &Entities, player: &Player) -> Option<(Slot, Compound)> {
        let root = Self::player_tree(entities, player)?;
        let seat = entities.by_id(player.controls.vehicle)?;
        let attach = entities.identity(seat).1;
        let tree = entities
            .snapshot_tree(root)?
            .into_disk_nbt()
            .expect("live vehicle tree");
        Some((
            root,
            Compound::new()
                .with("Attach", uuid_words(attach))
                .with("Entity", tree),
        ))
    }

    pub(super) fn restore_vehicle(&mut self, index: usize) {
        let player = &mut self.players[index];
        let Some(data) = player.data.as_mut() else {
            return;
        };
        let Some(saved) = data.data.compound("RootVehicle") else {
            return;
        };
        let Some(tree) = saved
            .compound("Entity")
            .and_then(|nbt| EntityTree::read(nbt, self.world.mob_registry(), 0))
        else {
            return;
        };
        // Only an undecodable tree needs to survive another save. Retrying
        // a UUID clash later could duplicate a mount after its chunk unloads.
        let attach = read_uuid(saved, "Attach");
        data.data.remove("RootVehicle");
        let Some(attach) = attach.filter(|&id| tree.contains_uuid(id)) else {
            tracing::warn!(player = %player.uuid, "Dropping RootVehicle with a missing seat");
            return;
        };
        // A crash can leave a mount in another dimension's chunk too.
        let elsewhere = self.entity_worlds().any(|(_, pool)| {
            let mut slots = pool.all_slots();
            slots.any(|slot| tree.contains_uuid(pool.identity(slot).1))
        });
        if elsewhere || !self.tree_uuids_available(&tree) {
            tracing::warn!(player = %self.players[index].uuid, "Dropping RootVehicle with a duplicate UUID");
            return;
        }
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        self.world.homes().returned_mount(&tree);
        self.install_tree(tree, id);
        let seat = self
            .entities
            .all_slots()
            .find_map(|s| {
                let (id, uuid, _) = self.entities.identity(s);
                (uuid == attach).then_some(id)
            })
            .expect("checked attachment");
        self.board_player(index, seat);
    }

    pub(super) fn boost(&mut self, index: usize, hand: Hand, slot: usize) {
        let Some(Vehicle::Mob(vehicle)) = self.vehicle(index) else {
            return;
        };
        let player = &self.players[index];
        let mob = self.entities.mob_mut(vehicle);
        let Some(&Steering::Stick { item, wear, .. }) = steering(mob) else {
            return;
        };
        let held = player.inventory.slot(slot);
        if player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
            || !controls(player, mob)
            || held.item().name() != item
            || Boost::get(mob).total.is_some()
        {
            return;
        }
        Boost {
            elapsed: 0,
            total: Some(140 + self.rng.below(841) as i32),
        }
        .set(mob);
        mob.sync.mark_boost_changed();
        let patch = held.patch().cloned();
        self.damage_held_item(index, hand == Hand::Off, wear);
        let inv = &mut self.players[index].inventory;
        if inv.slot(slot).is_empty() {
            let rod = ItemStack::new(
                glowberry_data::ItemId::from_name("minecraft:fishing_rod").unwrap(),
                1,
                patch,
            );
            let damage = ComponentType::from_name("minecraft:damage").unwrap();
            inv.set_slot(
                slot,
                rod.with_component(damage, Some(Component::Integer(0))),
            );
        }
    }

    pub(super) fn charge_jump(&mut self, index: usize, strength: u8) {
        if let Some(Vehicle::Mob(slot)) = self.vehicle(index)
            && matches!(
                steering(self.entities.mob(slot)),
                Some(Steering::Jump | Steering::Swim)
            )
            && self
                .entities
                .links
                .riders(self.entities.mob(slot).id)
                .next()
                == Some(self.players[index].entity_id)
            && controls(&self.players[index], self.entities.mob(slot))
        {
            self.players[index].controls.jump = Some(strength);
            let mob = self.entities.mob(slot);
            // A dash is heard as the key comes up, even if it comes to nothing.
            if strength > 0
                && (mob.ty.riding.swims() || mob.ty.hooks.mount.is_some_and(mounts::Kind::camel))
            {
                self.mob_event(slot, glowberry_data::game_event::ENTITY_ACTION, mob.pos);
            }
        }
    }

    // A chicken follows the target acquired by its rider on the previous
    // tick. A spider already has its own pursuit and attack goals.
    pub(super) fn jockey_target(&self, slot: Slot) -> Option<Target> {
        let mount = self.entities.mob(slot);
        if mount.no_ai || !mount.ty.riding.follows_rider {
            return None;
        }
        let id = self.entities.links.riders(mount.id).next()?;
        let Vehicle::Mob(child) = Vehicle::of(self.entities.by_id(id)?)? else {
            return None;
        };
        let rider = self.entities.mob(child);
        if rider.ty.hostile.is_none() || rider.goal_target == 0 {
            return None;
        }
        let feet = self
            .players
            .iter()
            .find(|p| p.entity_id == rider.goal_target)
            .map(|p| p.position)
            .or_else(|| {
                self.entities
                    .by_id(rider.goal_target)
                    .map(|slot| self.entities.identity(slot).2)
            })?;
        Some(Target {
            feet,
            eyes: None,
            pursuit: Some(Pursuit::Visit {
                speed: 1.,
                close: 1.,
            }),
        })
    }

    pub(super) fn drive(&mut self, slot: Slot) -> Option<Drive> {
        let mob = self.entities.mob(slot);
        let rider = self.entities.links.riders(mob.id).next()?;
        let player = self.players.iter_mut().find(|p| p.entity_id == rider)?;
        if !controls(player, mob) {
            player.controls.reported = false;
            return None;
        }
        // Leave the last driver's movement behind on the first driven turn.
        // A seat taken and released between turns never interrupts travel.
        if player.controls.input.0 & 31 != 0 || player.controls.jump.is_some() {
            player.controls.awaiting_drive = false;
        }
        let client_moves = player.controls.reported || player.controls.awaiting_drive;
        if mob.ty.riding.swims() {
            let key = |mask| f64::from(u8::from(player.controls.input.0 & mask != 0));
            let ahead = key(1) - key(2);
            let reins = Reins {
                yaw: player.yaw,
                pitch: player.pitch,
                forward: if ahead < 0. { ahead * 0.5 } else { ahead },
                sideways: key(4) - key(8),
            };
            let charge = player.controls.jump.take().map(jump_power);
            let reported = player.controls.reported;
            self.rein(slot, &reins, charge, reported);
            if client_moves {
                return Some(Drive::Reported);
            }
            let mob = self.entities.mob(slot);
            let wet = mob.travel_fluid(&self.world).is_some();
            return Some(Drive::Input {
                forward: reins.forward,
                sideways: reins.sideways,
                speed: if wet { 0. } else { mob.speed() as f32 * 0.02 },
            });
        }
        if matches!(steering(mob), Some(Steering::Soar)) {
            let mob = self.entities.mob_mut(slot);
            let turn = (player.yaw - mob.yaw + 180.).rem_euclid(360.) - 180.;
            mob.yaw += turn * 0.08;
            mob.head_yaw = mob.yaw;
            mob.pitch = player.pitch * 0.5;
            if client_moves {
                return Some(Drive::Reported);
            }
            soar(mob, player);
            return Some(Drive::Input {
                forward: 0.,
                sideways: 0.,
                speed: 0.,
            });
        }
        let mob = self.entities.mob_mut(slot);
        mob.yaw = player.yaw;
        mob.head_yaw = player.yaw;
        mob.pitch = player.pitch * 0.5;
        let mut forward = 1.;
        let mut sideways = 0.;
        let speed = if matches!(steering(mob), Some(Steering::Jump)) {
            let key = |mask| f64::from(u8::from(player.controls.input.0 & mask != 0));
            forward = key(1) - key(2);
            if forward < 0. {
                forward *= 0.25;
            }
            sideways = (key(4) - key(8)) * 0.5;
            let camel = mob.ty.hooks.mount.is_some_and(mounts::Kind::camel);
            // A horse saves a jump for when it lands. A camel forgets a dash it
            // can't make at once.
            if (camel || mob.on_ground)
                && let Some(charge) = player.controls.jump.take()
                && (!camel || mob.state[2] == 0 && mob.on_ground)
            {
                let power = jump_power(charge);
                if camel {
                    let [x, z] = player.forward();
                    let distance = 22.2222 * mob.speed() * power;
                    mob.vel[0] += distance * x;
                    mob.vel[2] += distance * z;
                    mob.vel[1] += jump_velocity(mob, power) * 1.4285;
                    mob.state[2] = 55;
                } else {
                    mob.vel[1] = jump_velocity(mob, power);
                }
                if !camel && forward > 0. {
                    let [x, z] = player.forward();
                    mob.vel[0] += 0.4 * x * power;
                    mob.vel[2] += 0.4 * z * power;
                }
            }
            mob.speed() as f32
        } else {
            steering_speed(mob)
        };
        // Once the client has taken over, a tick without a report means
        // there was no movement. Predicting it would move the mount twice.
        Some(if client_moves {
            Drive::Reported
        } else {
            Drive::Input {
                forward,
                sideways,
                speed,
            }
        })
    }

    pub(super) fn move_vehicle(
        &mut self,
        index: usize,
        mut report: play::VehiclePosition,
        ground: bool,
    ) {
        let Some(vehicle) = self.vehicle(index) else {
            return;
        };
        report.position = super::movement::bounded_position(report.position);
        if let Vehicle::Boat(slot) = vehicle {
            return self.move_boat(index, slot, report, ground);
        }
        let Vehicle::Mob(slot) = vehicle else {
            return;
        };
        let player = &self.players[index];
        let mob = self.entities.mob(slot);
        if self.entities.links.riders(mob.id).next() != Some(player.entity_id)
            || player.awaiting_teleport.is_some()
            || !controls(player, mob)
        {
            return;
        }
        let before = mob.pos;
        let delta = std::array::from_fn(|i| report.position[i] - before[i]);
        let seat = vehicle.seat(&self.entities, player.entity_id);
        let distance: f64 = (0..3)
            .map(|i| (seat[i] + delta[i] - player.last_tick_position[i]).powi(2))
            .sum();
        let pos = block_at(report.position);
        let clipped = || {
            let movement = physics::collide(&self.world, &mob.bbox(), delta);
            (0..3).any(|i| (movement.delta[i] - delta[i]).abs() > 0.0625)
        };
        if distance > 100.
            || !self
                .world
                .has_entity_chunk(crate::world::chunk::ChunkPos::of_block(pos))
            || clipped()
        {
            player.send(&play::VehiclePosition {
                position: before,
                rotation: [mob.yaw, mob.pitch],
            });
            return;
        }
        self.players[index].reported_vehicle(delta);
        let mob = self.entities.mob_mut(slot);
        // It is as wet as its last turn left it.
        let around = Immersion::of(&self.world, mob.bbox());
        mob.pos = report.position;
        [mob.yaw, mob.pitch] = report.rotation;
        mob.on_ground = ground;
        let mut result = mob.reported_fall(&self.world, delta[1]);
        let tread = mob.tread(&self.world, delta, &around);
        self.entities.refile(slot, before);
        self.position_player(index, vehicle);
        // The driver's client leaves these to the server.
        if let Some(tread) = tread {
            self.mob_tread(slot, tread, before);
        }
        let thud = result.landing.and_then(|landing| {
            self.mob_lands(slot, landing, before, report.position, &mut result.damage)
        });
        if let Some((kind, amount)) = result.damage {
            let source = if matches!(kind, Hazard::Stalagmite) {
                "minecraft:stalagmite"
            } else {
                "minecraft:fall"
            };
            self.mob_crash(slot, amount);
            self.damage_mob(slot, amount, source, None, 0, false);
        }
        self.mob_thuds(slot, thud, before);
    }

    /// A landing, for those aboard, the ground and whoever feels it. The hurt
    /// left in `damage` comes before the thud, so call `mob_thuds` with what
    /// this returns once it is dealt.
    #[must_use]
    pub(super) fn mob_lands(
        &mut self,
        slot: Slot,
        landing: Landing,
        before: [f64; 3],
        impact: [f64; 3],
        damage: &mut Option<(Hazard, f32)>,
    ) -> Option<[f64; 3]> {
        self.mob_landing(slot, landing, before, impact, damage);
        (landing.distance > 0.).then_some(impact)
    }

    /// The vibration follows the mob even after a second teleport, but
    /// identifies the block where it landed, including any trampling.
    pub(super) fn mob_thuds(&mut self, slot: Slot, at: Option<[f64; 3]>, before: [f64; 3]) {
        let Some(at) = at else { return };
        let mob = self.entities.mob(slot);
        let reach = mob.dimensions()[0] * 0.5;
        if at == mob.pos {
            self.world.foot_event(
                &self.rules,
                game_event::HIT_GROUND,
                at,
                before,
                reach,
                false,
            );
        } else {
            let floor = self.world.step_floor(at, before, reach);
            self.world.game_event(
                &self.rules,
                game_event::HIT_GROUND,
                mob.pos,
                false,
                Some(floor),
            );
        }
    }

    fn mob_landing(
        &mut self,
        slot: Slot,
        landing: Landing,
        before: [f64; 3],
        impact: [f64; 3],
        damage: &mut Option<(Hazard, f32)>,
    ) {
        let mob = self.entities.mob(slot);
        if landing.distance <= 0.5 {
            return;
        }
        let (id, pos) = (mob.id, mob.pos);
        // Dust depends on the drop before immunity or the floor softens the blow.
        if !mob.ty.hooks.lifeless && landing.distance >= 1. && !self.players.is_empty() {
            let excess = (landing.distance - mob.fall_care()[0]).floor();
            if excess > 0. && self.block_particle_viewers(pos).next().is_some() {
                let floor = self
                    .world
                    .tread_floor(impact, before, mob.dimensions()[0] * 0.5);
                if !floor.data().is_air() {
                    // A teleport projects the dust back onto the edge of
                    // the landing block, at the mob's new height.
                    let mut dust = pos;
                    if pos != impact {
                        let x = impact[0].floor() + 0.5;
                        let z = impact[2].floor() + 0.5;
                        let scale = 2. * (pos[0] - x).abs().max((pos[2] - z).abs());
                        if scale > 1. {
                            dust = [x + (pos[0] - x) / scale, pos[1], z + (pos[2] - z) / scale];
                        }
                    }
                    self.landing_dust(dust, floor, excess as f32);
                }
            }
        }
        if let Some((least, sound, volume)) = mob.ty.hooks.heavy_landing
            && landing.distance > least
            && !mob.flags.silent()
        {
            let source = mob.sound_source();
            self.entity_sound_from(sound, pos, volume, 1., source);
        }
        let mob = self.entities.mob(slot);
        if !mob.flags.silent() && self.overheard(pos, 1.) {
            let noises = (mob.ty.sounds.noises)(mob);
            let source = mob.sound_source();
            self.cushion(
                landing,
                pos,
                [noises.small_fall, noises.big_fall],
                source,
                None,
            );
        }
        let mob = self.entities.mob(slot);
        let mut bounds = mob.bbox();
        for axis in 0..3 {
            bounds.min[axis] += impact[axis] - pos[axis];
            bounds.max[axis] += impact[axis] - pos[axis];
        }
        self.land_on_block(bounds, landing.distance, false);
        let [x, y, z] = impact;
        let feet = crate::entity::mob::block_at([x, y - 0.000_001, z]);
        self.tread_on_eggs(feet, super::effects::Living::Mob(slot), true);
        if self.entities.mob(slot).ty.hooks.mount.is_some()
            && self.entities.links.riders(id).next().is_some()
            && let Some((kind, amount)) =
                damage.take_if(|(kind, _)| matches!(kind, Hazard::Fall | Hazard::Stalagmite))
        {
            let source = if matches!(kind, Hazard::Fall) {
                "minecraft:fall"
            } else {
                "minecraft:stalagmite"
            };
            self.mount_impact(slot, landing, amount, source);
        } else {
            self.passenger_fall(id, landing);
        }
    }

    /// Equines, llamas and camels take the blow first. The floor sounds last.
    fn mount_impact(&mut self, slot: Slot, landing: Landing, amount: f32, source: &'static str) {
        let id = self.entities.mob(slot).id;
        self.damage_mob(slot, amount, source, None, 0, false);
        self.passenger_fall(id, landing);
        self.mob_crash(slot, amount);
    }

    pub(super) fn passenger_fall(&mut self, vehicle: i32, landing: Landing) {
        let riders: SmallVec<[_; 2]> = self.entities.links.riders(vehicle).collect();
        for id in riders {
            if let Some(i) = self.players.iter().position(|p| p.entity_id == id) {
                if let Some(damage) = self.hurt_from_landing(i, landing) {
                    self.player_crash(i, damage);
                }
            } else if let Some(Vehicle::Mob(slot)) = self.entities.by_id(id).and_then(Vehicle::of) {
                let rider = self.entities.mob(slot);
                let (kind, damage) = landing.damage(rider.fall_care(), false);
                let crashes = damage > 0. && !rider.fall_damage_immune();
                if crashes && rider.ty.hooks.mount.is_some() {
                    self.mount_impact(slot, landing, damage, kind.registry_name());
                    continue;
                }
                self.passenger_fall(id, landing);
                // Even a dying passenger still makes the sound.
                if crashes {
                    self.mob_crash(slot, damage);
                    self.damage_mob(slot, damage, kind.registry_name(), None, 0, false);
                }
            }
        }
    }

    /// Some mounts lose a player whose eyes are under water.
    pub(super) fn player_goes_under(&self, index: usize, mount: Slot) -> bool {
        mount.is_mob()
            && tags::entity_type::DISMOUNTS_UNDERWATER.contains(self.entities.mob(mount).type_id.0)
            && !self.players[index].vitals.is_dead()
            && physics::eyes_in_water(&self.world, self.players[index].actor().eye_position())
    }

    pub(super) fn position_player(&mut self, index: usize, vehicle: Vehicle) {
        let player = &mut self.players[index];
        let pos = vehicle.seat(&self.entities, player.entity_id);
        let before = std::mem::replace(&mut player.position, pos);
        player.moved |= before != pos;
        player.on_ground = false;
        if before != pos && matches!(vehicle, Vehicle::Mob(_)) {
            let wet = |[x, y, z]: [f64; 3]| physics::in_water(&self.world, [x, y + 0.001, z]);
            if wet(pos) && !wet(before) {
                // A submerged rider can dismount before their movement tick.
                player.motion.splashed();
                let cause = player.cause();
                self.world
                    .caused_event(&self.rules, game_event::SPLASH, pos, false, cause);
                self.player_noise(index, "minecraft:entity.player.splash", 0.);
            }
        }
        self.update_view_centre(index);
    }

    pub(super) fn send_seats(&self, vehicle: i32) {
        // A part has no tracker to broadcast seat changes. The rider
        // still receives its own immediate mount and dismount packets.
        if self.entities.tracking_id(vehicle) == vehicle {
            self.show_seats(vehicle, &self.players);
        }
    }

    /// A player gets their own change immediately. Tracking sends the final
    /// list to all viewers (including that player) if it changed this tick.
    fn show_seats(&self, vehicle: i32, viewers: &[Player]) {
        let passengers: SmallVec<[_; 2]> = self.entities.links.riders(vehicle).collect();
        let seats = |passengers: &[i32]| {
            self.entities
                .passenger_packet(vehicle, passengers)
                .map(|packet| encode(&packet))
        };
        let mut full = None;
        let owner = self.entities.tracking_id(vehicle);
        for viewer in viewers.iter().filter(|p| p.tracking.contains(&owner)) {
            // A mount's changed seat list still names a spectator who
            // vanished from this viewer on the previous dismount.
            let known = |&id: &i32| {
                super::leads::knows(&self.entities, viewer, id)
                    || self
                        .players
                        .iter()
                        .any(|p| p.entity_id == id && p.game_mode == GameMode::Spectator)
            };
            let packet = if passengers.iter().all(known) {
                full.get_or_insert_with(|| seats(&passengers)).clone()
            } else {
                let seen: SmallVec<[_; 2]> = passengers.iter().copied().filter(known).collect();
                seats(&seen)
            };
            if let Some(packet) = packet {
                viewer.send_bytes(packet);
            }
        }
    }

    fn dismounted(&mut self, vehicle: Slot, cause: Cause) {
        let pos = self.entities.identity(vehicle).2;
        self.world
            .caused_event(&self.rules, game_event::ENTITY_DISMOUNT, pos, false, cause);
    }

    /// Everybody aboard gets off a body as it goes.
    pub(super) fn abandon(&mut self, body: Slot) {
        let id = self.entities.mob(body).id;
        let riders: SmallVec<[_; 2]> = self.entities.links.riders(id).collect();
        for rider in riders {
            let cause = match self.entities.by_id(rider) {
                Some(slot) => self.entity_cause(slot),
                None => match self.players.iter().find(|p| p.entity_id == rider) {
                    Some(player) => player.cause(),
                    None => continue,
                },
            };
            self.dismounted(body, cause);
        }
    }

    pub(super) fn unseat_player(&mut self, index: usize) {
        let vehicle = self.players[index].controls.vehicle;
        if vehicle != 0 {
            self.entities.links.remember_seats(vehicle);
            self.detach_rider(self.players[index].entity_id);
            // Detached parts have no tracker and the last rider frees the seat.
            if vehicle > 0 {
                self.show_seats(vehicle, &self.players[index..=index]);
            }
        }
    }

    pub(super) fn unseat(&mut self, id: i32) {
        if let Some(parent) = self.entities.links.vehicle(id) {
            self.entities.links.remember_seats(parent);
            self.detach_rider(id);
        }
    }

    /// Only the departing player needs a seat update before the removal.
    pub(super) fn release_root(&mut self, slot: Slot) {
        if !self.entities.links.has_root_riders()
            || !matches!(Vehicle::of(slot), Some(Vehicle::Root(_)))
        {
            return;
        }
        self.release_seats(slot);
    }

    pub(super) fn release_seats(&mut self, slot: Slot) {
        let (vehicle, _, pos) = self.entities.identity(slot);
        let riders: SmallVec<[_; 2]> = self.entities.links.riders(vehicle).collect();
        for rider in riders {
            self.detach_rider(rider);
            let Some(player) = self.players.iter_mut().find(|p| p.entity_id == rider) else {
                continue;
            };
            if player.tracking.contains(&vehicle) {
                let passengers: SmallVec<[_; 2]> = self
                    .entities
                    .links
                    .riders(vehicle)
                    .filter(|&id| super::leads::knows(&self.entities, player, id))
                    .collect();
                if let Some(packet) = self.entities.passenger_packet(vehicle, &passengers) {
                    player.send(&packet);
                }
            }
            player.position[1] = player.position[1].max(pos[1]);
            player.send_teleport(player.position, [0.; 2], KEEP_ALL);
        }
    }

    fn detach_rider(&mut self, id: i32) -> Option<i32> {
        let parent = self.entities.unlink_rider(id)?;
        let mut cause = Default::default();
        if let Some(slot) = self.entities.by_id(id) {
            self.entities.set_parent(slot, 0);
            cause = self.entity_cause(slot);
        } else if let Some(p) = self.players.iter_mut().find(|p| p.entity_id == id) {
            p.controls = Controls::default();
            cause = p.cause();
        }
        if let Some(slot) = self.entities.by_id(parent) {
            self.dismounted(slot, cause);
            self.manned(slot, false);
            if let Some(Vehicle::Cushion(slot)) = Vehicle::of(slot)
                && !self.entities.removed(slot)
            {
                self.fixture_sound(slot, "get_up");
            }
        }
        Some(parent)
    }

    fn step_off(&mut self, vehicle: Vehicle) {
        // It would otherwise drift out from under them before its next turn.
        if let Vehicle::Mob(slot) = vehicle
            && let Some(stepped_on) = self.entities.mob(slot).ty.hooks.stepped_on
        {
            stepped_on(self.entities.mob_mut(slot));
        }
    }

    pub(super) fn unseat_body(&mut self, index: usize) {
        if let Some(vehicle) = self.vehicle(index) {
            self.step_off(vehicle);
        }
        self.unseat_player(index);
    }

    pub(super) fn dismount(&mut self, index: usize) {
        let Some(vehicle) = self
            .entities
            .seat_slot(self.players[index].controls.vehicle)
            .and_then(Vehicle::of)
        else {
            return;
        };
        let player = &self.players[index];
        let rider = Leaver {
            width: 0.6,
            stances: &[Stance::Standing, Stance::Crouching, Stance::Crawling].map(Stance::height),
            yaw: player.yaw,
        };
        let (at, stance) = self.exit(vehicle, &rider);
        if let Some(stance) = stance {
            // The first suffocation check precedes the next pose update.
            self.players[index].stance =
                [Stance::Standing, Stance::Crouching, Stance::Crawling][stance];
        }
        self.step_off(vehicle);
        // Its client goes on looking and moving the way it was.
        let facing = [self.players[index].yaw, self.players[index].pitch];
        self.teleport_player_with(
            index,
            at,
            facing,
            [false, false, false, true, true],
            KEEP_SPEED,
        );
    }

    /// Where a rider ends up when it gets off, and which of its stances fits
    /// there if that matters.
    fn exit(&self, vehicle: Vehicle, rider: &Leaver) -> ([f64; 3], Option<usize>) {
        let at = match vehicle {
            Vehicle::Boat(slot) => {
                return boat_exit(&self.world, self.entities.boat(slot), rider);
            }
            Vehicle::Cart(slot) => {
                let cart = self.entities.cart(slot);
                let [x, y, z] = cart.pos;
                around(
                    &self.world,
                    block_at(cart.pos),
                    cart.rotation[0] + 90.,
                    [x, y + 0.7, z],
                    rider,
                )
            }
            Vehicle::Mob(slot) => dismount_position(&self.world, self.entities.mob(slot), rider),
            Vehicle::Stand(slot) => {
                let [x, _, z] = self.entities.stand(slot).pos;
                [x, self.entities.stand(slot).bounds().max[1], z]
            }
            Vehicle::Prop(slot) => {
                let prop = self.entities.prop(slot);
                let [x, _, z] = prop.pos;
                [x, prop.bounds().max[1], z]
            }
            Vehicle::Root(slot) => {
                let [x, y, z] = self.entities.identity(slot).2;
                [x, self.entities.bounds(slot).map_or(y, |b| b.max[1]), z]
            }
            Vehicle::Cushion(slot) => {
                let cushion = self.entities.cushion(slot);
                let [x, y, z] = cushion.pos;
                let height = if cushion.removed {
                    0.
                } else {
                    crate::entity::cushion::HEIGHT
                };
                [x, y + height, z]
            }
        };
        (at, None)
    }

    /// Puts a player or an entity on anything here that can carry it, however
    /// many are aboard, unless the stack would get too tall to save. The caller
    /// has checked that it isn't riding and that this makes no loop.
    pub(super) fn ride(&mut self, id: i32, vehicle: i32) -> bool {
        let Some(mount) = self
            .entities
            .by_id(vehicle)
            .filter(|&slot| !self.entities.removed(slot) && self.entities.carries(slot))
        else {
            return false;
        };
        if let Some(index) = self.players.iter().position(|p| p.entity_id == id) {
            if self.players[index].sleep.bed.is_some() {
                self.leave_bed(index);
                self.sleep_progress(true);
            }
            self.climb_aboard(index, vehicle);
            return true;
        }
        let Some(slot) = self.entities.by_id(id).filter(|&slot| {
            Vehicle::of(slot).is_some_and(|v| !matches!(v, Vehicle::Root(_)))
                && self.entities.stacks(mount, slot)
        }) else {
            return false;
        };
        // A portal it touched has lost it.
        self.crossings.retain(|trip| trip.id != id);
        if slot.is_mob() {
            self.wake_villager(slot, self.world.game_time());
        }
        // It takes its seat on its next turn.
        let mut pos = self.entities.identity(mount).2;
        if matches!(Vehicle::of(mount), Some(Vehicle::Root(_))) {
            // Until the next turn the rider still has its own height.
            pos[1] = self.entities.identity(slot).2[1];
        }
        self.entities.put(slot, pos);
        self.entities.links.remember_seats(vehicle);
        self.entities.link_rider(mount, slot);
        self.manned(mount, true);
        // A horse has its rider look where it is going.
        if mount.is_mob() && self.entities.mob(mount).ty.hooks.mount.is_some() {
            self.entities.turn(slot, self.entities.rotation(mount));
        }
        self.seat_riders(id, None);
        self.world.caused_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_MOUNT,
            pos,
            false,
            self.entity_cause(slot),
        );
        true
    }

    /// Takes a player or an entity off what it rides here.
    pub(super) fn get_off(&mut self, id: i32) {
        if let Some(index) = self.players.iter().position(|p| p.entity_id == id) {
            return self.dismount(index);
        }
        let Some(slot) = self.entities.by_id(id) else {
            return;
        };
        let vehicle = self
            .entities
            .parent(slot)
            .and_then(|id| self.entities.seat_slot(id))
            .and_then(Vehicle::of);
        // A display and its like are left hanging where their seat was.
        let stays = slot.pool() == crate::entity::PROPS;
        let bounds = self.entities.bounds(slot).filter(|_| !stays);
        let at = vehicle.zip(bounds).map(|(vehicle, bounds)| {
            let rider = Leaver {
                width: bounds.max[0] - bounds.min[0],
                stances: &[(bounds.max[1] - bounds.min[1]) as f32],
                yaw: self.entities.rotation(slot)[0],
            };
            self.exit(vehicle, &rider).0
        });
        self.unseat(id);
        if let Some(at) = at {
            self.entities.put(slot, at);
            self.show_put(slot);
            self.seat_riders(id, None);
        }
    }
}

/// Bits of a player position packet: angles are changes, and so is speed.
const KEEP_ANGLES: i32 = 8 | 16;
const KEEP_SPEED: i32 = 32 | 64 | 128 | 256;
pub(super) const KEEP_ALL: i32 = KEEP_ANGLES | KEEP_SPEED;

/// Whoever is getting off, with the heights it can make itself.
struct Leaver<'a> {
    width: f64,
    stances: &'a [f32],
    yaw: f32,
}

fn boat_exit(
    world: &dyn physics::Terrain,
    hull: &boat::Boat,
    rider: &Leaver,
) -> ([f64; 3], Option<usize>) {
    let [x, y, z] = hull.pos;
    let top = y + boat::HEIGHT;
    // The cardinal exits clear half the hull diagonal and half the rider's
    // width by 0.000005 blocks. Diagonal exits clear that distance on both axes.
    let radius = boat::WIDTH * std::f64::consts::FRAC_1_SQRT_2 + rider.width * 0.5 + 5e-6;
    let [dx, dz] = physics::heading(rider.yaw).map(f64::from);
    let reach = radius / dx.abs().max(dz.abs());
    let (out_x, out_z) = (x + dx * reach, z + dz * reach);
    let below = block_at([out_x, top - 1., out_z]);
    if !world.block(below).data().fluid.is_water() {
        for (stance, &height) in rider.stances.iter().enumerate() {
            for y in [top, top - 1.] {
                if let Some(at) = respawn::landing_at(world, [out_x, y, out_z], true, height) {
                    return (at, Some(stance));
                }
            }
        }
    }
    ([x, top, z], None)
}

fn dismount_position(world: &dyn physics::Terrain, mob: &Mob, rider: &Leaver) -> [f64; 3] {
    let [x, y, z] = mob.pos;
    let base = block_at(mob.pos);
    let top = y + mob.dimensions()[1];
    let fallback = [x, top, z];
    // Only a command puts anybody on one with neither a saddle nor young.
    let exit = match &mob.ty.riding.saddle {
        Some(saddle) => saddle.exit,
        None if mob.ty.hooks.mount.is_some() => Exit::Side,
        None if mob.ty.breeding.is_some() => Exit::Around,
        None => return fallback,
    };
    if exit == Exit::Top {
        return fallback;
    }
    if exit == Exit::Side {
        let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
        let radius = (mob.dimensions()[0] + rider.width) * 0.5 + 1e-5;
        let scale = radius / sin.abs().max(cos.abs());
        for side in [scale, -scale] {
            let (x, z) = (x - cos * side, z - sin * side);
            for dy in 0..=2 {
                let pos = block_at([x, y + f64::from(dy), z]);
                for &height in rider.stances.iter().take(2) {
                    if let Some([_, floor, _]) = respawn::landing(world, pos, true, height) {
                        let at = [x, floor, z];
                        if !physics::is_stuck(world, &crate::block::bounding_box(at, height)) {
                            return at;
                        }
                    }
                }
            }
        }
        return mob.pos;
    }
    if exit == Exit::Ahead {
        for turn in [0., -22.5, 22.5, -45., 45.] {
            let (sin, cos) = f64::from(rider.yaw + turn).to_radians().sin_cos();
            let scale = (mob.dimensions()[0] + 0.6) * 0.5 / sin.abs().max(cos.abs());
            let mut pos = block_at([x - scale * sin, top, z + scale * cos]);
            while pos.y >= base.y - 1 {
                for &height in rider.stances {
                    if let Some(at) = respawn::landing(world, pos, true, height) {
                        return at;
                    }
                }
                pos.y -= 1;
            }
        }
        return fallback;
    }
    around(world, base, mob.yaw, fallback, rider)
}

fn around(
    world: &dyn physics::Terrain,
    base: BlockPos,
    yaw: f32,
    fallback: [f64; 3],
    rider: &Leaver,
) -> [f64; 3] {
    let [dx, dz] = match ((yaw / 90. + 0.5).floor() as i32).rem_euclid(4) {
        0 => [0, 1],
        1 => [-1, 0],
        2 => [0, -1],
        _ => [1, 0],
    };
    for &height in rider.stances {
        for (right, forward) in [
            (1, 0),
            (-1, 0),
            (1, -1),
            (-1, -1),
            (1, 1),
            (-1, 1),
            (0, -1),
            (0, 1),
        ] {
            let pos = BlockPos::new(
                base.x - dz * right + dx * forward,
                base.y,
                base.z + dx * right + dz * forward,
            );
            if let Some(at) = respawn::landing(world, pos, true, height) {
                return at;
            }
        }
    }
    fallback
}

pub(super) enum PositionUpdate {
    Absolute,
    Relative,
    Skip,
}

impl crate::entity::riding::MotionSync {
    /// Boats and standard minecarts use the same three-tick interpolation.
    pub(super) fn movement(
        &mut self,
        id: i32,
        pos: [f64; 3],
        velocity: [f64; 3],
        rotation: [f32; 2],
        on_ground: bool,
        update: PositionUpdate,
    ) -> SmallVec<[bytes::Bytes; 4]> {
        let mut out = SmallVec::new();
        if super::items::velocity_changed(self.velocity, velocity) {
            self.velocity = velocity;
            out.push(encode(&play::SetEntityMotion {
                entity_id: id,
                velocity,
            }));
        }
        let turned = rotation.map(play::pack_angle) != self.rotation.map(play::pack_angle);
        if matches!(update, PositionUpdate::Skip) {
            if turned {
                out.push(encode(&play::MoveEntityRot {
                    entity_id: id,
                    yaw: rotation[0],
                    pitch: rotation[1],
                    on_ground,
                }));
            }
        } else {
            let mut delta = [0; 3];
            let fits = delta.iter_mut().enumerate().all(|(i, d)| {
                let units = |x: f64| (x * 4096.).round() as i64;
                let Ok(value) = i16::try_from(units(pos[i]) - units(self.base[i])) else {
                    return false;
                };
                *d = value;
                true
            });
            out.push(if !fits || matches!(update, PositionUpdate::Absolute) {
                self.since_teleport = 0;
                self.on_ground = on_ground;
                super::items::position_sync(id, pos, rotation, on_ground)
            } else if turned {
                encode(&play::MoveEntityPosRot {
                    entity_id: id,
                    delta: play::PositionDelta::Linear(delta),
                    yaw: rotation[0],
                    pitch: rotation[1],
                    on_ground,
                })
            } else {
                encode(&play::MoveEntityPos {
                    entity_id: id,
                    delta: play::PositionDelta::Linear(delta),
                    on_ground,
                })
            });
            self.base = pos;
        }
        self.rotation = rotation;
        out
    }
}

#[cfg(test)]
mod tests;
