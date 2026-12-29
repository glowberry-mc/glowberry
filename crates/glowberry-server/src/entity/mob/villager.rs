//! A villager's own state: its data, trades, gossip and the places it
//! remembers, read from and written to vanilla's entity NBT.
//!
//! Every field vanilla saves for a villager is modelled here or kept as it
//! came, so a villager that has only been loaded and saved again matches
//! what vanilla wrote.

use glowberry_data::{StaticRegistry, SyncedRegistry};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::Mob;

mod inventory;
mod trades;
pub(crate) use trades::{Draws, MAX_DRAWS};

pub use inventory::{Inventory, MEAL};

pub const NAME: &str = "minecraft:villager";

/// Experience needed to reach each level from 2 to 5.
const LEVEL_XP: [i32; 5] = [0, 10, 70, 150, 250];

/// How long a refused villager shakes its head, in ticks.
pub const UNHAPPY_TICKS: u8 = 40;

/// An adult has two opportunities to fill its offers in a work period.
pub(crate) const RESTOCK_LIMIT: i32 = 2;
const RESTOCK_SPACING: i64 = 2400;
const RESTOCK_WINDOW: i64 = 12_000;

#[derive(Clone, Default)]
pub struct Villager {
    /// Ids in the `villager_type` and `villager_profession` registries.
    pub kind: u8,
    pub profession: u8,
    pub level: i32,
    /// Whether the type no longer follows the biome it spawns in.
    pub finalized: bool,
    pub unhappy: u8,
    pub food: i32,
    pub inventory: Inventory,
    pub xp: i32,
    /// A trade earned the next level, but its map search has not finished.
    pub pending_level: bool,
    pub restocks_today: i32,
    pub last_restock: i64,
    pub last_gossip_decay: i64,
    /// The day the last restock check fell on, which vanilla doesn't save.
    pub last_restock_day: i64,
    /// `None` until a trader first needs them, as in vanilla.
    pub offers: Option<Vec<Offer>>,
    pub gossips: Vec<Gossip>,
    pub memories: Memories,
    /// The network id of the player trading with it.
    pub customer: Option<i32>,
    /// Set when a trade is made, so the next tick can tell the village.
    pub traded_with: Option<u128>,
    /// The game tick it last traded or answered, as vanilla keeps it from
    /// answering again within a second.
    pub answered: u64,
    /// The bed it sleeps in, saved as vanilla saves a sleeper's bed.
    pub sleeping: Option<BlockPos>,
    pub brain: Brain,
}

/// What a villager keeps between ticks that vanilla's brain doesn't save.
#[derive(Clone, Default)]
pub struct Brain {
    /// Only a villager that claimed the bed this session gets up when displaced.
    pub went_to_bed: bool,
    /// Only counts visible Hero ticks. Loading or curing starts a fresh wait.
    pub gift_delay: u16,
    pub gift_approach: u8,
    /// The game time it next looks for a bed, job site or bell.
    pub next_search: i64,
    /// The game time it next tries working at its job site.
    pub next_work: i64,
    pub next_farm: i64,
    pub next_gossip: i64,
    /// When it picked the job site it is walking to.
    pub chose_job_site: i64,
    /// Doors it opened or walked through, to close behind it.
    pub doors: Vec<BlockPos>,
    /// The path node it last checked for doors.
    pub door_node: Option<BlockPos>,
    pub door_cooldown: u8,
    pub next_food_search: i64,
    pub wanted_item: Option<i32>,
    pub next_social: i64,
    pub errand: Errand,
    pub courtship: Option<Courtship>,
    pub birth_hearts: bool,
}

#[derive(Clone, Copy)]
pub struct Courtship {
    pub partner: i32,
    pub birth: i64,
    pub initiator: bool,
}

/// These activities interrupt each other. Keep a hiding place in the same
/// space as the villager it was sharing food with.
#[derive(Clone, Copy, Default)]
pub enum Errand {
    #[default]
    None,
    Share {
        partner: i32,
        until: i64,
    },
    Alarm {
        bed: Option<Place>,
        left: u16,
    },
    Warn,
    Shelter {
        bed: Option<Place>,
    },
}

#[derive(Default)]
pub struct Profession {
    pub job_sites: &'static [&'static str],
    pub requested_items: &'static [&'static str],
    pub shares_wheat: bool,
}

impl Profession {
    const fn at(job_sites: &'static [&'static str]) -> Self {
        Self {
            job_sites,
            requested_items: &[],
            shares_wheat: false,
        }
    }
}

static NO_PROFESSION: Profession = Profession::at(&[]);

/// The job sites and sharing rules for each profession.
static PROFESSIONS: &[(&str, Profession)] = &[
    (
        "minecraft:armorer",
        Profession::at(&["minecraft:blast_furnace"]),
    ),
    ("minecraft:butcher", Profession::at(&["minecraft:smoker"])),
    (
        "minecraft:cartographer",
        Profession::at(&["minecraft:cartography_table"]),
    ),
    (
        "minecraft:cleric",
        Profession::at(&["minecraft:brewing_stand"]),
    ),
    (
        "minecraft:farmer",
        Profession {
            job_sites: &["minecraft:composter"],
            requested_items: &[
                "minecraft:wheat",
                "minecraft:wheat_seeds",
                "minecraft:beetroot_seeds",
                "minecraft:bone_meal",
            ],
            shares_wheat: true,
        },
    ),
    ("minecraft:fisherman", Profession::at(&["minecraft:barrel"])),
    (
        "minecraft:fletcher",
        Profession::at(&["minecraft:fletching_table"]),
    ),
    (
        "minecraft:leatherworker",
        Profession::at(&[
            "minecraft:cauldron",
            "minecraft:water_cauldron",
            "minecraft:lava_cauldron",
            "minecraft:powder_snow_cauldron",
        ]),
    ),
    (
        "minecraft:librarian",
        Profession::at(&["minecraft:lectern"]),
    ),
    (
        "minecraft:mason",
        Profession::at(&["minecraft:stonecutter"]),
    ),
    ("minecraft:shepherd", Profession::at(&["minecraft:loom"])),
    (
        "minecraft:toolsmith",
        Profession::at(&["minecraft:smithing_table"]),
    ),
    (
        "minecraft:weaponsmith",
        Profession::at(&["minecraft:grindstone"]),
    ),
];

fn profession(name: &str) -> &'static Profession {
    PROFESSIONS
        .iter()
        .find(|(id, _)| *id == name)
        .map_or(&NO_PROFESSION, |(_, profession)| profession)
}

/// The profession a job site block gives.
pub fn profession_at(block: &str) -> Option<&'static str> {
    PROFESSIONS
        .iter()
        .find(|(_, profession)| profession.job_sites.contains(&block))
        .map(|(name, _)| *name)
}

/// The job site blocks a profession works at; none for none and nitwit.
pub fn job_sites(name: &str) -> &'static [&'static str] {
    profession(name).job_sites
}

#[derive(Clone, Debug)]
pub struct Offer {
    /// The first cost at its base count, before demand and discounts.
    pub buy: ItemStack,
    /// Empty when the offer has one cost.
    pub buy_b: ItemStack,
    pub sell: ItemStack,
    pub uses: i32,
    pub max_uses: i32,
    pub reward_exp: bool,
    pub special_price: i32,
    pub demand: i32,
    pub price_multiplier: f32,
    pub xp: i32,
}

impl Offer {
    /// The first cost's count after demand and any special price.
    pub fn cost_a(&self) -> i32 {
        let base = self.buy.count();
        let demand = (base.wrapping_mul(self.demand) as f32 * self.price_multiplier).floor() as i32;
        base.wrapping_add(demand.max(0))
            .wrapping_add(self.special_price)
            .clamp(1, i32::from(self.buy.max_stack_size()))
    }

    pub fn out_of_stock(&self) -> bool {
        self.uses >= self.max_uses
    }

    /// Whether these two stacks pay for the offer, in this order.
    pub fn paid_by(&self, a: &ItemStack, b: &ItemStack) -> bool {
        costs(&self.buy, a) && a.count() >= self.cost_a() && {
            if self.buy_b.is_empty() {
                b.is_empty()
            } else {
                costs(&self.buy_b, b) && b.count() >= self.buy_b.count()
            }
        }
    }
}

/// Whether `stack` is the item a cost names. A cost with components, which
/// only a saved or modded offer has, wants exactly those: patches are
/// interned, so equal ones share an allocation.
pub fn costs(cost: &ItemStack, stack: &ItemStack) -> bool {
    stack.item() == cost.item()
        && !stack.is_empty()
        && cost.patch().is_none_or(|wanted| {
            stack
                .patch()
                .is_some_and(|have| std::sync::Arc::ptr_eq(wanted, have))
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GossipKind {
    MajorNegative,
    MinorNegative,
    MinorPositive,
    MajorPositive,
    Trading,
}

impl GossipKind {
    const ALL: [Self; 5] = [
        Self::MajorNegative,
        Self::MinorNegative,
        Self::MinorPositive,
        Self::MajorPositive,
        Self::Trading,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::MajorNegative => "major_negative",
            Self::MinorNegative => "minor_negative",
            Self::MinorPositive => "minor_positive",
            Self::MajorPositive => "major_positive",
            Self::Trading => "trading",
        }
    }

    /// Weight, cap, daily decay and the loss on passing it on.
    fn rules(self) -> [i32; 4] {
        match self {
            Self::MajorNegative => [-5, 100, 10, 10],
            Self::MinorNegative => [-1, 200, 20, 20],
            Self::MinorPositive => [1, 25, 1, 5],
            Self::MajorPositive => [5, 20, 0, 20],
            Self::Trading => [1, 25, 2, 20],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gossip {
    pub target: u128,
    pub kind: GossipKind,
    pub value: i32,
}

/// Gossip below this is forgotten.
const GOSSIP_FLOOR: i32 = 2;

/// A remembered block. The slot is local to this run and saves by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub dimension: u8,
    pub pos: BlockPos,
}

#[derive(Clone, Default)]
pub struct Memories {
    pub home: Option<Place>,
    pub job_site: Option<Place>,
    pub potential_job_site: Option<Place>,
    pub meeting_point: Option<Place>,
    pub last_slept: Option<i64>,
    pub last_woken: Option<i64>,
    pub last_worked_at_poi: Option<i64>,
    /// Memories Glowberry doesn't use, kept as they were saved.
    pub other: Option<Box<Compound>>,
}

/// A villager's home, its job sites and its bell.
pub type Places = [Option<Place>; 4];

impl Memories {
    pub fn places(&self) -> Places {
        [
            self.home,
            self.job_site,
            self.potential_job_site,
            self.meeting_point,
        ]
    }
}

const PLACES: [&str; 4] = [
    "minecraft:home",
    "minecraft:job_site",
    "minecraft:potential_job_site",
    "minecraft:meeting_point",
];
const TIMES: [&str; 3] = [
    "minecraft:last_slept",
    "minecraft:last_woken",
    "minecraft:last_worked_at_poi",
];

impl Memories {
    pub fn places_mut(&mut self) -> [&mut Option<Place>; 4] {
        [
            &mut self.home,
            &mut self.job_site,
            &mut self.potential_job_site,
            &mut self.meeting_point,
        ]
    }

    fn times(&mut self) -> [&mut Option<i64>; 3] {
        [
            &mut self.last_slept,
            &mut self.last_woken,
            &mut self.last_worked_at_poi,
        ]
    }

    fn read(&mut self, memories: &Compound) {
        let mut other = Compound::new();
        for (key, tag) in memories.iter() {
            let entry = tag.as_compound();
            // An expiring memory isn't one of these, so it stays as saved.
            let value = entry
                .filter(|entry| entry.len() == 1)
                .and_then(|entry| entry.get("value"));
            let read = value.is_some_and(|value| {
                if let Some(index) = PLACES.iter().position(|name| *name == key) {
                    read_place(value).is_some_and(|place| {
                        *self.places_mut()[index] = Some(place);
                        true
                    })
                } else if let Some(index) = TIMES.iter().position(|name| *name == key) {
                    value.as_long().is_some_and(|time| {
                        *self.times()[index] = Some(time);
                        true
                    })
                } else {
                    false
                }
            });
            if !read {
                other.insert(key, tag.clone());
            }
        }
        self.other = (!other.is_empty()).then(|| Box::new(other));
    }

    fn write(&self) -> Compound {
        let mut memories = Compound::new();
        let mut this = self.clone();
        for (name, place) in PLACES.iter().zip(this.places_mut()) {
            if let Some(place) = place {
                memories.insert(*name, Compound::new().with("value", write_place(*place)));
            }
        }
        for (name, time) in TIMES.iter().zip(this.times()) {
            if let Some(time) = time {
                memories.insert(*name, Compound::new().with("value", *time));
            }
        }
        if let Some(other) = &self.other {
            for (key, tag) in other.iter() {
                memories.insert(key, tag.clone());
            }
        }
        memories
    }
}

pub(super) fn read_place(tag: &Tag) -> Option<Place> {
    let place = tag.as_compound()?;
    let dimension = place.str("dimension")?;
    let dimension = crate::world::Dimension::names()
        .iter()
        .position(|name| *name == dimension)? as u8;
    let [x, y, z] = place.int_array("pos")?.try_into().ok()?;
    Some(Place {
        dimension,
        pos: BlockPos::new(x, y, z),
    })
}

pub(super) fn write_place(place: Place) -> Compound {
    Compound::new()
        .with(
            "dimension",
            crate::world::Dimension::names()[usize::from(place.dimension)],
        )
        .with(
            "pos",
            Tag::int_array(vec![place.pos.x, place.pos.y, place.pos.z]),
        )
}

pub(super) fn registry_id(registry: &str, name: &str) -> Option<u8> {
    StaticRegistry::get(registry)?
        .id_of(name)
        .and_then(|id| u8::try_from(id).ok())
}

pub(super) fn registry_name(registry: &str, id: u8) -> &'static str {
    StaticRegistry::get(registry)
        .expect("vanilla registry")
        .entries[usize::from(id)]
}

impl Villager {
    pub fn new() -> Self {
        Self {
            kind: registry_id("minecraft:villager_type", "minecraft:plains").expect("plains"),
            profession: registry_id("minecraft:villager_profession", "minecraft:none")
                .expect("no profession"),
            level: 1,
            ..Self::default()
        }
    }

    pub fn profession_name(&self) -> &'static str {
        registry_name("minecraft:villager_profession", self.profession)
    }

    pub fn profession_rules(&self) -> &'static Profession {
        profession(self.profession_name())
    }

    pub fn kind_name(&self) -> &'static str {
        registry_name("minecraft:villager_type", self.kind)
    }

    pub fn set_profession(&mut self, name: &str) {
        let profession = registry_id("minecraft:villager_profession", name).expect("profession");
        if profession != self.profession {
            self.offers = None;
            self.pending_level = false;
        }
        self.profession = profession;
    }

    /// Professions without trades: none and nitwit.
    pub fn trades(&self) -> bool {
        !matches!(
            self.profession_name(),
            "minecraft:none" | "minecraft:nitwit"
        )
    }

    pub fn can_level_up(&self) -> bool {
        (1..5).contains(&self.level) && self.xp >= LEVEL_XP[self.level as usize]
    }

    /// Sets the type the biome at a villager's feet gives it, unless it
    /// already has one for good.
    pub fn settle_kind(&mut self, biome: &str) {
        if !self.finalized {
            self.kind = registry_id("minecraft:villager_type", kind_for_biome(biome))
                .expect("villager type");
            self.finalized = true;
        }
    }

    pub fn inherit_kind(&mut self, kind: u8) {
        self.kind = kind;
        self.finalized = true;
    }

    /// The weighted gossip about `target`, which offsets its prices.
    pub fn reputation(&self, target: u128) -> i32 {
        self.gossips
            .iter()
            .filter(|gossip| gossip.target == target)
            .map(|gossip| gossip.value * gossip.kind.rules()[0])
            .sum()
    }

    /// Adds to what it thinks of `target`, keeping within the kind's cap.
    pub fn add_gossip(&mut self, target: u128, kind: GossipKind, amount: i32) {
        let max = kind.rules()[1];
        if let Some(index) = self
            .gossips
            .iter()
            .position(|gossip| gossip.target == target && gossip.kind == kind)
        {
            let old = self.gossips[index].value;
            let sum = old + amount;
            let value = if sum > max { max.max(old) } else { sum };
            if value < GOSSIP_FLOOR {
                self.gossips.remove(index);
            } else {
                self.gossips[index].value = value;
            }
        } else if amount >= GOSSIP_FLOOR {
            self.gossips.push(Gossip {
                target,
                kind,
                value: amount.min(max),
            });
        }
    }

    /// Ten draws with replacement, weighted by the magnitude of each
    /// rumour's impact on prices. Hearing it twice never adds the values.
    pub fn rumours(&self, rng: &mut crate::rng::Rng) -> smallvec::SmallVec<[Gossip; 10]> {
        let weight = |g: &Gossip| i64::from(g.kind.rules()[0]).abs() * i64::from(g.value.max(0));
        let total: i64 = self.gossips.iter().map(weight).sum();
        let mut selected = smallvec::SmallVec::new();
        if total > 0 {
            for _ in 0..10 {
                let mut draw = rng.between(0, total - 1);
                for &g in &self.gossips {
                    draw -= weight(&g);
                    if draw < 0 {
                        let value = g.value - g.kind.rules()[3];
                        let rumour = Gossip { value, ..g };
                        if value >= GOSSIP_FLOOR && !selected.contains(&rumour) {
                            selected.push(rumour);
                        }
                        break;
                    }
                }
            }
        }
        selected
    }

    pub fn hear(&mut self, gossip: &[Gossip], now: i64) {
        self.brain.next_gossip = now + 1200;
        for &news in gossip {
            if let Some(old) = self
                .gossips
                .iter_mut()
                .find(|g| g.target == news.target && g.kind == news.kind)
            {
                old.value = old.value.max(news.value);
            } else {
                self.gossips.push(news);
            }
        }
    }

    /// A day's forgetting.
    pub fn decay_gossip(&mut self) {
        self.gossips.retain_mut(|gossip| {
            gossip.value -= gossip.kind.rules()[2];
            gossip.value >= GOSSIP_FLOOR
        });
    }

    /// Forgets a day's gossip once a whole day has passed since it last did.
    pub fn age_gossip(&mut self, game_time: i64) {
        if self.last_gossip_decay == 0 {
            self.last_gossip_decay = game_time;
        } else if game_time >= self.last_gossip_decay + 24_000 {
            self.decay_gossip();
            self.last_gossip_decay = game_time;
        }
    }

    /// Reconciles the offers at the job site. Returns whether the customer's
    /// menu needs updated offers, including after a missed work session.
    pub fn restock_at_work(
        &mut self,
        tick: i64,
        day: i64,
        generate: impl FnOnce(&mut Self),
    ) -> bool {
        let previous_day = std::mem::replace(&mut self.last_restock_day, day);
        // Day zero also represents the absence of a previous observation.
        // Saved timestamps and counts can reach the limits of Java's integers.
        if tick > self.last_restock.wrapping_add(RESTOCK_WINDOW)
            || (previous_day > 0 && day > previous_day)
        {
            let missed = RESTOCK_LIMIT.wrapping_sub(self.restocks_today);
            self.restocks_today = 0;
            self.last_restock = tick;
            if missed > 0 {
                // Each missed session treats the offer as completely unused.
                if self.offers.is_none() {
                    generate(self);
                }
                for offer in self.offers.iter_mut().flatten() {
                    offer.uses = 0;
                    offer.demand = offer
                        .demand
                        .wrapping_sub(offer.max_uses.wrapping_mul(missed));
                }
                return true;
            }
        } else if self.restocks_today >= RESTOCK_LIMIT
            || (self.restocks_today != 0 && tick <= self.last_restock.wrapping_add(RESTOCK_SPACING))
        {
            return false;
        }
        if self.offers.is_none() {
            generate(self);
        }
        let Some(offers) = self.offers.as_mut() else {
            // A map search is still running. No result has been used yet.
            return false;
        };
        if offers.iter().all(|offer| offer.uses <= 0) {
            return false;
        }
        for offer in offers {
            let unused = offer.max_uses.wrapping_sub(offer.uses);
            offer.demand = offer.demand.wrapping_add(offer.uses.wrapping_sub(unused));
            offer.uses = 0;
        }
        self.restocks_today += 1;
        self.last_restock = tick;
        true
    }

    /// Recomputes each offer's special price for `customer` from gossip and
    /// the Hero of the Village level, if any.
    pub fn price_for(&mut self, customer: u128, hero: Option<u8>) {
        let reputation = self.reputation(customer);
        // Vanilla works the modifier out in single precision.
        let hero = hero.map_or(0.0, |level| f64::from(0.3_f32 + 0.0625 * f32::from(level)));
        for offer in self.offers.iter_mut().flatten() {
            offer.special_price = 0;
            if reputation != 0 {
                offer.special_price =
                    ((reputation as f32 * offer.price_multiplier).floor() as i32).wrapping_neg();
            }
            if hero > 0.0 {
                let cut = (hero * f64::from(offer.buy.count())).floor() as i32;
                offer.special_price = offer.special_price.wrapping_sub(cut.max(1));
            }
        }
    }

    pub(super) fn read(&mut self, key: &str, value: &Tag) -> bool {
        match key {
            "sleeping_pos" => {
                let Some(&[x, y, z]) = value.as_int_array() else {
                    return false;
                };
                self.sleeping = Some(BlockPos::new(x, y, z));
                true
            }
            // How Glowberry used to save it.
            "SleepingX" | "SleepingY" | "SleepingZ" => {
                let Tag::Int(value) = *value else {
                    return false;
                };
                let pos = self.sleeping.get_or_insert(BlockPos::new(0, 0, 0));
                match key {
                    "SleepingX" => pos.x = value,
                    "SleepingY" => pos.y = value,
                    _ => pos.z = value,
                }
                true
            }
            "VillagerData" => {
                let Some(data) = value.as_compound() else {
                    return false;
                };
                let kind = data.str("type").unwrap_or("minecraft:plains");
                let profession = data.str("profession").unwrap_or("minecraft:none");
                let Some(kind) = registry_id("minecraft:villager_type", kind) else {
                    return false;
                };
                // A job nobody has heard of is no job.
                let profession = registry_id("minecraft:villager_profession", profession)
                    .or_else(|| registry_id("minecraft:villager_profession", "minecraft:none"));
                let Some(profession) = profession else {
                    return false;
                };
                let level = data.int("level").unwrap_or(1);
                self.kind = kind;
                self.profession = profession;
                self.level = level.max(1);
                self.finalized = true;
                // Only the form vanilla writes back counts as read.
                data.len() == 3 && level >= 1
            }
            "VillagerDataFinalized" => {
                self.finalized |= value.as_byte().unwrap_or(0) != 0;
                matches!(value, Tag::Byte(0 | 1))
            }
            "FoodLevel" => value.as_byte().is_some_and(|food| {
                self.food = i32::from(food);
                true
            }),
            "Xp" => read_int(value, &mut self.xp),
            "glowberry:pending_level" => value.as_byte().is_some_and(|pending| {
                self.pending_level = pending != 0;
                true
            }),
            "RestocksToday" => read_int(value, &mut self.restocks_today),
            "LastRestock" => read_long(value, &mut self.last_restock),
            "LastGossipDecay" => read_long(value, &mut self.last_gossip_decay),
            "Gossips" => read_gossips(value).is_some_and(|gossips| {
                self.gossips = gossips;
                true
            }),
            "Offers" => read_offers(value).is_some_and(|offers| {
                self.offers = Some(offers);
                true
            }),
            "Brain" => {
                let Some(memories) = value
                    .as_compound()
                    .filter(|brain| brain.len() == 1)
                    .and_then(|brain| brain.compound("memories"))
                else {
                    return false;
                };
                self.memories.read(memories);
                true
            }
            "Inventory" => Inventory::read(value).is_some_and(|inventory| {
                self.inventory = inventory;
                true
            }),
            _ => false,
        }
    }

    fn write(&self, nbt: &mut Compound) {
        if let Some(bed) = self.sleeping {
            nbt.insert("sleeping_pos", vec![bed.x, bed.y, bed.z]);
        }
        nbt.insert(
            "VillagerData",
            Compound::new()
                .with("type", self.kind_name())
                .with("profession", self.profession_name())
                .with("level", self.level),
        );
        nbt.insert("VillagerDataFinalized", self.finalized);
        nbt.insert("FoodLevel", self.food as i8);
        self.write_trades(nbt);
        if self.pending_level {
            nbt.insert("glowberry:pending_level", true);
        }
        nbt.insert("LastRestock", self.last_restock);
        nbt.insert("LastGossipDecay", self.last_gossip_decay);
        nbt.insert("RestocksToday", self.restocks_today);

        nbt.insert(
            "Brain",
            Compound::new().with("memories", self.memories.write()),
        );
        nbt.insert("Inventory", self.inventory.write());
    }

    pub(crate) fn write_trades(&self, nbt: &mut Compound) {
        nbt.insert(
            "Gossips",
            Tag::list(
                self.gossips
                    .iter()
                    .map(|gossip| {
                        Tag::compound(
                            Compound::new()
                                .with("Target", super::super::saved::uuid_words(gossip.target))
                                .with("Type", gossip.kind.name())
                                .with("Value", gossip.value),
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
        );
        nbt.insert("Xp", self.xp);
        self.write_offers(nbt);
    }

    pub(super) fn write_offers(&self, nbt: &mut Compound) {
        if let Some(offers) = &self.offers {
            nbt.insert(
                "Offers",
                Compound::new().with(
                    "Recipes",
                    Tag::list(
                        offers
                            .iter()
                            .map(|o| Tag::compound(write_offer(o)))
                            .collect::<Vec<_>>(),
                    ),
                ),
            );
        }
    }
}

fn read_int(value: &Tag, into: &mut i32) -> bool {
    value.as_int().is_some_and(|value| {
        *into = value;
        true
    })
}

fn read_long(value: &Tag, into: &mut i64) -> bool {
    value.as_long().is_some_and(|value| {
        *into = value;
        true
    })
}

fn read_gossips(value: &Tag) -> Option<Vec<Gossip>> {
    value
        .as_list()?
        .iter()
        .map(|entry| {
            let entry = entry.as_compound()?;
            if entry.len() != 3 {
                return None;
            }
            let kind = entry.str("Type")?;
            Some(Gossip {
                target: super::super::saved::read_uuid(entry, "Target")?,
                kind: *GossipKind::ALL.iter().find(|k| k.name() == kind)?,
                value: entry.int("Value").filter(|&value| value > 0)?,
            })
        })
        .collect()
}

/// Reads the fields we can save again, accepting defaults written explicitly.
fn read_offers(value: &Tag) -> Option<Vec<Offer>> {
    let offers = value.as_compound()?;
    if offers.len() != 1 {
        return None;
    }
    offers
        .list("Recipes")?
        .iter()
        .map(|entry| {
            let entry = entry.as_compound()?;
            let cost = |key| {
                let cost = entry.compound(key)?;
                ItemStack::from_nbt(cost)
                    .ok()
                    .filter(|stack| !stack.is_empty())
            };
            // Vanilla leaves out fields at their defaults.
            let int = |key, default| match entry.get(key) {
                None => Some(default),
                Some(_) => entry.int(key),
            };
            let offer = Offer {
                buy: cost("buy")?,
                buy_b: match entry.get("buyB") {
                    Some(_) => cost("buyB")?,
                    None => ItemStack::EMPTY,
                },
                sell: ItemStack::from_nbt(entry.compound("sell")?).ok()?,
                uses: int("uses", 0)?,
                max_uses: int("maxUses", 4)?,
                reward_exp: match entry.get("rewardExp") {
                    None => true,
                    Some(_) => entry.bool("rewardExp")?,
                },
                special_price: int("specialPrice", 0)?,
                demand: int("demand", 0)?,
                price_multiplier: match entry.get("priceMultiplier") {
                    None => 0.0,
                    Some(_) => entry.float("priceMultiplier")?,
                },
                xp: int("xp", 1)?,
            };
            // Anything else stays with the villager's unread NBT.
            const FIELDS: [&str; 10] = [
                "buy",
                "buyB",
                "sell",
                "uses",
                "maxUses",
                "rewardExp",
                "specialPrice",
                "demand",
                "priceMultiplier",
                "xp",
            ];
            entry
                .iter()
                .all(|(key, _)| FIELDS.contains(&key))
                .then_some(offer)
        })
        .collect()
}

fn write_offer(offer: &Offer) -> Compound {
    let stack = |stack: &ItemStack| stack.to_nbt(|_| {}).unwrap_or_default();
    let mut nbt = Compound::new().with("buy", stack(&offer.buy));
    if !offer.buy_b.is_empty() {
        nbt.insert("buyB", stack(&offer.buy_b));
    }
    nbt.insert("sell", stack(&offer.sell));
    // Vanilla writes a field only when it differs from its default, in
    // this order.
    let fields: [(&str, Tag, bool); 7] = [
        ("uses", Tag::Int(offer.uses), offer.uses != 0),
        ("maxUses", Tag::Int(offer.max_uses), offer.max_uses != 4),
        (
            "rewardExp",
            Tag::Byte(i8::from(offer.reward_exp)),
            !offer.reward_exp,
        ),
        (
            "specialPrice",
            Tag::Int(offer.special_price),
            offer.special_price != 0,
        ),
        ("demand", Tag::Int(offer.demand), offer.demand != 0),
        (
            "priceMultiplier",
            Tag::Float(offer.price_multiplier),
            offer.price_multiplier != 0.0,
        ),
        ("xp", Tag::Int(offer.xp), offer.xp != 1),
    ];
    for (key, value, written) in fields {
        if written {
            nbt.insert(key, value);
        }
    }
    nbt
}

/// The villager type vanilla gives a biome, plains where it names none.
pub fn kind_for_biome(biome: &str) -> &'static str {
    match biome.strip_prefix("minecraft:").unwrap_or(biome) {
        "badlands" | "desert" | "eroded_badlands" | "wooded_badlands" => "minecraft:desert",
        "bamboo_jungle" | "jungle" | "sparse_jungle" => "minecraft:jungle",
        "savanna_plateau" | "savanna" | "windswept_savanna" => "minecraft:savanna",
        "deep_frozen_ocean" | "frozen_ocean" | "frozen_river" | "ice_spikes" | "snowy_beach"
        | "snowy_taiga" | "snowy_plains" | "grove" | "snowy_slopes" | "frozen_peaks"
        | "jagged_peaks" => "minecraft:snow",
        "swamp" | "mangrove_swamp" => "minecraft:swamp",
        "old_growth_spruce_taiga"
        | "old_growth_pine_taiga"
        | "windswept_gravelly_hills"
        | "windswept_hills"
        | "taiga"
        | "windswept_forest" => "minecraft:taiga",
        _ => "minecraft:plains",
    }
}

/// The biome's name, from its synced registry id.
pub fn biome_name(id: u16) -> &'static str {
    SyncedRegistry::get("minecraft:worldgen/biome")
        .and_then(|registry| registry.entries.get(usize::from(id)).copied())
        .unwrap_or("minecraft:plains")
}

impl Mob {
    // A sighting lasts 600 active ticks. The third byte times walks without a bed.
    pub fn golem_memory(&self) -> u16 {
        u16::from_le_bytes([self.state[0], self.state[1]])
    }
    pub fn wants_golem(&self, now: i64) -> bool {
        self.health > 0.
            && self.villager().is_some_and(|v| {
                v.memories
                    .last_slept
                    .is_some_and(|t| now.saturating_sub(t) < 24000)
            })
            && self.golem_memory() == 0
    }
    pub fn remember_golem(&mut self, ticks: u16) {
        self.state[..2].copy_from_slice(&ticks.to_le_bytes());
    }

    pub fn villager(&self) -> Option<&Villager> {
        if self.data.is_none() || self.type_id.name() != NAME {
            return None;
        }
        self.data()
    }

    pub fn villager_mut(&mut self) -> Option<&mut Villager> {
        if self.data.is_none() || self.type_id.name() != NAME {
            return None;
        }
        self.data_mut()
    }
}

pub(super) fn read_field(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    let read = mob
        .villager_mut()
        .is_some_and(|villager| villager.read(key, value));
    if read
        && key == "Brain"
        && let Some(other) = mob.villager_mut().and_then(|v| v.memories.other.as_mut())
        && let Some(ttl) = other
            .compound("minecraft:golem_detected_recently")
            .and_then(|m| m.long("ttl"))
    {
        other.remove("minecraft:golem_detected_recently");
        mob.remember_golem(ttl.clamp(0, 65535) as u16);
    }
    read
}

pub(super) fn write_fields(mob: &Mob, nbt: &mut Compound) {
    if let Some(villager) = mob.villager() {
        villager.write(nbt);
        if mob.golem_memory() > 0
            && let Some(memories) = nbt
                .compound_mut("Brain")
                .and_then(|b| b.compound_mut("memories"))
        {
            memories.insert(
                "minecraft:golem_detected_recently",
                Compound::new()
                    .with("value", true)
                    .with("ttl", i64::from(mob.golem_memory())),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(name: &str, count: i32) -> ItemStack {
        ItemStack::new(
            glowberry_data::ItemId::from_name(name).unwrap(),
            count,
            None,
        )
    }

    fn trade_offer(uses: i32, max_uses: i32, demand: i32, special_price: i32) -> Offer {
        Offer {
            buy: stack("minecraft:wheat", 20),
            buy_b: ItemStack::EMPTY,
            sell: stack("minecraft:emerald", 1),
            uses,
            max_uses,
            reward_exp: true,
            special_price,
            demand,
            price_multiplier: 0.05,
            xp: 2,
        }
    }

    fn restock_fixture(uses: i32, completed: i32, last: i64) -> Villager {
        let mut villager = Villager::new();
        assert!(villager.read("RestocksToday", &Tag::Int(completed)));
        assert!(villager.read("LastRestock", &Tag::Long(last)));
        let recipes = [
            trade_offer(uses, 4, 10, -3),
            trade_offer(3, 8, 20, 2),
            trade_offer(0, 16, 50, 0),
        ]
        .iter()
        .map(|offer| Tag::compound(write_offer(offer).with("maxUses", offer.max_uses)))
        .collect::<Vec<_>>();
        assert!(villager.read(
            "Offers",
            &Tag::compound(Compound::new().with("Recipes", recipes)),
        ));
        villager
    }

    fn saved_restock(villager: &Villager) -> (i32, i64, Vec<(i32, i32, i32)>) {
        let mut saved = Compound::new();
        villager.write(&mut saved);
        let offers = read_offers(saved.get("Offers").unwrap()).unwrap();
        (
            saved.int("RestocksToday").unwrap(),
            saved.long("LastRestock").unwrap(),
            offers
                .iter()
                .map(|offer| (offer.uses, offer.demand, offer.special_price))
                .collect(),
        )
    }

    fn already_generated(_: &mut Villager) {
        panic!("already generated")
    }

    #[test]
    fn restock_replays_every_vanilla_tick() {
        let Some(path) = std::env::var_os("GLOWBERRY_RESTOCK_TRACE") else {
            return;
        };
        let mut v = restock_fixture(4, 0, 0);
        let mut day = 0;
        let mut next = 1000;
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            match fields.as_slice() {
                ["clock", "limits", _, time] => day = time.parse::<i64>().unwrap() / 24_000,
                ["sellout", "limits", _] => v.offers.as_mut().unwrap()[0].uses = 4,
                ["restock", "limits", tick, ..] => {
                    assert_eq!(tick.parse::<i64>().unwrap(), next);
                    // Missed work updates the menu without counting as a refill.
                    let updated = v.restock_at_work(next, day, already_generated);
                    let filled = updated && v.restocks_today > 0;
                    let mut row = format!(
                        "restock limits {next} {filled} {} {}",
                        v.restocks_today, v.last_restock
                    );
                    for o in v.offers.as_ref().unwrap() {
                        use std::fmt::Write as _;
                        write!(row, " {},{},{}", o.uses, o.demand, o.special_price).unwrap();
                    }
                    assert_eq!(row, line);
                    next += 1;
                }
                _ => {}
            }
        }
        assert_eq!(next, 15_406);
    }

    #[test]
    fn restock_matches_vanilla_daily_limits() {
        // `limits` in tools/mob-probe's `villager-restock` scenario.
        let mut villager = restock_fixture(4, 0, 0);
        assert!(villager.restock_at_work(1000, 0, already_generated));
        assert_eq!(
            saved_restock(&villager),
            (1, 1000, vec![(0, 14, -3), (0, 18, 2), (0, 34, 0)])
        );

        villager.offers.as_mut().unwrap()[0].uses = 4;
        assert!(!villager.restock_at_work(3400, 0, already_generated));
        assert!(villager.restock_at_work(3401, 0, already_generated));
        assert_eq!(
            saved_restock(&villager),
            (2, 3401, vec![(0, 18, -3), (0, 10, 2), (0, 18, 0)])
        );

        villager.offers.as_mut().unwrap()[0].uses = 4;
        assert!(!villager.restock_at_work(3402, 0, already_generated));
        assert!(!villager.restock_at_work(3403, 1, already_generated));
        assert!(villager.restock_at_work(3404, 2, already_generated));
        assert_eq!(
            saved_restock(&villager),
            (1, 3404, vec![(0, 22, -3), (0, 2, 2), (0, 2, 0)])
        );

        assert!(!villager.restock_at_work(15_404, 2, already_generated));
        assert_eq!(villager.last_restock, 3404);
        assert!(villager.restock_at_work(15_405, 2, already_generated));
        assert_eq!(
            saved_restock(&villager),
            (0, 15_405, vec![(0, 18, -3), (0, -6, 2), (0, -14, 0)])
        );
    }

    #[test]
    fn restock_matches_vanilla_missed_work_and_clock_changes() {
        for (completed, expected) in [(0, [2, 4, 18]), (1, [6, 12, 34]), (2, [10, 18, 34])] {
            let mut villager = restock_fixture(2, completed, 500);
            assert!(villager.restock_at_work(12_501, 2, already_generated));
            let (count, last, offers) = saved_restock(&villager);
            assert_eq!((count, last), (i32::from(completed == 2), 12_501));
            assert_eq!(
                offers,
                vec![
                    (0, expected[0], -3),
                    (0, expected[1], 2),
                    (0, expected[2], 0)
                ]
            );
        }

        let mut villager = restock_fixture(2, 2, 500);
        assert!(!villager.restock_at_work(1000, 2, already_generated));
        assert!(!villager.restock_at_work(1001, 2, already_generated));
        assert!(!villager.restock_at_work(1002, 1, already_generated));
        assert!(villager.restock_at_work(1003, 2, already_generated));
        assert_eq!(
            saved_restock(&villager),
            (1, 1003, vec![(0, 10, -3), (0, 18, 2), (0, 34, 0)])
        );
    }

    #[test]
    fn restock_loads_explicit_offer_capacity() {
        let mut villager = restock_fixture(4, 0, 13_000);
        let offers = villager.offers.as_ref().unwrap();
        assert_eq!(offers[0].max_uses, 4);
        assert!(offers[0].out_of_stock());
        assert!(villager.restock_at_work(13_000, 1, already_generated));
        assert_eq!(saved_restock(&villager).2[0], (0, 14, -3));
    }

    #[test]
    fn restock_wraps_extreme_saved_counters_like_vanilla() {
        for (completed, last) in [(2, i64::MAX), (i32::MIN, 0)] {
            let mut villager = restock_fixture(4, completed, last);
            assert!(villager.restock_at_work(13_000, 1, already_generated));
            assert_eq!(
                saved_restock(&villager),
                (1, 13_000, vec![(0, 14, -3), (0, 18, 2), (0, 34, 0)])
            );
        }
    }

    #[test]
    fn reputation_changes_the_special_price() {
        let mut villager = Villager::new();
        villager.offers = Some(vec![trade_offer(0, 16, 0, 0)]);
        // Two trades' worth of trading gossip, and a cure.
        villager.add_gossip(7, GossipKind::Trading, 2);
        villager.add_gossip(7, GossipKind::Trading, 2);
        villager.add_gossip(7, GossipKind::MajorPositive, 20);
        villager.add_gossip(7, GossipKind::MinorPositive, 25);
        assert_eq!(villager.reputation(7), 4 + 100 + 25);
        villager.price_for(7, None);
        let offer = &villager.offers.as_ref().unwrap()[0];
        assert_eq!(offer.special_price, -6);
        assert_eq!(offer.cost_a(), 14);
    }

    #[test]
    fn gossip_caps_and_decays() {
        let mut villager = Villager::new();
        villager.add_gossip(1, GossipKind::MinorNegative, 25);
        for _ in 0..10 {
            villager.add_gossip(1, GossipKind::MinorNegative, 25);
        }
        assert_eq!(villager.reputation(1), -200);
        villager.add_gossip(2, GossipKind::Trading, 3);
        villager.decay_gossip();
        assert_eq!(villager.gossips.len(), 1);
        assert_eq!(villager.reputation(1), -180);
    }
}
