//! Compact per-chunk block entity storage and vanilla 26.3 NBT conversion.
//!
//! Each chunk holds a `Vec<BlockEntity>` sorted by packed chunk-local position
//! (`LocalPos`), costing zero heap in chunks without block entities. A chest,
//! trapped chest or barrel stores its 27 `ItemStack` slots in one boxed array
//! (432 bytes) and keeps any unmodelled NBT keys (such as `CustomName`, `Lock`,
//! `LootTable`) in an optional boxed `Compound` so loading and saving a vanilla
//! world is lossless. Furnaces box their three slots, timers and recipe tally.

use bytes::{BufMut, BytesMut};
use patinamc_data::StaticRegistry;
use patinamc_nbt::{Compound, Tag};
use patinamc_protocol::{WriteExt, item::ItemStack, packets::block::BlockPos};
use tracing::warn;

use crate::world::chunk::{ChunkPos, HEIGHT, MIN_Y};

pub mod furnace;
use furnace::{Furnace, FurnaceKind};

pub const STORAGE_SLOTS: usize = 27;

/// Chunk-local block position packed into 17 bits: `(local_y << 8) | (z << 4) | x`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalPos(u32);

impl LocalPos {
    pub fn from_block(pos: BlockPos) -> Option<Self> {
        if !(MIN_Y..MIN_Y + HEIGHT).contains(&pos.y) {
            return None;
        }
        let local_y = (pos.y - MIN_Y) as u32;
        let x = (pos.x & 15) as u32;
        let z = (pos.z & 15) as u32;
        Some(Self((local_y << 8) | (z << 4) | x))
    }

    pub fn x(self) -> usize {
        (self.0 & 15) as usize
    }

    pub fn z(self) -> usize {
        ((self.0 >> 4) & 15) as usize
    }

    pub fn y(self) -> i32 {
        MIN_Y + (self.0 >> 8) as i32
    }

    pub fn world_pos(self, chunk: ChunkPos) -> BlockPos {
        BlockPos::new(
            chunk.x * 16 + self.x() as i32,
            self.y(),
            chunk.z * 16 + self.z() as i32,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageKind {
    Chest,
    TrappedChest,
    Barrel,
}

impl StorageKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Chest => "minecraft:chest",
            Self::TrappedChest => "minecraft:trapped_chest",
            Self::Barrel => "minecraft:barrel",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "minecraft:chest" | "chest" => Some(Self::Chest),
            "minecraft:trapped_chest" | "trapped_chest" => Some(Self::TrappedChest),
            "minecraft:barrel" | "barrel" => Some(Self::Barrel),
            _ => None,
        }
    }

    pub fn network_type_id(self) -> Option<i32> {
        StaticRegistry::get("minecraft:block_entity_type")
            .and_then(|r| r.id_of(self.id()))
            .map(|id| id as i32)
    }
}

#[derive(Clone, Debug)]
pub struct StorageBlockEntity {
    pub kind: StorageKind,
    pub items: Box<[ItemStack; STORAGE_SLOTS]>,
    /// Unmodelled keys (CustomName, Lock, LootTable, components, ...) kept for lossless saving.
    pub extra: Option<Box<Compound>>,
}

impl StorageBlockEntity {
    pub fn new(kind: StorageKind) -> Self {
        Self {
            kind,
            items: Box::new(std::array::from_fn(|_| ItemStack::EMPTY)),
            extra: None,
        }
    }

    /// Takes every non-empty stack out of the container, for dropping when broken.
    pub fn take_all(&mut self) -> Vec<ItemStack> {
        let mut out = Vec::new();
        for slot in self.items.iter_mut() {
            let stack = std::mem::take(slot);
            if !stack.is_empty() {
                out.push(stack);
            }
        }
        out
    }
}

#[derive(Clone, Debug)]
pub enum BlockEntityData {
    Storage(StorageBlockEntity),
    Furnace(Box<Furnace>),
    /// Any block entity type PatinaMC doesn't model yet, preserved losslessly.
    Unmodelled(Box<Compound>),
}

#[derive(Clone, Debug)]
pub struct BlockEntity {
    pub pos: LocalPos,
    pub data: BlockEntityData,
}

impl BlockEntity {
    pub fn as_furnace(&self) -> Option<&Furnace> {
        match &self.data {
            BlockEntityData::Furnace(furnace) => Some(furnace),
            _ => None,
        }
    }

    pub fn as_furnace_mut(&mut self) -> Option<&mut Furnace> {
        match &mut self.data {
            BlockEntityData::Furnace(furnace) => Some(furnace),
            _ => None,
        }
    }

    pub fn as_storage(&self) -> Option<&StorageBlockEntity> {
        match &self.data {
            BlockEntityData::Storage(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_storage_mut(&mut self) -> Option<&mut StorageBlockEntity> {
        match &mut self.data {
            BlockEntityData::Storage(s) => Some(s),
            _ => None,
        }
    }
}

/// Extracts `"block_entities"` from a chunk's `extra` NBT compound on load,
/// parsing storage and furnace block entities and preserving other entries.
pub fn load_from_extra(extra: &mut Compound, out: &mut Vec<BlockEntity>) {
    let Some(Tag::List(list)) = extra.remove("block_entities") else {
        return;
    };
    for entry in list {
        let Tag::Compound(nbt) = entry else { continue };
        let (Some(x), Some(y), Some(z)) = (nbt.int("x"), nbt.int("y"), nbt.int("z")) else {
            continue;
        };
        let Some(pos) = LocalPos::from_block(BlockPos::new(x, y, z)) else {
            continue;
        };
        let id = nbt.str("id").unwrap_or_default();
        let data = if let Some(kind) = StorageKind::from_id(id) {
            BlockEntityData::Storage(parse_storage(kind, *nbt))
        } else if let Some(kind) = FurnaceKind::from_id(id) {
            BlockEntityData::Furnace(Box::new(Furnace::from_nbt(kind, *nbt)))
        } else {
            BlockEntityData::Unmodelled(nbt)
        };
        insert_sorted(out, BlockEntity { pos, data });
    }
}

fn parse_storage(kind: StorageKind, nbt: Compound) -> StorageBlockEntity {
    let mut storage = StorageBlockEntity::new(kind);
    let mut extra = Compound::new();
    for (key, tag) in nbt {
        match &*key {
            "id" | "x" | "y" | "z" | "keepPacked" => {}
            "Items" => load_items(Some(tag), storage.items.as_mut()),
            _ => {
                extra.insert(key, tag);
            }
        }
    }
    if !extra.is_empty() {
        storage.extra = Some(Box::new(extra));
    }
    storage
}

fn load_items(tag: Option<Tag>, slots: &mut [ItemStack]) {
    let Some(Tag::List(items)) = tag else { return };
    for entry in items {
        let Tag::Compound(item_nbt) = entry else {
            continue;
        };
        let Some(slot) = item_nbt.byte("Slot").and_then(|s| usize::try_from(s).ok()) else {
            continue;
        };
        if let Some(target) = slots.get_mut(slot) {
            match ItemStack::from_nbt(&item_nbt) {
                Ok(stack) => *target = stack,
                Err(err) => warn!(slot, %err, "skipped unreadable item in block entity"),
            }
        }
    }
}

fn save_items(nbt: &mut Compound, slots: &[ItemStack]) {
    let mut items = Vec::new();
    for (slot, stack) in slots.iter().enumerate() {
        if let Some(mut item) = stack.to_nbt(|ty| {
            warn!(
                component = ty.name(),
                "omitted unsavable component in block entity"
            );
        }) {
            item.insert("Slot", slot as i8);
            items.push(Tag::compound(item));
        }
    }
    if !items.is_empty() {
        nbt.insert("Items", Tag::list(items));
    }
}

/// Writes `block_entities` into a chunk's `extra` NBT compound under
/// `"block_entities"`, in vanilla 26.3's exact format.
pub fn save_into_extra(chunk_pos: ChunkPos, block_entities: &[BlockEntity], extra: &mut Compound) {
    let mut list = Vec::with_capacity(block_entities.len());
    for be in block_entities {
        let pos = be.pos.world_pos(chunk_pos);
        let base = |id: &'static str| {
            Compound::new()
                .with("id", id)
                .with("x", pos.x)
                .with("y", pos.y)
                .with("z", pos.z)
                .with("keepPacked", 0i8)
        };
        let compound = match &be.data {
            BlockEntityData::Storage(storage) => {
                let mut nbt = base(storage.kind.id());
                save_items(&mut nbt, storage.items.as_slice());
                if let Some(kept) = &storage.extra {
                    for (k, v) in kept.iter() {
                        nbt.insert(k, v.clone());
                    }
                }
                nbt
            }
            BlockEntityData::Furnace(furnace) => {
                let mut nbt = base(furnace.kind.id());
                furnace.write_nbt(&mut nbt);
                nbt
            }
            BlockEntityData::Unmodelled(nbt) => (**nbt).clone(),
        };
        list.push(Tag::Compound(Box::new(compound)));
    }
    extra.insert("block_entities", Tag::list(list));
}

pub fn write_chunk_block_entities(block_entities: &[BlockEntity], out: &mut BytesMut) {
    let mut entries = Vec::new();
    for be in block_entities {
        let type_id = match &be.data {
            BlockEntityData::Storage(s) => s.kind.network_type_id(),
            BlockEntityData::Furnace(furnace) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(furnace.kind.id()))
                .map(|id| id as i32),
            BlockEntityData::Unmodelled(nbt) => nbt.str("id").and_then(|id| {
                StaticRegistry::get("minecraft:block_entity_type")
                    .and_then(|r| r.id_of(id))
                    .map(|i| i as i32)
            }),
        };
        if let Some(type_id) = type_id {
            entries.push((be.pos, type_id));
        }
    }
    out.put_varint(entries.len() as i32);
    for (pos, type_id) in entries {
        let packed_xz = ((pos.x() as u8) << 4) | (pos.z() as u8);
        out.put_u8(packed_xz);
        out.put_i16(pos.y() as i16);
        out.put_varint(type_id);
        out.put_u8(0);
    }
}

pub fn insert_sorted(list: &mut Vec<BlockEntity>, entry: BlockEntity) {
    match list.binary_search_by_key(&entry.pos, |e| e.pos) {
        Ok(idx) => list[idx] = entry,
        Err(idx) => list.insert(idx, entry),
    }
}

pub fn find(list: &[BlockEntity], pos: LocalPos) -> Option<&BlockEntity> {
    list.binary_search_by_key(&pos, |e| e.pos)
        .ok()
        .map(|idx| &list[idx])
}

pub fn find_mut(list: &mut [BlockEntity], pos: LocalPos) -> Option<&mut BlockEntity> {
    list.binary_search_by_key(&pos, |e| e.pos)
        .ok()
        .map(|idx| &mut list[idx])
}

pub fn remove(list: &mut Vec<BlockEntity>, pos: LocalPos) -> Option<BlockEntityData> {
    list.binary_search_by_key(&pos, |e| e.pos)
        .ok()
        .map(|idx| list.remove(idx).data)
}

#[cfg(test)]
mod tests {
    use patinamc_data::ItemId;

    use super::*;

    #[test]
    fn block_entity_layout_stays_compact() {
        // 16 B per ItemStack -> 432 B for a 27-slot chest array.
        assert_eq!(size_of::<ItemStack>(), 16);
        assert_eq!(size_of::<[ItemStack; STORAGE_SLOTS]>(), 432);
        // Sorted Vec entry stays compact (32 bytes inline).
        assert!(size_of::<BlockEntity>() <= 32);
    }

    #[test]
    fn vanilla_blast_furnace_nbt_preserves_progress_items_and_pending_experience() {
        let mut initial = Compound::new().with(
            "block_entities",
            Tag::list(vec![Tag::compound(
                Compound::new()
                    .with("id", "minecraft:blast_furnace")
                    .with("x", 1)
                    .with("y", 64)
                    .with("z", 2)
                    .with("keepPacked", 0i8)
                    .with("cooking_time_spent", 99)
                    .with("cooking_total_time", 100)
                    .with("lit_time_remaining", 701)
                    .with("lit_total_time", 800)
                    .with("speed_multiplier", 2.0f32)
                    .with(
                        "RecipesUsed",
                        Compound::new().with("minecraft:diamond_from_blasting_diamond_ore", 2),
                    )
                    .with(
                        "Items",
                        Tag::list(vec![Tag::compound(
                            Compound::new()
                                .with("Slot", 0i8)
                                .with("id", "minecraft:diamond_ore")
                                .with("count", 1),
                        )]),
                    )
                    .with("CustomName", "Ore furnace"),
            )]),
        );
        let saved = initial.clone();
        let mut entries = Vec::new();
        load_from_extra(&mut initial, &mut entries);
        save_into_extra(ChunkPos { x: 0, z: 0 }, &entries, &mut initial);
        assert_eq!(initial, saved);
        let furnace = entries[0].as_furnace_mut().unwrap();
        furnace.tick();
        assert_eq!(
            furnace.items[furnace::OUTPUT].item().name(),
            "minecraft:diamond"
        );
        let mut rng = crate::rng::Rng::seeded(7);
        assert_eq!(furnace.take_experience(&mut rng), vec![3]);
        assert!(furnace.take_experience(&mut rng).is_empty());
    }

    #[test]
    fn vanilla_chest_nbt_round_trips_losslessly() {
        let item_nbt = Compound::new()
            .with("Slot", 5i8)
            .with("id", "minecraft:diamond")
            .with("count", 12i32);
        let chest_nbt = Compound::new()
            .with("id", "minecraft:chest")
            .with("x", 18i32)
            .with("y", 64i32)
            .with("z", -3i32)
            .with("keepPacked", 0i8)
            .with("CustomName", "\"My Stash\"")
            .with("Items", Tag::list(vec![Tag::Compound(Box::new(item_nbt))]));
        let sign_nbt = Compound::new()
            .with("id", "minecraft:sign")
            .with("x", 19i32)
            .with("y", 64i32)
            .with("z", -3i32)
            .with("is_waxed", 1i8);
        let mut extra = Compound::new().with(
            "block_entities",
            Tag::list(vec![
                Tag::Compound(Box::new(chest_nbt)),
                Tag::Compound(Box::new(sign_nbt)),
            ]),
        );

        let mut list = Vec::new();
        load_from_extra(&mut extra, &mut list);
        assert_eq!(list.len(), 2);

        let chest_pos = LocalPos::from_block(BlockPos::new(18, 64, -3)).unwrap();
        let chest = find(&list, chest_pos).unwrap().as_storage().unwrap();
        assert_eq!(chest.kind, StorageKind::Chest);
        assert_eq!(chest.items[5].item(), ItemId::from_name("diamond").unwrap());
        assert_eq!(chest.items[5].count(), 12);
        assert_eq!(
            chest.extra.as_deref().and_then(|e| e.str("CustomName")),
            Some("\"My Stash\"")
        );

        // Save back into NBT and reload to verify lossless round-trip.
        let mut out_extra = Compound::new();
        save_into_extra(ChunkPos { x: 1, z: -1 }, &list, &mut out_extra);
        let mut reloaded = Vec::new();
        load_from_extra(&mut out_extra, &mut reloaded);
        assert_eq!(reloaded.len(), 2);
        let reloaded_chest = find(&reloaded, chest_pos).unwrap().as_storage().unwrap();
        assert_eq!(reloaded_chest.items[5].item().name(), "minecraft:diamond");
        assert_eq!(reloaded_chest.items[5].count(), 12);
        assert_eq!(
            reloaded_chest
                .extra
                .as_deref()
                .and_then(|e| e.str("CustomName")),
            Some("\"My Stash\"")
        );
        // Unmodelled sign survived intact.
        let sign_pos = LocalPos::from_block(BlockPos::new(19, 64, -3)).unwrap();
        match &find(&reloaded, sign_pos).unwrap().data {
            BlockEntityData::Unmodelled(nbt) => {
                assert_eq!(nbt.str("id"), Some("minecraft:sign"));
                assert_eq!(nbt.byte("is_waxed"), Some(1));
            }
            _ => panic!("expected unmodelled sign"),
        }
    }
}
