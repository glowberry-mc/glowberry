//! Mobs a structure spawns as it is placed.
//!
//! Vanilla makes such a mob up from the level's own random, so which
//! drowned holds a trident or rides a zombie nautilus follows from the
//! seed. `tools/structure-probe`'s `spawn` command recorded those draws and
//! what the mob saved for 8,000 drowned, and the order here fits them all.
//!
//! The follow range bonus comes from the level. Other bonuses can use
//! the mob's own unseeded random. A mob picks up loot or breaks
//! doors more readily the longer its chunk has been lived in, which is
//! never, for a chunk being made: only Hard difficulty can let it happen
//! there, and Glowberry spawns the mob as Normal would.

use glowberry_data::tags;
use glowberry_nbt::{Compound, Tag};
use glowberry_terrain::random::{Rng, Xoroshiro};

use crate::World;

/// Whether a template's entity is one peaceful difficulty keeps out: the
/// igloo's zombie villager, and a bastion's hoglins and piglin brutes.
/// Its piglins stay, as peaceful bastions placed by the probe showed.
pub fn hostile(id: &str) -> bool {
    matches!(
        id,
        "minecraft:zombie_villager" | "minecraft:hoglin" | "minecraft:piglin_brute"
    )
}

const LEFT_HANDED: f32 = 0.05;
const BABY: f32 = 0.05;
/// A baby looks for a chicken to ride this often, and failing that brings
/// one of its own as often again.
const JOCKEY: f32 = 0.05;
const ARMED: f32 = 0.9;
const SHELL: f32 = 0.03;
const MOUNTED: f32 = 0.5;

/// The level supplies two draws for the follow range, then the hand.
/// Keep the exact scale observed in the saved double, including its last bit.
fn body(random: &mut Xoroshiro, id: &str, [x, y, z]: [i32; 3], range: f64) -> Compound {
    let bonus = (random.next_double() - random.next_double()) * 0.114_850_000_000_000_01;
    let modifier = Compound::new()
        .with("id", "minecraft:random_spawn_bonus")
        .with("amount", bonus)
        .with("operation", "add_multiplied_base");
    let follow = Compound::new()
        .with("id", "minecraft:follow_range")
        .with("base", range)
        .with("modifiers", vec![Tag::compound(modifier)]);
    let at = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
    Compound::new()
        .with("id", id)
        .with("Pos", Tag::list(at.map(Tag::from).to_vec()))
        .with(
            "Rotation",
            Tag::list(vec![Tag::from(0.0f32), Tag::from(0.0f32)]),
        )
        .with("LeftHanded", random.next_float() < LEFT_HANDED)
        .with("attributes", vec![Tag::compound(follow)])
}

pub(crate) fn elder_guardian(world: &mut impl World, pos: [i32; 3]) {
    if !world.peaceful() {
        let guardian = body(world.random(), "minecraft:elder_guardian", pos, 16.0);
        world.add_entity(
            guardian
                .with("Health", 80.0f32)
                .with("PersistenceRequired", true),
        );
    }
}

pub(crate) fn mansion_mob(world: &mut impl World, pos: [i32; 3], id: &'static str) {
    let allay = id == "minecraft:allay";
    if !allay && world.peaceful() {
        return;
    }
    let mob = body(world.random(), id, pos, if allay { 16.0 } else { 12.0 });
    if id == "minecraft:vindicator" {
        // Whether it can pick up equipment, which fresh chunks have no chance of.
        world.random().next_float();
    }
    let mob = mob
        .with("Motion", vec![Tag::Double(0.0); 3])
        .with("Health", if allay { 20.0f32 } else { 24.0f32 })
        .with("PersistenceRequired", true);
    let mob = match id {
        "minecraft:vindicator" => mob.with("CanJoinRaid", true).with(
            "equipment",
            Compound::new().with("mainhand", item("minecraft:iron_axe")),
        ),
        "minecraft:evoker" => mob.with("CanJoinRaid", true),
        _ => mob,
    };
    world.add_entity(mob);
}

/// The drowned an ocean ruin spawns at `pos`, as the entity to add: the
/// drowned itself, or what it rides with the drowned on its back. `None`
/// on peaceful, where vanilla spawns nothing and draws nothing.
pub fn drowned(world: &mut impl World, pos: [i32; 3]) -> Option<Compound> {
    if world.peaceful() {
        return None;
    }
    let biome = world.biome(pos[0], pos[1], pos[2]);
    let random = world.random();
    let drowned = body(random, "minecraft:drowned", pos, 35.0);
    // Whether it may pick up loot: never, in a chunk nobody has lived in.
    random.next_float();
    let baby = random.next_float() < BABY;
    let mut chicken = None;
    if baby && random.next_float() >= JOCKEY && random.next_float() < JOCKEY {
        // Each variant is one choice among those its biome allows.
        let variant = if tags::worldgen_biome::SPAWNS_COLD_VARIANT_FARM_ANIMALS.contains(biome) {
            "minecraft:cold"
        } else if tags::worldgen_biome::SPAWNS_WARM_VARIANT_FARM_ANIMALS.contains(biome) {
            "minecraft:warm"
        } else {
            "minecraft:temperate"
        };
        random.next_int_below(1);
        let sound = ["minecraft:classic", "minecraft:picky"][random.next_int_below(2) as usize];
        chicken = Some(
            body(random, "minecraft:chicken", pos, 16.0)
                .with("IsChickenJockey", true)
                .with("variant", variant)
                .with("sound_variant", sound),
        );
    }
    // Whether it may break doors, as with loot.
    random.next_float();
    let mut equipment = Compound::new();
    let mut trident = false;
    if random.next_float() > ARMED {
        trident = random.next_int_below(16) < 10;
        let held = if trident {
            "minecraft:trident"
        } else {
            "minecraft:fishing_rod"
        };
        equipment.insert("mainhand", item(held));
        // Whether what it holds is enchanted, as with loot.
        random.next_float();
    }
    if random.next_float() < SHELL {
        equipment.insert("offhand", item("minecraft:nautilus_shell"));
    }
    let mut drowned = drowned
        .with("PersistenceRequired", true)
        .with("IsBaby", baby);
    if !equipment.is_empty() {
        drowned.insert("equipment", equipment);
    }
    if let Some(chicken) = chicken {
        // A baby with a trident still draws for a nautilus it can't ride.
        if trident {
            random.next_float();
        }
        return Some(chicken.with("Passengers", Tag::list(vec![Tag::from(drowned)])));
    }
    if trident && random.next_float() < MOUNTED && !baby {
        let variant = if tags::worldgen_biome::SPAWNS_CORAL_VARIANT_ZOMBIE_NAUTILUS.contains(biome)
        {
            "minecraft:warm"
        } else {
            "minecraft:temperate"
        };
        random.next_int_below(1);
        let cooldown = 2400 + random.next_int_below(1201);
        let memories = Compound::new().with(
            "minecraft:attack_target_cooldown",
            Compound::new().with("value", cooldown),
        );
        return Some(
            body(random, "minecraft:zombie_nautilus", pos, 16.0)
                .with("PersistenceRequired", true)
                .with("variant", variant)
                .with("Brain", Compound::new().with("memories", memories))
                .with("Passengers", Tag::list(vec![Tag::from(drowned)])),
        );
    }
    Some(drowned)
}

fn item(id: &str) -> Compound {
    Compound::new().with("id", id).with("count", 1i32)
}
