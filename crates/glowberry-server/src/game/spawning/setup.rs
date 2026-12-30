//! The walk and live group setup draw from the same level stream. Chunk
//! population has its own random and does not go through this path.
use super::*;
use crate::entity::mob::block_at;
use crate::entity::{
    Slot,
    mob::vanilla::{self, illager, mounts, nether, zombie},
    riding::Jockey,
};
use crate::world::World;
use glowberry_data::{SyncedRegistry, spawns::Spot};

#[derive(Default)]
pub(super) struct Group {
    coat: Option<u8>,
    baby: bool,
    spider_effect: Option<crate::effects::EffectId>,
    school: aquatic::Group,
    pub(super) solitary: bool,
    pub(super) origin: super::Origin,
}

fn pickup(mob: &mut Mob, rng: &mut CarverRandom, factor: f32) {
    mob.flags.set_pickup(rng.next_f32() < 0.55 * factor);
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
        // Both turn after equipment and jockey rolls. Only siege headings
        // repeat with a fixed level seed.
        if matches!(self.origin, Origin::Reinforcement | Origin::Siege) {
            mob.yaw = if self.origin == Origin::Siege {
                rng.next_f32()
            } else {
                individual.next_f32()
            } * 360.;
            mob.head_yaw = mob.yaw;
            mob.sync.angles = [mob.yaw, mob.pitch, mob.head_yaw]
                .map(glowberry_protocol::packets::play::pack_angle);
        }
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
            mob.roll_spawn_traits(rng);
        }
        if self.origin == super::Origin::Natural
            && let Some(Jockey::Group(group)) = kind
            && group
                .requires
                .is_none_or(|item| mob.equipment("mainhand").item().name() == item)
            && group.has_room(world.terrain, mob.pos)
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
            _ => mob.ty.hooks.young_chance,
        };
        Self::age(mob, index, rng, chance);
    }

    fn age(mob: &mut Mob, index: u8, rng: &mut CarverRandom, chance: f32) {
        if index > 0 && rng.next_f32() <= chance && chance > 0. {
            mob.set_age(mob.ty.hooks.baby_age);
            if let Some(born) = mob.ty.hooks.born {
                born(mob);
            }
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
        let at = block_at(mob.pos);
        let settle = |mob: &mut Mob, rng: &mut CarverRandom| {
            terrain.with_spot([at.x, at.y, at.z], |spot| {
                let spot = Spot { biome, ..*spot };
                let mut drew = false;
                mob.settle_look(&spot, |count| {
                    drew = true;
                    rng.below(count as i32) as u32
                });
                // Even a hut cat with only one possible coat draws a number.
                if !drew && name == vanilla::companions::CAT {
                    rng.below(1);
                }
            });
        };
        // A cat's look is drawn after its gear.
        if name != vanilla::companions::CAT {
            settle(mob, rng);
        }
        let mut initialise = |mob: &mut Mob| {
            if let Some(hook) = mob.ty.hooks.generated {
                hook(mob, biome, difficulty, individual);
            }
        };
        if matches!(kind, Some(Jockey::ZombieHorse | Jockey::Strider)) {
            // A zombie horse from an egg or spawner comes without its rider.
            let alone =
                self.origin != super::Origin::Natural && matches!(kind, Some(Jockey::ZombieHorse));
            return (!alone).then(|| jockeys::roll(kind, false, rng)).flatten();
        }
        if let Some(waits) = mob.ty.hooks.first_waits {
            waits(mob, rng);
        }
        match name {
            "minecraft:cave_spider" => {
                initialise(mob);
                return None;
            }
            _ if mob.ty.hooks.group_age_roll => {
                Self::age(mob, index, rng, mob.ty.hooks.young_chance)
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
            _ if let Some(litter) = mob.ty.hooks.natural_litter => {
                litter(mob, biome, &mut self.coat, rng);
                // A spawner's mob is read from data, which says it picks up nothing.
                if self.origin == super::Origin::Spawner {
                    mob.flags.set_pickup(false);
                }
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
                || matches!(mob.ty.natural_spawn, Some(NaturalSpawn::Water(_)))
                    && mob.ty.hooks.young_chance > 0. =>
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
        mob.roll_spawn_traits(rng);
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
            zombie::SpawnBonuses::apply(mob, factor);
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
                    settle(mob, rng);
                    if let Some(voice) = &mob.ty.voice
                        && let Some(registry) = SyncedRegistry::get(voice.registry)
                    {
                        mob.voice = rng.below(registry.entries.len() as i32) as u8;
                    }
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
