//! Saved entities of every type, with random fields, against what went in.
use std::collections::HashMap;

use glowberry_anvil::EntityChunk;
use glowberry_data::WORLD_VERSION;

use super::*;
use crate::{
    checks::{Checked, compare},
    rng::Rng,
};

/// Everything saved with a chunk that isn't a mob.
const OTHERS: [&str; 45] = [
    "minecraft:item",
    "minecraft:experience_orb",
    "minecraft:arrow",
    "minecraft:spectral_arrow",
    "minecraft:trident",
    "minecraft:falling_block",
    "minecraft:tnt",
    "minecraft:small_fireball",
    "minecraft:fireball",
    "minecraft:wither_skull",
    "minecraft:snowball",
    "minecraft:egg",
    "minecraft:experience_bottle",
    "minecraft:ender_pearl",
    "minecraft:splash_potion",
    "minecraft:lingering_potion",
    "minecraft:firework_rocket",
    "minecraft:wind_charge",
    "minecraft:breeze_wind_charge",
    "minecraft:llama_spit",
    "minecraft:area_effect_cloud",
    "minecraft:end_crystal",
    "minecraft:painting",
    "minecraft:item_frame",
    "minecraft:glow_item_frame",
    "minecraft:eye_of_ender",
    "minecraft:ominous_item_spawner",
    "minecraft:evoker_fangs",
    "minecraft:armor_stand",
    "minecraft:cushion",
    "minecraft:block_display",
    "minecraft:item_display",
    "minecraft:text_display",
    "minecraft:interaction",
    "minecraft:marker",
    "minecraft:oak_boat",
    "minecraft:oak_chest_boat",
    "minecraft:minecart",
    "minecraft:chest_minecart",
    "minecraft:hopper_minecart",
    "minecraft:furnace_minecart",
    "minecraft:tnt_minecart",
    "minecraft:command_block_minecart",
    "minecraft:spawner_minecart",
    "minecraft:bamboo_raft",
];
/// Fields a new entity goes without.
const COMMON: [&str; 16] = [
    "CustomName",
    "CustomNameVisible",
    "Glowing",
    "HasVisualFire",
    "InLove",
    "LeftHanded",
    "NoAI",
    "NoGravity",
    "Owner",
    "Silent",
    "Tags",
    "TicksFrozen",
    "data",
    "equipment",
    "leash",
    "CanBreakDoors",
];

#[derive(Clone, Debug)]
enum Step {
    Be(&'static str),
    /// Another value for one of the fields it saves to begin with.
    Turn {
        which: usize,
        seed: u64,
    },
    Give(&'static str),
    Unknown(String, Tag),
    Drop(usize),
    Carry(&'static str),
}

fn draw(rng: &mut Rng, kinds: &[&'static str]) -> Vec<Step> {
    let kind = |rng: &mut Rng| kinds[rng.below(kinds.len() as u32) as usize];
    let mut steps = vec![Step::Be(kind(rng))];
    for i in 0..rng.below(8) {
        steps.push(match rng.below(9) {
            0..4 => Step::Turn {
                which: rng.below(64) as usize,
                seed: rng.next_u64(),
            },
            4 | 5 => Step::Give(COMMON[rng.below(COMMON.len() as u32) as usize]),
            6 => Step::Unknown(format!("example:field_{i}"), unknown(rng, 0)),
            7 => Step::Drop(rng.below(64) as usize),
            _ => Step::Carry(kind(rng)),
        });
    }
    steps
}

fn unknown(rng: &mut Rng, depth: u32) -> Tag {
    match rng.below(if depth < 3 { 12 } else { 8 }) {
        0 => Tag::Byte(rng.next_u64() as i8),
        1 => Tag::Short(rng.next_u64() as i16),
        2 => Tag::Int(rng.next_u64() as i32),
        3 => Tag::Long(rng.next_u64() as i64),
        4 => Tag::Float(rng.next_f32()),
        5 => Tag::Double(rng.next_f64()),
        6 => Tag::string("caf\u{e9} \u{1f980}\0"),
        7 => Tag::int_array([1, -2, 3]),
        8 | 9 => Tag::list(
            (0..rng.below(3))
                .map(|_| unknown(rng, depth + 1))
                .collect::<Vec<_>>(),
        ),
        _ => (0..rng.below(3))
            .map(|i| (format!("{i}"), unknown(rng, depth + 1)))
            .collect::<Compound>()
            .into(),
    }
}

fn simpler(step: &Step) -> Vec<Step> {
    match step {
        Step::Unknown(key, tag) if *tag != Tag::Byte(1) => {
            vec![Step::Unknown(key.clone(), Tag::Byte(1))]
        }
        _ => Vec::new(),
    }
}

/// Another plausible value of the same type, if it is a plain one.
fn turned(key: &str, tag: &Tag, rng: &mut Rng) -> Option<Tag> {
    Some(match tag {
        Tag::Byte(_) => Tag::Byte(rng.below(2) as i8),
        Tag::Short(_) => Tag::Short(rng.below(10) as i16),
        Tag::Int(_) => Tag::Int(rng.below(20) as i32),
        Tag::Long(_) => Tag::Long(rng.below(20).into()),
        Tag::Float(_) => Tag::Float(rng.next_f32()),
        Tag::Double(_) => Tag::Double(rng.next_f64()),
        Tag::List(_) if key == "Motion" => {
            Tag::list([(); 3].map(|()| Tag::Double(rng.next_f64())).to_vec())
        }
        _ => return None,
    })
}

fn given(key: &str) -> Tag {
    match key {
        "CustomName" => Tag::string("Name"),
        "Tags" => Tag::list(vec![Tag::string("a"), Tag::string("b")]),
        "Owner" => Tag::int_array([1, 2, 3, 4]),
        "leash" => Compound::new()
            .with("UUID", Tag::int_array([1, 2, 3, 4]))
            .into(),
        "data" => Compound::new().with("a", 1).into(),
        "TicksFrozen" | "InLove" => Tag::Int(7),
        "equipment" => {
            let hat = Compound::new()
                .with("id", "minecraft:iron_helmet")
                .with("count", 1);
            Compound::new().with("head", hat).into()
        }
        _ => Tag::Byte(1),
    }
}

/// Whether an entity saves `key` its own way, whatever it was loaded with.
fn settles(mobs: &MobRegistry, kind: &str, key: &str) -> bool {
    match key {
        // Out of range, for most of what the test comes up with.
        "Count" | "DragonPhase" | "PuffState" | "RabbitType" | "Strength" | "Variant" => true,
        // Each shares a counter with the countdown that comes after it.
        "FreezingTime" | "InWaterTime" => true,
        // Even before its first tick a shulker saves zero motion.
        "Motion" if kind == "minecraft:shulker" => true,
        // Those that hang on a block are placed by it. Others never rest.
        "Motion" | "OnGround" | "Pos" | "Rotation" => mobs.names().all(|mob| mob != kind),
        _ => match kind {
            // The one entity that drops what it doesn't know, as in vanilla,
            // and it isn't a mob. It always saves three as nought: gliding,
            // being hurt and a mace's grace.
            "minecraft:armor_stand" => {
                key.starts_with("example:")
                    || matches!(
                        key,
                        "CanBreakDoors"
                            | "FallFlying"
                            | "HurtTime"
                            | "InLove"
                            | "LeftHanded"
                            | "NoAI"
                            | "Owner"
                            | "Passengers"
                            | "current_impulse_context_reset_grace_time"
                            | "leash"
                    )
            }
            "minecraft:allay" => key == "CanPickUpLoot",
            "minecraft:camel" => key == "Tame",
            "minecraft:marker" => key == "Passengers",
            "minecraft:nautilus" => key == "Sitting",
            "minecraft:tadpole" => key == "FromBucket",
            "minecraft:vex" => key == "NoGravity",
            "minecraft:villager" => key == "VillagerDataFinalized",
            _ => false,
        },
    }
}

/// Whether everything an entity was loaded with was saved again.
fn kept(mobs: &MobRegistry, loaded: &Compound, saved: &Compound) -> Checked {
    let kind = loaded.str("id").unwrap_or_default();
    for (key, tag) in loaded.iter() {
        let now = saved.get(key);
        // Flags and clocks at nought may be left out.
        let nought = now.is_none() && tag.as_int() == Some(0);
        if now == Some(tag) || nought || settles(mobs, kind, key) {
            continue;
        }
        if let (Tag::List(riders), "Passengers", Some(Tag::List(now))) = (tag, key, now)
            && riders.len() == now.len()
        {
            for (rider, now) in riders.iter().zip(now.iter()) {
                kept(
                    mobs,
                    rider.as_compound().unwrap(),
                    now.as_compound().unwrap(),
                )?;
            }
            continue;
        }
        return Err(format!("{kind} lost {key}: {tag:?} was saved as {now:?}"));
    }
    Ok(())
}

/// Saves what a chunk of entities would hold, and reads it back.
fn through_bytes(nbt: Compound) -> Result<Compound, String> {
    let chunk = EntityChunk {
        data_version: WORLD_VERSION,
        position: [0, 0],
        entities: vec![nbt],
        extra: Compound::new(),
    };
    let bytes = chunk.to_bytes().map_err(|error| error.to_string())?;
    let mut chunk = EntityChunk::from_bytes(&bytes).map_err(|error| error.to_string())?;
    Ok(chunk.entities.remove(0))
}

struct Saver {
    mobs: MobRegistry,
    /// Each type as it is saved when new.
    plain: HashMap<&'static str, Compound>,
}

impl Saver {
    fn plain(&mut self, kind: &'static str) -> Compound {
        let new = || {
            let mut nbt = Compound::new();
            if kind == "minecraft:item" {
                let stack = Compound::new()
                    .with("id", "minecraft:stone")
                    .with("count", 1);
                nbt.insert("Item", stack);
            }
            let entity = summoned(kind, [0.5, 64.0, 0.5], 7, &mut nbt, &self.mobs);
            entity
                .unwrap_or_else(|| panic!("no {kind}"))
                .into_nbt()
                .unwrap()
        };
        self.plain.entry(kind).or_insert_with(new).clone()
    }

    fn rewrite(&self, nbt: &Compound) -> Result<Compound, String> {
        let nbt = through_bytes(nbt.clone())?;
        StoredEntity::read_counting(nbt, &self.mobs, &mut Counts::default())
            .and_then(StoredEntity::into_nbt)
            .map_err(|error| error.to_string())
    }

    fn run(&mut self, steps: &[Step]) -> Checked {
        let mut kind = None;
        let mut nbt = Compound::new();
        for step in steps {
            let field = |which: usize| {
                let keys = nbt.iter().map(|(key, _)| key);
                let mut keys: Vec<_> = keys
                    .filter(|key| !["id", "UUID", "Pos", "Rotation"].contains(key))
                    .filter(|key| !key.starts_with("example:"))
                    .collect();
                keys.sort_unstable();
                (!keys.is_empty()).then(|| keys[which % keys.len()].to_owned())
            };
            match step {
                Step::Be(new) => {
                    kind = Some(*new);
                    nbt = self.plain(new);
                }
                _ if kind.is_none() => return Ok(()),
                Step::Turn { which, seed } => {
                    if let Some(key) = field(*which)
                        && let Some(tag) =
                            turned(&key, nbt.get(&key).unwrap(), &mut Rng::seeded(*seed))
                    {
                        nbt.insert(key, tag);
                    }
                }
                Step::Give(key) => {
                    nbt.insert(*key, given(key));
                }
                Step::Unknown(key, tag) => {
                    nbt.insert(key.as_str(), tag.clone());
                }
                Step::Drop(which) => {
                    if let Some(key) = field(*which)
                        // A villager only goes without the second before it
                        // is in the world.
                        && !["Motion", "VillagerData"].contains(&key.as_str())
                    {
                        nbt.remove(&key);
                    }
                }
                Step::Carry(rider) => {
                    let rider = self.plain(rider);
                    nbt.insert("Passengers", vec![Tag::compound(rider)]);
                }
            }
        }
        let once = self.rewrite(&nbt)?;
        let twice = self.rewrite(&once)?;
        for (key, tag) in once.iter() {
            if twice.get(key) != Some(tag) {
                let again = twice.get(key);
                return Err(format!("{key} was saved as {tag:?}, then as {again:?}"));
            }
        }
        if let Some((key, tag)) = twice.iter().find(|(key, _)| !once.contains(key)) {
            return Err(format!("{key} came from nowhere as {tag:?}"));
        }
        kept(&self.mobs, &nbt, &once)
    }
}

#[test]
fn entities_save_what_they_were_loaded_with() {
    let mobs = MobRegistry::vanilla();
    let kinds: Vec<_> = mobs.names().chain(OTHERS).collect();
    let mut saver = Saver {
        mobs,
        plain: HashMap::new(),
    };
    compare(
        0..3000,
        |rng| draw(rng, &kinds),
        simpler,
        |steps| saver.run(steps),
    );
}
