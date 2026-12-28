//! Item placement is a load with a much smaller set of accepted fields.
//! Never copy an item's id, position or arbitrary extra keys into the chunk.

use glowberry_data::{BlockEntityTypeId, BlockState, property::TRIGGERED};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    item::{Component, ComponentValue, ItemStack, public_data},
    packets::block::BlockPos,
};

use crate::block_entity::{self, BlockEntityData, StorageKind};
use crate::game::normalise_id;

#[derive(Clone, Copy)]
pub(crate) enum Placement {
    Plain,
    Storage(StorageKind),
    Furnace,
    Campfire,
    Hive,
    Books,
    Shelf,
    Music,
    Pot,
    Brush,
    Sign,
    Lectern,
    Spawner,
    Trial,
    Vault,
    Sensor,
    Shrieker,
    Catalyst,
    Spring,
    Beacon,
    Conduit,
    Comparator,
    Banner,
    Skull,
    Enchanting,
}

impl Placement {
    pub(super) fn vanilla(id: &str) -> Option<Self> {
        if let Some(kind) = StorageKind::from_id(id) {
            return Some(Self::Storage(kind));
        }
        Some(match id {
            "minecraft:furnace" | "minecraft:blast_furnace" | "minecraft:smoker" => Self::Furnace,
            "minecraft:campfire" => Self::Campfire,
            "minecraft:beehive" => Self::Hive,
            "minecraft:chiseled_bookshelf" => Self::Books,
            "minecraft:shelf" => Self::Shelf,
            "minecraft:jukebox" => Self::Music,
            "minecraft:decorated_pot" => Self::Pot,
            "minecraft:brushable_block" => Self::Brush,
            "minecraft:sign" | "minecraft:hanging_sign" => Self::Sign,
            "minecraft:lectern" => Self::Lectern,
            "minecraft:mob_spawner" => Self::Spawner,
            "minecraft:trial_spawner" => Self::Trial,
            "minecraft:vault" => Self::Vault,
            "minecraft:sculk_sensor" | "minecraft:calibrated_sculk_sensor" => Self::Sensor,
            "minecraft:sculk_shrieker" => Self::Shrieker,
            "minecraft:sculk_catalyst" => Self::Catalyst,
            "minecraft:potent_sulfur" => Self::Spring,
            "minecraft:beacon" => Self::Beacon,
            "minecraft:conduit" => Self::Conduit,
            "minecraft:comparator" => Self::Comparator,
            "minecraft:banner" => Self::Banner,
            "minecraft:skull" => Self::Skull,
            "minecraft:enchanting_table" => Self::Enchanting,
            "minecraft:bell"
            | "minecraft:creaking_heart"
            | "minecraft:daylight_detector"
            | "minecraft:ender_chest"
            | "minecraft:copper_golem_statue" => Self::Plain,
            _ => return None,
        })
    }

    /// These blocks send an update even before they have any stored data.
    pub(crate) fn empty_update(self) -> Option<Tag> {
        let mut fields = Compound::new();
        match self {
            Self::Banner => {
                fields.insert("components", Compound::new());
            }
            Self::Spawner => {
                crate::game::spawner_defaults(&mut fields);
            }
            Self::Skull => (),
            _ => return None,
        }
        Some(fields.into())
    }

    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Storage(StorageKind::Hopper) => &["TransferCooldown"],
            Self::Storage(StorageKind::Crafter) => {
                &["disabled_slots", "triggered", "crafting_ticks_remaining"]
            }
            Self::Storage(StorageKind::BrewingStand) => &[
                "Fuel",
                "BrewTime",
                "total_brew_time",
                "total_fuel",
                "speed_multiplier",
            ],
            Self::Furnace => &[
                "lit_time_remaining",
                "lit_total_time",
                "cooking_time_spent",
                "cooking_total_time",
                "speed_multiplier",
                "RecipesUsed",
            ],
            Self::Campfire => &["CookingTimes", "CookingTotalTimes"],
            Self::Hive => &["flower_pos"],
            Self::Books => &["last_interacted_slot"],
            Self::Shelf => &["align_items_to_bottom"],
            Self::Music => &[
                "RecordItem",
                "ticks_since_song_started",
                "playlist_position",
            ],
            Self::Brush => &["item"],
            Self::Sign => &["allow_op_features"],
            Self::Lectern => &["Book", "Page"],
            Self::Spawner => &["SpawnData", "SpawnPotentials"],
            Self::Trial => &[
                "normal_config",
                "ominous_config",
                "next_mob_spawns_at",
                "spawn_data",
                "registered_players",
                "current_mobs",
                "cooldown_ends_at",
                "total_mobs_spawned",
                "ejecting_loot_table",
            ],
            Self::Vault => &["config", "shared_data", "server_data"],
            Self::Sensor => &["last_vibration_frequency", "listener"],
            Self::Shrieker => &["warning_level", "listener"],
            Self::Catalyst => &["cursors"],
            Self::Spring => &["countdown"],
            Self::Beacon => &["primary_effect", "secondary_effect"],
            Self::Conduit => &["Target"],
            Self::Comparator => &["OutputSignal"],
            _ => &[],
        }
    }

    /// The data component patches the new block first. Its other components
    /// then supply whole values, including empty inventories and blank faces.
    pub(crate) fn read(
        self,
        state: BlockState,
        pos: BlockPos,
        stack: &ItemStack,
        builder: bool,
    ) -> Option<BlockEntityData> {
        stack.patch()?;
        let ty = state.block().data().block_entity_type()?;
        let mut nbt = Compound::new()
            .with("id", ty.name())
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z);
        let empty = Compound::new();
        let protected = matches!(
            self,
            Self::Spawner | Self::Trial | Self::Sign | Self::Lectern
        );
        let raw = raw_data(stack, ty)
            .filter(|_| !protected || builder)
            .unwrap_or(&empty);
        let mut parts = stack
            .to_nbt(|_| {})?
            .remove("components")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        parts.remove("minecraft:block_entity_data");
        parts.remove("minecraft:block_state");
        if let Self::Storage(StorageKind::BrewingStand) = self {
            nbt.insert("total_fuel", 0);
            nbt.insert("total_brew_time", 0);
        }
        if let Self::Storage(StorageKind::Crafter) = self {
            nbt.insert(
                "triggered",
                i32::from(state.get(TRIGGERED).unwrap_or(false)),
            );
        }
        for &key in self.fields() {
            if let Some(tag) = raw.get(key)
                && valid_field(key, tag)
            {
                nbt.insert(key, tag.clone());
            }
        }
        match self {
            Self::Spawner => crate::game::placed_spawner(raw, &mut nbt),
            Self::Trial => {
                if let Some(mob) = nbt
                    .compound_mut("spawn_data")
                    .and_then(|data| data.compound_mut("entity"))
                    && let Some(id) = mob.str("id")
                {
                    mob.insert("id", normalise_id(id).into_owned());
                }
            }
            Self::Vault => vault_defaults(&mut nbt),
            Self::Sign => {
                if parts.remove("minecraft:waxed").is_some() {
                    nbt.insert("is_waxed", true);
                }
                take(
                    &mut parts,
                    &mut nbt,
                    "minecraft:sign_text_front",
                    "front_text",
                );
                take(
                    &mut parts,
                    &mut nbt,
                    "minecraft:sign_text_back",
                    "back_text",
                );
            }
            Self::Hive => take(&mut parts, &mut nbt, "minecraft:bees", "bees"),
            Self::Skull => {
                take(&mut parts, &mut nbt, "minecraft:profile", "profile");
                take(
                    &mut parts,
                    &mut nbt,
                    "minecraft:note_block_sound",
                    "note_block_sound",
                );
                take(&mut parts, &mut nbt, "minecraft:custom_name", "custom_name");
            }
            Self::Banner => take(
                &mut parts,
                &mut nbt,
                "minecraft:banner_patterns",
                "patterns",
            ),
            Self::Beacon => {
                for key in ["primary_effect", "secondary_effect"] {
                    if let Some(id) = nbt.str(key) {
                        nbt.insert(key, normalise_id(id).into_owned());
                    }
                }
            }
            Self::Pot => {
                if parts.remove("!minecraft:pot_decorations").is_none()
                    && let Some(sides) = parts.remove("minecraft:pot_decorations").or_else(|| {
                        stack
                            .item()
                            .default_component("minecraft:pot_decorations")
                            .map(|v| crate::game::json_to_nbt(&v))
                    })
                {
                    nbt.insert("sherds", sides);
                }
            }
            _ => {}
        }
        if matches!(
            self,
            Self::Storage(_) | Self::Furnace | Self::Beacon | Self::Banner | Self::Enchanting
        ) {
            take(&mut parts, &mut nbt, "minecraft:custom_name", "CustomName");
        }
        if matches!(self, Self::Storage(_) | Self::Furnace | Self::Beacon) {
            take(&mut parts, &mut nbt, "minecraft:lock", "lock");
        }
        if matches!(self, Self::Storage(_) | Self::Pot | Self::Brush)
            && !matches!(self, Self::Storage(StorageKind::BrewingStand))
        {
            let loot = parts
                .remove("minecraft:container_loot")
                .and_then(Tag::into_compound);
            let (table, seed) = match &loot {
                Some(data) => (data.str("loot_table"), data.long("seed")),
                None => (raw.str("LootTable"), raw.long("LootTableSeed")),
            };
            if let Some(table) = table {
                nbt.insert("LootTable", normalise_id(table).into_owned());
                if let Some(seed) = seed.filter(|&v| v != 0) {
                    nbt.insert("LootTableSeed", seed);
                }
            }
        }
        if matches!(
            self,
            Self::Storage(_)
                | Self::Furnace
                | Self::Campfire
                | Self::Books
                | Self::Shelf
                | Self::Pot
        ) && let Some(Tag::List(items)) = parts.remove("minecraft:container")
        {
            let mut slots = Vec::new();
            for entry in items.iter().filter_map(Tag::as_compound) {
                let Some(slot) = entry.int("slot").and_then(|n| u8::try_from(n).ok()) else {
                    continue;
                };
                let Some(item) = entry.compound("item") else {
                    continue;
                };
                if matches!(self, Self::Pot) {
                    if slot == 0 {
                        nbt.insert("item", item.clone());
                    }
                } else {
                    slots.push(Tag::compound(item.clone().with("Slot", slot as i8)));
                }
            }
            if !slots.is_empty() {
                nbt.insert("Items", slots);
            }
        }
        if !parts.is_empty() {
            nbt.insert("components", parts);
        }
        block_entity::tidy(&mut nbt, &empty);
        if !builder && matches!(self, Self::Sign) {
            nbt = public_data(nbt).into_compound()?;
        }
        Some(BlockEntityData::from_nbt(Box::new(nbt)))
    }
}

pub(crate) fn vault_defaults(nbt: &mut Compound) {
    if nbt.compound("config").is_none() {
        nbt.insert(
            "config",
            Compound::new().with(
                "key_item",
                Compound::new()
                    .with("id", "minecraft:trial_key")
                    .with("count", 1),
            ),
        );
    }
    for key in ["server_data", "shared_data"] {
        if nbt.compound(key).is_none() {
            nbt.insert(key, Compound::new());
        }
    }
}

fn valid_field(key: &str, tag: &Tag) -> bool {
    match key {
        "Target" => tag.as_int_array().is_some_and(|v| v.len() == 4),
        "flower_pos" => tag.as_int_array().is_some_and(|v| v.len() == 3),
        "allow_op_features" | "align_items_to_bottom" => tag.as_bool().is_some(),
        "speed_multiplier" => tag.as_float().is_some_and(|v| v.is_finite() && v > 0.),
        "Book" | "RecordItem" | "item" => tag
            .as_compound()
            .is_some_and(|data| ItemStack::from_nbt(data).is_ok()),
        "RecipesUsed" | "config" | "shared_data" | "server_data" | "listener" | "spawn_data" => {
            tag.as_compound().is_some()
        }
        "primary_effect" | "secondary_effect" | "ejecting_loot_table" => tag.as_str().is_some(),
        "cursors" | "registered_players" | "current_mobs" => tag.as_list().is_some(),
        _ => true,
    }
}

fn take(parts: &mut Compound, nbt: &mut Compound, part: &str, key: &str) {
    if let Some(tag) = parts.remove(part) {
        nbt.insert(key, tag);
    }
}

fn raw_data(stack: &ItemStack, ty: BlockEntityTypeId) -> Option<&Compound> {
    if let Some(Some(Component::EntityData(raw))) =
        crate::enchantments::component(stack, "minecraft:block_entity_data")
    {
        return (raw.kind == i32::from(ty.0)).then(|| raw.data.as_compound());
    }
    // A dispenser can load a short id. Saved stacks preserve its spelling.
    let saved = stack
        .patch()?
        .kept()
        .compound("minecraft:block_entity_data")?;
    (normalise_id(saved.str("id")?) == ty.name()).then_some(saved)
}

/// Check borrowed patch values before producing their persistent NBT. Containers
/// have their own stack and nesting limits in the decoder. These are the items
/// that must survive a placement, even when their combined size exceeds 64 KiB.
pub(crate) fn safe(stack: &ItemStack) -> bool {
    let Some(patch) = stack.patch() else {
        return true;
    };
    let mut left = 64 * 1024;
    patch.kept().iter().all(|(key, tag)| {
        key == "minecraft:container"
            || (spend(&mut left, key.len() + 32) && value(tag, 16, &mut left))
    }) && patch
        .added()
        .iter()
        .all(|(ty, part)| ty.name() == "minecraft:container" || component(part, 16, &mut left))
}

fn component(part: &Component, depth: u8, left: &mut usize) -> bool {
    if depth == 0 || !spend(left, size_of::<Component>()) {
        return false;
    }
    match part {
        Component::CustomData(data) => fields(data.as_compound(), depth, left),
        Component::EntityData(data) => fields(data.data.as_compound(), depth, left),
        Component::Text(tag) => value(tag, depth, left),
        Component::Lore(lines) => lines.iter().all(|v| value(v, depth, left)),
        Component::Other(v) => other(v, depth, left),
        Component::BlockState(props) => props
            .iter()
            .all(|p| spend(left, p.name.len() + p.value.len())),
        Component::Enchantments(levels) => spend(left, size_of_val(&**levels)),
        Component::Integer(_) | Component::Container(_) => true,
    }
}

fn other(v: &ComponentValue, depth: u8, left: &mut usize) -> bool {
    use ComponentValue as V;
    if depth == 0 || !spend(left, size_of::<ComponentValue>()) {
        return false;
    }
    match v {
        V::Nbt(tag) => value(tag, depth, left),
        V::String(s) | V::RegistryTag(s) => spend(left, s.len()),
        V::Record(list) | V::List(list) | V::RegistryList(list) => {
            list.iter().all(|v| other(v, depth - 1, left))
        }
        V::Optional(Some(inner)) => other(inner, depth - 1, left),
        V::Component(inner) => component(inner, depth - 1, left),
        V::Stack(stack) => stack.patch().is_none_or(|p| {
            fields(p.kept(), depth - 1, left)
                && p.added().iter().all(|(_, v)| component(v, depth - 1, left))
        }),
        _ => true,
    }
}

fn fields(data: &Compound, depth: u8, left: &mut usize) -> bool {
    data.iter()
        .all(|(key, tag)| spend(left, key.len() + 32) && value(tag, depth, left))
}

fn spend(left: &mut usize, n: usize) -> bool {
    if n > *left {
        return false;
    }
    *left -= n;
    true
}

fn value(tag: &Tag, depth: u8, left: &mut usize) -> bool {
    if depth == 0 || !spend(left, size_of::<Tag>()) {
        return false;
    }
    match tag {
        Tag::Compound(data) => fields(data, depth - 1, left),
        Tag::List(list) => list.iter().all(|v| value(v, depth - 1, left)),
        Tag::String(text) => spend(left, text.len()),
        Tag::IntArray(a) => spend(left, a.len() * 4),
        Tag::LongArray(a) => spend(left, a.len() * 8),
        Tag::ByteArray(a) => spend(left, a.len()),
        _ => true,
    }
}

#[cfg(test)]
pub(crate) fn unpack_shulker(stack: &ItemStack) -> block_entity::StorageBlockEntity {
    if stack.patch().is_none() {
        return block_entity::StorageBlockEntity::new(StorageKind::ShulkerBox);
    }
    let Some(BlockEntityData::Storage(storage)) = Placement::Storage(StorageKind::ShulkerBox).read(
        glowberry_data::block::SHULKER_BOX,
        BlockPos::new(0, 0, 0),
        stack,
        false,
    ) else {
        panic!("expected shulker storage")
    };
    storage
}
