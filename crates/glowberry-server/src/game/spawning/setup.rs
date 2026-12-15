//! The walk and live group setup draw from the same level stream. Chunk
//! population has its own random and does not go through this path.
use super::*;
use crate::entity::{
    Slot,
    mob::vanilla::{self, illager, mounts, nether, zombie},
    riding::Jockey,
};
use crate::world::World;

#[derive(Default)]
pub(super) struct Group {
    coat: Option<u8>,
    baby: bool,
    spider_effect: Option<crate::effects::EffectId>,
    school: aquatic::Group,
    pub(super) solitary: bool,
}

pub(super) fn shared_traits(mob: &mut Mob, rng: &mut CarverRandom) {
    mob.follow_bonus = (rng.next_f64() - rng.next_f64()) * 0.11485;
    mob.flags.set_left_handed(rng.next_f32() < 0.05);
}

fn pickup(mob: &mut Mob, rng: &mut CarverRandom, factor: f32) {
    let enabled = rng.next_f32() < 0.55 * factor;
    if mob.ty.hooks.preferred_weapons.is_some() {
        frostbite::set_pickup(mob, enabled);
    } else {
        mob.flags.set_pickup(enabled);
    }
}

const ARMOUR: [(&str, &str); 4] = [
    ("feet", "boots"),
    ("legs", "leggings"),
    ("chest", "chestplate"),
    ("head", "helmet"),
];

fn armour(mob: &mut Mob, rng: &mut CarverRandom, hard: bool, factor: f32) {
    if rng.next_f32() >= 0.15 * factor {
        return;
    }
    let mut tier = rng.below(3) as usize;
    for _ in 0..3 {
        tier += usize::from(rng.next_f32() < 0.1087);
    }
    let material = [
        "leather",
        "copper",
        "golden",
        "chainmail",
        "iron",
        "diamond",
    ][tier];
    for (slot, piece) in ARMOUR.into_iter().rev() {
        if slot != "head" && rng.next_f32() < if hard { 0.1 } else { 0.25 } {
            break;
        }
        mob.set_equipment(
            slot,
            &crate::loot::farm_stack(&format!("{material}_{piece}"), 1),
            None,
        );
    }
}

fn enchant(mob: &mut Mob, rng: &mut CarverRandom, factor: f32) {
    for slot in ["mainhand", "feet", "legs", "chest", "head"] {
        let stack = mob.equipment(slot);
        let chance = if slot == "mainhand" { 0.25 } else { 0.5 };
        if !stack.is_empty() && rng.next_f32() < chance * factor {
            let stack = crate::game::lightning::enchant_gear(rng, factor, &stack);
            mob.set_equipment(slot, &stack, None);
        }
    }
}

fn piglin(mob: &mut Mob, rng: &mut CarverRandom, factor: f32) {
    let baby = rng.next_f32() < 0.2;
    nether::remember(
        mob,
        "minecraft:hunted_recently",
        true,
        Some(i64::from(600 + rng.below(1801))),
    );
    if baby {
        mob.set_age(BABY_AGE);
    } else {
        // The hand uses the individual stream. Armour and enchanting
        // continue on the level stream even when the hand differs.
        let mut hand = CarverRandom::new(mob.uuid.as_u128() as i64);
        if !hand.next_bool() {
            nether::equip_piglin(mob, true);
        } else if hand.below(10) == 0 {
            nether::equip_spear(mob);
        } else {
            nether::equip_piglin(mob, false);
        }
        for (slot, piece) in ARMOUR.into_iter().rev() {
            if rng.next_f32() < 0.1 {
                mob.set_equipment(
                    slot,
                    &crate::loot::farm_stack(&format!("golden_{piece}"), 1),
                    None,
                );
            }
        }
        enchant(mob, rng, factor);
    }
}

fn undead_gear(mob: &mut Mob, hard: bool, factor: f32, rng: &mut CarverRandom) {
    let name = mob.type_id.name();
    mob.flags.set_breaks_doors(rng.next_f32() < 0.1 * factor);
    match name {
        nether::ZOMBIFIED => {
            if rng.below(20) == 0 {
                nether::equip_spear(mob)
            } else {
                nether::equip_zombified(mob)
            }
        }
        frostbite::NAME => {
            if rng.next_f32() > 0.75 {
                frostbite::equip_default(mob)
            }
        }
        "minecraft:drowned" => {
            if rng.next_f32() > 0.9 {
                let item = if rng.below(16) < 10 {
                    "trident"
                } else {
                    "fishing_rod"
                };
                mob.set_equipment("mainhand", &crate::loot::farm_stack(item, 1), None);
            }
        }
        _ => {
            armour(mob, rng, hard, factor);
            if rng.next_f32() < if hard { 0.05 } else { 0.01 } {
                let item = match rng.below(6) {
                    0 => "iron_sword",
                    1 => "iron_spear",
                    _ => "iron_shovel",
                };
                mob.set_equipment("mainhand", &crate::loot::farm_stack(item, 1), None);
            }
        }
    }
    enchant(mob, rng, factor);
    if name == "minecraft:drowned" && rng.next_f32() < 0.03 {
        mob.set_equipment(
            "offhand",
            &crate::loot::farm_stack("nautilus_shell", 1),
            Some(2.),
        );
    }
    if name == "minecraft:husk" {
        pickup(mob, rng, factor);
    }
}

impl Group {
    pub(super) fn place(
        &mut self,
        world: &mut SpawnWorld<'_>,
        mut mob: Mob,
        biome: u16,
        index: u8,
        rng: &mut CarverRandom,
    ) -> Slot {
        let mut individual = FeatureRandom::new(mob.uuid.as_u128() as i64);
        let partner = self.prepare(world.terrain, &mut mob, biome, index, rng, &mut individual);
        let kind = mob.ty.riding.jockey;
        *world.next_id += 1;
        let slot = world.entities.add_mob(mob, world.terrain.mob_registry());
        if let Some(partner) = partner {
            world.attach(slot, biome, &mut individual, partner, rng);
        }
        let mob = world.entities.mob_mut(slot);
        // A jockey's rider finishes its equipment rolls before the pack effect.
        if matches!(kind, Some(Jockey::Spider)) {
            use crate::effects::{Effect, EffectId};
            if index == 0 && world.terrain.difficulty() == Difficulty::Hard {
                let chunk = ChunkPos::containing(mob.pos[0], mob.pos[2]);
                if rng.next_f32() < 0.1 * world.terrain.spawn_equipment_factor(chunk) {
                    self.spider_effect = EffectId::named(match rng.below(5) {
                        0 | 1 => "minecraft:speed",
                        2 => "minecraft:strength",
                        3 => "minecraft:regeneration",
                        _ => "minecraft:invisibility",
                    });
                }
            }
            if let Some(effect) = self.spider_effect {
                mob.effects.add(mob.id, Effect::new(effect, -1, 0, true));
            }
        }
        if matches!(kind, Some(Jockey::ZombieHorse | Jockey::Strider)) {
            if matches!(kind, Some(Jockey::ZombieHorse)) {
                self.animal(mob, index, rng);
            }
            shared_traits(mob, rng);
        }
        if let Some(Jockey::Group(group)) = kind
            && group
                .requires
                .is_none_or(|item| mob.equipment("mainhand").item().name() == item)
            && rng.next_f32() < group.chance
            && (mob.age >= 0 || mob.type_id.name() != "minecraft:drowned")
        {
            world.mounted_group(slot, biome, &mut individual, group, rng);
        }
        slot
    }

    fn animal(&mut self, mob: &mut Mob, index: u8, rng: &mut CarverRandom) {
        if mob.ty.hooks.mount.is_some() {
            mounts::generate(mob, &mut self.coat, rng);
        }
        let chance = match mob.type_id.name() {
            "minecraft:ocelot" => 1.,
            "minecraft:camel"
            | "minecraft:donkey"
            | "minecraft:mule"
            | "minecraft:skeleton_horse"
            | "minecraft:zombie_horse" => 0.2,
            _ => 0.05,
        };
        if index > 0 && rng.next_f32() <= chance {
            mob.set_age(BABY_AGE);
        }
    }

    pub(super) fn prepare(
        &mut self,
        terrain: &World,
        mob: &mut Mob,
        biome: u16,
        index: u8,
        rng: &mut CarverRandom,
        individual: &mut FeatureRandom,
    ) -> Option<jockeys::Partner> {
        mob.sync.angles =
            [mob.yaw, mob.pitch, mob.head_yaw].map(glowberry_protocol::packets::play::pack_angle);
        let name = mob.type_id.name();
        let difficulty = terrain.difficulty();
        let hard = difficulty == Difficulty::Hard;
        let chunk = ChunkPos::containing(mob.pos[0], mob.pos[2]);
        let factor = || terrain.spawn_equipment_factor(chunk);
        let kind = mob.ty.riding.jockey;
        let mut partner = None;
        let baby_chance = match mob.ty.natural_spawn {
            Some(
                NaturalSpawn::Monster { baby_chance, .. }
                | NaturalSpawn::Exposed { baby_chance }
                | NaturalSpawn::Submerged { baby_chance }
                | NaturalSpawn::NetherMonster {
                    baby_group_chance: baby_chance,
                },
            ) => baby_chance,
            _ => 0.,
        };
        // These registrations share a baby roll across the pack. Piglins
        // and hoglins roll their ages separately before their attributes.
        let undead = baby_chance > 0.;
        mob.set_biome_variant(biome);
        let mut initialise = |mob: &mut Mob| {
            if let Some(hook) = mob.ty.hooks.generated {
                hook(mob, biome, difficulty, individual);
            }
        };
        if matches!(kind, Some(Jockey::ZombieHorse | Jockey::Strider)) {
            return jockeys::roll(kind, false, rng);
        }
        match name {
            "minecraft:cave_spider" => {
                initialise(mob);
                return None;
            }
            "minecraft:camel_husk" | "minecraft:zombie_nautilus" => {
                if name == "minecraft:zombie_nautilus" {
                    rng.below(1);
                    rng.below(1201);
                }
                if index > 0 {
                    rng.next_f32();
                }
            }
            "minecraft:cat" | "minecraft:bee" => self.animal(mob, index, rng),
            nether::BRUTE => nether::equip_brute(mob),
            nether::ZOGLIN => {
                if rng.next_f32() < 0.2 {
                    mob.set_age(BABY_AGE);
                }
            }
            illager::VEX => {
                illager::equip(mob);
                enchant(mob, rng, factor());
            }
            "minecraft:pillager"
            | "minecraft:witch"
            | "minecraft:vindicator"
            | "minecraft:illusioner"
            | "minecraft:evoker"
            | "minecraft:ravager" => {
                illager::equip(mob);
                if name == "minecraft:pillager" {
                    enchant(mob, rng, factor());
                    if rng.below(300) == 0 {
                        use crate::enchantments;
                        let bow = mob.equipment("mainhand");
                        let mut list = enchantments::list(&bow, false).to_vec();
                        let id = glowberry_data::SyncedRegistry::get("minecraft:enchantment")
                            .unwrap()
                            .id_of("minecraft:piercing")
                            .unwrap() as i32;
                        if !list.iter().any(|e| e.id == id) {
                            list.push(glowberry_protocol::item::Enchantment { id, level: 1 });
                            mob.set_equipment(
                                "mainhand",
                                &enchantments::with_list(&bow, false, &list),
                                None,
                            );
                        }
                    }
                }
                if rng.next_f32() < 0.06 && !matches!(name, "minecraft:witch" | "minecraft:ravager")
                {
                    illager::banner(mob);
                }
            }
            nether::PIGLIN => piglin(mob, rng, factor()),
            nether::HOGLIN => {
                if rng.next_f32() < 0.2 {
                    mob.set_age(BABY_AGE);
                }
                self.animal(mob, index, rng);
            }
            "minecraft:parrot" => mob.variant = rng.below(5) as u8,
            "minecraft:wolf" => {
                if index == 0 {
                    rng.below(1);
                }
                if let Some(voice) = &mob.ty.voice
                    && let Some(registry) = glowberry_data::SyncedRegistry::get(voice.registry)
                {
                    mob.voice = rng.below(registry.entries.len() as i32) as u8;
                }
            }
            "minecraft:axolotl" => {
                if index == 0 {
                    mob.variant = rng.below(4) as u8;
                }
                self.school.join(mob, index, rng);
            }
            _ if matches!(
                mob.ty.natural_spawn,
                Some(NaturalSpawn::Animal { .. } | NaturalSpawn::Ocelot)
            ) || mob.ty.hooks.mount.is_some()
                || mob.ty.hooks.swimmer.is_some_and(|s| s.jet) =>
            {
                if let Some(voice) = &mob.ty.voice
                    && let Some(registry) = glowberry_data::SyncedRegistry::get(voice.registry)
                {
                    rng.below(1);
                    mob.voice = rng.below(registry.entries.len() as i32) as u8;
                }
                if name == "minecraft:sheep" {
                    vanilla::sheep_colour(mob, biome, rng);
                } else {
                    initialise(mob);
                }
                self.animal(mob, index, rng);
                if mob.ty.hooks.mount.is_some() {
                    mounts::start_pose(mob, terrain.game_time());
                }
            }
            _ if !undead && name != "minecraft:tropical_fish" => initialise(mob),
            _ => {}
        }
        shared_traits(mob, rng);
        if undead {
            let factor = factor();
            pickup(mob, rng, factor);
            if index == 0 {
                self.baby = rng.next_f32() < baby_chance;
            }
            if self.baby {
                mob.set_age(BABY_AGE);
                partner = jockeys::roll(kind, true, rng);
            }
            undead_gear(mob, hard, factor, rng);
            // The follow modifier uses the individual's stream, independently
            // of the level draws for armour and the pack's baby roll.
            let mut traits = CarverRandom::new(mob.uuid.as_u128() as i64);
            let mut reinforcements = if name == nether::ZOMBIFIED {
                0.
            } else {
                traits.next_f64() * 0.1
            };
            let resistance = traits.next_f64() * 0.05;
            let extra = traits.next_f64() * 1.5 * f64::from(factor);
            if extra > 1. {
                mob.follow_bonus += (1. + mob.follow_bonus) * extra;
            }
            if traits.next_f32() < 0.05 * factor {
                mob.flags.set_breaks_doors(true);
                reinforcements += 0.5 + 0.25 * traits.next_f64();
                mob.set_attribute(
                    "minecraft:max_health",
                    f64::from(mob.ty.max_health) * (2. + 3. * traits.next_f64()),
                );
                mob.health = mob.max_health();
            }
            mob.data = Some(Box::new(zombie::SpawnBonuses {
                reinforcements,
                resistance,
            }));
            if name == zombie::INFECTED {
                zombie::settle_infected(mob, biome, |n| individual.below(n as i32) as usize);
            }
        } else {
            match name {
                "minecraft:skeleton" | "minecraft:bogged" | "minecraft:stray"
                | "minecraft:parched" => {
                    let factor = factor();
                    armour(mob, rng, hard, factor);
                    enchant(mob, rng, factor);
                    pickup(mob, rng, factor);
                }
                "minecraft:vindicator" => enchant(mob, rng, factor()),
                "minecraft:cat" => {
                    let full = terrain.day_time().div_euclid(24000).rem_euclid(8) == 0;
                    let variants =
                        glowberry_data::SyncedRegistry::get("minecraft:cat_variant").unwrap();
                    let mut choices = variants
                        .entries
                        .iter()
                        .enumerate()
                        .filter(|(_, id)| full || **id != "minecraft:all_black");
                    let count = choices.clone().count();
                    mob.variant = choices.nth(rng.below(count as i32) as usize).unwrap().0 as u8;
                    mob.voice = rng.below(2) as u8;
                }
                "minecraft:wither_skeleton" => pickup(mob, rng, factor()),
                "minecraft:slime" | "minecraft:magma_cube" => cube::roll_size(mob, factor(), rng),
                "minecraft:spider" => {
                    partner = jockeys::roll(kind, false, rng);
                }
                _ if mob.ty.hooks.swimmer.is_some() && name != "minecraft:axolotl" => {
                    if name == "minecraft:tropical_fish" {
                        self.solitary = self.school.live_pattern(mob, rng);
                    }
                    self.school.join(mob, index, rng);
                }
                _ => {}
            }
        }
        partner
    }
}
