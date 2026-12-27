use glowberry_data::{Aabb, BlockId, EntityTypeId, ItemId, TagKey, tags};
use glowberry_nbt::Compound;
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
use crate::game::tables::Stage;
use crate::{
    effects::{Effect, EffectId},
    entity::{
        ITEMS, intersects,
        item::NEVER_PICK_UP,
        mob::{
            BABY_AGE, anger, block_at,
            company::{ANGRY_WITH_ALL, flees, set_mood},
            nether::{
                ADMIRE_DISABLED, ADMIRES, ANGRY_AT, BRUTE, BRUTE_HOME, HOGLIN, INGOT, PIGLIN,
                ZOGLIN, ZOMBIFIED, conversion_time, equip_brute, forget, immune_to_conversion,
                memory, remember, set_conversion_time, set_offhand, store_loved_item, tick_memory,
            },
        },
        saved::{read_uuid, uuid_words},
    },
    game::{effects::Living, ray::Ray},
    loot,
    rng::Rng,
    vitals::DamageKind,
    world::chunk::ChunkPos,
};

/// The game tick on which it took a fancy to the gold it is after.
const SINCE: &str = "glowberry:since";
/// It gives up on gold it can't get to after this long, and won't go to any
/// for nearly as long again.
const PATIENCE: i64 = 203;
const DESPAIR: i64 = 201;
/// Marks that as the reason, so it still takes what comes within its grasp.
const GAVE_UP: &str = "glowberry:gave_up";

/// Whether it wants nothing to do with gold.
fn spurns_gold(mob: &Mob) -> bool {
    memory(mob, ADMIRE_DISABLED).is_some_and(|entry| !entry.contains(GAVE_UP))
}

pub(crate) fn piglin_may_target(mob: &Mob, player: &Player) -> bool {
    let mut armour = crate::inventory::ARMOUR;
    mob.age >= 0
        && (piglin_angry_at(mob, player)
            || memory(mob, ANGRY_WITH_ALL).is_some()
            || !armour.any(|slot| {
                item_has_tag(
                    player.inventory.slot(slot).item(),
                    tags::item::PIGLIN_SAFE_ARMOR,
                )
            }))
}

impl Game {
    pub(super) fn anger_from_hit(&mut self, slot: Slot, player: usize) {
        // A creative hit can change a wolf's pose. The anger queue checks
        // whether the player can be targeted.
        if let Some(spec) = self.entities.mob(slot).ty.hooks.neutral {
            match spec.on_hit {
                Some(on_hit) => on_hit(self, slot, player),
                None => {
                    self.queue_neutral_anger(slot, player);
                }
            }
            return;
        }
        if !attackable(&self.players[player]) {
            return;
        }
        match self.entities.mob(slot).type_id.name() {
            PIGLIN | BRUTE | HOGLIN => self.company_struck(slot, Living::Player(player)),
            _ if self.entities.mob(slot).ty.hooks.shy_in_light => self.retaliate(slot, player),
            _ => {}
        }
    }

    pub(crate) fn zombified_anger_activated(&mut self, slot: Slot, index: usize) {
        let player_id = self.players[index].entity_id;
        let mob = self.entities.mob_mut(slot);
        if anger(mob).is_some_and(|state| state.target.is_some())
            && (mob.goal_target != player_id || mob.state[0] == 0)
        {
            if mob.goal_target != player_id {
                mob.goal_target = player_id;
                mob.reset_navigation();
            }
            mob.goals
                .set_hostile(crate::entity::mob::hostile::HostileState {
                    idle_ticks: mob.goals.hostile().idle_ticks,
                    ..Default::default()
                });
            mob.state[0] = alert_delay(&mut self.rng);
            mob.state[1] = self.rng.below(21) as u8;
        }
    }

    pub(super) fn tick_zombified_alert(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.type_id.name() != ZOMBIFIED {
            return;
        }
        let Some(state) = anger(mob) else {
            return;
        };
        let Some(index) = self.players.iter().position(|player| {
            player.entity_id == mob.goal_target
                && attackable(player)
                && state.target.is_none_or(|who| who == player.uuid.as_u128())
        }) else {
            return;
        };
        let [x, y, z] = mob.pos;
        let origin = [x, y + mob.dimensions()[2], z];
        let mob = self.entities.mob_mut(slot);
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

    pub(crate) fn alert_zombified_neighbours(&mut self, source: Slot, player: usize) {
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
                    && !self.neutral_mate_busy(neighbour)
                    && intersects(&bounds, &neighbour.bbox())
                {
                    neighbours.push(slot);
                }
            }
        });
        for slot in neighbours {
            self.alert_neutral_mate(slot, player);
        }
    }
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
        replacement.flags.clear_damage_cooldown();
        replacement.set_aggressive(false);
        replacement.player_damage_ticks = mob.player_damage_ticks;
        replacement.effects = std::mem::take(&mut mob.effects);
        replacement.effects.leave_body();
        if nausea {
            replacement.effects.add(
                replacement.id,
                Effect::new(EffectId::named("minecraft:nausea").unwrap(), 200, 0, true),
            );
        }
        replacement.age = if mob.age < 0 { BABY_AGE } else { 0 };
        if let Some(data) = &mob.extra {
            let mut kept = Compound::new();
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
        replacement.flags.set_pickup(mob.picks_up_loot());
        if !replacement.ty.hooks.breaks_doors {
            replacement.flags.set_breaks_doors(false);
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
            if let Some(repellent) = nearest_repellent(
                &self.world,
                block_at(mob.pos),
                tags::block::HOGLIN_REPELLENTS,
            ) {
                mob.state[3] = 200;
                let dx = mob.pos[0] - (f64::from(repellent.x) + 0.5);
                let dz = mob.pos[2] - (f64::from(repellent.z) + 0.5);
                mob.state[4] =
                    ((dz.atan2(dx).to_degrees() + 22.5).rem_euclid(360.0) / 45.0) as u8 + 1;
            }
        }
        if !hoglin_pacified(mob) && mob.goals.in_love() == 0 {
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

    /// An idle piglin keeps away from soul fire. It looks for some once a
    /// second and walks on until it is out of range.
    pub(super) fn piglin_avoidance(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if !mob.ticks.wrapping_add(mob.id as u32).is_multiple_of(20) || mob.type_id.name() != PIGLIN
        {
            return None;
        }
        let fire = nearest_repellent(
            &self.world,
            block_at(mob.pos),
            tags::block::PIGLIN_REPELLENTS,
        )?;
        let at = [
            f64::from(fire.x) + 0.5,
            f64::from(fire.y),
            f64::from(fire.z) + 0.5,
        ];
        Some(super::companions::flee(mob.pos, at, 1.))
    }

    pub(super) fn zoglin_goal(
        &mut self,
        slot: Slot,
        melee: &crate::entity::mob::hostile::Melee,
    ) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let range = mob.follow_range();
        let looks = super::company::looks(mob);
        if mob.goal_target == 0 && !looks {
            return None;
        }
        let distance = |foe: &Living| distance_squared(mob.pos, foe.position(self));
        let eligible = |foe: &Living| {
            use crate::entity::stand::Flags;
            foe.health(self) > 0.
                && distance(foe) <= range * range
                && match *foe {
                    Living::Player(i) => attackable(&self.players[i]),
                    Living::Mob(other) => !matches!(
                        self.entities.mob(other).type_id.name(),
                        ZOGLIN | "minecraft:creeper"
                    ),
                    Living::Stand(other) => {
                        let stand = self.entities.stand(other);
                        !stand.is(Flags::MARKER)
                            && !stand.is(Flags::INVISIBLE)
                            && !stand.is(Flags::INVULNERABLE)
                    }
                }
        };
        let mut victim = self.living_by_id(mob.goal_target).filter(eligible);
        if victim.is_none() && looks {
            let area = Aabb {
                min: mob.pos.map(|v| v - range),
                max: mob.pos.map(|v| v + range),
            };
            let mut nearby = self.attackable_in(slot, &area);
            nearby.retain(|foe| eligible(foe));
            nearby.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
            victim = nearby
                .into_iter()
                .find(|&foe| super::hostile::sees(mob, self.melee_target(foe).1, &self.world));
        }
        let id = victim.map_or(0, |foe| foe.id(self));
        let mob = self.entities.mob_mut(slot);
        if id != mob.goal_target {
            mob.goal_target = id;
            mob.reset_navigation();
        }
        let state = mob.goals.hostile();
        Some(self.melee_goal(slot, victim?, melee, state, None))
    }

    pub(super) fn hoglin_attack(&mut self, slot: Slot, victim: Living, adult_damage: f32) {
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
        let index = match victim {
            Living::Player(index) => index,
            Living::Mob(prey) => {
                let kind = DamageKind::MobAttack.registry_name();
                if self.damage_mob(prey, damage, kind, Some(source), 0, false) {
                    let there = self.entities.mob(prey);
                    let power = knockback - 1. + there.knockback_scale();
                    if adult && power > 0. {
                        let push = self.hoglin_toss(there.pos, source.1, power);
                        let there = self.entities.mob_mut(prey);
                        there.vel = std::array::from_fn(|i| there.vel[i] + push[i]);
                    }
                    self.hoglin_struck(slot, prey);
                }
                return;
            }
            Living::Stand(other) => {
                self.damage_stand(
                    other,
                    damage,
                    DamageKind::MobAttack,
                    super::HitSource::melee(Some(source)),
                );
                return;
            }
        };
        let mut hit = super::HitSource::melee(Some(source));
        if adult {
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
            if power > 0. {
                hit.push = self.hoglin_toss(self.players[index].position, source.1, power);
            }
        }
        self.hurt_with_source(index, DamageKind::MobAttack, damage, hit);
    }

    fn hoglin_toss(&mut self, victim: [f64; 3], origin: [f64; 3], power: f64) -> [f64; 3] {
        let [dx, dz] = [victim[0] - origin[0], victim[2] - origin[2]];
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

fn nearest_repellent(
    world: &crate::world::World,
    origin: BlockPos,
    repellents: TagKey,
) -> Option<BlockPos> {
    const XZ: i32 = 8;
    const Y: i32 = 4;
    // Missing chunks and out-of-height blocks read as void air. A pack can
    // include it in the tag, in which case the palettes cannot rule out a hit.
    let range = |v: i32| ((v - XZ) >> 4)..=((v + XZ) >> 4);
    let mut chunks = range(origin.z)
        .flat_map(|z| range(origin.x).map(move |x| ChunkPos { x, z }))
        .filter_map(|pos| world.loaded(pos));
    let matches = |state: glowberry_data::BlockState| repellents.contains(state.block().0);
    if !matches(glowberry_data::block::VOID_AIR)
        && !chunks.any(|chunk| chunk.may_have_block(origin.y - Y, origin.y + Y, matches))
    {
        return None;
    }

    let mut best = 2 * XZ + Y + 1;
    let mut found = None;
    for y in -Y..=Y {
        for z in -XZ..=XZ {
            for x in -XZ..=XZ {
                let distance = x.abs() + y.abs() + z.abs();
                if distance >= best {
                    continue;
                }
                let position = BlockPos {
                    x: origin.x + x,
                    y: origin.y + y,
                    z: origin.z + z,
                };
                if matches(world.block(position)) {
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

pub(super) fn holds_grudge(mob: &Mob) -> bool {
    memory(mob, ANGRY_AT).is_some()
}

pub(super) fn piglin_angry_at(mob: &Mob, player: &Player) -> bool {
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
                && !flees(mob)
                && mob.health > 0.0
                && !mob.no_ai
                && memory(mob, ADMIRES).is_none()
                && intersects(&area, &mob.bbox())
                && (!needs_sight || !Ray::between(mob_eye(mob), eye).hits_collision(&self.world))
            {
                nearby.push(slot);
            }
        });
        let id = player.entity_id;
        for slot in nearby {
            let mob = self.entities.mob_mut(slot);
            remember(mob, ANGRY_AT, uuid_words(uuid), Some(600));
            if mob.age >= 0 {
                mob.goal_target = id;
                mob.reset_navigation();
            }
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
            || spurns_gold(mob)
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

    /// Gold comes before anything else on a piglin's mind, once it has had a
    /// look about and seen some. `looks` is when it does.
    pub(super) fn piglin_items(&mut self, slot: Slot, looks: bool) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.type_id.name() == BRUTE {
            tick_memory(mob, ANGRY_AT);
            return None;
        }
        if mob.type_id.name() != PIGLIN {
            return None;
        }
        let since = memory(mob, ADMIRES).map(|entry| entry.long(SINCE));
        tick_memory(mob, ANGRY_AT);
        let looks = tick_memory(mob, ADMIRE_DISABLED) || looks;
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
            self.look_up(slot);
            return None;
        }
        if spurns_gold(mob)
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
        let body = mob.bbox();
        let grasp = Aabb {
            min: [body.min[0] - 1.0, body.min[1], body.min[2] - 1.0],
            max: [body.max[0] + 1.0, body.max[1], body.max[2] + 1.0],
        };
        // Between looks it only notices what it could take on the spot.
        let sees_far = (since.is_some() || looks) && memory(mob, ADMIRE_DISABLED).is_none();
        let area = if sees_far {
            Aabb {
                min: mob.pos.map(|at| at - 9.0),
                max: mob.pos.map(|at| at + 9.0),
            }
        } else {
            grasp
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
                && (sees_far || item.pickup_delay == 0 && intersects(&grasp, &item.bbox()))
                && item_has_tag(item.stack.item(), tags::item::PIGLIN_LOVED)
                && !Ray::between(origin, [item.pos[0], item.pos[1] + 0.125, item.pos[2]])
                    .hits_collision(&self.world)
            {
                nearest = Some(item_slot);
                best = d;
            }
        });
        let Some(item_slot) = nearest else {
            let mob = self.entities.mob_mut(slot);
            // It only finds out that its gold has gone on its next look.
            if !looks && memory(mob, ADMIRES).is_some() {
                return Some(Target {
                    feet: mob.pos,
                    eyes: None,
                    pursuit: None,
                });
            }
            forget(mob, ADMIRES);
            return None;
        };
        let now = self.world.game_time();
        if let Some(since) = since {
            let since = since.unwrap_or(now);
            let mob = self.entities.mob_mut(slot);
            if now - since >= PATIENCE {
                forget(mob, ADMIRES);
                remember(mob, ADMIRE_DISABLED, true, Some(DESPAIR)).insert(GAVE_UP, true);
                return None;
            }
            // It sets its heart on the gold afresh for as long as it sees it.
            if memory(mob, ADMIRES).is_none() {
                remember(mob, ADMIRES, true, Some(120)).insert(SINCE, since);
            }
        } else {
            self.covet(slot).insert(SINCE, now);
        }
        let mob = self.entities.mob(slot);
        let item = self.entities.item(item_slot);
        if !intersects(&grasp, &item.bbox()) || item.pickup_delay != 0 {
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
        // Gold to barter with is soon thrown away again. Anything else it
        // means to keep, so it stays.
        if taken.item().name() != INGOT {
            self.entities.mob_mut(slot).persist();
        }
        self.admire_piglin_item(slot, taken);
        Some(Target {
            feet: self.entities.mob(slot).pos,
            eyes: None,
            pursuit: None,
        })
    }

    /// It forgets whoever it was after or running from.
    fn covet(&mut self, slot: Slot) -> &mut Compound {
        let mob = self.entities.mob_mut(slot);
        mob.goal_target = 0;
        mob.set_aggressive(false);
        ranged::clear(mob);
        if flees(mob) {
            set_mood(mob, None);
        }
        mob.reset_navigation();
        remember(mob, ADMIRES, true, Some(120))
    }

    fn admire_piglin_item(&mut self, slot: Slot, taken: ItemStack) {
        self.covet(slot);
        let mob = self.entities.mob(slot);
        let previous = mob.equipment("offhand");
        let at = mob.pos;
        self.piglin_offhand(slot, &taken);
        if !previous.is_empty() {
            self.mob_drop(at, previous);
        }
    }

    pub(super) fn piglin_offhand(&mut self, slot: Slot, stack: &ItemStack) {
        let old = self.entities.mob(slot).equipment("offhand");
        self.gear_event(slot, &old, stack);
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
        self.broadcast_entity(id, encode(&play::HandSwing::whack(id, Hand::Off)));
        for reward in loot::entity_roll(
            &mut self.world,
            "minecraft:gameplay/piglin_bartering",
            self.entities.mob(slot),
            Stage::mob(&self.players, &self.entities, slot),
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
}

pub(super) fn set_brute_home(mob: &mut Mob, dimension: &str) {
    if memory(mob, BRUTE_HOME).is_none() {
        let pos = block_at(mob.pos);
        remember(
            mob,
            BRUTE_HOME,
            Compound::new().with("dimension", dimension).with(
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
    fn repellent_search_crosses_sections_and_keeps_scan_order() {
        use glowberry_data::block;

        let dir = TestWorld(std::env::temp_dir().join(format!("repellent-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        let origin = BlockPos::new(0, 0, 0);
        let tag = tags::block::PIGLIN_REPELLENTS;
        assert_eq!(nearest_repellent(&game.world, origin, tag), None);
        for pos in [
            BlockPos::new(-8, -4, -8),
            BlockPos::new(2, 0, 0),
            BlockPos::new(-2, 0, 0),
            BlockPos::new(0, 0, -2),
            BlockPos::new(0, -2, 0),
        ] {
            let chunk = ChunkPos::of_block(pos);
            if game.world.loaded(chunk).is_none() {
                game.world.add_test_chunk(chunk, 0);
            }
            game.world.set_block(pos, block::SOUL_LANTERN);
            assert_eq!(nearest_repellent(&game.world, origin, tag), Some(pos));
        }
        assert_eq!(
            nearest_repellent(&game.world, origin, tags::block::HOGLIN_REPELLENTS),
            None
        );
    }

    #[test]
    fn repellent_tags_can_match_void_air() {
        let dir = TestWorld(std::env::temp_dir().join(format!("void-air-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        game.world.add_test_chunk(ChunkPos { x: 0, z: 0 }, 0);
        for origin in [BlockPos::new(1000, 0, 1000), BlockPos::new(0, -70, 0)] {
            assert_eq!(
                nearest_repellent(&game.world, origin, tags::block::AIR),
                Some(origin)
            );
        }
    }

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
