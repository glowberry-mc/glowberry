//! Inventories whose contents are visible or audible without opening a container.
use super::{Retry, load_items, save_items};
use crate::{game::tables::Stage, loot::Stock};
use glowberry_data::SyncedRegistry;
use glowberry_nbt::{Compound, Limits, Tag, read_network};
use glowberry_protocol::{
    item::{ItemStack, public_data},
    packets::block::BlockPos,
};
use std::sync::OnceLock;

pub const POT: &str = "minecraft:decorated_pot";
pub const SHELF: &str = "minecraft:shelf";
pub const BOOKS: &str = "minecraft:chiseled_bookshelf";
pub const JUKEBOX: &str = "minecraft:jukebox";

#[derive(Clone, Debug)]
pub struct Display {
    pub contents: Contents,
    pub extra: Compound,
}

#[derive(Clone, Debug)]
pub enum Contents {
    Pot(ItemStack, Retry),
    Shelf([ItemStack; 3]),
    Books {
        items: [ItemStack; 6],
        last: i32,
    },
    Disc {
        item: ItemStack,
        song: Option<Song>,
        clock: Option<SongClock>,
        position: i32,
        // A transfer writes the slot before it commits the block state and events.
        stop_pending: bool,
    },
}

/// Chunks outside the game thread carry elapsed ticks, independent of world time.
#[derive(Clone, Copy, Debug)]
pub enum SongClock {
    Saved(i64),
    Started(i64),
}

impl SongClock {
    pub fn elapsed(self, now: i64) -> i64 {
        match self {
            Self::Saved(ticks) => ticks,
            Self::Started(start) => now.saturating_sub(start).max(0),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Song {
    pub id: i32,
    pub duration: i64,
    pub signal: u8,
}

pub fn song(stack: &ItemStack) -> Option<Song> {
    if stack.is_empty() {
        return None;
    }
    let registry = SyncedRegistry::get("minecraft:jukebox_song")?;
    let key = "minecraft:jukebox_playable";
    let id = if let Some(change) = crate::enchantments::component(stack, key) {
        change?;
        let data = stack.to_nbt(|_| {})?;
        registry.id_of(data.compound("components")?.str(key)?)?
    } else {
        registry.id_of(stack.item().default_component(key)?.as_str()?)?
    };
    static SONGS: OnceLock<Box<[OnceLock<Option<Song>>]>> = OnceLock::new();
    let songs = SONGS.get_or_init(|| {
        (0..registry.entries.len())
            .map(|_| OnceLock::new())
            .collect()
    });
    *songs[id as usize].get_or_init(|| {
        let tag = read_network(&*registry.entry_nbt(id as usize), Limits::network()).ok()?;
        let fields = tag.as_compound()?;
        Some(Song {
            id: id as i32,
            duration: i64::from((fields.float("length_in_seconds")? * 20.).ceil() as i32) + 20,
            signal: fields.int("comparator_output")?.clamp(0, 15) as u8,
        })
    })
}

impl Contents {
    pub fn pot(item: ItemStack) -> Self {
        Self::Pot(item, Retry::new())
    }

    pub fn with_disc(&self, item: ItemStack, position: i32, now: i64) -> Self {
        let song = song(&item);
        Self::Disc {
            stop_pending: self.playing() && item.is_empty(),
            item,
            song,
            position,
            clock: song.map(|_| SongClock::Started(now)),
        }
    }

    pub fn empty(id: &str) -> Option<Self> {
        Some(match id {
            POT => Self::pot(ItemStack::EMPTY),
            SHELF => Self::Shelf(Default::default()),
            BOOKS => Self::Books {
                items: Default::default(),
                last: -1,
            },
            JUKEBOX => Self::Disc {
                item: ItemStack::EMPTY,
                song: None,
                clock: None,
                position: -1,
                stop_pending: false,
            },
            _ => return None,
        })
    }
    pub fn id(&self) -> &'static str {
        match self {
            Self::Pot(..) => POT,
            Self::Shelf(_) => SHELF,
            Self::Books { .. } => BOOKS,
            Self::Disc { .. } => JUKEBOX,
        }
    }
    pub fn items(&self) -> &[ItemStack] {
        match self {
            Self::Shelf(items) => items,
            Self::Books { items, .. } => items,
            Self::Pot(item, _) | Self::Disc { item, .. } => std::slice::from_ref(item),
        }
    }
    fn into_items(mut self) -> impl Iterator<Item = ItemStack> {
        (0..self.items().len())
            .map(move |i| {
                std::mem::take(match &mut self {
                    Self::Shelf(items) => &mut items[i],
                    Self::Books { items, .. } => &mut items[i],
                    Self::Pot(item, _) | Self::Disc { item, .. } => item,
                })
            })
            .filter(|stack| !stack.is_empty())
    }
    pub fn activate(&mut self, now: i64) {
        if let Self::Disc {
            clock: Some(clock @ SongClock::Saved(_)),
            ..
        } = self
        {
            *clock = SongClock::Started(now.saturating_sub(clock.elapsed(now)));
        }
    }

    pub fn freeze(&mut self, now: i64) {
        if let Self::Disc {
            clock: Some(clock), ..
        } = self
        {
            *clock = SongClock::Saved(clock.elapsed(now));
        }
    }

    pub fn playing(&self) -> bool {
        matches!(self, Self::Disc { clock: Some(_), .. })
    }
}

impl Display {
    /// The table and seed of a pot that is still to be filled, and when a
    /// machine can next try to.
    pub fn pending(&self) -> Option<(&str, i64, &Retry)> {
        let Contents::Pot(_, retry) = &self.contents else {
            return None;
        };
        let table = self.extra.str("LootTable")?;
        let seed = self.extra.long("LootTableSeed").unwrap_or_default();
        Some((table, seed, retry))
    }

    pub fn into_items(
        mut self,
        pos: BlockPos,
        world: &mut crate::world::World,
    ) -> impl Iterator<Item = ItemStack> + use<> {
        if let Some((table, seed, _)) = self.pending() {
            let item = crate::loot::single_stack(world, table, seed, 0., Stage::beside(pos));
            self.contents = Contents::pot(item.unwrap_or_else(Stock::take));
        }
        self.contents.into_items()
    }

    pub fn load(mut contents: Contents, mut extra: Compound) -> Self {
        for key in ["id", "x", "y", "z", "keepPacked"] {
            extra.remove(key);
        }
        match &mut contents {
            Contents::Pot(item, _) => {
                if extra.compound("sherds").is_some_and(Compound::is_empty) {
                    extra.remove("sherds");
                }
                if let Some(Tag::Compound(data)) = extra.remove("item") {
                    *item = ItemStack::from_nbt(&data).unwrap_or_default();
                }
            }
            Contents::Shelf(items) => load_items(extra.remove("Items"), items),
            Contents::Books { items, last } => {
                load_items(extra.remove("Items"), items);
                *last = extra
                    .remove("last_interacted_slot")
                    .and_then(|v| v.as_int())
                    .unwrap_or(-1)
                    .clamp(-1, 5);
            }
            Contents::Disc {
                item,
                song: track,
                clock,
                position,
                ..
            } => {
                if let Some(Tag::Compound(data)) = extra.remove("RecordItem") {
                    *item = ItemStack::from_nbt(&data).unwrap_or_default();
                    *track = song(item);
                }
                *position = extra
                    .remove("playlist_position")
                    .and_then(|p| p.as_int())
                    .unwrap_or(-1);
                *clock = extra
                    .long("ticks_since_song_started")
                    .filter(|_| track.is_some())
                    .map(SongClock::Saved);
                extra.remove("ticks_since_song_started");
            }
        }
        Self { contents, extra }
    }
    pub fn save(&self, mut data: Compound, time: i64) -> Compound {
        data.insert("components", Compound::new());
        for (key, value) in self.extra.iter() {
            data.insert(key, value.clone());
        }
        match &self.contents {
            Contents::Disc {
                item,
                clock,
                position,
                ..
            } => {
                if let Some(record) = item.to_nbt(|_| {}) {
                    data.insert("RecordItem", record);
                }
                if *position != -1 {
                    data.insert("playlist_position", *position);
                }
                if let Some(clock) = clock {
                    data.insert("ticks_since_song_started", clock.elapsed(time));
                }
            }
            Contents::Pot(item, _) => {
                if let Some(stack) = item.to_nbt(|_| {}) {
                    data.insert("item", stack);
                }
            }
            slots => {
                save_items(&mut data, slots.items());
                if !data.contains("Items") {
                    data.insert("Items", Tag::list(Vec::new()));
                }
                if let Contents::Books { last, .. } = slots {
                    data.insert("last_interacted_slot", *last);
                } else if !data.contains("align_items_to_bottom") {
                    data.insert("align_items_to_bottom", 0i8);
                }
            }
        }
        data
    }
    pub fn update(&self) -> Tag {
        let mut data = Compound::new();
        if let Contents::Pot(item, _) = &self.contents {
            for key in ["sherds", "LootTable", "LootTableSeed"] {
                if let Some(value) = self.extra.get(key) {
                    data.insert(key, value.clone());
                }
            }
            if let Some(stack) = item.to_nbt(|_| {}) {
                data.insert("item", stack);
            }
        }
        if let Contents::Shelf(items) = &self.contents {
            data.insert("Items", Tag::list(Vec::new()));
            save_items(&mut data, items);
            data.insert(
                "align_items_to_bottom",
                self.extra.byte("align_items_to_bottom").unwrap_or_default(),
            );
        }
        public_data(data)
    }
}
