//! What a command sees of a block entity, and what it may make of one.

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    item::{ComponentType, ItemStack, readable_patterns},
    packets::block::BlockPos,
};

use super::{BlockEntityData, StorageKind};
use crate::game::{beacon_grants, spawner_defaults};

impl crate::world::World {
    /// Includes the defaults of untouched containers that have no allocation.
    pub(crate) fn block_data(&self, pos: BlockPos) -> Option<Compound> {
        let kind = self.block(pos).block().data().block_entity_type()?;
        let empty;
        let data = if let Some(entity) = self.block_entity(pos) {
            &entity.data
        } else {
            empty = BlockEntityData::from_nbt(Box::new(Compound::new().with("id", kind.name())));
            &empty
        };
        Some(data.view_nbt(pos, self.game_time()))
    }
}

impl BlockEntityData {
    /// Everything it holds, with what a save leaves for the reader to fill in.
    pub fn view_nbt(&self, pos: BlockPos, time: i64) -> Compound {
        let mut nbt = self.save_nbt(pos, time);
        for (key, at) in [("x", pos.x), ("y", pos.y), ("z", pos.z)] {
            nbt.insert(key, at);
        }
        nbt.remove("keepPacked");
        if !nbt.contains("components") {
            nbt.insert("components", Compound::new());
        }
        let holds = match self {
            Self::Storage(storage) => storage.kind != StorageKind::ShulkerBox,
            Self::Furnace(_) | Self::Campfire(_) => true,
            _ => false,
        };
        if holds && !nbt.contains("Items") && !nbt.contains("LootTable") {
            nbt.insert("Items", Vec::<Tag>::new());
        }
        if matches!(self, Self::Hive(_)) && !nbt.contains("bees") {
            nbt.insert("bees", Vec::<Tag>::new());
        }
        if nbt.str("id") == Some("minecraft:mob_spawner") {
            spawner_defaults(&mut nbt);
            if !nbt.contains("SpawnPotentials") {
                nbt.insert("SpawnPotentials", Vec::<Tag>::new());
            }
        }
        nbt
    }
}

/// Takes out what a block entity would refuse to keep, so the values beside
/// it survive. What it already held `before` stays, even if nothing here
/// knows what it is.
pub fn tidy(nbt: &mut Compound, before: &Compound) {
    if nbt
        .str("id")
        .and_then(StorageKind::from_id)
        .is_some_and(StorageKind::is_chest)
    {
        // Keep foreign data from disk, but a command cannot add arbitrary
        // fields to a chest. The lock predicate uses a lower-case key.
        *nbt = std::mem::take(nbt)
            .into_iter()
            .filter(|(key, value)| {
                matches!(
                    &**key,
                    "id" | "Items"
                        | "components"
                        | "CustomName"
                        | "lock"
                        | "LootTable"
                        | "LootTableSeed"
                ) || before.get(key) == Some(value)
            })
            .collect();
    }
    let empty = |nbt: &Compound, key: &str| nbt.list(key).is_some_and(<[Tag]>::is_empty);
    let item = |tag: &Tag| {
        tag.as_compound()
            .is_some_and(|item| ItemStack::from_nbt(item).is_ok())
    };
    let mut spoilt: Vec<&str> = vec!["keepPacked"];
    if nbt.str("LootTable").is_none() {
        nbt.remove("LootTableSeed");
    }
    if empty(nbt, "SpawnPotentials") && nbt.str("id") != Some("minecraft:mob_spawner") {
        spoilt.push("SpawnPotentials");
    }
    match (nbt.get("SpawnData"), before.get("SpawnData")) {
        // A spawner goes on with the mob it had.
        (None, Some(kept)) => {
            nbt.insert("SpawnData", kept.clone());
        }
        (Some(data), _) if data.as_compound().is_none() => {
            nbt.remove("SpawnData");
        }
        _ => {}
    }
    // One layer that isn't a pattern spoils them all.
    if !nbt.list("patterns").is_some_and(readable_patterns) {
        spoilt.push("patterns");
    }
    if nbt.get("Book").is_none_or(|book| !item(book)) {
        spoilt.extend(["Book", "Page"]);
    }
    for key in ["primary_effect", "secondary_effect"] {
        if !nbt.str(key).is_some_and(beacon_grants) {
            spoilt.push(key);
        }
    }
    for key in spoilt {
        if nbt.get(key) != before.get(key) {
            nbt.remove(key);
        }
    }
    if let Some(parts) = nbt.compound("components") {
        let known = |(name, _): &(&str, &Tag)| {
            ComponentType::from_name(name.trim_start_matches('!')).is_some()
        };
        let parts = parts.iter().filter(known);
        let parts: Compound = parts.map(|(name, part)| (name, part.clone())).collect();
        nbt.insert("components", parts);
    }
    if nbt.get("bees") != before.get("bees")
        && let Some(Tag::List(bees)) = nbt.get_mut("bees")
    {
        let is_bee = |tag: &Tag| {
            tag.as_compound()?
                .compound("entity_data")?
                .str("id")
                .map(|_| ())
        };
        *bees = bees
            .iter()
            .filter(|tag| is_bee(tag).is_some())
            .cloned()
            .collect();
    }
    // A pot loses only the sides that aren't items. One can be just its name.
    if nbt.get("sherds") != before.get("sherds")
        && let Some(sherds) = nbt.remove("sherds")
    {
        let mut kept = Compound::new();
        for side in ["back", "left", "right", "front"] {
            let Some(tag) = sherds.as_compound().and_then(|sides| sides.get(side)) else {
                continue;
            };
            let sherd = match tag.as_str() {
                Some(id) => Tag::compound(Compound::new().with("id", id)),
                None => tag.clone(),
            };
            if item(&sherd) {
                kept.insert(side, sherd);
            }
        }
        if !kept.is_empty() {
            nbt.insert("sherds", kept);
        }
    }
    if nbt.get("item") != before.get("item")
        && let Some(stack) = nbt.compound("item").map(ItemStack::from_nbt)
    {
        match stack.ok().and_then(|stack| stack.to_nbt(|_| {})) {
            Some(stack) => nbt.insert("item", stack),
            None => nbt.remove("item"),
        };
    }
    if let Some(name) = nbt.str("profile").map(str::to_owned) {
        nbt.insert("profile", Compound::new().with("name", name));
    }
    for face in ["front_text", "back_text"] {
        if let Some(face) = nbt.compound_mut(face)
            && face.contains("color")
            && face
                .str("color")
                .is_none_or(|name| glowberry_protocol::item::dye_id(name).is_none())
        {
            face.insert("color", "black");
        }
    }
}
