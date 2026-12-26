//! Compact per-chunk block entity storage and vanilla 26.4 NBT conversion.
//!
//! Each chunk holds a `Vec<BlockEntity>` sorted by packed chunk-local position
//! (`LocalPos`), costing zero heap in chunks without block entities. A chest,
//! trapped chest or barrel stores its 27 `ItemStack` slots in one boxed array
//! with room for a hopper cooldown. It keeps unmodelled NBT keys (such as `CustomName`, `lock`,
//! `LootTable`) in an optional boxed `Compound` so loading and saving a vanilla
//! world is lossless. Furnaces box their three slots, timers and recipe tally.

use crate::world::{
    catalysts::{self, Catalyst},
    gateways::{self, Gateway},
    springs::{self, Spring},
};
use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

use bytes::{BufMut, BytesMut};
use glowberry_data::{BlockId, StaticRegistry};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    WriteExt,
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::block::BlockPos,
};
use tracing::warn;

use crate::{effects::EffectId, game::tables::Stopped, world::chunk::ChunkPos};

pub mod brewing;
pub mod campfire;
pub mod command;
pub mod display;
mod edit;
pub mod furnace;
mod hive;
pub mod structure;
pub use edit::tidy;
pub use glowberry_block_updates::{DIRECTION_IDS, MovingBlock, scheduled::LocalPos};
pub use hive::Hive;
pub mod writing;
pub use writing::{Lectern, Sign};
pub mod transfer;
use furnace::{Furnace, FurnaceKind};

pub const STORAGE_SLOTS: usize = 27;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageKind {
    Chest,
    TrappedChest,
    Barrel,
    Dispenser,
    Dropper,
    Hopper,
    ShulkerBox,
    BrewingStand,
    Crafter,
    /// Menu only. Its slots live on the player, never in a chunk.
    EnderChest,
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
            Self::ShulkerBox => "minecraft:shulker_box",
            Self::BrewingStand => "minecraft:brewing_stand",
            Self::Crafter => "minecraft:crafter",
            Self::EnderChest => "minecraft:ender_chest",
        }
    }

    /// How many of the 27 stored slots the container uses.
    pub fn slots(self) -> usize {
        match self {
            Self::Chest
            | Self::TrappedChest
            | Self::Barrel
            | Self::ShulkerBox
            | Self::EnderChest => STORAGE_SLOTS,
            Self::Dispenser | Self::Dropper | Self::Crafter => 9,
            Self::Hopper | Self::BrewingStand => 5,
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
            "minecraft:shulker_box" | "shulker_box" => Some(Self::ShulkerBox),
            "minecraft:brewing_stand" | "brewing_stand" => Some(Self::BrewingStand),
            "minecraft:crafter" | "crafter" => Some(Self::Crafter),
            _ => None,
        }
    }

    pub fn for_block(block: BlockId) -> Option<Self> {
        Self::from_id(block.data().block_entity_type()?.name())
    }

    pub fn menu_for(block: BlockId) -> Option<Self> {
        if block == glowberry_data::block::ENDER_CHEST.block() {
            Some(Self::EnderChest)
        } else {
            Self::for_block(block)
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Chest | Self::TrappedChest => "container.chest",
            Self::EnderChest => "container.enderchest",
            Self::ShulkerBox => "container.shulkerBox",
            Self::Barrel => "container.barrel",
            Self::Dispenser => "container.dispenser",
            Self::Dropper => "container.dropper",
            Self::Hopper => "container.hopper",
            Self::BrewingStand => "container.brewing",
            Self::Crafter => "container.crafter",
        }
    }

    pub fn network_type_id(self) -> Option<i32> {
        StaticRegistry::get("minecraft:block_entity_type")
            .and_then(|r| r.id_of(self.id()))
            .map(|id| id as i32)
    }
}

/// Unsaved tick state. Atomic so the IO worker can share a chunk snapshot
/// while the game thread advances a timer without a copy or dirty mark.
#[derive(Debug, Default)]
pub struct TickScratch(std::sync::atomic::AtomicU16);

impl TickScratch {
    pub fn new(value: u16) -> Self {
        Self(std::sync::atomic::AtomicU16::new(value))
    }

    pub fn get(&self) -> u16 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set(&self, value: u16) {
        self.0.store(value, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Clone for TickScratch {
    fn clone(&self) -> Self {
        Self::new(self.get())
    }
}

/// When a machine's last try to fill a container was stopped, as one more than
/// `Retry::clock` read, or 0 if none was. Trying on every tick would leave no
/// steps for anything else. It isn't saved, and a player who opens the
/// container never waits.
#[derive(Debug)]
pub struct Retry(AtomicU32);

impl Retry {
    /// How many ticks a machine leaves the container alone for.
    const WAIT: i64 = 20;
    /// The clock starts again after this many ticks, which is almost seven years.
    const ROUND: i64 = u32::MAX as i64;

    pub fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    /// The game time, moved on by a whole wait for every change of packs, so
    /// that a change ends them all.
    fn clock(now: i64) -> i64 {
        let swapped = i64::from(glowberry_data::swaps()) * Self::WAIT;
        now.wrapping_add(swapped).rem_euclid(Self::ROUND)
    }

    /// Whether a machine has to leave the container as it is for now.
    pub fn holds_back(&self, table: &str, now: i64) -> bool {
        let last = self.0.load(Relaxed).checked_sub(1);
        let waiting = last.is_some_and(|last| {
            (Self::clock(now) - i64::from(last)).rem_euclid(Self::ROUND) < Self::WAIT
        });
        waiting || crate::game::tables::hopeless(table)
    }

    /// Notes that a machine's try has just been stopped.
    pub fn stopped(&self, table: &str, now: i64) {
        crate::game::tables::note_stopped(table);
        self.0.store(Self::clock(now) as u32 + 1, Relaxed);
    }
}

impl Clone for Retry {
    fn clone(&self) -> Self {
        Self(AtomicU32::new(self.0.load(Relaxed)))
    }
}

#[derive(Clone, Debug)]
pub struct StorageBlockEntity {
    pub kind: StorageKind,
    cooldown: Cooldown,
    pub(crate) retry: Retry,
    /// Tick order for hopper transfers. This scratch value is never saved.
    pub last_transfer_tick: TickScratch,
    pub items: Box<StorageItems>,
    /// Unmodelled keys (CustomName, lock, LootTable, components, ...) kept for lossless saving.
    pub extra: Option<Box<Compound>>,
}

#[derive(Clone, Copy, Debug)]
enum Cooldown {
    Saved,
    Fresh,
    Running,
    Ready,
}

/// Machines with smaller grids use the spare space in the inventory allocation for
/// their timers. Even a chest still fits in the original 27 slots and one word.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum StorageItems {
    Ordinary([ItemStack; STORAGE_SLOTS]),
    Crafter {
        slots: [ItemStack; 9],
        disabled: u16,
        triggered: bool,
        remaining: i32,
    },
    Hopper {
        slots: [ItemStack; 5],
        /// Remaining ticks off-world, and an absolute game tick while loaded.
        cooldown: i64,
    },
    Stand {
        slots: [ItemStack; 5],
        progress: brewing::Progress,
    },
}

impl Deref for StorageItems {
    type Target = [ItemStack];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Ordinary(slots) => slots,
            Self::Crafter { slots, .. } => slots,
            Self::Hopper { slots, .. } | Self::Stand { slots, .. } => slots,
        }
    }
}

impl DerefMut for StorageItems {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Ordinary(slots) => slots,
            Self::Crafter { slots, .. } => slots,
            Self::Hopper { slots, .. } | Self::Stand { slots, .. } => slots,
        }
    }
}

impl StorageBlockEntity {
    pub(crate) fn set_slot(&mut self, slot: usize, stack: ItemStack) {
        if !stack.is_empty()
            && let StorageItems::Crafter { disabled, .. } = &mut *self.items
        {
            *disabled &= !(1 << slot);
        }
        self.items[slot] = stack;
    }

    pub fn new(kind: StorageKind) -> Self {
        Self {
            kind,
            items: Box::new(match kind {
                StorageKind::Crafter => StorageItems::Crafter {
                    slots: Default::default(),
                    disabled: 0,
                    triggered: false,
                    remaining: 0,
                },
                StorageKind::Hopper => StorageItems::Hopper {
                    slots: Default::default(),
                    cooldown: -1,
                },
                StorageKind::BrewingStand => StorageItems::Stand {
                    slots: Default::default(),
                    progress: Default::default(),
                },
                _ => StorageItems::Ordinary(Default::default()),
            }),
            extra: None,
            cooldown: Cooldown::Saved,
            last_transfer_tick: TickScratch::new(0),
            retry: Retry::new(),
        }
    }

    pub fn cooldown_at(&self, time: i64) -> i32 {
        let StorageItems::Hopper { cooldown, .. } = &*self.items else {
            return 0;
        };
        match self.cooldown {
            Cooldown::Ready => 0,
            Cooldown::Fresh => -i32::from(time <= *cooldown),
            Cooldown::Saved => *cooldown as i32,
            Cooldown::Running => cooldown.saturating_sub(time).clamp(0, i64::from(i32::MAX)) as i32,
        }
    }

    pub fn set_cooldown(&mut self, time: i64, delay: i32) {
        if delay > 0 {
            let StorageItems::Hopper { cooldown, .. } = &mut *self.items else {
                return;
            };
            *cooldown = time.saturating_add(i64::from(delay));
            self.cooldown = Cooldown::Running;
        } else {
            self.cooldown = Cooldown::Ready;
        }
    }

    pub fn activate_cooldown(&mut self, time: i64) -> bool {
        let delay = self.cooldown_at(time);
        // A new hopper reports -1 until its first tick, even when locked.
        if delay == -1
            && let StorageItems::Hopper { cooldown, .. } = &mut *self.items
        {
            *cooldown = time;
            self.cooldown = Cooldown::Fresh;
        } else {
            self.set_cooldown(time, delay);
        }
        delay > 0
    }

    pub fn freeze_cooldown(&mut self, time: i64) {
        let remaining = self.cooldown_at(time);
        let StorageItems::Hopper { cooldown, .. } = &mut *self.items else {
            return;
        };
        *cooldown = i64::from(remaining);
        self.cooldown = Cooldown::Saved;
    }

    pub fn cooldown_running(&self, time: i64) -> bool {
        self.cooldown_at(time) > 0
    }

    /// Rolls pending loot so callers can read the world before mutating the
    /// container, which keeps its table if that is stopped.
    pub fn roll_loot(
        &self,
        context: &crate::loot::Breaking<'_>,
        rng: &mut impl crate::loot::LootRandom,
        maps: &crate::loot::ChestMaps,
    ) -> Option<Result<[ItemStack; STORAGE_SLOTS], Stopped>> {
        let extra = self.extra.as_deref()?;
        let table = extra.str("LootTable")?;
        let seed = extra.long("LootTableSeed").unwrap_or_default();
        let mut items = std::array::from_fn(|i| self.items.get(i).cloned().unwrap_or_default());
        let filled = crate::loot::fill_container(
            table,
            seed,
            context,
            rng,
            &mut items[..self.kind.slots()],
            maps,
        );
        Some(filled.map(|()| items))
    }

    /// Commits the items and clears the saved table so it can only roll once.
    pub fn store_rolled_loot(&mut self, items: [ItemStack; STORAGE_SLOTS]) {
        let len = self.items.len();
        self.items.clone_from_slice(&items[..len]);
        if let Some(extra) = &mut self.extra {
            extra.remove("LootTable");
            extra.remove("LootTableSeed");
            if extra.is_empty() {
                self.extra = None;
            }
        }
    }

    pub fn pack_shulker(&self, mut stack: ItemStack) -> ItemStack {
        if let Some(extra) = &self.extra {
            if let Some(name) = extra.get("CustomName") {
                stack = with_shulker_component(
                    stack,
                    "minecraft:custom_name",
                    Component::Text(name.clone()),
                );
            }
            if let Some(lock) = extra.get("lock") {
                stack = with_shulker_component(
                    stack,
                    "minecraft:lock",
                    Component::Other(ComponentValue::Nbt(lock.clone())),
                );
            }
            if let Some(table) = extra.str("LootTable") {
                let mut loot = Compound::new().with("loot_table", table);
                if let Some(seed) = extra.long("LootTableSeed").filter(|&seed| seed != 0) {
                    loot.insert("seed", seed);
                }
                stack = with_shulker_component(
                    stack,
                    "minecraft:container_loot",
                    Component::Other(ComponentValue::Nbt(Tag::compound(loot))),
                );
            }
        }
        if let Some(last) = self.items.iter().rposition(|item| !item.is_empty()) {
            let slots = self.items[..=last]
                .iter()
                .map(|item| (!item.is_empty()).then(|| item.clone()))
                .collect();
            stack =
                with_shulker_component(stack, "minecraft:container", Component::Container(slots));
        }
        stack
    }

    pub fn into_items(mut self) -> impl Iterator<Item = ItemStack> {
        (0..self.items.len())
            .map(move |i| std::mem::take(&mut self.items[i]))
            .filter(|stack| !stack.is_empty())
    }
}

fn with_shulker_component(stack: ItemStack, name: &str, value: Component) -> ItemStack {
    let component = ComponentType::from_name(name).expect("shulker component");
    stack.with_component(component, Some(value))
}

const COMPARATOR_ID: &str = "minecraft:comparator";
const MOVING_ID: &str = "minecraft:piston";

/// The chunk format stores the start of the last piston step.
trait MovingNbt: Sized {
    fn from_nbt(nbt: &Compound) -> Option<Self>;
    fn write_nbt(&self, nbt: &mut Compound);
}
impl MovingNbt for MovingBlock {
    fn from_nbt(nbt: &Compound) -> Option<Self> {
        let entry = glowberry_anvil::BlockStateEntry::from_tag(nbt.get("blockState")?.clone());
        let steps = (nbt.float("progress").unwrap_or(0.0) * 2.0).clamp(0.0, 2.0) as u8;
        Some(Self {
            state: crate::world::block_state(&entry.ok()?).ok()?,
            facing: *DIRECTION_IDS.get(usize::try_from(nbt.int("facing")?).ok()?)?,
            extending: nbt.bool("extending").unwrap_or(false),
            source: nbt.bool("source").unwrap_or(false),
            steps,
            saved_steps: steps,
            ticked: 0,
        })
    }

    fn write_nbt(&self, nbt: &mut Compound) {
        let facing = DIRECTION_IDS.iter().position(|&d| d == self.facing);
        nbt.insert(
            "blockState",
            crate::world::block_entry(self.state).into_tag(),
        );
        nbt.insert("facing", facing.unwrap_or(0) as i8);
        // Vanilla resumes at the start of the last half step.
        nbt.insert("progress", f32::from(self.saved_steps) / 2.0);
        nbt.insert("extending", i8::from(self.extending));
        nbt.insert("source", i8::from(self.source));
    }
}

#[derive(Clone, Debug)]
pub struct Beacon {
    pub saved_level: u8,
    pub powers: [Option<EffectId>; 2],
    pub scan: TickScratch,
    pub extra: Option<Box<Compound>>,
}

impl Beacon {
    pub const CHECKED: u16 = 1 << 14;
    const KEYS: [&'static str; 2] = ["primary_effect", "secondary_effect"];

    fn load(mut nbt: Box<Compound>) -> Self {
        let saved_level = nbt.int("Levels").unwrap_or_default().clamp(0, 4) as u8;
        for key in ["id", "x", "y", "z", "keepPacked", "Levels"] {
            nbt.remove(key);
        }
        if nbt.compound("components").is_some_and(Compound::is_empty) {
            nbt.remove("components");
        }
        let powers = Self::KEYS.map(|key| {
            let id = EffectId::named(nbt.str(key)?)?;
            nbt.remove(key);
            Some(id)
        });
        Self {
            saved_level,
            powers,
            scan: TickScratch::new(0),
            extra: (!nbt.is_empty()).then_some(nbt),
        }
    }

    /// The menu starts at zero on load. Keep the on-disk value until a base check.
    pub fn level(&self) -> i32 {
        if self.scan.get() & Self::CHECKED == 0 {
            0
        } else {
            i32::from(self.saved_level)
        }
    }

    fn write(&self, mut data: Compound, level: i32) -> Compound {
        data.insert("Levels", level);
        for (key, power) in Self::KEYS.into_iter().zip(self.powers) {
            if let Some(id) = power {
                data.insert(key, id.name());
            }
        }
        data
    }
}

#[derive(Clone, Debug)]
pub enum BlockEntityData {
    Storage(StorageBlockEntity),
    Furnace(Box<Furnace>),
    Display(Box<display::Display>),
    Brush(Box<crate::block::brushable::Brush>),
    Campfire(Box<campfire::Campfire>),
    Hive(Box<Hive>),
    Beacon(Beacon),
    Conduit(Box<Compound>, TickScratch),
    /// A comparator's output level, which vanilla keeps beside the block.
    Comparator(u8),
    Sensor(crate::world::vibrations::Sensor),
    Catalyst(Catalyst),
    Spring(Spring),
    Gateway(Box<Gateway>),
    Moving(MovingBlock),
    EndPortal,
    Sign(Box<Sign>),
    Lectern(Box<Lectern>),
    Command(Box<command::CommandBlock>),
    Structure(Box<structure::StructureBlock>),
    Jigsaw(Box<structure::Jigsaw>),
    Test(Box<structure::TestBlock>),
    /// Any block entity type Glowberry doesn't model yet, preserved losslessly.
    Unmodelled(Box<Compound>),
}

impl BlockEntityData {
    pub fn metadata(&self) -> Option<&Compound> {
        match self {
            Self::Brush(b) => Some(&b.data),
            BlockEntityData::Display(d) => Some(&d.extra),
            BlockEntityData::Storage(storage) => storage.extra.as_deref(),
            BlockEntityData::Furnace(furnace) => Some(&furnace.extra),
            BlockEntityData::Hive(hive) => Some(&hive.data),
            Self::Sensor(sensor) => sensor.extra(),
            Self::Catalyst(catalyst) => catalyst.extra(),
            Self::Spring(spring) => spring.extra(),
            Self::Gateway(gateway) => gateway.extra(),
            Self::Beacon(beacon) => beacon.extra.as_deref(),
            Self::Conduit(nbt, _) | Self::Unmodelled(nbt) => Some(nbt),
            _ => None,
        }
    }

    /// Whether vanilla writes `Items` even when there are none.
    pub fn lists_items(&self) -> bool {
        matches!(self, Self::Storage(storage) if storage.kind != StorageKind::ShulkerBox)
    }

    /// Only the fields sent in chunk and block entity update packets.
    pub fn power_update(&self) -> Option<(&'static str, Tag)> {
        let (id, tag) = match self {
            Self::Unmodelled(nbt) if TickerKind::of(nbt) == Some(TickerKind::Spawner) => {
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
                ("minecraft:mob_spawner", update)
            }
            Self::Unmodelled(nbt) if TickerKind::of(nbt) == Some(TickerKind::TrialSpawner) => {
                let mut update = Compound::new();
                for key in ["next_mob_spawns_at", "spawn_data"] {
                    if let Some(value) = nbt.get(key) {
                        update.insert(key, value.clone());
                    }
                }
                ("minecraft:trial_spawner", update)
            }
            Self::Unmodelled(nbt) if TickerKind::of(nbt) == Some(TickerKind::Vault) => {
                let shared = nbt.compound("shared_data").cloned().unwrap_or_default();
                (
                    "minecraft:vault",
                    Compound::new().with("shared_data", shared),
                )
            }
            // What these look like is all in their data.
            Self::Unmodelled(nbt) if nbt.str("id") == Some("minecraft:banner") => {
                let mut update = Compound::new().with("components", Compound::new());
                for key in ["CustomName", "components", "patterns"] {
                    if let Some(value) = nbt.get(key) {
                        update.insert(key, value.clone());
                    }
                }
                ("minecraft:banner", update)
            }
            Self::Unmodelled(nbt) if nbt.str("id") == Some("minecraft:skull") => {
                let mut update = Compound::new();
                for key in ["custom_name", "note_block_sound", "profile"] {
                    if let Some(value) = nbt.get(key) {
                        update.insert(key, value.clone());
                    }
                }
                ("minecraft:skull", update)
            }
            Self::Gateway(gateway) => (gateways::ID, gateway.show(Compound::new())),
            Self::Unmodelled(nbt) if nbt.str("id") == Some("minecraft:copper_golem_statue") => {
                ("minecraft:copper_golem_statue", Compound::new())
            }
            Self::Unmodelled(nbt) if nbt.str("id") == Some("minecraft:creaking_heart") => {
                ("minecraft:creaking_heart", Compound::new())
            }
            Self::Structure(block) => (structure::STRUCTURE, block.write(Compound::new())),
            Self::Jigsaw(block) => (structure::JIGSAW, block.write(Compound::new())),
            Self::Test(block) => (structure::TEST, block.write(Compound::new())),
            Self::Beacon(beacon) => (
                "minecraft:beacon",
                beacon.write(Compound::new(), beacon.level()),
            ),
            Self::Conduit(data, _) => {
                let mut tag = Compound::new();
                if let Some(target) = data.get("Target") {
                    tag.insert("Target", target.clone());
                }
                ("minecraft:conduit", tag)
            }
            _ => return None,
        };
        Some((id, glowberry_protocol::item::public_data(tag)))
    }

    pub fn ticks_in_order(&self) -> bool {
        matches!(
            self,
            Self::Furnace(_)
                | Self::Sensor(_)
                | Self::Beacon(..)
                | Self::Conduit(..)
                | Self::Gateway(_)
                | Self::Campfire(_)
                | Self::Storage(StorageBlockEntity {
                    kind: StorageKind::Hopper | StorageKind::BrewingStand | StorageKind::Crafter,
                    ..
                })
        ) || matches!(self, Self::Display(d) if matches!(&d.contents, display::Contents::Disc { item, .. } if !item.is_empty()))
            || matches!(self, Self::Hive(hive) if !hive.occupants().is_empty())
            || matches!(self, Self::Catalyst(catalyst) if !catalyst.charges().is_empty())
    }

    pub fn from_nbt(mut nbt: Box<Compound>) -> Self {
        let id = nbt.str("id").unwrap_or_default();
        if let Some(kind) = StorageKind::from_id(id) {
            Self::Storage(parse_storage(kind, *nbt))
        } else if let Some(kind) = FurnaceKind::from_id(id) {
            Self::Furnace(Box::new(Furnace::from_nbt(kind, *nbt)))
        } else if matches!(id, "minecraft:sign" | "minecraft:hanging_sign") {
            Self::Sign(Box::new(Sign::load(*nbt)))
        } else if let Some(contents) = display::Contents::empty(id) {
            Self::Display(Box::new(display::Display::load(contents, *nbt)))
        } else if id == crate::block::brushable::ID {
            Self::Brush(Box::new(crate::block::brushable::Brush {
                data: *nbt,
                ..Default::default()
            }))
        } else if id == campfire::ID {
            Self::Campfire(Box::new(campfire::Campfire::load(*nbt)))
        } else if id == "minecraft:beacon" {
            Self::Beacon(Beacon::load(nbt))
        } else if id == "minecraft:conduit" {
            Self::Conduit(nbt, TickScratch::new(0))
        } else if id == "minecraft:beehive" {
            Self::Hive(Box::new(Hive::new(*nbt)))
        } else if id == "minecraft:vault" {
            // Vanilla writes the count but never reads it back.
            if let Some(data) = nbt.compound_mut("server_data") {
                data.remove("total_ejections_needed");
            }
            Self::Unmodelled(nbt)
        } else if id == command::ID {
            Self::Command(Box::new(command::CommandBlock::load(*nbt)))
        } else if id == structure::STRUCTURE {
            Self::Structure(Box::new(structure::StructureBlock::load(&nbt)))
        } else if id == structure::TEST {
            Self::Test(Box::new(structure::TestBlock::load(&nbt)))
        } else if id == structure::JIGSAW {
            Self::Jigsaw(Box::new(structure::Jigsaw::load(&nbt)))
        } else if id == "minecraft:lectern" {
            Self::Lectern(Box::new(Lectern::load(*nbt)))
        } else if matches!(
            id,
            "minecraft:sculk_sensor"
                | "minecraft:calibrated_sculk_sensor"
                | "minecraft:sculk_shrieker"
        ) {
            crate::world::vibrations::Sensor::load(*nbt)
        } else if id == catalysts::ID {
            Self::Catalyst(Catalyst::load(*nbt))
        } else if id == springs::ID {
            Self::Spring(Spring::load(*nbt))
        } else if id == gateways::ID {
            Self::Gateway(Box::new(Gateway::load(*nbt)))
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
    pub fn metadata(&self) -> Option<&Compound> {
        self.data.metadata()
    }

    pub fn custom_name(&self) -> Option<glowberry_protocol::Text> {
        Some(glowberry_protocol::Text::from_nbt(
            self.metadata()?.get("CustomName")?.clone(),
        ))
    }

    pub fn lectern(&self) -> Option<&Lectern> {
        match &self.data {
            BlockEntityData::Lectern(desk) => Some(desk),
            _ => None,
        }
    }

    pub fn sign(&self) -> Option<&Sign> {
        match &self.data {
            BlockEntityData::Sign(sign) => Some(sign),
            _ => None,
        }
    }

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
    let mut indices = None;
    for entry in list {
        let Tag::Compound(nbt) = entry else { continue };
        let (Some(x), Some(y), Some(z)) = (nbt.int("x"), nbt.int("y"), nbt.int("z")) else {
            continue;
        };
        let Some(pos) = LocalPos::from_block(BlockPos::new(x, y, z)) else {
            continue;
        };
        let entity = BlockEntity {
            pos,
            data: BlockEntityData::from_nbt(nbt),
        };
        if indices.is_none() && out.last().is_none_or(|last| last.pos < pos) {
            out.push(entity);
        } else if out.len() < 32 {
            insert_sorted(out, entity);
        } else {
            // Large imported lists can be arbitrarily ordered. Replace duplicates
            // immediately so only distinct positions hold inventories while loading.
            // At most one slot per 17-bit local position, so a u32 index suffices.
            let slots = indices.get_or_insert_with(|| {
                out.iter()
                    .zip(0u32..)
                    .map(|(entity, i)| (entity.pos, i))
                    .collect::<HashMap<_, _>>()
            });
            let index = *slots.entry(pos).or_insert(out.len() as u32) as usize;
            if index == out.len() {
                out.push(entity);
            } else {
                out[index] = entity;
            }
        }
    }
    if indices.is_some() {
        out.sort_unstable_by_key(|entity| entity.pos);
    }
}

fn parse_storage(kind: StorageKind, nbt: Compound) -> StorageBlockEntity {
    let mut storage = StorageBlockEntity::new(kind);
    let mut extra = Compound::new();
    let unrolled = nbt.str("LootTable").is_some();
    if let StorageItems::Hopper { cooldown, .. } = &mut *storage.items {
        *cooldown = i64::from(nbt.int("TransferCooldown").unwrap_or(-1));
    }
    for (key, tag) in nbt {
        match &*key {
            // As good as none, and vanilla doesn't write it either.
            "LootTableSeed" if tag.as_long() == Some(0) => {}
            "id" | "x" | "y" | "z" => {}
            "Items" if !unrolled => load_items(Some(tag), &mut storage.items),
            "Items" => {}
            "TransferCooldown" if kind == StorageKind::Hopper => {}
            _ => {
                extra.insert(key, tag);
            }
        }
    }
    if let StorageItems::Crafter {
        slots,
        disabled,
        remaining,
        triggered,
    } = &mut *storage.items
    {
        *remaining = extra
            .int("crafting_ticks_remaining")
            .unwrap_or_default()
            .max(0);
        *triggered = extra.int("triggered") == Some(1);
        for &slot in extra.int_array("disabled_slots").unwrap_or_default() {
            if (0..9).contains(&slot) && slots[slot as usize].is_empty() {
                *disabled |= 1 << slot;
            }
        }
        for key in ["disabled_slots", "triggered", "crafting_ticks_remaining"] {
            extra.remove(key);
        }
        if extra.byte("keepPacked") == Some(0) {
            extra.remove("keepPacked");
        }
        if extra.compound("components").is_some_and(Compound::is_empty) {
            extra.remove("components");
        }
    }
    if let StorageItems::Stand { slots, progress } = &mut *storage.items {
        *progress = brewing::Progress::load(&mut extra, slots);
    }
    if !extra.is_empty() {
        storage.extra = Some(Box::new(extra));
    }
    storage
}

pub(crate) fn load_items(tag: Option<Tag>, slots: &mut [ItemStack]) {
    let Some(Tag::List(items)) = tag else { return };
    for entry in items {
        let Tag::Compound(item_nbt) = entry else {
            continue;
        };
        // One that doesn't say goes in the first slot.
        let slot = usize::from(item_nbt.byte("Slot").unwrap_or(0) as u8);
        if let Some(target) = slots.get_mut(slot) {
            match ItemStack::from_nbt(&item_nbt) {
                Ok(stack) => *target = stack,
                Err(err) => warn!(slot, %err, "skipped unreadable item in block entity"),
            }
        }
    }
}

pub(crate) fn save_items(nbt: &mut Compound, slots: &[ItemStack]) {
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
    pub fn save_nbt(&self, pos: BlockPos, time: i64) -> Compound {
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
                if matches!(
                    storage.kind,
                    StorageKind::ShulkerBox | StorageKind::BrewingStand
                ) {
                    nbt.insert("components", Compound::new());
                }
                save_items(&mut nbt, &storage.items);
                if let StorageItems::Crafter {
                    disabled,
                    remaining,
                    triggered,
                    ..
                } = &*storage.items
                {
                    nbt.insert("components", Compound::new());
                    if !nbt.contains("Items") {
                        nbt.insert("Items", Tag::list(Vec::new()));
                    }
                    nbt.insert("triggered", i32::from(*triggered));
                    nbt.insert("crafting_ticks_remaining", *remaining);
                    nbt.insert(
                        "disabled_slots",
                        Tag::int_array(
                            (0..9)
                                .filter(|i| disabled & (1 << i) != 0)
                                .collect::<Vec<_>>(),
                        ),
                    );
                }
                if let StorageItems::Stand { progress, .. } = &*storage.items {
                    if !nbt.contains("Items") {
                        nbt.insert("Items", Tag::list(Vec::new()));
                    }
                    progress.save(&mut nbt);
                }
                if storage.kind == StorageKind::Hopper {
                    nbt.insert("TransferCooldown", storage.cooldown_at(time));
                }
                if let Some(kept) = &storage.extra {
                    for (key, value) in kept.iter() {
                        nbt.insert(key, value.clone());
                    }
                }
                nbt
            }
            Self::Brush(b) => b.data.clone(),
            Self::Display(d) => d.save(base(d.contents.id()), time),
            Self::Campfire(fire) => fire.save(base(campfire::ID)),
            Self::Furnace(furnace) => {
                let mut nbt = base(furnace.kind.id());
                furnace.write_nbt(&mut nbt);
                nbt
            }
            Self::Sensor(sensor) => sensor.save(base(sensor.id())),
            Self::Catalyst(catalyst) => catalyst.save(base(catalysts::ID)),
            Self::Spring(spring) => spring.save(base(springs::ID), time),
            Self::Gateway(gateway) => gateway.save(base(gateways::ID)),
            Self::Comparator(output) => {
                base(COMPARATOR_ID).with("OutputSignal", i32::from(*output))
            }
            Self::Moving(moving) => {
                let mut nbt = base(MOVING_ID);
                moving.write_nbt(&mut nbt);
                nbt
            }
            Self::Sign(sign) => sign.save(base(sign.id())),
            Self::Lectern(desk) => desk.save(base("minecraft:lectern")),
            Self::Command(block) => block.save(base(command::ID)),
            Self::Structure(block) => block.save(base(structure::STRUCTURE)),
            Self::Jigsaw(block) => block.save(base(structure::JIGSAW)),
            Self::Test(block) => block.save(base(structure::TEST)),
            Self::EndPortal => base("minecraft:end_portal"),
            Self::Hive(hive) => hive.snapshot(time),
            Self::Beacon(beacon) => {
                let mut data = base("minecraft:beacon").with("components", Compound::new());
                if let Some(extra) = &beacon.extra {
                    for (key, value) in extra.iter() {
                        data.insert(key, value.clone());
                    }
                }
                beacon.write(data, i32::from(beacon.saved_level))
            }
            Self::Conduit(nbt, _) | Self::Unmodelled(nbt) => {
                let mut nbt = (**nbt).clone();
                // A block placed without data has no position of its own yet,
                // and loading goes by the one saved.
                for (key, at) in [("x", pos.x), ("y", pos.y), ("z", pos.z)] {
                    nbt.insert(key, at);
                }
                nbt
            }
        }
    }
}

/// Writes `block_entities` into a chunk's `extra` NBT compound.
pub fn save_into_extra(
    chunk_pos: ChunkPos,
    block_entities: &[BlockEntity],
    time: i64,
    extra: &mut Compound,
) {
    let list = block_entities
        .iter()
        .map(|be| Tag::compound(be.data.save_nbt(be.pos.world_pos(chunk_pos), time)))
        .collect::<Vec<_>>();
    extra.insert("block_entities", Tag::list(list));
}

/// Encodes the block entity list in `level_chunk_with_light`.
/// Chests, trapped chests and barrels have an empty update tag (`0x00` TAG_End),
/// as sent in vanilla's chunk packet.
pub fn write_chunk_block_entities(block_entities: &[BlockEntity], out: &mut BytesMut) {
    let mut entries = Vec::new();
    for be in block_entities {
        let type_id = match &be.data {
            BlockEntityData::Storage(s) => s.kind.network_type_id(),
            BlockEntityData::Brush(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(crate::block::brushable::ID))
                .map(|id| id as i32),
            BlockEntityData::Display(d) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(d.contents.id()))
                .map(|id| id as i32),
            BlockEntityData::Campfire(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(campfire::ID))
                .map(|id| id as i32),
            BlockEntityData::Furnace(furnace) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(furnace.kind.id()))
                .map(|id| id as i32),
            BlockEntityData::Sensor(sensor) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(sensor.id()))
                .map(|id| id as i32),
            BlockEntityData::Catalyst(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(catalysts::ID))
                .map(|id| id as i32),
            BlockEntityData::Spring(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(springs::ID))
                .map(|id| id as i32),
            BlockEntityData::Gateway(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(gateways::ID))
                .map(|id| id as i32),
            BlockEntityData::Comparator(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(COMPARATOR_ID))
                .map(|id| id as i32),
            BlockEntityData::Moving(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(MOVING_ID))
                .map(|id| id as i32),
            BlockEntityData::Sign(sign) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(sign.id()))
                .map(|id| id as i32),
            BlockEntityData::Lectern(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of("minecraft:lectern"))
                .map(|id| id as i32),
            BlockEntityData::Command(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(command::ID))
                .map(|id| id as i32),
            BlockEntityData::Structure(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(structure::STRUCTURE))
                .map(|id| id as i32),
            BlockEntityData::Test(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(structure::TEST))
                .map(|id| id as i32),
            BlockEntityData::Jigsaw(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of(structure::JIGSAW))
                .map(|id| id as i32),
            BlockEntityData::Hive(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of("minecraft:beehive"))
                .map(|id| id as i32),
            BlockEntityData::EndPortal => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of("minecraft:end_portal"))
                .map(|id| id as i32),
            BlockEntityData::Beacon(_) => StaticRegistry::get("minecraft:block_entity_type")
                .and_then(|r| r.id_of("minecraft:beacon"))
                .map(|id| id as i32),
            BlockEntityData::Conduit(nbt, _) | BlockEntityData::Unmodelled(nbt) => {
                nbt.str("id").and_then(|id| {
                    StaticRegistry::get("minecraft:block_entity_type")
                        .and_then(|r| r.id_of(id))
                        .map(|i| i as i32)
                })
            }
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
        if let Some((_, update)) = be.data.power_update() {
            update.write_network(out);
        } else if let BlockEntityData::Sign(sign) = &be.data {
            sign.update().write_network(out);
        } else if let BlockEntityData::Brush(b) = &be.data {
            b.update().write_network(out);
        } else if let BlockEntityData::Display(d) = &be.data {
            d.update().write_network(out);
        } else if let BlockEntityData::Campfire(fire) = &be.data {
            fire.update().write_network(out);
        } else if let BlockEntityData::Moving(moving) = &be.data {
            // A client that gets the chunk mid-move carries on from here.
            let mut update = Compound::new();
            moving.write_nbt(&mut update);
            Tag::compound(update).write_network(out);
        } else {
            // An absent update tag encodes as TAG_End (0).
            out.put_u8(0);
        }
    }
}

/// Blocks whose saved NBT is their whole state and which act on every tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickerKind {
    Spawner,
    TrialSpawner,
    Vault,
}

impl TickerKind {
    pub fn of(nbt: &Compound) -> Option<Self> {
        match nbt.str("id")? {
            "minecraft:mob_spawner" => Some(Self::Spawner),
            "minecraft:trial_spawner" => Some(Self::TrialSpawner),
            "minecraft:vault" => Some(Self::Vault),
            _ => None,
        }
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
    use glowberry_data::ItemId;

    use super::*;

    #[test]
    fn moving_pistons_read_both_direction_widths_and_write_a_byte() {
        for facing in [Tag::Byte(5), Tag::Int(5)] {
            let data = Compound::new()
                .with("blockState", "minecraft:stone")
                .with("facing", facing);
            let moving = MovingBlock::from_nbt(&data).unwrap();
            let mut saved = Compound::new();
            moving.write_nbt(&mut saved);
            assert_eq!(saved.get("facing"), Some(&Tag::Byte(5)));
        }
    }

    #[test]
    fn unordered_load_matches_inserting_each_valid_entry_in_order() {
        let barrel = |y: i32, serial: i32| {
            Compound::new()
                .with("id", "minecraft:barrel")
                .with("x", 1)
                .with("y", y)
                .with("z", 2)
                .with("serial", serial)
        };
        let initial = || {
            let mut extra = Compound::new().with(
                "block_entities",
                vec![Tag::compound(barrel(4, -1)), Tag::compound(barrel(99, -1))],
            );
            let mut out = Vec::new();
            load_from_extra(&mut extra, &mut out);
            out
        };
        let mut actual = initial();
        let mut expected = initial();
        let mut entries = Vec::new();
        for (serial, y) in (0..96).rev().chain(0..64).enumerate() {
            let nbt = barrel(y, serial as i32);
            insert_sorted(
                &mut expected,
                BlockEntity {
                    pos: LocalPos::from_block(BlockPos::new(1, y, 2)).unwrap(),
                    data: BlockEntityData::from_nbt(Box::new(nbt.clone())),
                },
            );
            entries.push(Tag::compound(nbt));
        }
        entries.push(Tag::compound(barrel(400, -2)));
        entries.push(Tag::compound(Compound::new().with("y", 4)));
        entries.push(Tag::Int(1));
        let mut extra = Compound::new().with("block_entities", entries);
        load_from_extra(&mut extra, &mut actual);
        let saved = |entities: &[BlockEntity]| {
            let mut extra = Compound::new();
            save_into_extra(ChunkPos { x: 0, z: 0 }, entities, 0, &mut extra);
            extra
        };
        assert_eq!(saved(&actual), saved(&expected));
    }

    #[test]
    fn shulker_keeps_name_lock_contents_and_pending_loot_when_replaced() {
        let mut box_entity = StorageBlockEntity::new(StorageKind::ShulkerBox);
        let item = ItemStack::new(
            glowberry_data::ItemId::from_name("blue_shulker_box").unwrap(),
            1,
            None,
        );
        let stone = glowberry_data::ItemId::from_name("stone").unwrap();
        let lock = Compound::new().with("items", "minecraft:stick");
        let mut extra = Compound::new()
            .with("CustomName", "Named shulker")
            .with("lock", lock);
        for pending in [false, true] {
            if pending {
                extra.insert("LootTable", "minecraft:chests/simple_dungeon");
                extra.insert("LootTableSeed", 42_i64);
            } else {
                box_entity.items[4] = ItemStack::new(stone, 12, None);
            }
            box_entity.extra = Some(Box::new(extra.clone()));
            let dropped = box_entity.pack_shulker(item.clone());
            let saved = dropped
                .to_nbt(|ty| panic!("missing saved component {ty:?}"))
                .unwrap();
            let loaded = ItemStack::from_nbt(&saved).unwrap();
            let replaced = crate::block::placed::unpack_shulker(&loaded);
            assert_eq!(replaced.extra.as_deref(), Some(&extra));
            if pending {
                assert!(replaced.items[4].is_empty());
            } else {
                assert_eq!(replaced.items[4].item(), stone);
                assert_eq!(replaced.items[4].count(), 12);
            }
        }
    }

    #[test]
    fn block_entity_layout_stays_compact() {
        // 16 B per ItemStack -> 432 B for a 27-slot chest array.
        assert_eq!(size_of::<ItemStack>(), 16);
        assert_eq!(size_of::<[ItemStack; STORAGE_SLOTS]>(), 432);
        assert!(size_of::<StorageItems>() <= 440);
        // Sorted Vec entry stays compact (32 bytes inline).
        assert!(size_of::<BlockEntity>() <= 32);
        // What a machine's wait takes fits in space that was there anyway.
        assert_eq!(size_of::<StorageBlockEntity>(), 24);
        assert_eq!(
            size_of::<display::Contents>(),
            size_of::<([ItemStack; 6], [i32; 2])>()
        );
    }

    /// However long the world has run, a wait lasts as long, and one that is
    /// over stays over.
    #[test]
    fn a_wait_ends_once() {
        const TABLE: &str = "t:box";
        let round = Retry::ROUND;
        for start in [0, 65_516, 65_536, round - 21, round - 20, round - 1, round] {
            let retry = Retry::new();
            assert!(!retry.holds_back(TABLE, start), "{start}");
            retry.stopped(TABLE, start);
            for after in 0..70_000 {
                let held = retry.holds_back(TABLE, start + after);
                assert_eq!(held, after < 20, "{after} after {start}");
            }
        }
    }

    #[test]
    fn stand_resumes_a_batch_and_drops_the_remainder_of_a_stacked_reagent() {
        let pos = BlockPos::new(3, 70, 6);
        let bottle = Compound::new()
            .with("Slot", 1_i8)
            .with("id", "minecraft:splash_potion")
            .with(
                "components",
                Compound::new().with(
                    "minecraft:potion_contents",
                    Compound::new().with("potion", "minecraft:healing"),
                ),
            );
        let reagent = Compound::new()
            .with("Slot", 3_i8)
            .with("id", "minecraft:dragon_breath")
            .with("count", 2);
        let disk = Compound::new()
            .with("id", "minecraft:brewing_stand")
            .with("Items", vec![Tag::compound(bottle), Tag::compound(reagent)])
            .with("BrewTime", 1)
            .with("total_brew_time", 400)
            .with("Fuel", 19)
            .with("total_fuel", 20)
            .with("speed_multiplier", 1.0_f32);
        let mut data = BlockEntityData::from_nbt(Box::new(disk));
        let BlockEntityData::Storage(stand) = &mut data else {
            panic!()
        };
        let StorageItems::Stand { slots, progress } = &mut *stand.items else {
            panic!()
        };
        let change = progress.tick(slots);
        assert!(change.finished);
        assert_eq!(change.drop.item().name(), "minecraft:glass_bottle");
        assert_eq!(slots[1].item().name(), "minecraft:lingering_potion");
        assert_eq!(crate::potion::name(&slots[1]), Some("minecraft:healing"));
        assert_eq!(slots[3].count(), 1);
        let saved = data.save_nbt(pos, 0);
        assert_eq!(saved.int("BrewTime"), Some(0));
        assert_eq!(saved.int("Fuel"), Some(19));
    }

    #[test]
    fn blocks_placed_without_data_load_where_they_were_saved() {
        let pos = BlockPos::new(-7, 70, 25);
        let chunk = ChunkPos::of_block(pos);
        for id in ["trial_spawner", "vault", "mob_spawner", "conduit"] {
            let nbt = Compound::new().with("id", format!("minecraft:{id}"));
            let placed = BlockEntity {
                pos: LocalPos::from_block(pos).unwrap(),
                data: BlockEntityData::from_nbt(Box::new(nbt)),
            };
            let mut extra = Compound::new();
            save_into_extra(chunk, &[placed], 0, &mut extra);
            let mut loaded = Vec::new();
            load_from_extra(&mut extra, &mut loaded);
            assert_eq!(loaded.len(), 1, "{id}");
            assert_eq!(loaded[0].pos.world_pos(chunk), pos, "{id}");
        }
    }

    #[test]
    fn vanilla_hopper_nbt_keeps_items_and_transfer_cooldown() {
        let pos = BlockPos::new(7, -20, 9);
        let disk = Compound::new()
            .with("id", "minecraft:hopper")
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z)
            .with("keepPacked", 0i8)
            .with("TransferCooldown", 7)
            .with(
                "Items",
                Tag::list(vec![Tag::compound(
                    Compound::new()
                        .with("Slot", 4i8)
                        .with("id", "minecraft:iron_ingot")
                        .with("count", 31),
                )]),
            );
        let data = BlockEntityData::from_nbt(Box::new(disk.clone()));
        assert_eq!(data.save_nbt(pos, 0), disk);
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
        save_into_extra(ChunkPos { x: 0, z: 0 }, &entries, 0, &mut initial);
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
        use glowberry_protocol::Reader;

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
        save_into_extra(ChunkPos { x: 0, z: 0 }, &block_entities, 0, &mut extra);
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
        let nbt = glowberry_nbt::read_network_slice(&mut tail, glowberry_nbt::Limits::unlimited())
            .unwrap();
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
            state: glowberry_data::block::CHEST,
            pos,
            tool: &ItemStack::EMPTY,
            metadata: None,
            breaker: true,
            luck: 0.0,
            explosion_radius: None,
            block_at: &|_| glowberry_data::block::AIR,
            stage: None,
        };
        let mut fallback = crate::rng::Rng::seeded(1);
        let rolled = storage
            .roll_loot(&context, &mut fallback, &Default::default())
            .unwrap()
            .unwrap();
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
        assert!(
            storage
                .roll_loot(&context, &mut fallback, &Default::default())
                .is_none()
        );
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
            .with("is_waxed", 1i8)
            .with("example:key", "kept");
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
        save_into_extra(ChunkPos { x: 1, z: -1 }, &list, 0, &mut out_extra);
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
        let sign_pos = LocalPos::from_block(BlockPos::new(19, 64, -3)).unwrap();
        let sign = find(&reloaded, sign_pos).unwrap().sign().unwrap();
        assert_eq!(sign.id(), "minecraft:sign");
        assert!(sign.waxed);
        assert_eq!(sign.save(Compound::new()).str("example:key"), Some("kept"));
    }
}
