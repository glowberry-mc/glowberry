//! Vanilla 26.3's entity NBT. Unknown entity types, including their passenger
//! trees, stay encoded between the IO thread's read and write.

use std::sync::Arc;

use patinamc_nbt::{Compound, Limits, Tag};
use patinamc_protocol::item::ItemStack;

use super::{
    item::{DroppedItem, SyncState},
    orb::Orb,
};

const ITEM: &str = "minecraft:item";
const ORB: &str = "minecraft:experience_orb";

#[derive(Clone)]
pub struct SavedFields {
    health: i16,
    pub no_gravity: bool,
    extra: Option<Arc<Compound>>,
}

impl Default for SavedFields {
    fn default() -> Self {
        Self {
            health: 5,
            no_gravity: false,
            extra: None,
        }
    }
}

pub enum StoredEntity {
    Item(DroppedItem),
    Orb(Orb),
    Raw(Arc<[u8]>),
}

impl StoredEntity {
    pub fn read(nbt: Compound) -> patinamc_anvil::Result<Self> {
        // Until we simulate riding, keep these roots and their passengers intact.
        let kind = nbt.str("id");
        if matches!(kind, Some(ITEM | ORB))
            && !nbt.contains("Passengers")
            && let Some(base) = Base::read(&nbt)
        {
            match kind {
                Some(ITEM) => {
                    if let Some(item) = read_item(&nbt, base) {
                        return Ok(Self::Item(item));
                    }
                }
                Some(ORB) => return Ok(Self::Orb(read_orb(&nbt, base))),
                _ => {}
            }
        }
        let encoded = patinamc_nbt::to_disk_bytes("", &Tag::compound(nbt))?;
        Ok(Self::Raw(encoded.into()))
    }

    pub fn into_nbt(self) -> patinamc_anvil::Result<Compound> {
        match self {
            Self::Item(item) => Ok(write_item(item)),
            Self::Orb(orb) => Ok(write_orb(orb)),
            Self::Raw(bytes) => Ok(patinamc_nbt::read_disk_compound_slice(
                &mut &bytes[..],
                Limits::unlimited(),
            )?),
        }
    }
}

struct Base {
    uuid: u128,
    pos: [f64; 3],
    velocity: [f64; 3],
    rotation: [f32; 2],
    on_ground: bool,
}

impl Base {
    fn read(nbt: &Compound) -> Option<Self> {
        let pos = doubles(nbt, "Pos")?;
        if !pos.into_iter().all(f64::is_finite) {
            return None;
        }
        let velocity = doubles(nbt, "Motion")?.map(|v| {
            if v.is_finite() && v.abs() <= 10.0 {
                v
            } else {
                0.0
            }
        });
        let &[Tag::Float(yaw), Tag::Float(pitch)] = nbt.list("Rotation")? else {
            return None;
        };
        if !yaw.is_finite() || !pitch.is_finite() {
            return None;
        }
        Some(Self {
            uuid: read_uuid(nbt, "UUID")?,
            pos,
            velocity,
            rotation: [yaw, pitch],
            on_ground: nbt.bool("OnGround").unwrap_or(false),
        })
    }

    fn write(self, kind: &str, saved: SavedFields) -> Compound {
        let mut nbt = Compound::new()
            .with("id", kind)
            .with("UUID", uuid_words(self.uuid))
            .with("Pos", self.pos.map(Tag::Double).to_vec())
            .with("Motion", self.velocity.map(Tag::Double).to_vec())
            .with("Rotation", self.rotation.map(Tag::Float).to_vec())
            .with("fall_distance", 0.0_f64)
            .with("Fire", 0_i16)
            .with("Air", 300_i16)
            .with("OnGround", self.on_ground)
            .with("Invulnerable", false)
            .with("PortalCooldown", 0_i32)
            .with("Health", saved.health);
        if saved.no_gravity {
            nbt.insert("NoGravity", true);
        }
        if let Some(extra) = saved.extra {
            for (key, value) in extra.iter() {
                nbt.insert(key, value.clone());
            }
        }
        nbt
    }
}

impl SavedFields {
    fn read(nbt: &Compound, specific: &[&str], item_extra: Option<Compound>) -> Self {
        let mut extra = Compound::new();
        for (key, tag) in nbt.iter() {
            let covered = match (key, tag) {
                (
                    "id" | "UUID" | "Pos" | "Motion" | "Rotation" | "OnGround" | "Health" | "Age"
                    | "NoGravity",
                    _,
                )
                | ("Air", Tag::Short(300))
                | ("Fire", Tag::Short(0))
                | ("Invulnerable", Tag::Byte(0))
                | ("PortalCooldown", Tag::Int(0))
                | ("fall_distance", Tag::Double(0.0)) => true,
                _ => specific.contains(&key),
            };
            if !covered {
                extra.insert(key, tag.clone());
            }
        }
        if let Some(item_extra) = item_extra
            && !item_extra.is_empty()
        {
            extra.insert("Item", item_extra);
        }
        Self {
            health: nbt.short("Health").unwrap_or(5),
            no_gravity: nbt.bool("NoGravity").unwrap_or(false),
            extra: (!extra.is_empty()).then(|| Arc::new(extra)),
        }
    }
}

fn read_item(nbt: &Compound, base: Base) -> Option<DroppedItem> {
    let item = nbt.compound("Item")?;
    let stack = ItemStack::from_nbt(item).ok()?;
    let item_extra = item
        .iter()
        .filter(|(key, _)| !matches!(*key, "id" | "count" | "components"))
        .map(|(key, tag)| (key, tag.clone()))
        .collect();
    Some(DroppedItem {
        id: 0, // Assigned on the game thread when the chunk arrives.
        uuid: base.uuid,
        pos: base.pos,
        vel: base.velocity,
        yaw: base.rotation[0],
        pitch: base.rotation[1],
        stack,
        age: nbt.short("Age").unwrap_or(0),
        pickup_delay: nbt.short("PickupDelay").unwrap_or(0),
        on_ground: base.on_ground,
        ticks: 0,
        thrower: read_uuid(nbt, "Thrower"),
        owner: read_uuid(nbt, "Owner"),
        removed: false,
        sync: SyncState {
            base: base.pos,
            velocity: base.velocity,
            on_ground: base.on_ground,
            ..SyncState::default()
        },
        saved: SavedFields::read(
            nbt,
            &["Item", "PickupDelay", "Owner", "Thrower"],
            Some(item_extra),
        ),
    })
}

fn write_item(item: DroppedItem) -> Compound {
    let mut nbt = Base {
        uuid: item.uuid,
        pos: item.pos,
        velocity: item.vel,
        rotation: [item.yaw, item.pitch],
        on_ground: item.on_ground,
    }
    .write(ITEM, item.saved)
    .with("Age", item.age)
    .with("PickupDelay", item.pickup_delay);
    if let Some(owner) = item.owner {
        nbt.insert("Owner", uuid_words(owner));
    }
    if let Some(thrower) = item.thrower {
        nbt.insert("Thrower", uuid_words(thrower));
    }
    if let Some(stack) = item.stack.to_nbt(|component| {
        tracing::warn!(
            component = component.name(),
            "item entity component has no saved form"
        );
    }) {
        let mut saved = nbt
            .remove("Item")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        for (key, tag) in stack {
            saved.insert(key, tag);
        }
        nbt.insert("Item", saved);
    }
    nbt
}

fn read_orb(nbt: &Compound, base: Base) -> Orb {
    Orb {
        id: 0,
        uuid: base.uuid,
        pos: base.pos,
        velocity: base.velocity,
        rotation: base.rotation,
        points: i32::from(nbt.short("Value").unwrap_or(0)),
        count: nbt.int("Count").filter(|&count| count > 0).unwrap_or(1),
        age: nbt.short("Age").unwrap_or(0),
        ticks: 0,
        target: None,
        on_ground: base.on_ground,
        saved: SavedFields::read(nbt, &["Value", "Count"], None),
    }
}

fn write_orb(orb: Orb) -> Compound {
    Base {
        uuid: orb.uuid,
        pos: orb.pos,
        velocity: orb.velocity,
        rotation: orb.rotation,
        on_ground: orb.on_ground,
    }
    .write(ORB, orb.saved)
    .with("Age", orb.age)
    .with("Value", orb.points as i16)
    .with("Count", orb.count)
}

fn doubles(nbt: &Compound, key: &str) -> Option<[f64; 3]> {
    match nbt.list(key)? {
        [Tag::Double(x), Tag::Double(y), Tag::Double(z)] => Some([*x, *y, *z]),
        _ => None,
    }
}

fn read_uuid(nbt: &Compound, key: &str) -> Option<u128> {
    let words: &[i32; 4] = nbt.int_array(key)?.try_into().ok()?;
    Some(
        words
            .iter()
            .fold(0, |uuid, &word| (uuid << 32) | u128::from(word as u32)),
    )
}

fn uuid_words(uuid: u128) -> Vec<i32> {
    [96, 64, 32, 0].map(|shift| (uuid >> shift) as i32).to_vec()
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use patinamc_anvil::{EntityChunk, RegionFile, entities::overworld_folder};

    use super::*;

    #[test]
    fn vanilla_entity_nbt_survives_the_server_codec() {
        let Some(world) = std::env::var_os("PATINAMC_VANILLA_WORLD") else {
            eprintln!("PATINAMC_VANILLA_WORLD is not set, skipping");
            return;
        };
        let dir = overworld_folder(Path::new(&world));
        if !dir.exists() {
            eprintln!("no entity regions in {}, skipping", dir.display());
            return;
        }
        let (mut items, mut orbs, mut raw) = (0, 0, 0);
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "mca") {
                continue;
            }
            let name = path.file_stem().unwrap().to_str().unwrap();
            let mut parts = name
                .split('.')
                .skip(1)
                .map(|part| part.parse::<i32>().unwrap());
            let (rx, rz) = (parts.next().unwrap(), parts.next().unwrap());
            let region = RegionFile::open(&path, false).unwrap().unwrap();
            for i in 0..1024 {
                let (x, z) = (rx * 32 + i % 32, rz * 32 + i / 32);
                let Some(bytes) = region.read(x, z).unwrap() else {
                    continue;
                };
                for nbt in EntityChunk::from_bytes(&bytes).unwrap().entities {
                    let entry = StoredEntity::read(nbt.clone()).unwrap();
                    match &entry {
                        StoredEntity::Item(_) => items += 1,
                        StoredEntity::Orb(_) => orbs += 1,
                        StoredEntity::Raw(_) => raw += 1,
                    }
                    assert_eq!(entry.into_nbt().unwrap(), nbt, "entity in chunk {x} {z}");
                }
            }
        }
        eprintln!("{items} items, {orbs} orbs and {raw} dormant roots matched vanilla NBT");
    }
}
