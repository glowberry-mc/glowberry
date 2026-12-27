use glowberry_data::{Aabb, villagers::Activity};
use glowberry_protocol::{encode, item::ItemStack, packets::play};

use crate::{
    entity::{
        ITEMS, Slot, intersects,
        item::{BLOCK_DROP_DELAY, HALF_WIDTH, NEVER_PICK_UP},
        mob::{
            BREEDING_COOLDOWN, Mob, Pursuit, Target,
            villager::{Courtship, Errand, MEAL, Villager, biome_name},
        },
    },
    game::{Game, ray::Ray},
};

const ANIMAL_HEARTS: u8 = 18;
const VILLAGER_HEARTS: u8 = 12;
const NO_BED: u8 = 13;
const SOCIAL_RANGE: f64 = 8.0;
const TALK_RANGE_SQUARED: f64 = 5.0;
const WALK: f32 = 0.5;
const ITEM_RANGE: f64 = 4.0;
const SHARE_TICKS: i64 = 60;

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|axis| (a[axis] - b[axis]).powi(2)).sum()
}

pub(super) fn eye(mob: &Mob) -> [f64; 3] {
    let [x, y, z] = mob.pos;
    [x, y + mob.dimensions()[2], z]
}

fn willing(mob: &Mob, villager: &Villager) -> bool {
    mob.age == 0
        && mob.health > 0.0
        && !mob.no_ai
        && !mob.panicking()
        && villager.sleeping.is_none()
        && villager.customer.is_none()
        && villager
            .inventory
            .food_points()
            .saturating_add(villager.food)
            >= MEAL
}

fn can_pick_up(mob: &Mob) -> bool {
    mob.health > 0.0
        && mob.picks_up_loot()
        && mob
            .extra
            .as_ref()
            .is_none_or(|extra| extra.get("Inventory").is_none())
}

fn wants(villager: &Villager, stack: &ItemStack) -> bool {
    villager.inventory.wants(stack, villager.profession_rules())
}

impl Game {
    pub(in crate::game) fn pick_up_villager_items(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if !can_pick_up(mob)
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
        {
            return;
        }
        let bounds = mob.bbox();
        let area = Aabb {
            min: [bounds.min[0] - 1.0, bounds.min[1], bounds.min[2] - 1.0],
            max: [bounds.max[0] + 1.0, bounds.max[1], bounds.max[2] + 1.0],
        };
        let collector = mob.id;
        for dropped in self.entities.items_in(&area) {
            let item = self.entities.item(dropped);
            let mob = self.entities.mob(slot);
            let villager = mob.villager().expect("villager");
            if item.pickup_delay != 0 || !wants(villager, &item.stack) {
                continue;
            }
            let stack = item.stack.clone();
            let count = stack.count();
            let villager = self
                .entities
                .mob_mut(slot)
                .villager_mut()
                .expect("villager");
            let left = villager.inventory.add(stack);
            let amount = count - left.count();
            let item = self.entities.item_mut(dropped);
            let id = item.id;
            item.removed = left.is_empty();
            item.sync.stack_changed = !item.removed;
            item.stack = left;
            self.broadcast_entity(
                id,
                encode(&play::TakeItemEntity {
                    item_entity_id: id,
                    collector_entity_id: collector,
                    amount,
                }),
            );
        }
    }

    pub(super) fn villager_food_goal(&mut self, slot: Slot, now: i64) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let villager = mob.villager()?;
        if !can_pick_up(mob)
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
        {
            return None;
        }
        let mut wanted = villager.brain.wanted_item;
        if now >= villager.brain.next_food_search {
            let origin = eye(mob);
            let area = Aabb {
                min: mob.pos.map(|coord| coord - ITEM_RANGE),
                max: mob.pos.map(|coord| coord + ITEM_RANGE),
            };
            wanted = None;
            let mut nearest = ITEM_RANGE * ITEM_RANGE;
            self.entities.visit_sections(&area, |other| {
                if other.pool() != ITEMS {
                    return;
                }
                let item = self.entities.item(other);
                let distance = distance_squared(mob.pos, item.pos);
                if distance < nearest
                    && !item.removed
                    && item.pickup_delay != NEVER_PICK_UP
                    && intersects(&area, &item.bbox())
                    && wants(villager, &item.stack)
                    && !Ray::between(origin, [item.pos[0], item.pos[1] + HALF_WIDTH, item.pos[2]])
                        .hits_collision(&self.world)
                {
                    wanted = Some(item.id);
                    nearest = distance;
                }
            });
            let brain = &mut self.entities.mob_mut(slot).villager_mut()?.brain;
            brain.wanted_item = wanted;
            brain.next_food_search = now + 20;
        }
        let item = self.entities.item(self.entities.by_id(wanted?)?);
        let mob = self.entities.mob(slot);
        let villager = mob.villager()?;
        (!item.removed
            && item.pickup_delay != NEVER_PICK_UP
            && distance_squared(mob.pos, item.pos) < ITEM_RANGE * ITEM_RANGE
            && wants(villager, &item.stack))
        .then_some(Target {
            feet: item.pos,
            eyes: Some(item.pos[1] + HALF_WIDTH),
            pursuit: Some(Pursuit::Visit {
                speed: WALK,
                close: 0.5,
            }),
        })
    }

    pub(super) fn villager_social_goal(
        &mut self,
        slot: Slot,
        activity: Activity,
        now: i64,
    ) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let villager = mob.villager()?;
        if let Some(courtship) = villager.brain.courtship {
            return self.court_villager(slot, courtship, activity, now);
        }
        if !matches!(activity, Activity::Idle | Activity::Meet) || mob.age < 0 {
            return None;
        }
        if let Errand::Share { partner, until } = villager.brain.errand {
            if now < until
                && let Some(other) = self.entities.by_id(partner)
                && other.pool() == slot.pool()
                && let Some(target) = self.approach_to_share(slot, other)
            {
                return Some(target);
            }
            self.entities.mob_mut(slot).villager_mut()?.brain.errand = Errand::None;
        }
        let mob = self.entities.mob(slot);
        let villager = mob.villager()?;
        if now < villager.brain.next_social {
            return None;
        }
        let mate = (activity == Activity::Idle && willing(mob, villager))
            .then(|| {
                self.nearest_social_villager(slot, |mob, villager| {
                    villager.brain.courtship.is_none() && willing(mob, villager)
                })
            })
            .flatten();
        let delay = 20 + i64::from(self.rng.below(40));
        self.entities
            .mob_mut(slot)
            .villager_mut()?
            .brain
            .next_social = now + delay;
        if let Some(mate) = mate {
            let parent = self.entities.mob(slot).id;
            let partner = self.entities.mob(mate).id;
            let birth = now + 275 + i64::from(self.rng.below(50));
            let courtship = Courtship {
                partner,
                birth,
                initiator: true,
            };
            self.entities.mob_mut(slot).villager_mut()?.brain.courtship = Some(courtship);
            self.entities.mob_mut(mate).villager_mut()?.brain.courtship = Some(Courtship {
                partner: parent,
                birth,
                initiator: false,
            });
            self.villager_breeding_event(partner, ANIMAL_HEARTS);
            self.villager_breeding_event(parent, ANIMAL_HEARTS);
            return Some(towards(self.entities.mob(mate)));
        }
        let other = self.nearest_social_villager(slot, |_, _| true)?;
        let partner = self.entities.mob(other).id;
        let brain = &mut self.entities.mob_mut(slot).villager_mut()?.brain;
        brain.errand = Errand::Share {
            partner,
            until: now + SHARE_TICKS,
        };
        brain.next_social += SHARE_TICKS;
        self.approach_to_share(slot, other)
    }

    fn nearest_social_villager(
        &self,
        slot: Slot,
        eligible: impl Fn(&Mob, &Villager) -> bool,
    ) -> Option<Slot> {
        let mob = self.entities.mob(slot);
        let area = Aabb {
            min: mob.pos.map(|x| x - SOCIAL_RANGE),
            max: mob.pos.map(|x| x + SOCIAL_RANGE),
        };
        let mut nearest = None;
        let mut best = SOCIAL_RANGE * SOCIAL_RANGE;
        self.entities.visit_sections(&area, |other| {
            if other == slot || other.pool() != slot.pool() {
                return;
            }
            let other_mob = self.entities.mob(other);
            let distance = distance_squared(mob.pos, other_mob.pos);
            if distance <= best
                && other_mob.health > 0.0
                && other_mob
                    .villager()
                    .is_some_and(|villager| eligible(other_mob, villager))
                && !Ray::between(eye(mob), eye(other_mob)).hits_collision(&self.world)
            {
                nearest = Some(other);
                best = distance;
            }
        });
        nearest
    }

    fn approach_to_share(&mut self, slot: Slot, other: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let target = self.entities.mob(other);
        let recipient = target.villager()?;
        if target.health <= 0.0 || Ray::between(eye(mob), eye(target)).hits_collision(&self.world) {
            return None;
        }
        let walk = towards(target);
        let distance = distance_squared(mob.pos, target.pos);
        if distance > TALK_RANGE_SQUARED {
            return Some(walk);
        }
        let now = self.world.game_time();
        let speaker = mob.villager()?;
        let exchange = (speaker.brain.next_gossip <= now && recipient.brain.next_gossip <= now)
            .then(|| {
                (
                    speaker.rumours(&mut self.rng),
                    recipient.rumours(&mut self.rng),
                )
            });
        let target_food = recipient.inventory.food_points();
        let recipient = recipient.profession_rules();
        let target_pos = target.pos;
        let mob = self.entities.mob_mut(slot);
        let uuid = mob.uuid.as_u128();
        let [x, y, z] = eye(mob);
        let length = distance.sqrt();
        let velocity = std::array::from_fn(|axis| {
            (target_pos[axis] - mob.pos[axis]) * (0.3 / length.max(1.0e-4))
        });
        let villager = mob.villager_mut()?;
        let profession = villager.profession_rules();
        let stacks = villager.inventory.share(target_food, profession, recipient);
        if let Some((outgoing, incoming)) = exchange {
            villager.hear(&incoming, now);
            self.entities
                .mob_mut(other)
                .villager_mut()?
                .hear(&outgoing, now);
            self.summon_defender(slot, 5);
        }
        for stack in stacks {
            self.spawn_item(
                [x, y - 0.3, z],
                velocity,
                stack,
                BLOCK_DROP_DELAY,
                Some(uuid),
            );
        }
        Some(walk)
    }

    fn court_villager(
        &mut self,
        slot: Slot,
        courtship: Courtship,
        activity: Activity,
        now: i64,
    ) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let mate = self
            .entities
            .by_id(courtship.partner)
            .filter(|mate| mate.pool() == slot.pool());
        let can_continue = now <= courtship.birth
            && (if courtship.initiator {
                activity == Activity::Idle
            } else {
                activity != Activity::Rest
            })
            && willing(mob, mob.villager()?)
            && mate.is_some_and(|mate| {
                let partner = self.entities.mob(mate);
                partner.villager().is_some_and(|villager| {
                    villager
                        .brain
                        .courtship
                        .is_some_and(|pair| pair.partner == mob.id)
                        && willing(partner, villager)
                        && distance_squared(mob.pos, partner.pos) <= 16.0 * 16.0
                        && !Ray::between(eye(mob), eye(partner)).hits_collision(&self.world)
                })
            });
        if !can_continue {
            self.end_courtship(slot);
            return None;
        }
        let mate = mate?;
        let partner = self.entities.mob(mate);
        let target = towards(partner);
        if courtship.initiator && distance_squared(mob.pos, partner.pos) <= TALK_RANGE_SQUARED {
            if now == courtship.birth {
                self.end_courtship(slot);
                self.try_villager_birth(slot, mate);
                return None;
            }
            if self.rng.below(35) == 0 {
                self.villager_breeding_event(partner.id, VILLAGER_HEARTS);
                self.villager_breeding_event(mob.id, VILLAGER_HEARTS);
            }
        }
        Some(target)
    }

    pub(super) fn end_courtship(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        let Some(pair) = mob.villager_mut().and_then(|v| v.brain.courtship.take()) else {
            return;
        };
        if let Some(mate) = self.entities.by_id(pair.partner)
            && mate.pool() == slot.pool()
            && let Some(partner) = self.entities.mob_mut(mate).villager_mut()
            && partner
                .brain
                .courtship
                .is_some_and(|other| other.partner == id)
        {
            partner.brain.courtship = None;
        }
    }

    fn try_villager_birth(&mut self, slot: Slot, mate: Slot) {
        for parent in [slot, mate] {
            let villager = self
                .entities
                .mob_mut(parent)
                .villager_mut()
                .expect("villager");
            villager.food = villager.inventory.eat_meal(villager.food);
        }
        let Some(bed) = self.bed_for_child(slot) else {
            for parent in [mate, slot] {
                self.villager_breeding_event(self.entities.mob(parent).id, NO_BED);
            }
            return;
        };
        let parent = self.entities.mob(slot);
        let pos = parent.pos;
        let registry = self.world.mob_registry();
        let kind = registry.get(parent.type_id).expect("registered parents");
        let mut child = Mob::new(kind, crate::host::uuid().as_u128(), pos);
        let villager = child.villager_mut().expect("villager");
        match self.rng.below(4) {
            0 | 1 => {
                villager.settle_kind(biome_name(self.world.biome(pos.map(|v| v.floor() as i32))))
            }
            2 => villager.inherit_kind(parent.villager().expect("villager").kind),
            _ => villager.inherit_kind(self.entities.mob(mate).villager().expect("villager").kind),
        }
        villager.memories.home = Some(bed);
        villager.brain.birth_hearts = true;
        for parent in [slot, mate] {
            self.entities.mob_mut(parent).set_age(BREEDING_COOLDOWN);
        }
        self.add_bred_mob(child);
    }

    pub(in crate::game) fn villager_birth_hearts(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        if mob
            .villager_mut()
            .is_some_and(|v| std::mem::take(&mut v.brain.birth_hearts))
        {
            self.villager_breeding_event(id, VILLAGER_HEARTS);
        }
    }

    fn villager_breeding_event(&self, id: i32, event: u8) {
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event,
            }),
        );
    }
}

fn towards(mob: &Mob) -> Target {
    Target {
        feet: mob.pos,
        eyes: Some(eye(mob)[1]),
        pursuit: Some(Pursuit::Visit {
            speed: WALK,
            close: 2.0,
        }),
    }
}
