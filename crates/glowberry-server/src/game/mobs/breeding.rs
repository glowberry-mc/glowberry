//! Feeding and animal goals run on the game thread in entity tick order.

use glowberry_data::{Aabb, ItemId};

use super::*;
use crate::entity::{
    intersects,
    mob::{BREEDING_COOLDOWN, Eggs},
};
use vanilla::companions::{Companion, sitting};

const LOVE_TICKS: i32 = 600;
const HEARTS: u8 = 18;
const COURTSHIP_UPDATES: u8 = 30;

fn compatible(entities: &Entities, a: Slot, b: Slot, courting: bool) -> bool {
    if a.pool() == b.pool() {
        // Wild wolves accept meat and show hearts, but only tame pairs mate.
        return !courting
            || entities.mob(a).ty.hooks.companion() != Some(Companion::Wolf)
            || [a, b]
                .into_iter()
                .all(|s| vanilla::companions::owner(entities.mob(s)).is_some());
    }
    if !courting || !b.is_mob() {
        return false;
    }
    use vanilla::mounts::Kind::*;
    matches!(
        (
            entities.mob(a).ty.hooks.mount,
            entities.mob(b).ty.hooks.mount
        ),
        (Some(Horse), Some(Donkey))
            | (Some(Donkey), Some(Horse))
            | (Some(Llama | Trader), Some(Llama | Trader))
    )
}

impl Game {
    /// Whether it took the food.
    pub(super) fn feed_mob(
        &mut self,
        player: usize,
        slot: Slot,
        off_hand: bool,
        item: ItemId,
    ) -> bool {
        let mob = self.entities.mob_mut(slot);
        if mob.ty.hooks.companion() == Some(Companion::Cat)
            && vanilla::companions::owner(mob).is_none()
            || mob.ty.riding.swims() && mob.age >= 0 && !vanilla::mounts::tame(mob)
        {
            return false;
        }
        let breeding = mob.ty.breeding.as_ref();
        if !mob.ty.can_love() && mob.ty.hooks.swimmer.is_some() {
            return self.feed_larva(player, slot, off_hand, item);
        }
        if !mob.ty.is_food(item)
            || nether::hoglin_pacified(mob)
            || mob
                .ty
                .hooks
                .refuses_food
                .is_some_and(|refuses| refuses(mob))
        {
            return false;
        }
        let in_love = mob.ty.can_love() && mob.age == 0 && mob.goals.in_love() <= 0;
        if in_love
            && mob.ty.hooks.clutch.is_some_and(|clutch| match clutch.eggs {
                Eggs::Carried { laden, .. } => laden(mob),
                Eggs::Dropped { .. } => false,
            })
        {
            return false;
        }
        if in_love {
            mob.goals.set_in_love(LOVE_TICKS);
            saved::record_love_cause(mob, self.players[player].uuid);
        } else if mob.can_grow() {
            mob.feed_baby();
        } else {
            return false;
        }
        let (id, pos, hooks) = (mob.id, mob.pos, &mob.ty.hooks);
        let sound = breeding
            .and_then(|breeding| breeding.eating_sound)
            .or(hooks.sterile_feeding)
            .filter(|_| !mob.flags.silent())
            .map(|play| {
                let own = || Noise::from(play(mob));
                mob.pack_voice("eat_sound").unwrap_or_else(own)
            });
        self.players[player].statistics.used(item);
        let food = ItemStack::new(item, 1, None);
        self.trigger(
            player,
            "minecraft:player_interacted_with_entity",
            crate::game::advancements::Event {
                mob: Some(slot),
                item: Some(&food),
                ..Default::default()
            },
        );
        self.spend_food(player, off_hand, item);
        if in_love {
            self.mob_hearts(id);
        }
        if let Some(sound) = sound {
            let voice = if in_love { 1.0 } else { 1.5 };
            let pitch = |rng: &mut crate::rng::Rng| (rng.next_f32() - rng.next_f32()) * 0.2 + voice;
            if hooks.double_bite {
                for _ in 0..2 {
                    let pitch = pitch(&mut self.rng);
                    self.attached_sound(slot, sound.name, 6, pitch, None);
                }
            } else {
                let pitch = pitch(&mut self.rng);
                self.entity_sound(sound, pos, hooks.eating_volume, pitch);
            }
        }
        true
    }

    /// Return the container to the hand when the last serving is gone.
    pub(super) fn spend_food(&mut self, index: usize, off_hand: bool, item: ItemId) {
        let player = &mut self.players[index];
        if player.game_mode == GameMode::Creative {
            return;
        }
        let hand = if off_hand { Hand::Off } else { Hand::Main };
        let slot = super::super::bows::hand_slot(player, hand);
        let remainder = if tags::item::NAUTILUS_BUCKET_FOOD.contains(item.0) {
            loot::farm_stack("water_bucket", 1)
        } else {
            super::super::food::remainder(player.inventory.slot(slot))
        };
        player.inventory.consume(off_hand, 1);
        if !remainder.is_empty() {
            if player.inventory.slot(slot).is_empty() {
                player.inventory.set_slot(slot, remainder);
            } else {
                player.inventory.add_or_throw(remainder);
                self.throw_from_inventory(index);
            }
        }
    }

    fn mob_hearts(&self, id: i32) {
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: HEARTS,
            }),
        );
    }

    pub(super) fn send_growth_particle(&mut self, slot: Slot) {
        self.growth_particle(slot, "minecraft:happy_villager");
    }

    pub(super) fn growth_particle(&mut self, slot: Slot, particle: &str) {
        let mob = self.entities.mob(slot);
        let [width, height, _] = mob.dimensions();
        let [x, y, z] = mob.pos;
        let pos = [
            x + self.rng.between_f64(-0.5, 0.5) * width,
            y + self.rng.next_f64() * height + 0.5,
            z + self.rng.between_f64(-0.5, 0.5) * width,
        ];
        let mut packet = None;
        for player in self
            .players
            .iter()
            .filter(|p| distance_squared(pos, p.position) <= 1024.0)
        {
            let body = packet.get_or_insert_with(|| {
                let id = StaticRegistry::get("minecraft:particle_type")
                    .and_then(|registry| registry.id_of(particle))
                    .expect("vanilla growth particle");
                encode(&play::LevelParticles {
                    particle_id: id as i32,
                    override_limiter: false,
                    always_show: false,
                    uniform: false,
                    position: pos,
                    delta: [0.0; 3],
                    speed: 0.0,
                    count: 1,
                })
            });
            player.send_bytes(body.clone());
        }
    }

    pub(super) fn animal_goal(&mut self, slot: Slot, player: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let courting = mob.age == 0 && mob.goals.in_love() > 0 && !sitting(mob);
        let following = mob.age < 0 && player.is_none_or(|target| target.pursuit.is_none());
        if mob.health <= 0.0 || mob.no_ai || mob.panicking() || !(courting || following) {
            let mob = self.entities.mob_mut(slot);
            mob.goal_target = 0;
            mob.goals.set_courtship_ticks(0);
            return None;
        }

        // Vanilla evaluates these goals every other tick, offset by entity id.
        let update = mob.goal_update();
        let current = self.entities.by_id(mob.goal_target).filter(|&other| {
            if !compatible(&self.entities, slot, other, courting) {
                return false;
            }
            let other = self.entities.mob(other);
            other.health > 0.0
                && if courting {
                    other.goals.in_love() > 0
                        && !other.panicking()
                        && !sitting(other)
                        && mob.goals.courtship_ticks() < COURTSHIP_UPDATES * 2
                } else {
                    other.age >= 0 && (9.0..=256.0).contains(&distance_squared(mob.pos, other.pos))
                }
        });
        let other = current.or_else(|| {
            update
                .then(|| self.nearest_animal(slot, courting))
                .flatten()
        });
        let asks = other.is_some() && courting && current.is_none();
        let ready = self.entities.mob(slot).ty.hooks.ready_to_breed;
        let unready = asks && ready.is_some_and(|ready| !ready(self, slot));
        let other = other.filter(|_| !unready);
        let Some(other) = other else {
            let mob = self.entities.mob_mut(slot);
            mob.goal_target = 0;
            mob.goals.set_courtship_ticks(0);
            return None;
        };
        let mob = self.entities.mob(slot);
        let animal = self.entities.mob(other);
        let target = Target {
            feet: animal.pos,
            eyes: courting.then(|| animal.pos[1] + animal.dimensions()[2]),
            pursuit: Some(if courting {
                Pursuit::Breed
            } else {
                Pursuit::Parent
            }),
        };
        let (other_id, distance) = (animal.id, distance_squared(mob.pos, animal.pos));
        let mob = self.entities.mob_mut(slot);
        mob.goal_target = other_id;
        if current.is_none() {
            mob.goals.set_courtship_ticks(0);
        }
        if courting && update {
            mob.goals
                .set_courtship_ticks(mob.goals.courtship_ticks() + 1);
            // Only one of a pair that carries its eggs asks. Either can drop one.
            let ready = mob.ty.hooks.clutch.is_none_or(|clutch| {
                (mob.id < other_id || matches!(clutch.eggs, Eggs::Dropped { .. }))
                    && (clutch.ready)(mob.goals.courtship_ticks(), &mut self.rng)
            });
            if mob.goals.courtship_ticks() >= COURTSHIP_UPDATES && distance < 9.0 && ready {
                self.breed_animals(slot, other);
            }
        }
        Some(target)
    }

    fn nearest_animal(&self, slot: Slot, courting: bool) -> Option<Slot> {
        let mob = self.entities.mob(slot);
        let bounds = mob.bbox();
        let padding = [8.0, if courting { 8.0 } else { 4.0 }, 8.0];
        let area = Aabb {
            min: std::array::from_fn(|axis| bounds.min[axis] - padding[axis]),
            max: std::array::from_fn(|axis| bounds.max[axis] + padding[axis]),
        };
        let mut nearest = None;
        let mut best = if courting { 64.0 } else { f64::INFINITY };
        self.entities.visit_sections(&area, |other| {
            if other == slot || !compatible(&self.entities, slot, other, courting) {
                return;
            }
            let animal = self.entities.mob(other);
            if animal.health <= 0.0
                || animal.age < 0
                || (courting
                    && (animal.goals.in_love() <= 0 || animal.panicking() || sitting(animal)))
                || !intersects(&area, &animal.bbox())
            {
                return;
            }
            let distance = distance_squared(mob.pos, animal.pos);
            if distance < best
                || (!courting && distance == best)
                || (nearest.is_none() && distance == best)
            {
                nearest = Some(other);
                best = distance;
            }
        });
        if !courting && best < 9.0 {
            None
        } else {
            nearest
        }
    }

    fn breed_animals(&mut self, first: Slot, second: Slot) {
        let parent = self.entities.mob(first);
        let mate = self.entities.mob(second);
        let (pos, id, clutch) = (parent.pos, parent.id, parent.ty.hooks.clutch);
        let registry = self.world.mob_registry();
        let child_type = if parent
            .ty
            .hooks
            .mount
            .is_some_and(vanilla::mounts::Kind::llama)
        {
            EntityTypeId::from_name("minecraft:llama").unwrap()
        } else if parent.type_id != mate.type_id {
            EntityTypeId::from_name("minecraft:mule").unwrap()
        } else {
            parent.type_id
        };
        let kind = registry.get(child_type).expect("registered offspring");
        let mut child = Mob::new(kind, crate::host::uuid().as_u128(), pos);
        let initialise = parent
            .ty
            .breeding
            .as_ref()
            .expect("registered breeding behaviour")
            .offspring;
        let biome = self.world.biome(pos.map(|v| v.floor() as i32));
        initialise(&mut child, parent, mate, biome, &mut self.rng);
        vanilla::mounts::start_pose(&mut child, self.world.game_time());
        let breeder = [parent, mate].into_iter().find_map(|adult| {
            let uuid = saved::read_uuid(adult.extra.as_deref()?, "LoveCause")?;
            self.players.iter().position(|p| p.uuid.as_u128() == uuid)
        });
        if let Some(index) = breeder {
            self.players[index]
                .statistics
                .custom(glowberry_data::custom_stat::ANIMALS_BRED);
            self.trigger(
                index,
                "minecraft:bred_animals",
                crate::game::advancements::Event {
                    parents: Some([first, second]),
                    entity: clutch.is_none().then(|| child.type_id.name()),
                    ..Default::default()
                },
            );
        }
        for slot in [first, second] {
            let parent = self.entities.mob_mut(slot);
            parent.set_age(BREEDING_COOLDOWN);
            parent.goals.set_in_love(0);
        }

        self.mob_hearts(id);
        if clutch.is_none() {
            self.add_bred_mob(child);
        }
        // Breeding spawns one ordinary, unowned orb, even for values like 5 XP.
        if self
            .world
            .game_rules()
            .get_bool("minecraft:mob_drops", true)
        {
            let points = 1 + self.rng.below(7) as i32;
            self.add_experience_orb(pos, points);
        }
        let Some(clutch) = clutch else {
            return;
        };
        match clutch.eggs {
            Eggs::Carried { conceive, .. } => {
                let carrier = if self.rng.below(2) == 0 {
                    first
                } else {
                    second
                };
                conceive(self.entities.mob_mut(carrier));
            }
            Eggs::Dropped { item, sound } => {
                if let Some(item) = ItemId::from_name(item) {
                    self.mob_drop(pos, ItemStack::new(item, 1, None));
                }
                let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 0.5;
                self.entity_sound(sound, pos, 1., pitch);
            }
        }
    }

    pub(in crate::game) fn add_bred_mob(&mut self, mut child: Mob) {
        if let Some(born) = child.ty.hooks.born {
            born(&mut child);
        }
        child.set_age(child.ty.hooks.baby_age);
        child.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.entities.add_mob(child, self.world.mob_registry());
    }
}
