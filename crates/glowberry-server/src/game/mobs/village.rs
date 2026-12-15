use super::*;
use crate::{
    block::{BlockWorld, flags},
    effects::{Effect, EffectId},
    entity::mob::{
        block_at,
        vanilla::zombie,
        villager::{self, GossipKind},
    },
    game::effects::Living,
};
use glowberry_anvil::Difficulty;
use glowberry_data::block;
use std::sync::Arc;

const RETAINED: [&str; 5] = [
    "VillagerData",
    "Offers",
    "Gossips",
    "Xp",
    "VillagerDataFinalized",
];

pub(super) fn transfer(source: &Mob, target: &mut Mob) {
    if target.type_id.name() == zombie::INFECTED {
        target.no_ai = source.no_ai;
        let mut saved = Compound::new();
        source.ty.hooks.write_fields.unwrap()(source, &mut saved);
        let extra = Arc::make_mut(target.extra.get_or_insert_with(Default::default));
        for key in RETAINED {
            if let Some(value) = saved.get(key) {
                extra.insert(key, value.clone());
            }
        }
        extra.insert("ConversionTime", -1);
    } else if source.type_id.name() == zombie::INFECTED
        && let Some(nbt) = source.extra.as_ref()
    {
        target.no_ai = source.no_ai;
        for key in RETAINED {
            if let Some(value) = nbt.get(key) {
                target.ty.hooks.read_field.unwrap()(target, key, value);
            }
        }
        if let Some(uuid) = saved::read_uuid(nbt, "ConversionPlayer") {
            let v = target.villager_mut().unwrap();
            v.add_gossip(uuid, GossipKind::MajorPositive, 20);
            v.add_gossip(uuid, GossipKind::MinorPositive, 25);
        }
    }
}

impl Game {
    pub(super) fn infect_villager(&mut self, slot: Slot, attacker: i32) -> bool {
        let Some(source) = self
            .entities
            .by_id(attacker)
            .filter(|&s| Entities::is_mob(s))
        else {
            return false;
        };
        if !zombie::infects(self.entities.mob(source).type_id.name()) {
            return false;
        }
        match self.world.difficulty() {
            Difficulty::Hard => {}
            Difficulty::Normal if self.rng.below(2) == 0 => {}
            _ => return false,
        }
        let who = self.entities.mob(source).uuid.as_u128();
        self.entities
            .mob_mut(slot)
            .villager_mut()
            .unwrap()
            .add_gossip(who, GossipKind::MinorNegative, 25);
        self.wake_villager(slot, self.world.game_time());
        self.village_conversion(slot, zombie::INFECTED, 1026);
        true
    }

    fn village_conversion(&mut self, slot: Slot, name: &str, event: i32) {
        let (pos, silent) = self.convert_mob(slot, name, name == villager::NAME);
        if !silent {
            let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
            level.level_event(None, event, block_at(pos), 0);
            let effects = level.effects;
            self.apply_effects(effects);
        }
    }

    pub(super) fn tick_cure(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let Some(time) = mob
            .extra
            .as_ref()
            .and_then(|n| n.int("ConversionTime"))
            .filter(|&t| t >= 0 && mob.health > 0.)
        else {
            return false;
        };
        let mut step = 1;
        if self.rng.next_f32() < 0.01 {
            let pos = block_at(mob.pos);
            let mut found = 0;
            'scan: for x in -4..4 {
                for y in -4..4 {
                    for z in -4..4 {
                        let state =
                            self.world
                                .block(BlockPos::new(pos.x + x, pos.y + y, pos.z + z));
                        if state.block() == block::IRON_BARS.block()
                            || tags::block::BEDS.contains(state.block().0)
                        {
                            step += i32::from(self.rng.next_f32() < 0.3);
                            found += 1;
                            if found == 14 {
                                break 'scan;
                            }
                        }
                    }
                }
            }
        }
        if time <= step {
            // Only bound equipment follows the villager. Return picked up items.
            use glowberry_data::enchantments::Action;
            let gear: SmallVec<[_; 2]> = mob.equipped().collect();
            for (_, name, stack) in gear {
                if crate::enchantments::enabled(&stack, crate::enchantments::ANY, Action::Binding) {
                    continue;
                }
                let mob = self.entities.mob_mut(slot);
                let pos = mob.pos;
                let drop = mob.equipment_drop_chance(name) > 1.
                    && !crate::enchantments::enabled(
                        &stack,
                        crate::enchantments::ANY,
                        Action::Vanishing,
                    );
                let extra = Arc::make_mut(mob.extra.as_mut().unwrap());
                for key in ["equipment", "drop_chances"] {
                    if let Some(fields) = extra.compound_mut(key) {
                        fields.remove(name);
                        if fields.is_empty() {
                            extra.remove(key);
                        }
                    }
                }
                if drop {
                    self.mob_drop(pos, stack);
                }
            }
            self.village_conversion(slot, villager::NAME, 1027);
            return true;
        }
        Arc::make_mut(self.entities.mob_mut(slot).extra.as_mut().unwrap())
            .insert("ConversionTime", time - step);
        false
    }

    pub(super) fn village_interaction(
        &mut self,
        index: usize,
        slot: Slot,
        hand: Hand,
        held: &ItemStack,
    ) -> bool {
        let mob = self.entities.mob_mut(slot);
        let pos = mob.pos;
        match (mob.type_id.name(), held.item().name()) {
            (zombie::INFECTED, "minecraft:golden_apple")
                if mob.effects.level("minecraft:weakness") > 0 =>
            {
                let id = mob.id;
                let nbt = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
                nbt.insert(
                    "ConversionPlayer",
                    saved::uuid_words(self.players[index].uuid.as_u128()),
                );
                let duration = 3600 + self.rng.below(2401) as i32;
                nbt.insert("ConversionTime", duration);
                mob.sync.dirty = true;
                self.clear_effects(Living::Mob(slot), EffectId::named("minecraft:weakness"));
                self.add_effect(
                    Living::Mob(slot),
                    Effect::new(
                        EffectId::named("minecraft:strength").unwrap(),
                        duration,
                        0,
                        true,
                    ),
                );
                self.broadcast_entity(
                    id,
                    encode(&play::EntityEvent {
                        entity_id: id,
                        event: 16,
                    }),
                );
            }
            ("minecraft:iron_golem", "minecraft:iron_ingot") if mob.health < mob.max_health() => {
                mob.health = (mob.health + 25.).min(mob.max_health());
                mob.sync.dirty = true;
                self.entity_sound("minecraft:entity.iron_golem.repair", pos, 1., 1.);
            }
            ("minecraft:snow_golem", "minecraft:shears") if mob.state[0] != 0 => {
                mob.state[0] = 0;
                mob.sync.dirty = true;
                self.entity_sound("minecraft:entity.snow_golem.shear", pos, 1., 1.);
                self.mob_drop(
                    pos,
                    ItemStack::new(
                        glowberry_data::ItemId::from_name("minecraft:carved_pumpkin").unwrap(),
                        1,
                        None,
                    ),
                );
                self.damage_held_item(index, hand == Hand::Off, 1);
                return true;
            }
            _ => return false,
        }
        self.players[index].statistics.used(held.item());
        if self.players[index].game_mode != GameMode::Creative {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        true
    }
}

const IRON: &str = "minecraft:iron_golem";
const SNOW: &str = "minecraft:snow_golem";

impl Game {
    pub(in crate::game) fn build_defender(&mut self, pos: BlockPos) {
        let at = |x, y, z| BlockPos::new(pos.x + x, pos.y + y, pos.z + z);
        let head = at(0, 1, 0);
        let feet = at(0, -1, 0);
        let material = self.world.block(pos);
        if ![block::CARVED_PUMPKIN.block(), block::JACK_O_LANTERN.block()]
            .contains(&self.world.block(head).block())
            || self.world.block(feet) != material
        {
            return;
        }
        let mut parts: SmallVec<[BlockPos; 5]> = smallvec::smallvec![head, pos, feet];
        let (name, nbt) = if material == block::IRON_BLOCK {
            let Some((x, z)) = [(1, 0), (0, 1)].into_iter().find(|&(x, z)| {
                [-1, 1].into_iter().all(|s| {
                    self.world.block(at(x * s, 0, z * s)) == material
                        && [-1, 1]
                            .into_iter()
                            .all(|y| self.world.block(at(x * s, y, z * s)).data().is_air())
                })
            }) else {
                return;
            };
            parts.push(at(x, 0, z));
            parts.push(at(-x, 0, -z));
            (IRON, Compound::new().with("PlayerCreated", true))
        } else if material == block::SNOW_BLOCK {
            (SNOW, Compound::new())
        } else {
            return;
        };
        let centre = [
            f64::from(pos.x) + 0.5,
            f64::from(feet.y) + 0.05,
            f64::from(pos.z) + 0.5,
        ];
        if self.summon(name, centre, nbt).is_err() {
            return;
        }
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        for part in parts {
            let state = level.block(part);
            level.set_block(part, block::AIR, flags::DEFAULT);
            level.level_event(
                None,
                glowberry_protocol::packets::block::LevelEvent::DESTROY_BLOCK,
                part,
                i32::from(state.id()),
            );
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }

    fn snow_trail(&mut self, slot: Slot) {
        let [x, y, z] = self.entities.mob(slot).pos;
        let biome = self.world.biome([x, y, z].map(|a| a.floor() as i32));
        if glowberry_data::BiomeClimate::get(biome).is_some_and(|b| b.melts_snow_golems) {
            self.damage_mob(slot, 1., "minecraft:on_fire", None, 0, false);
        }
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:mob_griefing", true)
        {
            return;
        }
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        for dx in [-0.25, 0.25] {
            for dz in [-0.25, 0.25] {
                let p = block_at([x + dx, y, z + dz]);
                if level.block(p).data().is_air()
                    && level
                        .block(BlockPos::new(p.x, p.y - 1, p.z))
                        .is_spawn_ground()
                {
                    level.set_block(p, block::SNOW, flags::DEFAULT);
                }
            }
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }

    pub(super) fn defender_goal(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        let snow = mob.type_id.name() == SNOW;
        if snow {
            self.snow_trail(slot);
        }
        let mob = self.entities.mob_mut(slot);
        mob.state[1] = mob.state[1].saturating_sub(1);
        if mob.goal_target == 0 && !mob.ticks.is_multiple_of(10) {
            return None;
        }
        let mob = self.entities.mob(slot);
        let range = if snow { 16. } else { 32. };
        let mut best = range * range;
        let mut victim = None;
        if !snow
            && mob.state[0] == 0
            && let Some((uuid, until)) = crate::entity::mob::nether::anger(mob)
            && until > self.world.game_time()
            && let Some((i, player)) = self
                .players
                .iter()
                .enumerate()
                .find(|(_, p)| p.uuid.as_u128() == uuid && hostile::attackable(p))
        {
            let d = distance_squared(mob.pos, player.position);
            if d < best {
                victim = Some(Living::Player(i));
                best = d;
            }
        }
        let area = Aabb {
            min: mob.pos.map(|x| x - range),
            max: mob.pos.map(|x| x + range),
        };
        self.entities.visit_sections(&area, |other| {
            if !Entities::is_mob(other) {
                return;
            }
            let prey = self.entities.mob(other);
            if prey.health <= 0. {
                return;
            }
            if !snow
                && mob.state[0] == 0
                && let Some(v) = prey.villager()
            {
                for (i, p) in self.players.iter().enumerate() {
                    let d = distance_squared(mob.pos, p.position);
                    if d < best && hostile::attackable(p) && v.reputation(p.uuid.as_u128()) <= -100
                    {
                        best = d;
                        victim = Some(Living::Player(i));
                    }
                }
            }
            if prey.ty.hostile.is_none() || (!snow && prey.type_id.name() == "minecraft:creeper") {
                return;
            }
            let d = distance_squared(mob.pos, prey.pos);
            if d < best && hostile::sees(mob, hostile::mob_eyes(prey), &self.world) {
                best = d;
                victim = Some(Living::Mob(other));
            }
        });
        let Some(victim) = victim else {
            self.entities.mob_mut(slot).goal_target = 0;
            return None;
        };
        let (mut target, eyes, _) = self.melee_target(victim);
        let id = victim.id(self);
        let mob = self.entities.mob_mut(slot);
        if snow && mob.goal_target != id {
            mob.state[1] = 20;
        }
        mob.goal_target = id;
        let reach = if snow { 10. } else { 2. };
        target.pursuit = Some(Pursuit::Visit {
            speed: 1.,
            close: reach * 0.8,
        });
        if best > f64::from(reach * reach) || mob.state[1] > 0 {
            return Some(target);
        }
        mob.state[1] = 20;
        let owner = (mob.id, mob.uuid.as_u128());
        if snow {
            let mut position = hostile::mob_eyes(mob);
            position[1] -= 0.1;
            let mut direction = std::array::from_fn(|i| eyes[i] - position[i]);
            direction[1] += direction[0].hypot(direction[2]) * 0.2;
            self.launch_projectile(
                &projectile::SNOWBALL,
                crate::game::projectiles::Shot {
                    owner,
                    position,
                    direction,
                    inherited: [0.; 3],
                    speed: 1.6,
                    spread: 12.,
                    base_damage: 0.,
                    critical: false,
                    pickup: crate::entity::arrow::Pickup::Disallowed,
                    ammunition: ItemStack::new(
                        glowberry_data::ItemId::from_name("minecraft:snowball").unwrap(),
                        1,
                        None,
                    ),
                    weapon: ItemStack::default(),
                },
            );
            self.entity_sound("minecraft:entity.snow_golem.shoot", position, 1., 1.);
        } else {
            self.broadcast_entity(
                owner.0,
                encode(&play::EntityEvent {
                    entity_id: owner.0,
                    event: 4,
                }),
            );
            let damage = 7.5 + self.rng.below(15) as f32;
            if self.strike_living(slot, victim, damage)
                && let Living::Mob(other) = victim
            {
                self.entities.mob_mut(other).vel[1] += 0.4;
            }
        }
        Some(target)
    }
}

impl Game {
    pub(super) fn trader_goal(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        if mob
            .data::<villager::Villager>()
            .is_some_and(|v| v.customer.is_some())
        {
            return Some(Target {
                feet: mob.pos,
                eyes: None,
                pursuit: Some(Pursuit::Hold),
            });
        }
        let data = mob.extra.as_mut()?;
        let &[x, y, z] = data.int_array("wander_target")? else {
            return None;
        };
        let feet = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
        if distance_squared(feet, mob.pos) < 4. {
            Arc::make_mut(data).remove("wander_target");
            return None;
        }
        Some(Target {
            feet,
            eyes: None,
            pursuit: Some(Pursuit::Visit {
                speed: 0.35,
                close: 2.,
            }),
        })
    }

    pub(super) fn trader_drink(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return;
        }
        let pos = mob.pos;
        if mob.state[0] > 0 {
            mob.state[0] -= 1;
            if mob.state[0] == 0 {
                let stack = mob.equipment("mainhand");
                self.mob_hand(slot, Hand::Main, ItemStack::EMPTY);
                if stack.item().name() == "minecraft:milk_bucket" {
                    self.clear_effects(Living::Mob(slot), None);
                    self.entity_sound("minecraft:entity.wandering_trader.reappeared", pos, 1., 1.);
                } else {
                    for effect in crate::potion::scaled(&stack) {
                        self.apply_potion(Living::Mob(slot), effect, 1., HitSource::default());
                    }
                    self.entity_sound("minecraft:entity.wandering_trader.disappeared", pos, 1., 1.);
                }
            }
        } else {
            let dark = !physics::Terrain::bright_outside(&self.world);
            if dark == (mob.effects.level("minecraft:invisibility") > 0) {
                return;
            }
            mob.state[0] = 32;
            let stack = if dark {
                witch::bottle("minecraft:potion", "minecraft:invisibility")
            } else {
                ItemStack::new(
                    glowberry_data::ItemId::from_name("minecraft:milk_bucket").unwrap(),
                    1,
                    None,
                )
            };
            self.mob_hand(slot, Hand::Main, stack);
            let sound = if dark {
                "minecraft:entity.wandering_trader.drink_potion"
            } else {
                "minecraft:entity.wandering_trader.drink_milk"
            };
            self.entity_sound(sound, pos, 1., 1.);
        }
    }

    pub(in crate::game) fn summon_defender(&mut self, slot: Slot, needed: usize) {
        let now = self.world.game_time();
        let centre = self.entities.mob(slot).pos;
        let ready = |m: &Mob| {
            m.health > 0.
                && m.villager().is_some_and(|v| {
                    v.memories
                        .last_slept
                        .is_some_and(|t| now.saturating_sub(t) < 24000)
                })
                && m.golem_memory() == 0
        };
        if !ready(self.entities.mob(slot)) {
            return;
        }
        let area = Aabb {
            min: centre.map(|x| x - 16.),
            max: centre.map(|x| x + 16.),
        };
        let mut nearby: SmallVec<[Slot; 8]> = SmallVec::new();
        let mut present = false;
        self.entities.visit_sections(&area, |s| {
            if !Entities::is_mob(s) {
                return;
            }
            let m = self.entities.mob(s);
            if m.type_id.name() == IRON
                && m.health > 0.
                && m.pos.iter().zip(centre).all(|(&a, b)| (a - b).abs() <= 16.)
            {
                present = true
            }
            if m.villager().is_some()
                && m.pos.iter().zip(centre).all(|(&a, b)| (a - b).abs() <= 10.)
            {
                nearby.push(s)
            }
        });
        if !present
            && nearby
                .iter()
                .filter(|&&s| ready(self.entities.mob(s)))
                .count()
                >= needed
        {
            let origin = block_at(centre);
            'search: for _ in 0..10 {
                let x = origin.x + self.rng.below(17) as i32 - 8;
                let z = origin.z + self.rng.below(17) as i32 - 8;
                for y in (origin.y - 6..=origin.y + 6).rev() {
                    if !self
                        .world
                        .block(BlockPos::new(x, y - 1, z))
                        .is_spawn_ground()
                    {
                        continue;
                    }
                    if (-1..=1).all(|dx| {
                        (-1..=1).all(|dz| {
                            (0..3).all(|dy| {
                                self.world
                                    .block(BlockPos::new(x + dx, y + dy, z + dz))
                                    .allows_spawn_inside()
                            })
                        })
                    }) {
                        present = self
                            .summon(
                                IRON,
                                [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5],
                                Compound::new(),
                            )
                            .is_ok();
                        if present {
                            break 'search;
                        }
                    }
                    break;
                }
            }
        }
        if present {
            for s in nearby {
                self.entities.mob_mut(s).remember_golem(600);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::entity_chunks::tests::{TestWorld, join_probe, load, open_game};
    use glowberry_data::ItemId;

    fn setup() -> (TestWorld, Game) {
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        game.world.set_difficulty(Difficulty::Hard);
        game.world.set_day_time(18000);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        (dir, game)
    }
    fn reload(game: &mut Game, s: Slot) {
        let nbt = StoredEntity::Mob(game.entities.mob(s).clone())
            .into_nbt()
            .unwrap();
        let StoredEntity::Mob(mut copy) =
            StoredEntity::read_counting(nbt, game.world.mob_registry(), &mut Default::default())
                .unwrap()
        else {
            panic!("mob failed to load")
        };
        copy.id = game.entities.mob(s).id;
        *game.entities.mob_mut(s) = copy;
    }
    #[test]
    fn infection_and_cure_keep_the_custom_offer_across_reload() {
        let (_dir, mut game) = setup();
        let _rx = join_probe(&mut game, [8.5, -60., 8.5]);
        let player = game.players[0].uuid.as_u128();
        let at = [9.5, -60., 8.5];
        let source = game
            .summon("minecraft:zombie", at, Compound::new())
            .unwrap();
        let farmer = game.summon(villager::NAME, at, Compound::new()).unwrap();
        let v = game.entities.mob_mut(farmer).villager_mut().unwrap();
        v.set_profession("minecraft:farmer");
        v.add_level_offers(&mut game.world, &mut game.trade_draws, 1, block_at(at), 1);
        v.level = 2;
        v.xp = 17;
        v.add_gossip(12, GossipKind::Trading, 4);
        let offers = v.offers.clone().unwrap();
        assert!(game.strike_living(source, Living::Mob(farmer), 100.));
        let infected = game
            .entities
            .mob_slots()
            .find(|&s| game.entities.mob(s).type_id.name() == zombie::INFECTED)
            .unwrap();
        let shovel = ItemStack::new(ItemId::from_name("minecraft:iron_shovel").unwrap(), 1, None);
        game.entities
            .mob_mut(infected)
            .equip_loot("mainhand", &shovel);
        let apple = ItemStack::new(
            ItemId::from_name("minecraft:golden_apple").unwrap(),
            1,
            None,
        );
        assert!(!game.village_interaction(0, infected, Hand::Main, &apple));
        game.add_effect(
            Living::Mob(infected),
            Effect::new(EffectId::named("minecraft:weakness").unwrap(), 100, 0, true),
        );
        assert!(game.village_interaction(0, infected, Hand::Main, &apple));
        let extra = Arc::make_mut(game.entities.mob_mut(infected).extra.as_mut().unwrap());
        assert!((3600..=6000).contains(&extra.int("ConversionTime").unwrap()));
        extra.insert("ConversionTime", 4);
        assert!(!game.tick_cure(infected));
        reload(&mut game, infected);
        for t in 1..=3 {
            assert_eq!(game.tick_cure(infected), t == 3);
        }
        let cured = game
            .entities
            .mob_slots()
            .find_map(|s| {
                let m = game.entities.mob(s);
                if m.health > 0. && m.villager().is_some() {
                    assert!(m.equipment("mainhand").is_empty());
                    m.villager()
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(cured.profession_name(), "minecraft:farmer");
        assert_eq!(
            (
                cured.xp,
                cured.level,
                cured.reputation(player),
                cured.reputation(12)
            ),
            (17, 2, 125, 4)
        );
        assert_eq!(cured.offers.as_ref().unwrap().len(), offers.len());
        for (a, b) in cured.offers.as_ref().unwrap().iter().zip(offers) {
            assert_eq!(
                (a.buy.item(), a.sell.item(), a.uses),
                (b.buy.item(), b.sell.item(), b.uses)
            );
        }
        let drops = game
            .entities
            .slots()
            .filter(|s| s.pool() == crate::entity::ITEMS)
            .map(|s| game.entities.item(s).stack.item())
            .collect::<Vec<_>>();
        assert_eq!(drops, [shovel.item()]);
        if let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") {
            let trace = std::fs::read_to_string(file).unwrap();
            assert!(
                trace
                    .lines()
                    .any(|l| l == "cure_drop minecraft:iron_shovel")
            );
        }
    }

    #[test]
    fn trader_drinks_and_removes_invisibility() {
        let (_dir, mut game) = setup();
        let s = game
            .summon(vanilla::mounts::WANDERER, [8.5, -60., 8.5], Compound::new())
            .unwrap();
        for (time, held, hidden) in [
            (18000, "minecraft:potion", true),
            (6000, "minecraft:milk_bucket", false),
        ] {
            game.world.set_day_time(time);
            game.world.step_time_and_weather();
            game.trader_drink(s);
            assert_eq!(
                game.entities.mob(s).equipment("mainhand").item().name(),
                held
            );
            for _ in 1..33 {
                assert_ne!(
                    game.entities.mob(s).effects.level("minecraft:invisibility") > 0,
                    hidden
                );
                game.trader_drink(s);
            }
            let m = game.entities.mob(s);
            assert!(m.equipment("mainhand").is_empty());
            assert_eq!(m.effects.level("minecraft:invisibility") > 0, hidden);
            if let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") {
                let trace = std::fs::read_to_string(file).unwrap();
                assert!(
                    trace
                        .lines()
                        .any(|line| line == format!("drink {time} 32 {hidden}"))
                );
            }
        }
    }

    #[test]
    fn snow_golem_trail_and_volley() {
        let (_dir, mut game) = setup();
        let s = game
            .summon(SNOW, [8.5, -60., 8.5], Compound::new())
            .unwrap();
        game.summon("minecraft:zombie", [12.5, -60., 8.5], Compound::new())
            .unwrap();
        let mut fire = Vec::new();
        for t in 1..=100 {
            let before = game.entities.len();
            game.defender_goal(s);
            if game.entities.len() > before {
                assert_eq!(game.entities.at(before).pool(), crate::entity::SNOWBALLS);
                fire.push(t);
            }
        }
        let trail = game.world.block(BlockPos::new(8, -60, 8)) == block::SNOW;
        assert!(trail);
        assert!(fire.len() >= 3);
        if let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") {
            let trace = std::fs::read_to_string(file).unwrap();
            let shots: Vec<i32> = trace
                .lines()
                .filter_map(|l| l.strip_prefix("snowball "))
                .map(|s| {
                    let (tick, snow) = s.split_once(' ').unwrap();
                    assert_eq!(trail, snow == "true");
                    tick.parse().unwrap()
                })
                .collect();
            assert!(shots.len() >= 2);
            for pair in fire.windows(2) {
                assert_eq!(pair[1] - pair[0], shots[1] - shots[0]);
            }
        }
    }

    #[test]
    fn replay_village_mobs() {
        let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") else {
            return;
        };
        let (_dir, mut game) = setup();
        let at = [9.5, -60., 8.5];
        let _rx = join_probe(&mut game, [8.5, -60., 8.5]);
        let trader = game
            .summon(
                vanilla::mounts::WANDERER,
                at,
                Compound::new().with("DespawnDelay", 4),
            )
            .unwrap();
        let id = game.entities.mob(trader).id;
        let mut checked = 0;
        for line in std::fs::read_to_string(file).unwrap().lines() {
            let row = line.split_ascii_whitespace().collect::<Vec<_>>();
            match row.as_slice() {
                ["infection", difficulty, count] => {
                    game.world.set_difficulty(
                        Difficulty::parse(&difficulty.to_ascii_lowercase()).unwrap(),
                    );
                    let z = game
                        .summon("minecraft:zombie", at, Compound::new())
                        .unwrap();
                    let mut hits = 0i32;
                    for _ in 0..32 {
                        let v = game.summon(villager::NAME, at, Compound::new()).unwrap();
                        hits += i32::from(game.infect_villager(v, game.entities.mob(z).id));
                    }
                    let tolerance = if *difficulty == "NORMAL" { 12 } else { 0 };
                    assert!(
                        hits.abs_diff(count.parse().unwrap()) <= tolerance,
                        "{line} got {hits}"
                    );
                }
                ["gather", panic, count, first] => {
                    let (_plot, mut plot) = setup();
                    let mut group = Vec::new();
                    for i in 0..count.parse::<usize>().unwrap() {
                        let at = [7. + i as f64, -60., 8.];
                        let s = plot.summon(villager::NAME, at, Compound::new()).unwrap();
                        plot.entities
                            .mob_mut(s)
                            .villager_mut()
                            .unwrap()
                            .memories
                            .last_slept = Some(0);
                        group.push(s);
                    }
                    let needed = if *panic == "true" { 3 } else { 5 };
                    plot.summon_defender(group[0], needed);
                    let found = plot
                        .entities
                        .mob_slots()
                        .any(|s| plot.entities.mob(s).type_id.name() == IRON);
                    assert_eq!(found, *first != "-1", "{line}");
                    if found {
                        reload(&mut plot, group[0]);
                        assert_eq!(plot.entities.mob(group[0]).golem_memory(), 600);
                    }
                }
                ["repair", health, _] => {
                    let iron = game
                        .summon(IRON, at, Compound::new().with("Health", 40f32))
                        .unwrap();
                    let item =
                        ItemStack::new(ItemId::from_name("minecraft:iron_ingot").unwrap(), 2, None);
                    assert!(game.village_interaction(0, iron, Hand::Main, &item));
                    assert_eq!(
                        game.entities.mob(iron).health,
                        health.parse::<f32>().unwrap()
                    );
                }
                ["offers", count] => {
                    assert!(game.use_villager(0, trader, true));
                    assert_eq!(
                        game.entities
                            .mob(trader)
                            .data::<villager::Villager>()
                            .unwrap()
                            .offers
                            .as_ref()
                            .unwrap()
                            .len(),
                        count.parse::<usize>().unwrap()
                    );
                    game.close_open_container(0, false);
                }
                ["trader", tick, delay] => {
                    if *tick == "3" {
                        reload(&mut game, trader)
                    }
                    game.tick_entities();
                    let left = game
                        .entities
                        .by_id(id)
                        .filter(|&s| !game.entities.removed(s))
                        .and_then(|s| game.entities.mob(s).extra.as_ref()?.int("DespawnDelay"))
                        .unwrap_or(-1);
                    assert_eq!(left, delay.parse::<i32>().unwrap(), "{line}");
                }
                _ => continue,
            }
            checked += 1;
        }
        assert_eq!(checked, 14);
    }
}
