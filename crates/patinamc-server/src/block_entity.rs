//! Compact per-chunk block entity storage and vanilla 26.3 NBT conversion.
//!
//! Each chunk holds a `Vec<BlockEntity>` sorted by packed chunk-local position
//! (`LocalPos`), costing zero heap in chunks without block entities. A chest,
//! trapped chest or barrel stores its 27 `ItemStack` slots in one boxed array
//! (432 bytes) and keeps any unmodelled NBT keys (such as `CustomName`, `Lock`,
//! `LootTable`) in an optional boxed `Compound` so loading and saving a vanilla
//! world is lossless. Furnaces box their three slots, timers and recipe tally.

use bytes::{BufMut, BytesMut};
use patinamc_data::{BlockState, StaticRegistry, property::Direction};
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
    pub(crate) fn from_index(index: u32) -> Self {
        debug_assert!(index < (HEIGHT as u32) << 8);
        Self(index)
    }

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
    Dispenser,
    Dropper,
    Hopper,
}

impl StorageKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Chest => "minecraft:chest",
            Self::TrappedChest => "minecraft:trapped_chest",
            Self::Barrel => "minecraft:barrel",
            Self::Dispenser => "minecraft:dispenser",
            Self::Dropper => "minecraft:dropper",
            Self::Hopper => "minecraft:hopper",
        }
    }

    /// How many of the 27 stored slots the container uses.
    pub fn slots(self) -> usize {
        match self {
            Self::Chest | Self::TrappedChest | Self::Barrel => STORAGE_SLOTS,
            Self::Dispenser | Self::Dropper => 9,
            Self::Hopper => 5,
        }
    }

    pub fn is_chest(self) -> bool {
        matches!(self, Self::Chest | Self::TrappedChest)
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "minecraft:chest" | "chest" => Some(Self::Chest),
            "minecraft:trapped_chest" | "trapped_chest" => Some(Self::TrappedChest),
            "minecraft:barrel" | "barrel" => Some(Self::Barrel),
            "minecraft:dispenser" | "dispenser" => Some(Self::Dispenser),
            "minecraft:dropper" | "dropper" => Some(Self::Dropper),
            "minecraft:hopper" | "hopper" => Some(Self::Hopper),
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

    /// Rolls pending loot so callers can read the world before mutating the container.
    pub fn roll_loot(
        &self,
        context: &crate::loot::Breaking<'_>,
        rng: &mut crate::rng::Rng,
    ) -> Option<[ItemStack; STORAGE_SLOTS]> {
        let extra = self.extra.as_deref()?;
        let table = extra.str("LootTable")?;
        let seed = extra.long("LootTableSeed").unwrap_or_default();
        let mut items = (*self.items).clone();
        crate::loot::fill_container(table, seed, context, rng, &mut items);
        Some(items)
    }

    /// Commits the items and clears the saved table so it can only roll once.
    pub fn store_rolled_loot(&mut self, items: [ItemStack; STORAGE_SLOTS]) {
        *self.items = items;
        if let Some(extra) = &mut self.extra {
            extra.remove("LootTable");
            extra.remove("LootTableSeed");
            if extra.is_empty() {
                self.extra = None;
            }
        }
    }

    pub fn into_items(self) -> impl Iterator<Item = ItemStack> {
        (*self.items).into_iter().filter(|stack| !stack.is_empty())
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

const COMPARATOR_ID: &str = "minecraft:comparator";
const MOVING_ID: &str = "minecraft:piston";

/// The six directions as vanilla numbers them in NBT and block events.
pub const DIRECTION_IDS: [Direction; 6] = [
    Direction::Down,
    Direction::Up,
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];

/// A block a piston is carrying into this position, or the piston's own
/// head or base on the way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovingBlock {
    /// What arrives.
    pub state: BlockState,
    /// The way the piston faces, which a retraction moves against.
    pub facing: Direction,
    pub extending: bool,
    /// Part of the piston itself rather than a block it moves.
    pub source: bool,
    /// Half blocks travelled so far. At two it arrives on its next tick.
    pub steps: u8,
    /// The game tick it last advanced on, as far as the low bits tell.
    pub ticked: u32,
}

impl MovingBlock {
    fn from_nbt(nbt: &Compound) -> Option<Self> {
        let entry = patinamc_anvil::BlockStateEntry::from_tag(nbt.get("blockState")?.clone());
        Some(Self {
            state: crate::world::block_state(&entry.ok()?).ok()?,
            facing: *DIRECTION_IDS.get(usize::try_from(nbt.int("facing")?).ok()?)?,
            extending: nbt.bool("extending").unwrap_or(false),
            source: nbt.bool("source").unwrap_or(false),
            steps: (nbt.float("progress").unwrap_or(0.0) * 2.0).clamp(0.0, 2.0) as u8,
            ticked: 0,
        })
    }

    fn write_nbt(&self, nbt: &mut Compound) {
        let facing = DIRECTION_IDS.iter().position(|&d| d == self.facing);
        nbt.insert(
            "blockState",
            crate::world::block_entry(self.state).into_tag(),
        );
        nbt.insert("facing", facing.unwrap_or(0) as i32);
        nbt.insert("progress", f32::from(self.steps) / 2.0);
        nbt.insert("extending", i8::from(self.extending));
        nbt.insert("source", i8::from(self.source));
    }
}

#[derive(Clone, Debug)]
pub enum BlockEntityData {
    Storage(StorageBlockEntity),
    Furnace(Box<Furnace>),
    /// A comparator's output level, which vanilla keeps beside the block.
    Comparator(u8),
    Moving(MovingBlock),
    /// Any block entity type PatinaMC doesn't model yet, preserved losslessly.
    Unmodelled(Box<Compound>),
}

impl BlockEntityData {
    pub fn from_nbt(nbt: Box<Compound>) -> Self {
        let id = nbt.str("id").unwrap_or_default();
        if let Some(kind) = StorageKind::from_id(id) {
            Self::Storage(parse_storage(kind, *nbt))
        } else if let Some(kind) = FurnaceKind::from_id(id) {
            Self::Furnace(Box::new(Furnace::from_nbt(kind, *nbt)))
        } else if id == COMPARATOR_ID {
            Self::Comparator(nbt.int("OutputSignal").unwrap_or(0).clamp(0, 15) as u8)
        } else if id == MOVING_ID
            && let Some(moving) = MovingBlock::from_nbt(&nbt)
        {
            Self::Moving(moving)
        } else {
            Self::Unmodelled(nbt)
        }
    }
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
        insert_sorted(
            out,
            BlockEntity {
                pos,
                data: BlockEntityData::from_nbt(nbt),
            },
        );
    }
}

fn parse_storage(kind: StorageKind, nbt: Compound) -> StorageBlockEntity {
    let mut storage = StorageBlockEntity::new(kind);
    let mut extra = Compound::new();
    let unrolled = nbt.str("LootTable").is_some();
    for (key, tag) in nbt {
        match &*key {
            "id" | "x" | "y" | "z" => {}
            "Items" if !unrolled => load_items(Some(tag), storage.items.as_mut()),
            "Items" => {}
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

impl BlockEntityData {
    pub fn save_nbt(&self, pos: BlockPos) -> Compound {
        let base = |id: &'static str| {
            Compound::new()
                .with("id", id)
                .with("x", pos.x)
                .with("y", pos.y)
                .with("z", pos.z)
                .with("keepPacked", 0i8)
        };
        match self {
            Self::Storage(storage) => {
                let mut nbt = base(storage.kind.id());
                save_items(&mut nbt, storage.items.as_slice());
                if let Some(kept) = &storage.extra {
                    for (key, value) in kept.iter() {
                        nbt.insert(key, value.clone());
                    }
                }
                nbt
            }
            Self::Furnace(furnace) => {
                let mut nbt = base(furnace.kind.id());
                furnace.write_nbt(&mut nbt);
                nbt
            }
            Self::Comparator(output) => {
                base(COMPARATOR_ID).with("OutputSignal", i32::from(*output))
            }
            Self::Moving(moving) => {
                let mut nbt = base(MOVING_ID);
                moving.write_nbt(&mut nbt);
                nbt
            }
            Self::Unmodelled(nbt) => (**nbt).clone(),
        }
    }
}

/// Writes `block_entities` into a chunk's `extra` NBT compound.
pub fn save_into_extra(chunk_pos: ChunkPos, block_entities: &[BlockEntity], extra: &mut Compound) {
    let list = block_entities
        .iter()
        .map(|be| Tag::compound(be.data.save_nbt(be.pos.world_pos(chunk_pos))))
        .collect::<Vec<_>>();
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
            BlockEntityData::Comparator(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(COMPARATOR_ID))
                .map(|id| id as i32),
            BlockEntityData::Moving(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(MOVING_ID))
                .map(|id| id as i32),
            BlockEntityData::Unmodelled(nbt) => nbt.str("id").and_then(|id| {
                StaticRegistry::get("minecraft:block_entity_type")
                    .and_then(|r| r.id_of(id))
                    .map(|i| i as i32)
            }),
        };
        if let Some(type_id) = type_id {
            entries.push((be, type_id));
        }
    }
    out.put_varint(entries.len() as i32);
    for (be, type_id) in entries {
        let pos = be.pos;
        let packed_xz = ((pos.x() as u8) << 4) | (pos.z() as u8);
        out.put_u8(packed_xz);
        out.put_i16(pos.y() as i16);
        out.put_varint(type_id);
        if let BlockEntityData::Unmodelled(nbt) = &be.data
            && nbt.str("id") == Some("minecraft:mob_spawner")
        {
            let mut update = Compound::new();
            for key in [
                "Delay",
                "MaxNearbyEntities",
                "MaxSpawnDelay",
                "MinSpawnDelay",
                "RequiredPlayerRange",
                "SpawnCount",
                "SpawnData",
                "SpawnRange",
            ] {
                if let Some(value) = nbt.get(key) {
                    update.insert(key, value.clone());
                }
            }
            Tag::compound(update).write_network(out);
        } else if let BlockEntityData::Moving(moving) = &be.data {
            // A client that gets the chunk mid-move carries on from here.
            let mut update = Compound::new();
            moving.write_nbt(&mut update);
            Tag::compound(update).write_network(out);
        } else {
            out.put_u8(0);
        }
    }
}

/// A monster spawner's saved NBT. It stays as vanilla saves it, whatever the
/// server does with its timers.
pub fn is_spawner(nbt: &Compound) -> bool {
    nbt.str("id") == Some("minecraft:mob_spawner")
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
    fn spawner_sends_its_mob_and_keeps_disk_data() {
        use patinamc_protocol::Reader;

        let spawn = Compound::new().with("entity", Compound::new().with("id", "minecraft:spider"));
        let update = Compound::new()
            .with("SpawnData", spawn)
            .with("Delay", 20i16);
        let nbt = update
            .clone()
            .with("id", "minecraft:mob_spawner")
            .with("x", 1)
            .with("y", -5)
            .with("z", 2)
            .with("SpawnPotentials", Tag::list(Vec::new()))
            .with("components", Compound::new());
        let disk = Tag::list(vec![Tag::compound(nbt)]);
        let mut extra = Compound::new().with("block_entities", disk.clone());
        let mut block_entities = Vec::new();
        load_from_extra(&mut extra, &mut block_entities);
        save_into_extra(ChunkPos { x: 0, z: 0 }, &block_entities, &mut extra);
        assert_eq!(extra.get("block_entities"), Some(&disk));

        let mut bytes = BytesMut::new();
        write_chunk_block_entities(&block_entities, &mut bytes);
        let mut packet = Reader::new(&bytes);
        assert_eq!(packet.varint().unwrap(), 1);
        assert_eq!(packet.u8().unwrap(), 0x12);
        assert_eq!(packet.u16().unwrap() as i16, -5);
        let registry = StaticRegistry::get("minecraft:block_entity_type").unwrap();
        assert_eq!(
            packet.varint().unwrap() as u32,
            registry.id_of("minecraft:mob_spawner").unwrap()
        );
        let mut tail = packet.bytes(packet.remaining()).unwrap();
        let nbt =
            patinamc_nbt::read_network_slice(&mut tail, patinamc_nbt::Limits::unlimited()).unwrap();
        assert_eq!(nbt.as_compound(), Some(&update));
        assert!(tail.is_empty());
    }

    #[test]
    fn dungeon_chest_unpacks_once_with_vanilla_slots() {
        let pos = BlockPos::new(-1, 0, -2);
        let mut storage = parse_storage(
            StorageKind::Chest,
            Compound::new()
                .with("LootTable", "minecraft:chests/simple_dungeon")
                .with("LootTableSeed", -1188166040713153105i64)
                .with("CustomName", "Dungeon"),
        );
        let context = crate::loot::Breaking {
            state: patinamc_data::block::CHEST,
            pos,
            tool: &ItemStack::EMPTY,
            breaker: true,
            luck: 0.0,
            explosion_radius: None,
            block_at: &|_| patinamc_data::block::AIR,
        };
        let mut fallback = crate::rng::Rng::seeded(1);
        let rolled = storage.roll_loot(&context, &mut fallback).unwrap();
        storage.store_rolled_loot(rolled);

        // From feature-probe loot, using the seed found in the first dungeon.
        let items: Vec<_> = storage
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.is_empty())
            .map(|(slot, item)| (slot, item.item().name(), item.count()))
            .collect();
        assert_eq!(
            items,
            [
                (1, "minecraft:bone", 1),
                (3, "minecraft:pumpkin_seeds", 1),
                (4, "minecraft:bone", 2),
                (5, "minecraft:pumpkin_seeds", 1),
                (7, "minecraft:bread", 1),
                (8, "minecraft:pumpkin_seeds", 1),
                (9, "minecraft:bone", 1),
                (12, "minecraft:pumpkin_seeds", 1),
                (14, "minecraft:diamond_horse_armor", 1),
                (15, "minecraft:bone", 1),
                (16, "minecraft:string", 1),
                (17, "minecraft:enchanted_book", 1),
                (22, "minecraft:beetroot_seeds", 1),
                (23, "minecraft:bone", 1),
                (24, "minecraft:beetroot_seeds", 1),
                (25, "minecraft:copper_horse_armor", 1),
                (26, "minecraft:pumpkin_seeds", 1),
            ]
        );
        let book = storage.items[17].to_nbt(|_| unreachable!()).unwrap();
        assert_eq!(
            book.compound("components")
                .unwrap()
                .compound("minecraft:stored_enchantments")
                .unwrap()
                .int("minecraft:lure"),
            Some(1)
        );
        assert_eq!(
            storage.extra.as_deref().unwrap().str("CustomName"),
            Some("Dungeon")
        );
        assert!(storage.roll_loot(&context, &mut fallback).is_none());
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
