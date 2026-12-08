//! Mobs a structure spawns as it is placed.
//!
//! Vanilla makes such a mob up from the level's own random, so which
//! drowned holds a trident or rides a zombie nautilus follows from the
//! seed. `tools/structure-probe`'s `spawn` command recorded those draws and
//! what the mob saved for 8,000 drowned, and the order here fits them all.
//!
//! Two things are left out. The bonuses a mob's attributes get come partly
//! from a random of its own that no seed reaches, so none of them is saved
//! and vanilla loads the mob without. And a mob picks up loot or breaks
//! doors more readily the longer its chunk has been lived in, which is
//! never, for a chunk being made: only Hard difficulty can let it happen
//! there, and PatinaMC spawns the mob as Normal would.

use patinamc_nbt::{Compound, Tag};
use patinamc_terrain::random::{Rng, Xoroshiro};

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

fn in_tag(biome: u16, tag: &str) -> bool {
    patinamc_data::tag("minecraft:worldgen/biome", tag)
        .is_some_and(|ids| ids.binary_search(&u32::from(biome)).is_ok())
}

/// What every mob draws first: two for its follow range and one for the
/// hand it favours.
fn handedness(random: &mut Xoroshiro) -> bool {
    random.next_double();
    random.next_double();
    random.next_float() < LEFT_HANDED
}

fn body(id: &str, [x, y, z]: [i32; 3], left_handed: bool) -> Compound {
    let at = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
    Compound::new()
        .with("id", id)
        .with("Pos", Tag::list(at.map(Tag::from).to_vec()))
        .with(
            "Rotation",
            Tag::list(vec![Tag::from(0.0f32), Tag::from(0.0f32)]),
        )
        .with("LeftHanded", left_handed)
}

pub(crate) fn elder_guardian(world: &mut impl World, pos: [i32; 3]) {
    if !world.peaceful() {
        let left_handed = handedness(world.random());
        world.add_entity(
            body("minecraft:elder_guardian", pos, left_handed)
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
    let left_handed = handedness(world.random());
    if id == "minecraft:vindicator" {
        // Whether it can pick up equipment, which fresh chunks have no chance of.
        world.random().next_float();
    }
    let mob = body(id, pos, left_handed)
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
    let left_handed = handedness(random);
    // Whether it may pick up loot: never, in a chunk nobody has lived in.
    random.next_float();
    let baby = random.next_float() < BABY;
    let mut chicken = None;
    if baby && random.next_float() >= JOCKEY && random.next_float() < JOCKEY {
        // Each variant is one choice among those its biome allows.
        let variant = if in_tag(biome, "minecraft:spawns_cold_variant_farm_animals") {
            "minecraft:cold"
        } else if in_tag(biome, "minecraft:spawns_warm_variant_farm_animals") {
            "minecraft:warm"
        } else {
            "minecraft:temperate"
        };
        random.next_int_below(1);
        let sound = ["minecraft:classic", "minecraft:picky"][random.next_int_below(2) as usize];
        let left_handed = handedness(random);
        chicken = Some(
            body("minecraft:chicken", pos, left_handed)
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
    let mut drowned = body("minecraft:drowned", pos, left_handed)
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
        let variant = if in_tag(biome, "minecraft:spawns_coral_variant_zombie_nautilus") {
            "minecraft:warm"
        } else {
            "minecraft:temperate"
        };
        random.next_int_below(1);
        let cooldown = 2400 + random.next_int_below(1201);
        let left_handed = handedness(random);
        let memories = Compound::new().with(
            "minecraft:attack_target_cooldown",
            Compound::new().with("value", cooldown),
        );
        return Some(
            body("minecraft:zombie_nautilus", pos, left_handed)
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
