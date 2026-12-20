use glowberry_data::{Aabb, BlockId, EntityTypeId, ItemId, TagKey, tags};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::{BlockPos, Hand},
        play,
    },
};
use smallvec::SmallVec;
#[cfg(test)]
use uuid::Uuid;

use super::{
    Game, Mob, Player, Pursuit, Slot, Target, distance_squared, hostile::attackable, ranged,
};
use crate::{
    effects::{Effect, EffectId},
    entity::{
        ITEMS, intersects,
        item::NEVER_PICK_UP,
        mob::{
            BABY_AGE, block_at,
            nether::{
                ADMIRE_DISABLED, ADMIRES, ANGRY_AT, BRUTE, BRUTE_HOME, HOGLIN, INGOT, PIGLIN,
                ZOGLIN, ZOMBIFIED, anger, clear_anger, conversion_time, equip_brute, forget,
                immune_to_conversion, memory, remember, renew_anger, set_anger,
                set_conversion_time, set_offhand, store_loved_item, tick_memory,
            },
        },
        saved::{read_uuid, uuid_words},
    },
    game::ray::Ray,
    loot,
    rng::Rng,
    vitals::DamageKind,
};

pub(super) fn may_target(mob: &Mob, player: &Player, now: i64, universal: bool) -> bool {
    match mob.type_id.name() {
        ZOMBIFIED => anger(mob)
            .is_some_and(|(who, until)| until > now && (universal || who == player.uuid.as_u128())),
        PIGLIN => {
            let mut armour = crate::inventory::ARMOUR;
            mob.age >= 0
                && (piglin_angry_at(mob, player)
                    || !armour.any(|slot| {
                        item_has_tag(
                            player.inventory.slot(slot).item(),
                            tags::item::PIGLIN_SAFE_ARMOR,
                        )
                    }))
        }
        _ => true,
    }
}

impl Game {
    pub(super) fn anger_from_hit(&mut self, slot: Slot, player: usize) {
        if !attackable(&self.players[player]) {
            return;
        }
        match self.entities.mob(slot).type_id.name() {
            crate::entity::mob::vanilla::bee::NAME => {
                self.anger_bees(self.entities.mob(slot).pos, player, 16.0)
            }
            "minecraft:iron_golem" if self.entities.mob(slot).state[0] == 0 => {
                let until = anger_expiry(self.world.game_time(), &mut self.rng);
                set_anger(
                    self.entities.mob_mut(slot),
                    self.players[player].uuid.as_u128(),
                    until,
                );
            }
            ZOMBIFIED => {
                self.start_zombified_anger(slot, player);
                self.alert_zombified_neighbours(slot, player);
            }
            PIGLIN => self.piglin_hurt(slot, player),
            BRUTE => {
                let uuid = self.players[player].uuid.as_u128();
                remember(
                    self.entities.mob_mut(slot),
                    ANGRY_AT,
                    uuid_words(uuid),
                    Some(600),
                );
            }
            _ if self.entities.mob(slot).ty.hooks.shy_in_light => self.retaliate(slot, player),
            crate::entity::mob::vanilla::enderman::NAME => self.enderman_hurt_by(slot, player),
            _ => {}
        }
    }

    pub(super) fn tick_neutral_anger(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.type_id.name() != ZOMBIFIED {
            return;
        }
        let Some((who, until)) = anger(mob) else {
            return;
        };
        let now = self.world.game_time();
        let rules = self.world.game_rules();
        let universal = rules.get_bool("minecraft:universal_anger", false);
        let forgive_dead = rules.get_bool("minecraft:forgive_dead_players", true);
        let player = self
            .players
            .iter()
            .position(|player| player.uuid.as_u128() == who);
        if until <= now
            || player.is_some_and(|index| {
                let player = &self.players[index];
                if player.vitals.is_dead() {
                    forgive_dead
                } else {
                    !attackable(player) && !universal
                }
            })
        {
            clear_anger(self.entities.mob_mut(slot));
            return;
        }
        let Some(index) = (if universal {
            self.players
                .iter()
                .position(|player| player.entity_id == mob.goal_target && attackable(player))
        } else {
            player.filter(|&index| self.players[index].entity_id == mob.goal_target)
        }) else {
            return;
        };
        let [x, y, z] = mob.pos;
        let origin = [x, y + mob.dimensions()[2], z];
        let mob = self.entities.mob_mut(slot);
        // While a player remains the target, vanilla pushes the expiry back.
        renew_anger(mob, anger_expiry(now, &mut self.rng));
        if mob.state[1] != 0 {
            mob.state[1] -= 1;
            if mob.state[1] == 0 && !mob.flags.silent() {
                self.entity_sound(
                    "minecraft:entity.zombified_piglin.angry",
                    [x, y, z],
                    0.6,
                    1.8,
                );
            }
        }
        let mob = self.entities.mob_mut(slot);
        mob.state[0] = mob.state[0].saturating_sub(1);
        if mob.state[0] == 0 {
            mob.state[0] = alert_delay(&mut self.rng);
            if !Ray::between(origin, self.players[index].actor().eye_position())
                .hits_collision(&self.world)
            {
                self.alert_zombified_neighbours(slot, index);
            }
        }
    }

    fn start_zombified_anger(&mut self, slot: Slot, index: usize) {
        let mob = self.entities.mob_mut(slot);
        let player = &self.players[index];
        let until = anger_expiry(self.world.game_time(), &mut self.rng);
        if mob.goal_target != player.entity_id {
            mob.goal_target = player.entity_id;
            mob.reset_navigation();
            mob.goals
                .set_hostile(crate::entity::mob::hostile::HostileState {
                    idle_ticks: mob.goals.hostile().idle_ticks,
                    ..Default::default()
                });
            mob.state[0] = alert_delay(&mut self.rng);
            mob.state[1] = self.rng.below(21) as u8;
        }
        set_anger(mob, player.uuid.as_u128(), until);
    }

    fn alert_zombified_neighbours(&mut self, source: Slot, player: usize) {
        let mob = self.entities.mob(source);
        let [x, y, z] = mob.pos;
        let radius = mob.follow_range();
        let bounds = Aabb {
            min: [x - radius, y - 10.0, z - radius],
            max: [x + 1.0 + radius, y + 11.0, z + 1.0 + radius],
        };
        let mut neighbours = SmallVec::<[Slot; 8]>::new();
        self.entities.visit_sections(&bounds, |slot| {
            if slot != source && slot.is_mob() {
                let neighbour = self.entities.mob(slot);
                if neighbour.type_id.name() == ZOMBIFIED
                    && !neighbour.no_ai
                    && neighbour.health > 0.0
                    && neighbour.goal_target == 0
                    && intersects(&bounds, &neighbour.bbox())
                {
                    neighbours.push(slot);
                }
            }
        });
        for slot in neighbours {
            self.start_zombified_anger(slot, player);
        }
    }
}

pub(super) fn anger_expiry(now: i64, rng: &mut Rng) -> i64 {
    now.saturating_add(rng.between(400, 780))
}

fn alert_delay(rng: &mut Rng) -> u8 {
    rng.between(80, 120) as u8
}

pub(super) fn is_tusked(mob: &Mob) -> bool {
    matches!(mob.type_id.name(), HOGLIN | ZOGLIN)
}

pub(super) fn hoglin_pacified(mob: &Mob) -> bool {
    mob.type_id.name() == HOGLIN && mob.state[3] != 0
}

impl Game {
    pub(super) fn tick_zombification(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        let (kind, sound) = match mob.type_id.name() {
            HOGLIN => (ZOGLIN, "minecraft:entity.hoglin.converted_to_zombified"),
            PIGLIN => (ZOMBIFIED, "minecraft:entity.piglin.converted_to_zombified"),
            BRUTE => (
                ZOMBIFIED,
                "minecraft:entity.piglin_brute.converted_to_zombified",
            ),
            _ => return false,
        };
        if mob.health <= 0.0 || mob.no_ai {
            return false;
        }
        if !self.world.piglins_zombify() || immune_to_conversion(mob) {
            set_conversion_time(mob, 0);
            return false;
        }
        let elapsed = conversion_time(mob) + 1;
        set_conversion_time(mob, elapsed);
        if elapsed <= 300 {
            return false;
        }
        if mob.type_id.name() == PIGLIN {
            self.drop_piglin_inventory(slot, true);
        }
        let (source, silent, _) = self.convert_mob(slot, kind, true);
        if !silent {
            self.entity_sound_from(sound, source, 1.0, 1.0, 5);
        }
        true
    }

    pub(in crate::game) fn convert_mob(
        &mut self,
        slot: Slot,
        kind: &str,
        nausea: bool,
    ) -> ([f64; 3], bool, Slot) {
        let registry = self.world.mob_registry();
        let ty = registry
            .get(EntityTypeId::from_name(kind).unwrap())
            .unwrap();
        let mob = self.entities.mob_mut(slot);
        let mut replacement = Mob::new(ty, crate::host::uuid().as_u128(), mob.pos);
        replacement.id = self.next_entity_id;
        self.next_entity_id += 1;
        replacement.vel = mob.vel;
        replacement.yaw = mob.yaw;
        replacement.pitch = mob.pitch;
        replacement.head_yaw = mob.head_yaw;
        replacement.sync.set_on_ground(mob.on_ground);
        replacement.on_ground = mob.on_ground;
        replacement.fall = mob.fall;
        replacement.hurt_ticks = mob.hurt_ticks;
        replacement.flags = mob.flags;
        if !crate::entity::mob::vanilla::zombie::infects(kind) && kind != ZOMBIFIED {
            replacement.flags.set_breaks_doors(false);
        }
        replacement.flags.clear_damage_cooldown();
        replacement.set_aggressive(false);
        replacement.player_damage_ticks = mob.player_damage_ticks;
        replacement.effects = std::mem::take(&mut mob.effects);
        if nausea {
            replacement.effects.add(
                replacement.id,
                Effect::new(EffectId::named("minecraft:nausea").unwrap(), 200, 0, true),
            );
        }
        replacement.age = if mob.age < 0 { BABY_AGE } else { 0 };
        if let Some(data) = &mob.extra {
            let mut kept = glowberry_nbt::Compound::new();
            for key in [
                "CustomName",
                "CustomNameVisible",
                "PersistenceRequired",
                "Tags",
                "custom_data",
                "LeftHanded",
                "equipment",
                "drop_chances",
                "CanPickUpLoot",
            ] {
                if let Some(value) = data.get(key) {
                    kept.insert(key, value.clone());
                }
            }
            if !kept.is_empty() {
                replacement.extra = Some(std::sync::Arc::new(kept));
            }
        }
        replacement.set_portal_cooldown(mob.portal_cooldown());
        use crate::entity::mob::vanilla::frostbite;
        if replacement.ty.hooks.preferred_weapons.is_some() {
            frostbite::set_pickup(&mut replacement, mob.picks_up_loot());
        } else if mob.type_id.name() == frostbite::NAME {
            replacement.flags.set_pickup(mob.picks_up_loot());
        }
        if mob.type_id.name() == crate::entity::mob::vanilla::storm::MOOSHROOM {
            replacement.no_ai = mob.no_ai;
            replacement.health = mob.health;
            replacement.age = mob.age;
        }
        if matches!(mob.type_id.name(), "minecraft:pig" | "minecraft:villager")
            && kind != crate::entity::mob::vanilla::zombie::INFECTED
        {
            replacement.no_ai = mob.no_ai;
            std::sync::Arc::make_mut(replacement.extra.get_or_insert_with(Default::default))
                .insert("PersistenceRequired", true);
        }
        if matches!(
            kind,
            "minecraft:villager" | crate::entity::mob::vanilla::zombie::INFECTED
        ) {
            super::village::transfer(mob, &mut replacement);
        }
        if mob.type_id.name() == "minecraft:pig" && kind == ZOMBIFIED {
            crate::entity::mob::nether::equip_zombified(&mut replacement);
        }
        let (source, silent) = (mob.pos, mob.flags.silent());
        mob.health = 0.0;
        mob.death_ticks = 20;
        let converted = self.entities.add_mob(replacement, registry);
        (source, silent, converted)
    }

    pub(super) fn hoglin_avoidance(&mut self, slot: Slot) -> Option<Option<Target>> {
        let mob = self.entities.mob_mut(slot);
        if mob.type_id.name() != HOGLIN {
            return None;
        }
        mob.state[3] = mob.state[3].saturating_sub(1);
        // Stagger the repellent sensors when a group loads together.
        if mob.ticks == 0 || (mob.ticks.wrapping_add(mob.id as u32)).is_multiple_of(20) {
            mob.state[4] = 0;
            if let Some(repellent) = nearest_hoglin_repellent(&self.world, block_at(mob.pos)) {
                mob.state[3] = 200;
                let dx = mob.pos[0] - (f64::from(repellent.x) + 0.5);
                let dz = mob.pos[2] - (f64::from(repellent.z) + 0.5);
                mob.state[4] =
                    ((dz.atan2(dx).to_degrees() + 22.5).rem_euclid(360.0) / 45.0) as u8 + 1;
            }
        }
        if mob.state[3] == 0 && mob.goals.in_love() == 0 && mob.age >= 0 {
            return None;
        }
        mob.set_aggressive(false);
        if mob.state[4] == 0 {
            return Some(None);
        }
        mob.goal_target = 0;
        let angle = f64::from(mob.state[4] - 1) * std::f64::consts::FRAC_PI_4;
        Some(Some(Target {
            feet: [
                mob.pos[0] + 8.0 * angle.cos(),
                mob.pos[1],
                mob.pos[2] + 8.0 * angle.sin(),
            ],
            eyes: None,
            pursuit: Some(Pursuit::Walk { speed: 1.0 }),
        }))
    }

    pub(super) fn hoglin_attack(&mut self, slot: Slot, index: usize, adult_damage: f32) {
        let mob = self.entities.mob(slot);
        let adult = mob.age >= 0;
        let fallback = if adult { adult_damage } else { 0.5 };
        let base = mob.attribute("minecraft:attack_damage", f64::from(fallback)) as f32;
        let damage = if adult && base >= 1.0 {
            base * 0.5 + self.rng.below(base as u32) as f32
        } else {
            base
        };
        let source = (mob.id, mob.pos);
        let knockback = mob
            .registered_attribute("minecraft:attack_knockback")
            .unwrap_or_default();
        let sound = if mob.type_id.name() == HOGLIN {
            "minecraft:entity.hoglin.attack"
        } else {
            "minecraft:entity.zoglin.attack"
        };
        if !mob.flags.silent() {
            self.entity_sound_from(sound, source.1, 1.0, 1.0, 5);
        }
        self.broadcast_entity(
            source.0,
            encode(&play::EntityEvent {
                entity_id: source.0,
                event: 4,
            }),
        );
        let mut hit = super::HitSource::melee(Some(source));
        if adult {
            hit.push = self.hoglin_toss(index, source.1, knockback);
        }
        self.hurt_with_source(index, DamageKind::MobAttack, damage, hit);
    }

    fn hoglin_toss(&mut self, index: usize, origin: [f64; 3], knockback: f64) -> [f64; 3] {
        let player = &self.players[index];
        let resistance = crate::inventory::ARMOUR
            .map(|slot| {
                crate::enchantments::attribute_value(
                    player.inventory.slot(slot),
                    crate::enchantments::armour_mask(slot),
                    "minecraft:knockback_resistance",
                    0.0,
                )
            })
            .sum::<f64>();
        let power = knockback - resistance.clamp(0.0, 1.0);
        if power <= 0.0 {
            return [0.0; 3];
        }
        let [dx, dz] = [
            player.position[0] - origin[0],
            player.position[2] - origin[2],
        ];
        let angle = self.rng.between(-10, 10) as f64;
        let scale = power * f64::from(self.rng.next_f32() * 0.5 + 0.2) / dx.hypot(dz).max(1.0e-5);
        let (sin, cos) = angle.sin_cos();
        [
            (dx * cos + dz * sin) * scale,
            power * f64::from(self.rng.next_f32()) * 0.5,
            (dz * cos - dx * sin) * scale,
        ]
    }
}

fn nearest_hoglin_repellent(world: &crate::world::World, origin: BlockPos) -> Option<BlockPos> {
    let repellents = tags::block::HOGLIN_REPELLENTS;
    let mut best = 21;
    let mut found = None;
    for y in -4_i32..=4 {
        for z in -8_i32..=8 {
            for x in -8_i32..=8 {
                let distance = x.abs() + y.abs() + z.abs();
                if distance >= best {
                    continue;
                }
                let position = BlockPos {
                    x: origin.x + x,
                    y: origin.y + y,
                    z: origin.z + z,
                };
                if repellents.contains(world.block(position).block().0) {
                    best = distance;
                    found = Some(position);
                }
            }
        }
    }
    found
}

pub(super) fn item_has_tag(item: ItemId, tag: TagKey) -> bool {
    tag.contains(item.0)
}

pub(in crate::game) fn piglin_guarded(block: BlockId) -> bool {
    tags::block::GUARDED_BY_PIGLINS.contains(block.0)
}

fn mob_eye(mob: &Mob) -> [f64; 3] {
    [mob.pos[0], mob.pos[1] + mob.dimensions()[2], mob.pos[2]]
}

fn piglin_angry_at(mob: &Mob, player: &Player) -> bool {
    memory(mob, ANGRY_AT).and_then(|entry| read_uuid(entry, "value")) == Some(player.uuid.as_u128())
}

impl Game {
    pub(in crate::game) fn anger_piglins_near_player(&mut self, index: usize, needs_sight: bool) {
        let player = &self.players[index];
        if !attackable(player) || self.world.difficulty() == glowberry_anvil::Difficulty::Peaceful {
            return;
        }
        let bounds = player.hitbox();
        let area = Aabb {
            min: bounds.min.map(|at| at - 16.0),
            max: bounds.max.map(|at| at + 16.0),
        };
        let eye = player.actor().eye_position();
        let uuid = player.uuid.as_u128();
        let mut nearby = SmallVec::<[Slot; 8]>::new();
        self.entities.visit_sections(&area, |slot| {
            if !slot.is_mob() {
                return;
            }
            let mob = self.entities.mob(slot);
            if mob.type_id.name() == PIGLIN
                && mob.goal_target == 0
                && mob.health > 0.0
                && !mob.no_ai
                && memory(mob, ADMIRES).is_none()
                && intersects(&area, &mob.bbox())
                && (!needs_sight || !Ray::between(mob_eye(mob), eye).hits_collision(&self.world))
            {
                nearby.push(slot);
            }
        });
        for slot in nearby {
            remember(
                self.entities.mob_mut(slot),
                ANGRY_AT,
                uuid_words(uuid),
                Some(600),
            );
        }
    }

    pub(super) fn offer_piglin_ingot(&mut self, slot: Slot, index: usize, hand: Hand) -> bool {
        let mob = self.entities.mob(slot);
        let player = &self.players[index];
        let offhand = hand == Hand::Off;
        let stack = if offhand {
            player.inventory.off_hand()
        } else {
            player.inventory.main_hand()
        };
        if mob.type_id.name() != PIGLIN
            || mob.age < 0
            || mob.no_ai
            || mob.health <= 0.0
            || stack.item().name() != INGOT
            || memory(mob, ADMIRES).is_some()
            || memory(mob, ADMIRE_DISABLED).is_some()
        {
            return false;
        }
        let gift = stack.with_count(1);
        if player.game_mode != play::GameMode::Creative {
            self.players[index].inventory.consume(offhand, 1);
        }
        self.admire_piglin_item(slot, gift);
        true
    }

    pub(super) fn piglin_items(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.type_id.name() == BRUTE {
            tick_memory(mob, ANGRY_AT);
            return None;
        }
        if mob.type_id.name() != PIGLIN {
            return None;
        }
        tick_memory(mob, ANGRY_AT);
        tick_memory(mob, ADMIRE_DISABLED);
        tick_memory(mob, ADMIRES);
        let held = mob.equipment("offhand");
        if !held.is_empty() && item_has_tag(held.item(), tags::item::PIGLIN_LOVED) {
            if memory(mob, ADMIRES).is_some() {
                return Some(Target {
                    feet: mob.pos,
                    eyes: None,
                    pursuit: None,
                });
            }
            self.finish_piglin_admiration(slot, held);
            return None;
        }
        if memory(mob, ADMIRE_DISABLED).is_some()
            || mob
                .extra
                .as_ref()
                .and_then(|extra| extra.bool("CanPickUpLoot"))
                == Some(false)
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
        {
            return None;
        }

        let mob = self.entities.mob(slot);
        let origin = mob_eye(mob);
        let area = Aabb {
            min: mob.pos.map(|at| at - 9.0),
            max: mob.pos.map(|at| at + 9.0),
        };
        let mut nearest = None;
        let mut best = 81.0;
        self.entities.visit_sections(&area, |item_slot| {
            if item_slot.pool() != ITEMS {
                return;
            }
            let item = self.entities.item(item_slot);
            let d = distance_squared(mob.pos, item.pos);
            if d < best
                && !item.removed
                && item.pickup_delay != NEVER_PICK_UP
                && item_has_tag(item.stack.item(), tags::item::PIGLIN_LOVED)
                && !Ray::between(origin, [item.pos[0], item.pos[1] + 0.125, item.pos[2]])
                    .hits_collision(&self.world)
            {
                nearest = Some(item_slot);
                best = d;
            }
        });
        let item_slot = nearest?;
        let item = self.entities.item(item_slot);
        let body = mob.bbox();
        let overlap = Aabb {
            min: [body.min[0] - 1.0, body.min[1], body.min[2] - 1.0],
            max: [body.max[0] + 1.0, body.max[1], body.max[2] + 1.0],
        };
        if !intersects(&overlap, &item.bbox()) || item.pickup_delay != 0 {
            return Some(Target {
                feet: item.pos,
                eyes: Some(item.pos[1]),
                pursuit: Some(Pursuit::Walk { speed: 1.0 }),
            });
        }
        let count = if item.stack.item().name() == "minecraft:gold_nugget" {
            item.stack.count()
        } else {
            1
        };
        let collector = mob.id;
        let item = self.entities.item_mut(item_slot);
        let taken = item.stack.with_count(count);
        let item_entity_id = item.id;
        let thrower = item.thrower;
        item.stack = item.stack.with_count(item.stack.count() - count);
        item.removed = item.stack.is_empty();
        item.sync.stack_changed = !item.removed;
        self.broadcast_entity(
            item_entity_id,
            encode(&play::TakeItemEntity {
                item_entity_id,
                collector_entity_id: collector,
                amount: count,
            }),
        );
        if let Some(index) = self
            .players
            .iter()
            .position(|p| Some(p.uuid.as_u128()) == thrower)
        {
            self.trigger(
                index,
                "minecraft:thrown_item_picked_up_by_entity",
                crate::game::advancements::Event {
                    mob: Some(slot),
                    item: Some(&taken),
                    ..Default::default()
                },
            );
        }
        self.admire_piglin_item(slot, taken);
        Some(Target {
            feet: self.entities.mob(slot).pos,
            eyes: None,
            pursuit: None,
        })
    }

    fn admire_piglin_item(&mut self, slot: Slot, taken: ItemStack) {
        let mob = self.entities.mob_mut(slot);
        let previous = mob.equipment("offhand");
        let at = mob.pos;
        mob.goal_target = 0;
        mob.set_aggressive(false);
        ranged::clear(mob);
        mob.reset_navigation();
        remember(mob, ADMIRES, true, Some(119));
        self.piglin_offhand(slot, &taken);
        if !previous.is_empty() {
            self.mob_drop(at, previous);
        }
    }

    fn piglin_offhand(&mut self, slot: Slot, stack: &ItemStack) {
        let mob = self.entities.mob_mut(slot);
        set_offhand(mob, stack);
        let id = mob.id;
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(1, stack.clone())],
            }),
        );
    }

    fn finish_piglin_admiration(&mut self, slot: Slot, held: ItemStack) {
        self.piglin_offhand(slot, &ItemStack::EMPTY);
        let mob = self.entities.mob_mut(slot);
        if mob.age < 0 || held.item().name() != INGOT {
            let left = store_loved_item(mob, held);
            let at = mob.pos;
            self.mob_drop(at, left);
            return;
        }
        let origin = mob_eye(mob);
        let at = mob.pos;
        let id = mob.id;
        let closest = self
            .players
            .iter()
            .filter(|player| {
                player.game_mode != play::GameMode::Spectator && !player.vitals.is_dead()
            })
            .filter_map(|player| {
                let distance = distance_squared(at, player.position);
                (distance <= 16.0 * 16.0
                    && !Ray::between(origin, player.actor().eye_position())
                        .hits_collision(&self.world))
                .then_some((distance, player.position))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let [x, y, z] = closest.map_or_else(
            || {
                [
                    at[0] + self.rng.between_f64(-4.0, 4.0),
                    at[1],
                    at[2] + self.rng.between_f64(-4.0, 4.0),
                ]
            },
            |(_, pos)| pos,
        );
        let pos = [origin[0], origin[1] - 0.3, origin[2]];
        let delta = [x - pos[0], y + 1.0 - pos[1], z - pos[2]];
        let norm = delta.iter().map(|d| d * d).sum::<f64>().sqrt().max(1.0e-5);
        let velocity = delta.map(|d| d * 0.3 / norm);
        self.broadcast_entity(
            id,
            encode(&play::HandSwing {
                stab_ticks: None,
                entity_id: id,
                hand: Hand::Off,
            }),
        );
        for reward in loot::entity_roll(
            &mut self.world,
            "minecraft:gameplay/piglin_bartering",
            self.entities.mob(slot),
        ) {
            self.spawn_item(
                pos,
                velocity,
                reward,
                crate::entity::item::BLOCK_DROP_DELAY,
                None,
            );
        }
    }

    pub(super) fn drop_piglin_inventory(&mut self, slot: Slot, converting: bool) {
        let mob = self.entities.mob_mut(slot);
        if mob.type_id.name() != PIGLIN {
            return;
        }
        let at = mob.pos;
        let offhand = if converting && memory(mob, ADMIRES).is_some() {
            let stack = mob.equipment("offhand");
            set_offhand(mob, &ItemStack::EMPTY);
            stack
        } else {
            ItemStack::EMPTY
        };
        let inventory = mob.extra.as_mut().and_then(|data| {
            data.get("Inventory")?;
            std::sync::Arc::make_mut(data).remove("Inventory")
        });
        if !offhand.is_empty() {
            self.mob_drop(at, offhand);
        }
        if let Some(glowberry_nbt::Tag::List(items)) = inventory {
            for stack in items.iter().filter_map(glowberry_nbt::Tag::as_compound) {
                if let Ok(stack) = ItemStack::from_nbt(stack) {
                    self.mob_drop(at, stack);
                }
            }
        }
    }

    fn piglin_hurt(&mut self, slot: Slot, player: usize) {
        let mob = self.entities.mob_mut(slot);
        let held = mob.equipment("offhand");
        let uuid = self.players[player].uuid.as_u128();
        forget(mob, ADMIRES);
        remember(mob, ADMIRE_DISABLED, true, Some(400));
        remember(mob, ANGRY_AT, uuid_words(uuid), Some(600));
        if !held.is_empty() && item_has_tag(held.item(), tags::item::PIGLIN_LOVED) {
            self.piglin_offhand(slot, &ItemStack::EMPTY);
            if held.item().name() != INGOT {
                let mob = self.entities.mob_mut(slot);
                let remaining = store_loved_item(mob, held);
                let at = mob.pos;
                self.mob_drop(at, remaining);
            }
        }
    }
}

pub(super) fn set_brute_home(mob: &mut Mob, dimension: &str) {
    if memory(mob, BRUTE_HOME).is_none() {
        let pos = block_at(mob.pos);
        remember(
            mob,
            BRUTE_HOME,
            glowberry_nbt::Compound::new()
                .with("dimension", dimension)
                .with(
                    "pos",
                    glowberry_nbt::Tag::int_array(vec![pos.x, pos.y, pos.z]),
                ),
            None,
        );
    }
}

impl Game {
    pub(super) fn brute_guard(&self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if mob.type_id.name() != BRUTE {
            return None;
        }
        let home = memory(mob, BRUTE_HOME)?.compound("value")?;
        let [x, y, z] = home.int_array("pos")? else {
            return None;
        };
        let feet = [f64::from(*x) + 0.5, f64::from(*y), f64::from(*z) + 0.5];
        let distance = distance_squared(mob.pos, feet);
        (home.str("dimension") == Some(self.world.dimension().id()) && distance > 25.0).then_some(
            Target {
                feet,
                eyes: None,
                pursuit: Some(Pursuit::Walk { speed: 0.6 }),
            },
        )
    }
}

impl Game {
    pub(in crate::game) fn prepare_loaded_bastion_mob(&self, mob: &mut Mob) {
        if mob.type_id.name() != BRUTE {
            return;
        }
        // The bundled bastion templates still carry the legacy equipment
        // list. Older Glowberry saves retain it with no axe or home memory.
        let template = mob.extra.as_ref().is_some_and(|nbt| {
            nbt.contains("HandItems")
                && nbt.bool("PersistenceRequired") == Some(true)
                && memory(mob, BRUTE_HOME).is_none()
        });
        if !template {
            return;
        }
        if mob.equipment("mainhand").is_empty() {
            equip_brute(mob);
        }
        set_brute_home(mob, self.world.dimension().id());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::entity_chunks::tests::{TestWorld, open_game};
    use glowberry_nbt::Compound;

    #[test]
    fn nether_mobs_convert_on_the_same_tick_as_vanilla() {
        let world =
            TestWorld(std::env::temp_dir().join(format!("glowberry-zombify-{}", Uuid::new_v4())));
        let mut game = open_game(&world.0);
        for (source, target) in [(HOGLIN, ZOGLIN), (PIGLIN, ZOMBIFIED), (BRUTE, ZOMBIFIED)] {
            let [x, y, z] = [0.5, -60.0, 0.5];
            let mut data = Compound::new().with("CustomName", "Conversion");
            if source == HOGLIN {
                data.insert("Age", -24_000_i32);
            } else if source == PIGLIN {
                data.insert("IsBaby", true);
            }
            game.summon(source, [x, y, z], data).unwrap();
            let slot = game.entities.mob_slots().last().unwrap();
            game.entities.mob_mut(slot).set_portal_cooldown(300);
            let original = game.entities.mob(slot);
            let baby = original.age < 0;
            let equipment = original.equipment("mainhand");
            for tick in 1..=301 {
                assert_eq!(
                    game.tick_zombification(slot),
                    tick == 301,
                    "{source} tick {tick}"
                );
            }
            let converted = game.entities.mob(game.entities.mob_slots().last().unwrap());
            assert_eq!(converted.type_id.name(), target);
            assert_eq!(converted.portal_cooldown(), 300);
            assert_eq!(converted.age < 0, baby);
            assert_eq!(converted.equipment("mainhand").item(), equipment.item());
            assert_eq!(
                converted.extra.as_ref().unwrap().str("CustomName"),
                Some("Conversion")
            );
            assert_eq!(converted.effects.level("minecraft:nausea"), 1);
        }
    }
}
