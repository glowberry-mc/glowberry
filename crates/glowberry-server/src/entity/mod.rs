//! Entities other than players. Owned by the game thread.
//!
//! Following docs/memory.md: each entity type has a pool of plain structs
//! with slots reused through a free list, entities tick in the order they
//! joined the level (a level-wide list, not pool by pool), area lookups go
//! section by section with each section in insertion order, and network ids
//! are handed out once and never reused.

pub mod arrow;
pub mod attributes;
pub mod boat;
pub mod bobber;
pub mod cart;
pub mod cloud;
pub mod crystal;
pub mod current;
pub mod cushion;
pub mod edit;
pub mod eye;
pub mod falling_block;
pub mod fireball;
pub mod frame;
pub mod item;
pub mod mob;
pub mod ominous;
pub mod orb;
pub mod painting;
pub mod physics;
pub mod projectile;
pub mod prop;
pub mod riding;
pub mod saved;
pub mod stand;
pub mod tnt;
mod tracking;

use tracking::Tracked;
pub(crate) use tracking::{FlightUpdates, Tracking};

use std::{collections::HashMap, hash::BuildHasherDefault, sync::Arc};

use glowberry_data::Aabb;
use glowberry_nbt::Compound;
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use crate::{
    block::Felt,
    rng::Rng,
    world::{ChunkHasher, chunk::ChunkPos},
};
use arrow::Arrow;
use boat::Boat;
use bobber::Bobber;
use cart::Cart;
use cloud::Cloud;
use crystal::Crystal;
use eye::Eye;
use falling_block::FallingBlock;
use fireball::Fireball;
use item::DroppedItem;
use mob::{Mob, MobRegistry};
use ominous::OminousItem;
use orb::Orb;
use physics::Terrain;
use saved::StoredEntity;
use tnt::PrimedTnt;

/// A 16 block cube of the world, packed for use as a key.
type SectionKey = u64;

fn section_around(pos: [f64; 3]) -> [i64; 3] {
    pos.map(|v| (v.floor() as i64) >> 4)
}

fn section_of(pos: [f64; 3]) -> SectionKey {
    section_key(section_around(pos))
}

fn section_key([x, y, z]: [i64; 3]) -> SectionKey {
    // 22 bits each for x and z, 20 for y: far beyond the world's limits.
    ((x as u64 & 0x3F_FFFF) << 42) | ((z as u64 & 0x3F_FFFF) << 20) | (y as u64 & 0xF_FFFF)
}

/// Undoes `section_key`. Shifting down again brings back the sign.
fn section_at(key: SectionKey) -> [i64; 3] {
    [
        key as i64 >> 42,
        (key << 44) as i64 >> 44,
        (key << 22) as i64 >> 42,
    ]
}

/// Where a section comes when vanilla looks through a box.
type SectionRank = (i64, SectionKey);

fn rank(section: [i64; 3]) -> SectionRank {
    (section[0], section_key(section))
}

/// The sections vanilla looks through for whatever a selector's box or distance
/// takes in. It misses an entity in any other, however far that one reaches.
#[derive(Clone, Copy)]
pub struct Window {
    lo: [i64; 3],
    hi: [i64; 3],
}

impl Window {
    pub fn around(area: &Aabb) -> Self {
        let [x, y, z] = area.min;
        let [to_x, to_y, to_z] = area.max;
        let mut lo = section_around([x - 2.0, y - 4.0, z - 2.0]);
        let mut hi = section_around([to_x + 2.0, to_y, to_z + 2.0]);
        // A key holds no more of y than this.
        lo[1] = lo[1].max(-1 << 19);
        hi[1] = hi[1].min((1 << 19) - 1);
        Self { lo, hi }
    }

    fn covers(&self, section: [i64; 3]) -> bool {
        (0..3).all(|axis| (self.lo[axis]..=self.hi[axis]).contains(&section[axis]))
    }

    /// Whether an entity at `pos` is in one of them.
    pub fn holds(&self, pos: [f64; 3]) -> bool {
        self.covers(section_around(pos))
    }
}

/// Pool and index are packed into four bytes in the tick and section lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Slot(u32);

impl Slot {
    fn new(pool: usize, index: usize) -> Self {
        assert!(index < 1 << 24);
        Self(((pool as u32) << 24) | index as u32)
    }

    pub fn pool(self) -> usize {
        (self.0 >> 24) as usize
    }

    pub fn is_mob(self) -> bool {
        self.pool() >= FIRST_MOB
    }

    /// Whether one blow is all it takes to break it.
    pub fn is_fixture(self) -> bool {
        matches!(self.pool(), FRAMES | PAINTINGS | CUSHIONS)
    }

    /// Whether it is an arrow, a trident or anything else shot or thrown.
    pub fn is_projectile(self) -> bool {
        matches!(
            self.pool(),
            ARROWS | FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES
        )
    }

    /// Whether it stands in a projectile's way without being alive.
    pub fn is_object(self) -> bool {
        matches!(self.pool(), CRYSTALS | BOATS | CARTS | FALLING_BLOCKS | TNT)
    }

    fn index(self) -> usize {
        (self.0 & 0xff_ffff) as usize
    }
}

pub const ITEMS: usize = 0;
pub const ORBS: usize = 1;
pub const ARROWS: usize = 2;
pub const FALLING_BLOCKS: usize = 3;
pub const TNT: usize = 4;
pub const FIREBALLS: usize = 5;
pub const LARGE_FIREBALLS: usize = 6;
pub const EYES: usize = 7;
pub const ICE_BALLS: usize = 8;
pub const SNOWBALLS: usize = 9;
pub const EGGS: usize = 10;
pub const BOTTLES: usize = 11;
pub const PEARLS: usize = 12;
pub const SPLASH_POTIONS: usize = 13;
pub const LINGERING_POTIONS: usize = 14;
pub const ROCKETS: usize = 15;
pub const WIND_CHARGES: usize = 16;
pub const BOBBERS: usize = 17;
pub const CLOUDS: usize = 18;
pub const CARTS: usize = CLOUDS + 1;
pub const CRYSTALS: usize = CARTS + 1;
pub const BOATS: usize = CRYSTALS + 1;
pub const FRAMES: usize = BOATS + 1;
pub const FANGS: usize = FRAMES + 1;
pub const PAINTINGS: usize = FANGS + 1;
pub const OMINOUS_ITEMS: usize = PAINTINGS + 1;
pub const STANDS: usize = OMINOUS_ITEMS + 1;
/// Displays, interactions and markers.
pub const PROPS: usize = STANDS + 1;
pub const CUSHIONS: usize = PROPS + 1;
pub const FIRST_MOB: usize = CUSHIONS + 1;

/// Where viewers last saw an entity that only commands move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub pos: [f64; 3],
    pub pitch: f32,
    pub yaw: f32,
    pub on_ground: bool,
}

/// Stationary entities only need what viewers saw while a command's change
/// is waiting for their next tracking update.
#[derive(Clone, Default)]
pub struct StationarySync {
    // Fangs use yaw for their attack. Only the tracker and commands use pitch.
    pitch: f32,
    delay: u8,
    before: Option<Box<Shown>>,
}

impl StationarySync {
    /// To call with what viewers see now, before changing it.
    fn changing(&mut self, now: Shown) {
        self.before.get_or_insert_with(|| Box::new(now));
    }

    /// What to show a new viewer of an entity that is now at `now`. The next
    /// update moves everybody on from there.
    pub fn shown(&self, now: Shown) -> Shown {
        self.before.as_deref().copied().unwrap_or(now)
    }

    pub fn update(&mut self, interval: u8) -> Option<Shown> {
        if self.delay > 0 {
            self.delay -= 1;
            return None;
        }
        self.delay = interval - 1;
        self.before.take().map(|before| *before)
    }
}

#[derive(Clone)]
pub struct Fangs {
    pub sync: StationarySync,
    pub id: i32,
    pub uuid: u128,
    pub pos: [f64; 3],
    pub yaw: f32,
    pub owner: u128,
    pub warmup: i32,
    pub on_ground: bool,
    pub saved: saved::SavedFields,
}

impl Fangs {
    pub fn now(&self) -> Shown {
        Shown {
            pos: self.pos,
            yaw: self.yaw,
            pitch: self.sync.pitch,
            on_ground: self.on_ground,
        }
    }
}

struct Pool<T> {
    entries: Vec<Option<T>>,
    free: Vec<u32>,
}

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<T> Pool<T> {
    fn add(&mut self, pool: usize, value: T) -> Slot {
        let index = self.free.pop().map_or(self.entries.len(), |i| i as usize);
        if index == self.entries.len() {
            self.entries.push(Some(value));
        } else {
            self.entries[index] = Some(value);
        }
        Slot::new(pool, index)
    }

    fn get(&self, slot: Slot) -> &T {
        self.entries[slot.index()].as_ref().expect("live slot")
    }

    fn get_mut(&mut self, slot: Slot) -> &mut T {
        self.entries[slot.index()].as_mut().expect("live slot")
    }

    fn remove(&mut self, slot: Slot) {
        self.entries[slot.index()] = None;
        self.free.push(slot.index() as u32);
    }
}

/// How far through `order` a pass has got, and where it stops.
struct Pass {
    next: usize,
    end: usize,
}

#[derive(Default)]
pub struct Entities {
    items: Pool<DroppedItem>,
    orbs: Pool<Tracked<Orb>>,
    arrows: Pool<Tracked<Arrow>>,
    falling_blocks: Pool<Tracked<FallingBlock>>,
    tnt: Pool<PrimedTnt>,
    fireballs: Pool<Tracked<Fireball>>,
    large_fireballs: Pool<Tracked<Fireball>>,
    thrown: [Pool<Tracked<Fireball>>; BOBBERS - ICE_BALLS],
    bobbers: Pool<Tracked<Bobber>>,
    clouds: Pool<Cloud>,
    boats: Pool<Boat>,
    carts: Pool<Cart>,
    eyes: Pool<Tracked<Eye>>,
    fangs: Pool<Fangs>,
    crystals: Pool<Crystal>,
    frames: Pool<frame::Frame>,
    paintings: Pool<painting::Painting>,
    ominous_items: Pool<OminousItem>,
    stands: Pool<stand::Stand>,
    props: Pool<prop::Prop>,
    cushions: Pool<cushion::Cushion>,
    mobs: Vec<Pool<Mob>>,
    /// The mobs whose bodies have parts, by id, with how many each has.
    jointed: Vec<(i32, u8)>,
    pub links: riding::Links,
    /// Victim id to attacker id and victim tick. Only mobs hit in this session need an entry.
    pub(crate) attackers: HashMap<i32, (i32, u32)>,
    /// Those a command gave a new maximum health. What they have over it goes
    /// on their next turn.
    pub(crate) refitted: std::collections::HashSet<i32>,
    /// Short-lived neutral anger activation / scan delay per mob entity id.
    pub(crate) neutral_pending: HashMap<i32, mob::PendingAnger>,
    /// Active door-breaking progress per mob entity id.
    pub(crate) door_breaks: HashMap<i32, mob::DoorBreak>,
    /// Zombies on their way to turtle eggs, by entity id. Kept as `guides`.
    pub(crate) egg_raids: HashMap<i32, mob::EggRaid>,
    /// The way to a landmark for each fed dolphin, by entity id. Its goal
    /// takes the entry out each tick and only puts it back to carry on.
    pub(crate) guides: HashMap<i32, crate::game::Guide>,
    /// Chunks last held for the guide whose search is loading a start.
    pub(crate) guide_view: Option<crate::world::View>,
    pub(crate) waypoints: Vec<(i32, u128, crate::game::scoreboard::Beacon)>,
    pub portal_exits: Vec<(ChunkPos, u64)>,
    pub(crate) pearl_holds: Vec<(ChunkPos, i64)>,
    order: Vec<Slot>,
    pass: Option<Pass>,
    /// Slots to free once the pass is over. Whoever has one can still look.
    gone: Vec<Slot>,
    sections: HashMap<SectionKey, Vec<Slot>>,
    by_id: HashMap<i32, Slot, BuildHasherDefault<ChunkHasher>>,
}

impl Entities {
    pub fn new(mobs: &MobRegistry) -> Self {
        Self {
            mobs: (0..mobs.len()).map(|_| Pool::default()).collect(),
            ..Self::default()
        }
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn at(&self, index: usize) -> Slot {
        self.order[index]
    }

    pub fn by_id(&self, id: i32) -> Option<Slot> {
        self.by_id.get(&id).copied()
    }

    /// The mob one of whose parts has this id, with the number of the part.
    /// Parts count from one.
    pub fn by_part(&self, id: i32) -> Option<(Slot, u8)> {
        self.jointed.iter().find_map(|&(owner, count)| {
            let part = u8::try_from(id.checked_sub(owner)?).ok()?;
            let slot = (1..=count).contains(&part).then(|| self.by_id(owner))?;
            Some((slot?, part))
        })
    }

    /// The client creates a body's parts when it sees the body.
    pub(crate) fn tracking_id(&self, id: i32) -> i32 {
        self.by_part(id).map_or(id, |(_, n)| id - i32::from(n))
    }

    /// A bounded selector reaches the parts through the owner's box.
    pub(crate) fn part_slots<'a>(
        &'a self,
        slot: Slot,
        area: &Aabb,
    ) -> impl Iterator<Item = Slot> + use<'a> {
        let body = slot.is_mob().then(|| self.mob(slot));
        let count = body
            .and_then(|mob| mob.ty.hooks.parts)
            .filter(|_| intersects(area, &self.volume(slot)))
            .map_or(0, mob::Parts::count);
        (1..=count).filter_map(move |n| self.by_id(body?.id + i32::from(n)))
    }

    pub(crate) fn place_parts(&mut self, slot: Slot) {
        let mob = self.mobs[slot.pool() - FIRST_MOB].get(slot);
        let Some(parts) = mob.ty.hooks.parts else {
            return;
        };
        let owner = mob.id;
        for (offset, &Aabb { min, max }) in (1..).zip((parts.boxes)(mob)) {
            let slot = self.by_id[&(owner + offset)];
            self.props.get_mut(slot).pos =
                [(min[0] + max[0]) * 0.5, min[1], (min[2] + max[2]) * 0.5];
        }
    }

    /// Every part of a living body near `area`, wherever the rest of it is.
    pub fn visit_parts(&self, area: &Aabb, mut visit: impl FnMut(Slot, u8, Aabb)) {
        for &(id, _) in &self.jointed {
            let slot = self.by_id(id).expect("a live jointed mob");
            let mob = self.mob(slot);
            let Some(parts) = mob.ty.hooks.parts.filter(|_| mob.health > 0.) else {
                continue;
            };
            for (part, bounds) in (1..).zip((parts.boxes)(mob)) {
                if intersects(area, bounds) {
                    visit(slot, part, *bounds);
                }
            }
        }
    }

    pub fn item(&self, slot: Slot) -> &DroppedItem {
        debug_assert_eq!(slot.pool(), ITEMS);
        self.items.get(slot)
    }

    pub fn item_mut(&mut self, slot: Slot) -> &mut DroppedItem {
        debug_assert_eq!(slot.pool(), ITEMS);
        self.items.get_mut(slot)
    }

    pub fn orb(&self, slot: Slot) -> &Orb {
        debug_assert_eq!(slot.pool(), ORBS);
        &self.orbs.get(slot).body
    }

    pub fn orb_mut(&mut self, slot: Slot) -> &mut Orb {
        debug_assert_eq!(slot.pool(), ORBS);
        &mut self.orbs.get_mut(slot).body
    }

    pub fn arrow(&self, slot: Slot) -> &Arrow {
        debug_assert_eq!(slot.pool(), ARROWS);
        &self.arrows.get(slot).body
    }

    pub fn arrow_mut(&mut self, slot: Slot) -> &mut Arrow {
        debug_assert_eq!(slot.pool(), ARROWS);
        &mut self.arrows.get_mut(slot).body
    }

    pub fn falling_block(&self, slot: Slot) -> &FallingBlock {
        debug_assert_eq!(slot.pool(), FALLING_BLOCKS);
        &self.falling_blocks.get(slot).body
    }

    pub fn tnt(&self, slot: Slot) -> &PrimedTnt {
        debug_assert_eq!(slot.pool(), TNT);
        self.tnt.get(slot)
    }

    pub fn tnt_mut(&mut self, slot: Slot) -> &mut PrimedTnt {
        debug_assert_eq!(slot.pool(), TNT);
        self.tnt.get_mut(slot)
    }

    pub fn cart(&self, slot: Slot) -> &Cart {
        debug_assert_eq!(slot.pool(), CARTS);
        self.carts.get(slot)
    }

    pub fn cart_mut(&mut self, slot: Slot) -> &mut Cart {
        debug_assert_eq!(slot.pool(), CARTS);
        self.carts.get_mut(slot)
    }

    pub fn add_cart(&mut self, entity: Cart) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.carts.add(CARTS, entity);
        self.insert(slot, id, pos)
    }

    pub fn boat(&self, slot: Slot) -> &Boat {
        debug_assert_eq!(slot.pool(), BOATS);
        self.boats.get(slot)
    }

    pub fn boat_mut(&mut self, slot: Slot) -> &mut Boat {
        debug_assert_eq!(slot.pool(), BOATS);
        self.boats.get_mut(slot)
    }

    fn restore_lead(&mut self, id: i32, extra: &mut Option<Arc<Compound>>) {
        if let Some(target) = riding::LeadTarget::take(extra) {
            self.links.set_lead(riding::Lead {
                mob: id,
                holder: 0,
                unresolved_ticks: 0,
                target,
                spin: 0.,
            });
        }
    }

    pub fn add_boat(&mut self, mut entity: Boat) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        self.restore_lead(id, &mut entity.cargo.saved.extra);
        let slot = self.boats.add(BOATS, entity);
        self.insert(slot, id, pos)
    }

    pub fn cloud(&self, slot: Slot) -> &Cloud {
        debug_assert_eq!(slot.pool(), CLOUDS);
        self.clouds.get(slot)
    }

    pub fn cloud_mut(&mut self, slot: Slot) -> &mut Cloud {
        debug_assert_eq!(slot.pool(), CLOUDS);
        self.clouds.get_mut(slot)
    }

    /// A large cloud can reach across several section boundaries.
    pub fn clouds_in(&self, area: Aabb) -> impl Iterator<Item = (Slot, &Cloud)> {
        self.clouds
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| Some((Slot::new(CLOUDS, i), entry.as_ref()?)))
            .filter(move |(_, cloud)| !cloud.removed && intersects(&area, &cloud.bounds()))
    }

    pub fn add_cloud(&mut self, mut entity: Cloud) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        entity.first_update = true;
        entity.sent_velocity = entity.saved.motion().map(|v| v as f32);
        let slot = self.clouds.add(CLOUDS, entity);
        self.insert(slot, id, pos)
    }

    pub fn bobber(&self, slot: Slot) -> &Bobber {
        debug_assert_eq!(slot.pool(), BOBBERS);
        &self.bobbers.get(slot).body
    }

    pub fn bobber_mut(&mut self, slot: Slot) -> &mut Bobber {
        debug_assert_eq!(slot.pool(), BOBBERS);
        &mut self.bobbers.get_mut(slot).body
    }

    pub fn add_bobber(&mut self, entity: Bobber) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.bobbers.add(
            BOBBERS,
            Tracked {
                tracking: Tracking::new(pos, entity.velocity, entity.rotation(), entity.grounded()),
                body: entity,
            },
        );
        self.insert(slot, id, pos)
    }

    pub fn painting(&self, slot: Slot) -> &painting::Painting {
        self.paintings.get(slot)
    }
    pub fn painting_mut(&mut self, slot: Slot) -> &mut painting::Painting {
        self.paintings.get_mut(slot)
    }
    pub fn add_painting(&mut self, entity: painting::Painting) -> Slot {
        let (id, pos) = (entity.id, entity.position());
        let slot = self.paintings.add(PAINTINGS, entity);
        self.insert(slot, id, pos)
    }

    pub fn cushion(&self, slot: Slot) -> &cushion::Cushion {
        self.cushions.get(slot)
    }
    pub fn cushion_mut(&mut self, slot: Slot) -> &mut cushion::Cushion {
        self.cushions.get_mut(slot)
    }
    pub fn add_cushion(&mut self, entity: cushion::Cushion) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.cushions.add(CUSHIONS, entity);
        self.insert(slot, id, pos)
    }

    pub fn frame(&self, slot: Slot) -> &frame::Frame {
        self.frames.get(slot)
    }
    pub fn frame_mut(&mut self, slot: Slot) -> &mut frame::Frame {
        self.frames.get_mut(slot)
    }
    pub fn has_frames(&self) -> bool {
        self.frames.entries.len() > self.frames.free.len()
    }

    /// What a comparator reads from the frame in a cell that faces this way,
    /// if there is just the one.
    pub fn frame_signal(
        &self,
        at: BlockPos,
        face: glowberry_data::property::Direction,
    ) -> Option<u8> {
        if !self.has_frames() {
            return None;
        }
        let corner = [at.x, at.y, at.z].map(f64::from);
        let cell = Aabb {
            min: corner,
            max: corner.map(|v| v + 1.0),
        };
        let (mut signal, mut found) = (0, 0);
        self.visit_sections(&cell, |slot| {
            if slot.pool() == FRAMES {
                let frame = self.frame(slot);
                if !frame.removed && frame.anchor == at && frame.face == face {
                    signal = frame.signal();
                    found += 1;
                }
            }
        });
        (found == 1).then_some(signal)
    }

    #[cfg(test)]
    pub fn frames(&self) -> impl Iterator<Item = &frame::Frame> {
        self.frames
            .entries
            .iter()
            .flatten()
            .filter(|frame| !frame.removed)
    }
    pub fn add_frame(&mut self, entity: frame::Frame) -> Slot {
        let (id, pos) = (entity.id, entity.position());
        let slot = self.frames.add(FRAMES, entity);
        self.insert(slot, id, pos)
    }

    pub fn crystal(&self, slot: Slot) -> &Crystal {
        debug_assert_eq!(slot.pool(), CRYSTALS);
        self.crystals.get(slot)
    }

    pub fn crystal_mut(&mut self, slot: Slot) -> &mut Crystal {
        debug_assert_eq!(slot.pool(), CRYSTALS);
        self.crystals.get_mut(slot)
    }

    pub fn eye(&self, slot: Slot) -> &Eye {
        debug_assert_eq!(slot.pool(), EYES);
        &self.eyes.get(slot).body
    }

    pub fn eye_mut(&mut self, slot: Slot) -> &mut Eye {
        debug_assert_eq!(slot.pool(), EYES);
        &mut self.eyes.get_mut(slot).body
    }

    pub fn is_guided(&self, slot: Slot) -> bool {
        slot.pool() == LARGE_FIREBALLS && self.fireball(slot).guided()
    }

    pub fn fireball(&self, slot: Slot) -> &Fireball {
        match slot.pool() {
            LARGE_FIREBALLS => &self.large_fireballs.get(slot).body,
            FIREBALLS => &self.fireballs.get(slot).body,
            pool @ ICE_BALLS..=WIND_CHARGES => &self.thrown[pool - ICE_BALLS].get(slot).body,
            _ => unreachable!("ball projectile slot"),
        }
    }

    pub fn fireball_mut(&mut self, slot: Slot) -> &mut Fireball {
        match slot.pool() {
            LARGE_FIREBALLS => &mut self.large_fireballs.get_mut(slot).body,
            FIREBALLS => &mut self.fireballs.get_mut(slot).body,
            pool @ ICE_BALLS..=WIND_CHARGES => {
                &mut self.thrown[pool - ICE_BALLS].get_mut(slot).body
            }
            _ => unreachable!("ball projectile slot"),
        }
    }

    pub fn falling_block_mut(&mut self, slot: Slot) -> &mut FallingBlock {
        debug_assert_eq!(slot.pool(), FALLING_BLOCKS);
        &mut self.falling_blocks.get_mut(slot).body
    }

    pub fn has_arrows(&self) -> bool {
        self.arrows.entries.len() != self.arrows.free.len()
    }

    pub fn find_mob_by_uuid(&self, uuid: u128) -> Option<Slot> {
        self.order
            .iter()
            .copied()
            .find(|&slot| Self::is_mob(slot) && self.mob(slot).uuid.as_u128() == uuid)
    }

    /// Finds a mob or a boat, either of which can hold a lead.
    pub fn find_led(&self, uuid: u128) -> Option<Slot> {
        self.order.iter().copied().find(|&slot| {
            (Self::is_mob(slot) || slot.pool() == BOATS) && self.identity(slot).1 == uuid
        })
    }

    pub fn is_mob(slot: Slot) -> bool {
        slot.pool() >= FIRST_MOB
    }

    pub fn mob(&self, slot: Slot) -> &Mob {
        self.mobs[slot.pool() - FIRST_MOB].get(slot)
    }

    pub fn mob_mut(&mut self, slot: Slot) -> &mut Mob {
        self.mobs[slot.pool() - FIRST_MOB].get_mut(slot)
    }

    #[cfg(test)]
    pub fn slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|slot| slot.pool() == ITEMS)
    }

    #[cfg(test)]
    pub(crate) fn knots(&self) -> impl Iterator<Item = &prop::Prop> {
        self.all_slots()
            .filter(|&s| self.is_knot(s) && !self.removed(s))
            .map(|s| self.prop(s))
    }

    pub fn all_slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.order.iter().copied()
    }

    /// A reconnect can restore an entity before its old slot is swept.
    pub(crate) fn live_uuids(&self) -> impl Iterator<Item = u128> + '_ {
        self.all_slots()
            .filter(|&slot| !self.removed(slot))
            .map(|slot| self.identity(slot).1)
    }

    pub fn orb_slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|slot| slot.pool() == ORBS)
    }

    /// Iterate a single species directly. Rare prey like endermites usually
    /// have an empty pool even where there are many nearby mobs.
    pub fn of_type(&self, ty: mob::RegisteredMob) -> impl Iterator<Item = (Slot, &Mob)> {
        let pool = usize::from(ty.pool);
        self.mobs[pool - FIRST_MOB]
            .entries
            .iter()
            .enumerate()
            .filter_map(move |(index, entry)| Some((Slot::new(pool, index), entry.as_ref()?)))
            .filter(|(_, mob)| mob.death_ticks < 20)
    }

    pub fn mob_slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|slot| slot.pool() >= FIRST_MOB)
    }

    pub fn add_item(&mut self, entity: DroppedItem) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.items.add(ITEMS, entity);
        self.insert(slot, id, pos)
    }

    pub fn add_orb(&mut self, entity: Orb) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.orbs.add(
            ORBS,
            Tracked {
                tracking: Tracking::new(pos, entity.velocity, entity.rotation, entity.on_ground),
                body: entity,
            },
        );
        self.insert(slot, id, pos)
    }

    pub fn add_arrow(&mut self, entity: Arrow) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.arrows.add(
            ARROWS,
            Tracked {
                tracking: Tracking {
                    mode: FlightUpdates::AlwaysMoveAndTurn,
                    ..Tracking::new(pos, entity.velocity, entity.rotation, entity.on_ground)
                },
                body: entity,
            },
        );
        self.insert(slot, id, pos)
    }

    pub fn add_falling_block(&mut self, entity: FallingBlock) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.falling_blocks.add(
            FALLING_BLOCKS,
            Tracked {
                tracking: Tracking::new(pos, entity.velocity, entity.rotation, entity.on_ground),
                body: entity,
            },
        );
        self.insert(slot, id, pos)
    }

    pub fn add_tnt(&mut self, entity: PrimedTnt) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.tnt.add(TNT, entity);
        self.insert(slot, id, pos)
    }

    pub fn add_crystal(&mut self, mut entity: Crystal) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        entity.sent_velocity = Some(entity.velocity.map(|v| v as f32));
        let slot = self.crystals.add(CRYSTALS, entity);
        self.insert(slot, id, pos)
    }

    pub fn add_fangs(&mut self, entity: Fangs) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.fangs.add(FANGS, entity);
        self.insert(slot, id, pos)
    }
    pub fn fangs(&self, slot: Slot) -> &Fangs {
        self.fangs.get(slot)
    }
    pub fn fangs_mut(&mut self, slot: Slot) -> &mut Fangs {
        self.fangs.get_mut(slot)
    }

    pub fn add_ominous_item(&mut self, entity: OminousItem) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.ominous_items.add(OMINOUS_ITEMS, entity);
        self.insert(slot, id, pos)
    }
    pub fn ominous_item(&self, slot: Slot) -> &OminousItem {
        self.ominous_items.get(slot)
    }
    pub fn ominous_item_mut(&mut self, slot: Slot) -> &mut OminousItem {
        self.ominous_items.get_mut(slot)
    }

    pub fn stand(&self, slot: Slot) -> &stand::Stand {
        debug_assert_eq!(slot.pool(), STANDS);
        self.stands.get(slot)
    }
    pub fn stand_mut(&mut self, slot: Slot) -> &mut stand::Stand {
        debug_assert_eq!(slot.pool(), STANDS);
        self.stands.get_mut(slot)
    }
    pub fn add_stand(&mut self, mut entity: stand::Stand) -> Slot {
        entity.sent_angles =
            [entity.yaw, entity.pitch].map(glowberry_protocol::packets::play::pack_angle);
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.stands.add(STANDS, entity);
        self.insert(slot, id, pos)
    }

    pub fn prop(&self, slot: Slot) -> &prop::Prop {
        debug_assert_eq!(slot.pool(), PROPS);
        self.props.get(slot)
    }

    pub(crate) fn is_knot(&self, slot: Slot) -> bool {
        slot.pool() == PROPS && self.prop(slot).is_knot()
    }

    /// Hanging targets a projectile can hit or a fishing line can catch.
    pub(crate) fn is_hanging_target(&self, slot: Slot) -> bool {
        slot.is_fixture() || self.is_knot(slot)
    }

    pub fn prop_mut(&mut self, slot: Slot) -> &mut prop::Prop {
        debug_assert_eq!(slot.pool(), PROPS);
        self.props.get_mut(slot)
    }
    pub fn add_prop(&mut self, mut entity: prop::Prop) -> Slot {
        entity.sync_pos();
        entity.resend();
        entity.sent_angles = entity
            .rotation
            .map(glowberry_protocol::packets::play::pack_angle);
        entity.set(prop::flag::SENT_GROUNDED, entity.is(prop::flag::GROUNDED));
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.props.add(PROPS, entity);
        self.insert(slot, id, pos)
    }

    pub fn add_eye(&mut self, entity: Eye) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let slot = self.eyes.add(
            EYES,
            Tracked {
                tracking: Tracking::new(pos, entity.velocity, entity.rotation, false),
                body: entity,
            },
        );
        self.insert(slot, id, pos)
    }

    pub fn player_pearls(&self) -> impl Iterator<Item = &Fireball> {
        self.thrown[PEARLS - ICE_BALLS]
            .entries
            .iter()
            .flatten()
            .map(|p| &p.body)
            .filter(|p| p.player_pearl && !p.removed)
    }

    pub fn discard_pearls(&mut self, owner: u128) -> bool {
        let mut released = false;
        for pearl in self.thrown[PEARLS - ICE_BALLS]
            .entries
            .iter_mut()
            .flatten()
            .map(|p| &mut p.body)
            .filter(|p| p.player_pearl && !p.removed && p.owner == owner)
        {
            released = true;
            pearl.removed = true;
        }
        released
    }

    pub fn add_fireball(&mut self, entity: Fireball) -> Slot {
        let (id, pos) = (entity.id, entity.pos);
        let pool = entity.projectile().pool;
        let entry = Tracked {
            tracking: Tracking::new(pos, entity.velocity, entity.rotation, entity.on_ground),
            body: entity,
        };
        let slot = match pool {
            FIREBALLS => self.fireballs.add(pool, entry),
            LARGE_FIREBALLS => self.large_fireballs.add(pool, entry),
            _ => self.thrown[pool - ICE_BALLS].add(pool, entry),
        };
        self.insert(slot, id, pos)
    }

    pub fn add_mob(&mut self, mut entity: Mob, mobs: &MobRegistry) -> Slot {
        let ty = mobs.get(entity.type_id).expect("registered mob type");
        let pool = usize::from(ty.pool);
        let (id, pos) = (entity.id, entity.pos);
        if crate::game::scoreboard::mob_range(entity.extra.as_deref()) > 0. {
            self.waypoints
                .push((id, entity.uuid.as_u128(), Default::default()));
        }
        self.restore_lead(id, &mut entity.extra);
        // A saved endpoint is only attached once its holder resolves.
        entity.flags.set_leashed(false);
        if let Some(parts) = entity.ty.hooks.parts {
            self.jointed.push((id, parts.count()));
            // Parts share the prop pool and id lookup, but only the owner goes
            // into the section and turn lists. Its turn places all the parts.
            for (offset, &(width, height)) in (1..).zip(parts.sizes) {
                let kind = prop::Kind::Part {
                    network_id: id + offset,
                    kind: entity.type_id,
                    width: width as f32,
                    height: height as f32,
                };
                let mut part = prop::Prop::new(kind, crate::host::uuid().as_u128(), [0.; 3]);
                part.id = id + offset;
                self.by_id.insert(part.id, self.props.add(PROPS, part));
            }
        }
        let slot = self.mobs[pool - FIRST_MOB].add(pool, entity);
        self.insert(slot, id, pos)
    }

    fn insert(&mut self, slot: Slot, id: i32, pos: [f64; 3]) -> Slot {
        self.order.push(slot);
        self.sections.entry(section_of(pos)).or_default().push(slot);
        self.by_id.insert(id, slot);
        slot
    }

    pub(crate) fn snapshot_single(&self, slot: Slot) -> Option<StoredEntity> {
        self.snapshot_single_with(slot, false)
    }

    pub(super) fn snapshot_single_with(
        &self,
        slot: Slot,
        include_dying: bool,
    ) -> Option<StoredEntity> {
        match slot.pool() {
            ITEMS => {
                let item = self.item(slot);
                (!item.removed).then(|| StoredEntity::Item(item.clone()))
            }
            ORBS => {
                let orb = self.orb(slot);
                (orb.count > 0).then(|| StoredEntity::Orb(orb.clone()))
            }
            ARROWS => {
                let arrow = self.arrow(slot);
                (!arrow.removed).then(|| StoredEntity::Arrow(arrow.clone()))
            }
            FALLING_BLOCKS => {
                let entity = self.falling_block(slot);
                (!entity.removed).then(|| StoredEntity::FallingBlock(entity.clone()))
            }
            TNT => {
                let entity = self.tnt(slot);
                (!entity.removed).then(|| StoredEntity::Tnt(entity.clone()))
            }
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                let entity = self.fireball(slot);
                (!entity.removed && !entity.player_pearl)
                    .then(|| StoredEntity::Fireball(entity.clone()))
            }
            CARTS => {
                let cart = self.cart(slot);
                (!cart.removed).then(|| StoredEntity::Cart(cart.clone()))
            }
            BOATS => {
                let boat = self.boat(slot);
                (!boat.removed).then(|| {
                    let mut boat = boat.clone();
                    if let Some(i) = self.links.lead(boat.id) {
                        let target = self.links.leads[i].target.saved();
                        boat.cargo.data_mut().insert("leash", target);
                    }
                    StoredEntity::Boat(boat)
                })
            }
            CLOUDS => {
                let entity = self.cloud(slot);
                (!entity.removed).then(|| StoredEntity::Cloud(entity.clone()))
            }
            FANGS => (!self.removed(slot)).then(|| StoredEntity::Fangs(self.fangs(slot).clone())),
            OMINOUS_ITEMS => {
                let entity = self.ominous_item(slot);
                (!entity.removed).then(|| StoredEntity::OminousItem(entity.clone()))
            }
            BOBBERS => None, // A line only lives as long as its owner is here.
            EYES => {
                let eye = self.eye(slot);
                (!eye.expired()).then(|| StoredEntity::Eye(eye.clone()))
            }
            CRYSTALS => {
                let crystal = self.crystal(slot);
                (!crystal.removed).then(|| StoredEntity::Crystal(crystal.clone()))
            }
            PAINTINGS => {
                (!self.removed(slot)).then(|| StoredEntity::Painting(self.painting(slot).clone()))
            }
            FRAMES => (!self.removed(slot)).then(|| StoredEntity::Frame(self.frame(slot).clone())),
            STANDS => {
                let stand = self.stand(slot);
                (!stand.removed() && (include_dying || stand.health > 0.))
                    .then(|| StoredEntity::Stand(stand.clone()))
            }
            // Only command data can snapshot a part. Neither a save nor a
            // dimension transfer can recreate one without the owner.
            PROPS if !include_dying && self.prop(slot).is_part() => None,
            PROPS => (!self.removed(slot)).then(|| StoredEntity::Prop(self.prop(slot).clone())),
            CUSHIONS => {
                (!self.removed(slot)).then(|| StoredEntity::Cushion(self.cushion(slot).clone()))
            }
            _ => self.snapshot_mob_with(slot, include_dying),
        }
    }

    pub fn on_ground(&self, slot: Slot) -> bool {
        match slot.pool() {
            ITEMS => self.item(slot).on_ground,
            ORBS => self.orb(slot).on_ground,
            ARROWS => self.arrow(slot).on_ground,
            FALLING_BLOCKS => self.falling_block(slot).on_ground,
            TNT => self.tnt(slot).on_ground,
            FRAMES => self.frame(slot).on_ground,
            PAINTINGS => self.painting(slot).on_ground,
            OMINOUS_ITEMS => self.ominous_item(slot).on_ground,
            FANGS => self.fangs(slot).on_ground,
            CRYSTALS => self.crystal(slot).on_ground,
            CARTS => self.cart(slot).on_ground,
            BOATS => self.boat(slot).on_ground,
            CLOUDS => self.cloud(slot).on_ground,
            STANDS => self.stand(slot).grounded(),
            PROPS => self.prop(slot).is(prop::flag::GROUNDED),
            CUSHIONS => self.cushion(slot).on_ground,
            BOBBERS => self.bobber(slot).grounded(),
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => self.fireball(slot).on_ground,
            EYES => false,
            _ => self.mob(slot).on_ground,
        }
    }

    /// The box of an entity that keeps players from building where it is.
    pub fn blocks_building(&self, slot: Slot) -> Option<Aabb> {
        let solid = slot.is_mob()
            || matches!(slot.pool(), CARTS | BOATS | TNT | CRYSTALS)
            || slot.pool() == STANDS && !self.stand(slot).is(stand::Flags::MARKER);
        solid.then(|| self.bounds(slot)).flatten()
    }

    /// The entity's box, unless it is on its way out.
    pub fn bounds(&self, slot: Slot) -> Option<Aabb> {
        let cube = |pos: [f64; 3], half: f64| Aabb {
            min: [pos[0] - half, pos[1], pos[2] - half],
            max: [pos[0] + half, pos[1] + half * 2.0, pos[2] + half],
        };
        match slot.pool() {
            ITEMS => {
                let item = self.item(slot);
                (!item.removed).then(|| item.bbox())
            }
            ORBS => {
                let orb = self.orb(slot);
                (orb.count > 0).then(|| cube(orb.pos, 0.25))
            }
            ARROWS => {
                let arrow = self.arrow(slot);
                (!arrow.removed).then(|| cube(arrow.pos, 0.25))
            }
            FALLING_BLOCKS => {
                let entity = self.falling_block(slot);
                (!entity.removed).then(|| entity.bounds())
            }
            TNT => {
                let entity = self.tnt(slot);
                (!entity.removed).then(|| entity.bounds())
            }
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                let entity = self.fireball(slot);
                (!entity.removed).then(|| entity.body())
            }
            CRYSTALS => {
                let crystal = self.crystal(slot);
                (!crystal.removed).then(|| cube(crystal.pos, 1.0))
            }
            PAINTINGS => (!self.removed(slot)).then(|| self.painting(slot).bounds()),
            FRAMES => (!self.removed(slot)).then(|| self.frame(slot).bounds()),
            EYES | FANGS | OMINOUS_ITEMS => None,
            STANDS => {
                let stand = self.stand(slot);
                (!stand.removed() && stand.health > 0.).then(|| stand.bounds())
            }
            PROPS => (!self.removed(slot)).then(|| self.prop(slot).bounds()),
            CUSHIONS => (!self.removed(slot)).then(|| self.cushion(slot).bounds()),
            CARTS => {
                let cart = self.cart(slot);
                (!cart.removed).then(|| cart.bounds())
            }
            BOATS => {
                let boat = self.boat(slot);
                (!boat.removed).then(|| boat.bounds())
            }
            CLOUDS => {
                let cloud = self.cloud(slot);
                (!cloud.removed).then(|| cloud.bounds())
            }
            BOBBERS => {
                let b = self.bobber(slot);
                (!b.removed).then(|| b.bounds())
            }
            _ => {
                let mob = self.mob(slot);
                (mob.health > 0.0).then(|| mob.bbox())
            }
        }
    }

    /// The room an entity takes up, even one that nothing can touch.
    pub fn volume(&self, slot: Slot) -> Aabb {
        self.bounds(slot).unwrap_or_else(|| {
            let [width, height] = match slot.pool() {
                FANGS => [0.5, 0.8],
                EYES | OMINOUS_ITEMS => [0.25; 2],
                _ => [0.0; 2],
            };
            let [x, y, z] = self.identity(slot).2;
            Aabb {
                min: [x - width / 2.0, y, z - width / 2.0],
                max: [x + width / 2.0, y + height, z + width / 2.0],
            }
        })
    }

    /// Whether blocks and builders treat an entity as if it were not there.
    pub fn intangible(&self, slot: Slot) -> bool {
        slot.pool() == PROPS || slot.pool() == STANDS && self.stand(slot).is(stand::Flags::MARKER)
    }

    /// How many entities' boxes meet `area`, of those a block feels. Cushions
    /// are too light to count.
    pub fn count_in(&self, area: &Aabb, felt: Felt) -> u32 {
        let mut count = 0;
        self.visit_sections(area, |slot| {
            let counts = match felt {
                Felt::Anything => true,
                Felt::Living => slot.is_mob() || slot.pool() == STANDS,
                Felt::Arrows => slot.pool() == ARROWS,
            };
            if counts
                && !self.intangible(slot)
                && slot.pool() != CUSHIONS
                && self
                    .bounds(slot)
                    .is_some_and(|bounds| intersects(area, &bounds))
            {
                count += 1;
            }
        });
        count
    }

    pub fn identity(&self, slot: Slot) -> (i32, u128, [f64; 3]) {
        match slot.pool() {
            ITEMS => {
                let item = self.item(slot);
                (item.id, item.uuid, item.pos)
            }
            ORBS => {
                let orb = self.orb(slot);
                (orb.id, orb.uuid, orb.pos)
            }
            ARROWS => {
                let arrow = self.arrow(slot);
                (arrow.id, arrow.uuid, arrow.pos)
            }
            FALLING_BLOCKS => {
                let entity = self.falling_block(slot);
                (entity.id, entity.uuid, entity.pos)
            }
            TNT => {
                let entity = self.tnt(slot);
                (entity.id, entity.uuid, entity.pos)
            }
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                let entity = self.fireball(slot);
                (entity.id, entity.uuid, entity.pos)
            }
            CARTS => {
                let cart = self.cart(slot);
                (cart.id, cart.uuid, cart.pos)
            }
            BOATS => {
                let boat = self.boat(slot);
                (boat.id, boat.uuid, boat.pos)
            }
            CLOUDS => {
                let c = self.cloud(slot);
                (c.id, c.uuid, c.pos)
            }
            BOBBERS => {
                let b = self.bobber(slot);
                (b.id, b.uuid, b.pos)
            }
            CRYSTALS => {
                let crystal = self.crystal(slot);
                (crystal.id, crystal.uuid, crystal.pos)
            }
            PAINTINGS => {
                let p = self.painting(slot);
                (p.id, p.uuid, p.position())
            }
            FRAMES => {
                let f = self.frame(slot);
                (f.id, f.uuid, f.position())
            }
            FANGS => {
                let f = self.fangs(slot);
                (f.id, f.uuid, f.pos)
            }
            OMINOUS_ITEMS => {
                let entity = self.ominous_item(slot);
                (entity.id, entity.uuid, entity.pos)
            }
            EYES => {
                let eye = self.eye(slot);
                (eye.id, eye.uuid, eye.pos)
            }
            STANDS => {
                let stand = self.stand(slot);
                (stand.id, stand.uuid, stand.pos)
            }
            PROPS => {
                let prop = self.prop(slot);
                (prop.id, prop.uuid, prop.pos)
            }
            CUSHIONS => {
                let cushion = self.cushion(slot);
                (cushion.id, cushion.uuid, cushion.pos)
            }
            _ => {
                let mob = self.mob(slot);
                (mob.id, mob.uuid.as_u128(), mob.pos)
            }
        }
    }

    /// Registry id and optional custom name used by selectors and command feedback.
    pub fn description(&self, slot: Slot) -> (&'static str, Option<&glowberry_nbt::Tag>) {
        let (kind, extra) = self.saved_fields(slot);
        (kind, extra.and_then(|n| n.get("CustomName")))
    }

    pub(crate) fn saved_fields(
        &self,
        slot: Slot,
    ) -> (&'static str, Option<&glowberry_nbt::Compound>) {
        let (kind, extra) = match slot.pool() {
            ITEMS => (saved::ITEM, &self.item(slot).saved.extra),
            ORBS => (saved::ORB, &self.orb(slot).saved.extra),
            ARROWS => (self.arrow(slot).kind.name(), &self.arrow(slot).extra),
            FALLING_BLOCKS => (falling_block::NAME, &self.falling_block(slot).extra),
            TNT => (tnt::NAME, &self.tnt(slot).extra),
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                let ball = self.fireball(slot);
                (ball.name(), &ball.extra)
            }
            CARTS => (
                self.cart(slot).kind.name(),
                &self.cart(slot).cargo.saved.extra,
            ),
            BOATS => (
                self.boat(slot).kind.name(),
                &self.boat(slot).cargo.saved.extra,
            ),
            FANGS => ("minecraft:evoker_fangs", &self.fangs(slot).saved.extra),
            CLOUDS => (cloud::NAME, &self.cloud(slot).saved.extra),
            BOBBERS => (bobber::NAME, &self.bobber(slot).extra),
            PAINTINGS => (painting::NAME, &self.painting(slot).saved.extra),
            FRAMES => (self.frame(slot).name(), &self.frame(slot).saved.extra),
            CRYSTALS => (crystal::NAME, &self.crystal(slot).saved.extra),
            EYES => (eye::NAME, &self.eye(slot).saved.extra),
            STANDS => (stand::NAME, &self.stand(slot).extra),
            PROPS => (self.prop(slot).name(), &self.prop(slot).extra),
            CUSHIONS => (cushion::NAME, &self.cushion(slot).saved.extra),
            OMINOUS_ITEMS => (ominous::NAME, &self.ominous_item(slot).saved.extra),
            _ => {
                let mob = self.mob(slot);
                (mob.type_id.name(), &mob.extra)
            }
        };
        (kind, extra.as_deref())
    }

    pub(crate) fn extra_mut(
        &mut self,
        slot: Slot,
    ) -> &mut Option<std::sync::Arc<glowberry_nbt::Compound>> {
        match slot.pool() {
            ITEMS => &mut self.item_mut(slot).saved.extra,
            ORBS => &mut self.orb_mut(slot).saved.extra,
            ARROWS => &mut self.arrow_mut(slot).extra,
            FALLING_BLOCKS => &mut self.falling_block_mut(slot).extra,
            TNT => &mut self.tnt_mut(slot).extra,
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                &mut self.fireball_mut(slot).extra
            }
            CARTS => &mut self.cart_mut(slot).cargo.saved.extra,
            BOATS => &mut self.boat_mut(slot).cargo.saved.extra,
            PAINTINGS => &mut self.painting_mut(slot).saved.extra,
            FRAMES => &mut self.frame_mut(slot).saved.extra,
            CRYSTALS => &mut self.crystal_mut(slot).saved.extra,
            EYES => &mut self.eye_mut(slot).saved.extra,
            STANDS => &mut self.stand_mut(slot).extra,
            PROPS => &mut self.prop_mut(slot).extra,
            CUSHIONS => &mut self.cushion_mut(slot).saved.extra,
            OMINOUS_ITEMS => &mut self.ominous_item_mut(slot).saved.extra,
            FANGS => &mut self.fangs_mut(slot).saved.extra,
            CLOUDS => &mut self.cloud_mut(slot).saved.extra,
            BOBBERS => &mut self.bobber_mut(slot).extra,
            _ => &mut self.mob_mut(slot).extra,
        }
    }

    pub fn removed(&self, slot: Slot) -> bool {
        match slot.pool() {
            ITEMS => self.item(slot).removed,
            ORBS => self.orb(slot).count <= 0,
            ARROWS => self.arrow(slot).removed,
            FALLING_BLOCKS => self.falling_block(slot).removed,
            TNT => self.tnt(slot).removed,
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => self.fireball(slot).removed,
            CARTS => self.cart(slot).removed,
            BOATS => self.boat(slot).removed,
            CLOUDS => self.cloud(slot).removed,
            BOBBERS => self.bobber(slot).removed,
            PAINTINGS => self.painting(slot).removed,
            FRAMES => self.frame(slot).removed,
            CRYSTALS => self.crystal(slot).removed,
            EYES => self.eye(slot).expired(),
            OMINOUS_ITEMS => self.ominous_item(slot).removed,
            STANDS => self.stand(slot).removed(),
            PROPS => self.prop(slot).is(prop::flag::REMOVED),
            CUSHIONS => self.cushion(slot).removed,
            FANGS => self.fangs(slot).warmup < -22,
            _ => self.mob(slot).death_ticks >= 20,
        }
    }

    /// Marks an entity for the next sweep, a mob as if it had been killed. It
    /// stops counting at once.
    pub fn discard(&mut self, slot: Slot) {
        match slot.pool() {
            ITEMS => self.item_mut(slot).removed = true,
            ORBS => self.orb_mut(slot).count = 0,
            ARROWS => self.arrow_mut(slot).removed = true,
            FALLING_BLOCKS => self.falling_block_mut(slot).removed = true,
            TNT => self.tnt_mut(slot).removed = true,
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                self.fireball_mut(slot).removed = true
            }
            CARTS => self.cart_mut(slot).removed = true,
            BOATS => self.boat_mut(slot).removed = true,
            CLOUDS => self.cloud_mut(slot).removed = true,
            BOBBERS => self.bobber_mut(slot).removed = true,
            PAINTINGS => self.painting_mut(slot).removed = true,
            FRAMES => self.frame_mut(slot).removed = true,
            CUSHIONS => self.cushion_mut(slot).removed = true,
            CRYSTALS => self.crystal_mut(slot).removed = true,
            EYES => self.eye_mut(slot).ticks = u8::MAX,
            OMINOUS_ITEMS => self.ominous_item_mut(slot).removed = true,
            STANDS => self.stand_mut(slot).set(stand::Flags::REMOVED, true),
            PROPS => self.prop_mut(slot).set(prop::flag::REMOVED, true),
            FANGS => self.fangs_mut(slot).warmup = -23,
            _ => {
                let mob = self.mob_mut(slot);
                mob.health = 0.;
                mob.death_ticks = 20;
            }
        }
    }

    pub fn sweep(&mut self) -> Vec<i32> {
        self.remove_where(|entities, slot| entities.removed(slot))
    }

    /// Removes matching entities without disturbing the order of survivors.
    /// Safe during a pass.
    pub fn remove_where(&mut self, mut remove: impl FnMut(&Self, Slot) -> bool) -> Vec<i32> {
        let mut gone = Vec::new();
        // Decide and snapshot before removing anything. A passenger can
        // precede its vehicle in tick order or sit across a chunk edge.
        for index in 0..self.order.len() {
            let slot = self.order[index];
            if remove(self, slot) {
                gone.push(self.identity(slot).0);
            }
        }
        if gone.is_empty() {
            return gone;
        }
        let mut parts_gone = Vec::new();
        let mut pending = gone.iter().peekable();
        let mut kept = 0;
        for index in 0..self.order.len() {
            let slot = self.order[index];
            if pending
                .peek()
                .is_none_or(|&&id| self.by_id(id) != Some(slot))
            {
                self.order[kept] = slot;
                kept += 1;
                continue;
            }
            let (id, _, pos) = self.identity(slot);
            unfile(&mut self.sections, section_of(pos), slot);
            self.by_id.remove(&id);
            self.refitted.remove(&id);
            if slot.is_mob() {
                if let Some(parts) = self.mob(slot).ty.hooks.parts {
                    self.jointed.retain(|&(jointed, _)| jointed != id);
                    for n in 1..=parts.count() {
                        let part_id = id + i32::from(n);
                        parts_gone.push(part_id);
                        let part = self.by_id.remove(&part_id).unwrap();
                        if self.keep_seated_part(part) {
                            continue;
                        }
                        if self.pass.is_some() {
                            self.discard(part);
                            self.gone.push(part);
                        } else {
                            self.props.remove(part);
                        }
                    }
                }
                self.attackers.remove(&id);
                self.neutral_pending.remove(&id);
                self.door_breaks.remove(&id);
                self.egg_raids.remove(&id);
                self.guides.remove(&id);
            }
            if let Some(pass) = &mut self.pass {
                pass.next -= usize::from(kept < pass.next);
                pass.end -= usize::from(kept < pass.end);
                self.discard(slot);
                self.gone.push(slot);
            } else {
                self.free(slot);
            }
            pending.next();
        }
        self.order.truncate(kept);
        gone.extend(parts_gone);
        self.prune_links(&mut gone);
        gone
    }

    /// Lets something else have the slot.
    fn free(&mut self, slot: Slot) {
        match slot.pool() {
            ITEMS => self.items.remove(slot),
            ORBS => self.orbs.remove(slot),
            ARROWS => self.arrows.remove(slot),
            FALLING_BLOCKS => self.falling_blocks.remove(slot),
            TNT => self.tnt.remove(slot),
            FIREBALLS => self.fireballs.remove(slot),
            LARGE_FIREBALLS => self.large_fireballs.remove(slot),
            pool @ ICE_BALLS..=WIND_CHARGES => self.thrown[pool - ICE_BALLS].remove(slot),
            CARTS => self.carts.remove(slot),
            BOATS => self.boats.remove(slot),
            CLOUDS => self.clouds.remove(slot),
            BOBBERS => self.bobbers.remove(slot),
            PAINTINGS => self.paintings.remove(slot),
            FRAMES => self.frames.remove(slot),
            CRYSTALS => self.crystals.remove(slot),
            EYES => self.eyes.remove(slot),
            OMINOUS_ITEMS => self.ominous_items.remove(slot),
            STANDS => self.stands.remove(slot),
            PROPS => self.props.remove(slot),
            CUSHIONS => self.cushions.remove(slot),
            FANGS => self.fangs.remove(slot),
            pool => self.mobs[pool - FIRST_MOB].remove(slot),
        }
    }

    /// Starts giving everyone in the list a turn. Until [`Self::end_pass`] the
    /// list can change in any way: nobody left loses their turn, whoever joins
    /// waits for the next pass and a slot stays good, but
    /// [`removed`](Self::removed), after its entity has gone.
    pub fn begin_pass(&mut self) {
        assert!(self.pass.is_none(), "one pass at a time");
        self.pass = Some(Pass {
            next: 0,
            end: self.order.len(),
        });
    }

    /// Whose turn it is, if there is anybody left in the pass.
    pub fn next_turn(&mut self) -> Option<Slot> {
        let pass = self.pass.as_mut()?;
        if pass.next == pass.end {
            return None;
        }
        pass.next += 1;
        Some(self.order[pass.next - 1])
    }

    pub fn end_pass(&mut self) {
        self.pass = None;
        for slot in std::mem::take(&mut self.gone) {
            self.free(slot);
        }
    }

    /// Whether an entity left the list during this pass. Something new can
    /// have its id by now, if it went away and came back.
    pub fn has_left(&self, slot: Slot) -> bool {
        self.gone.contains(&slot)
    }

    /// Moves an entity to the section list for where it now is.
    pub fn refile(&mut self, slot: Slot, before: [f64; 3]) {
        self.file(slot, before, self.identity(slot).2);
    }

    /// Moves an entity from the section list of one place to that of another.
    pub fn file(&mut self, slot: Slot, from: [f64; 3], to: [f64; 3]) {
        if slot.pool() == PROPS && self.prop(slot).is_part() {
            return;
        }
        let (from, to) = (section_of(from), section_of(to));
        if from != to {
            if slot.is_projectile() {
                self.tracking_mut(slot).entered_section();
            }
            unfile(&mut self.sections, from, slot);
            self.sections.entry(to).or_default().push(slot);
        }
    }

    /// A rising block can move an entity across a section boundary. Finish
    /// the spatial query before changing any of the section lists. Return
    /// displaced hanging entities for the game to break once the borrow ends.
    pub fn lift_above(&mut self, area: &Aabb) -> smallvec::SmallVec<[Slot; 4]> {
        self.displace(area, |_, _, bounds| {
            Some([0.0, area.max[1] - bounds.min[1], 0.0])
        })
    }

    pub fn push_from_lid(
        &mut self,
        world: &crate::world::World,
        area: &Aabb,
        delta: [f64; 3],
    ) -> smallvec::SmallVec<[Slot; 4]> {
        self.displace(area, |_, _, bounds| {
            Some(physics::collide(world, bounds, delta).delta)
        })
    }

    pub(crate) fn set_velocity(&mut self, slot: Slot, axis: usize, speed: f64) {
        match slot.pool() {
            ITEMS => self.item_mut(slot).sync.urgent = true,
            STANDS => self.stand_mut(slot).set(stand::Flags::URGENT, true),
            PROPS => {
                let prop = self.prop_mut(slot);
                let mut velocity = prop.velocity();
                velocity[axis] = speed;
                prop.set_velocity(velocity);
            }
            _ => {}
        }
        if let Some(velocity) = self.velocity_mut(slot) {
            velocity[axis] = speed;
        }
    }

    /// How fast an entity is going, or nothing for one that can't be sped up.
    pub(crate) fn velocity(&mut self, slot: Slot) -> [f64; 3] {
        self.velocity_mut(slot)
            .map_or([0.; 3], |velocity| *velocity)
    }

    /// The speed of anything that has one and can be sped up. A display keeps
    /// its own elsewhere.
    pub(crate) fn velocity_mut(&mut self, slot: Slot) -> Option<&mut [f64; 3]> {
        Some(match slot.pool() {
            ITEMS => &mut self.item_mut(slot).vel,
            ORBS => &mut self.orb_mut(slot).velocity,
            ARROWS => &mut self.arrow_mut(slot).velocity,
            FALLING_BLOCKS => &mut self.falling_block_mut(slot).velocity,
            TNT => &mut self.tnt_mut(slot).velocity,
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                &mut self.fireball_mut(slot).velocity
            }
            CARTS => &mut self.cart_mut(slot).velocity,
            BOATS => &mut self.boat_mut(slot).velocity,
            BOBBERS => &mut self.bobber_mut(slot).velocity,
            STANDS => &mut self.stand_mut(slot).vel,
            EYES | CRYSTALS | FANGS | FRAMES | PAINTINGS | CUSHIONS | OMINOUS_ITEMS | CLOUDS
            | PROPS => {
                return None;
            }
            _ => &mut self.mob_mut(slot).vel,
        })
    }

    /// Stationary entities keep non-zero falls with their other saved fields.
    fn update_saved_fall(&mut self, slot: Slot, update: impl FnOnce(&mut f64)) {
        let extra = self.extra_mut(slot);
        let old = extra
            .as_ref()
            .and_then(|nbt| nbt.double("fall_distance"))
            .unwrap_or(0.);
        let mut fall = if old.is_finite() { old.max(0.) } else { 0. };
        update(&mut fall);
        if fall == old {
            return;
        }
        if fall == 0. {
            if let Some(data) = extra {
                Arc::make_mut(data).remove("fall_distance");
                extra.take_if(|data| data.is_empty());
            }
        } else {
            Arc::make_mut(extra.get_or_insert_default()).insert("fall_distance", fall);
        }
    }

    /// Runs an entity's upward speed and the distance it has fallen through
    /// `rule`, for a force that acts on all of them alike.
    pub(crate) fn lift(&mut self, slot: Slot, rule: impl FnOnce(&mut f64, &mut f64)) {
        let before = match slot.pool() {
            EYES => self.eye(slot).velocity[1],
            PROPS => self.prop(slot).velocity()[1],
            _ => match self.velocity_mut(slot) {
                Some(velocity) => velocity[1],
                None => return,
            },
        };
        let mut up = before;
        match slot.pool() {
            ARROWS => rule(&mut up, &mut self.arrow_mut(slot).fall),
            BOBBERS => rule(&mut up, &mut self.bobber_mut(slot).fall),
            ITEMS => rule(&mut up, &mut self.item_mut(slot).fall),
            ORBS => rule(&mut up, &mut self.orb_mut(slot).fall),
            TNT => rule(&mut up, &mut self.tnt_mut(slot).fall),
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                rule(&mut up, &mut self.fireball_mut(slot).fall)
            }
            FALLING_BLOCKS => rule(&mut up, &mut self.falling_block_mut(slot).fall_distance),
            CARTS => rule(&mut up, &mut self.cart_mut(slot).fall),
            BOATS => rule(&mut up, &mut self.boat_mut(slot).fall),
            STANDS => rule(&mut up, &mut self.stand_mut(slot).fall),
            _ if slot.is_mob() => rule(&mut up, &mut self.mob_mut(slot).fall),
            _ => self.update_saved_fall(slot, |fall| rule(&mut up, fall)),
        }
        if up != before {
            if slot.pool() == EYES {
                self.eye_mut(slot).velocity[1] = up;
            } else if slot.pool() == PROPS && self.prop(slot).temporary() {
                // A spring changes the saved speed silently. Keep any earlier blast pending.
                let prop = self.prop_mut(slot);
                let pushed = prop.is(prop::flag::PUSHED);
                let mut velocity = prop.velocity();
                velocity[1] = up;
                prop.set_velocity(velocity);
                prop.set(prop::flag::PUSHED, pushed);
            } else {
                self.set_velocity(slot, 1, up);
            }
        }
    }

    /// Where an entity is, unless it is one that stays put.
    fn position_mut(&mut self, slot: Slot) -> Option<&mut [f64; 3]> {
        Some(match slot.pool() {
            ITEMS => &mut self.item_mut(slot).pos,
            ORBS => &mut self.orb_mut(slot).pos,
            ARROWS => &mut self.arrow_mut(slot).pos,
            FALLING_BLOCKS => &mut self.falling_block_mut(slot).pos,
            TNT => &mut self.tnt_mut(slot).pos,
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                &mut self.fireball_mut(slot).pos
            }
            CARTS => &mut self.cart_mut(slot).pos,
            BOATS => &mut self.boat_mut(slot).pos,
            CLOUDS => &mut self.cloud_mut(slot).pos,
            BOBBERS => &mut self.bobber_mut(slot).pos,
            STANDS => {
                let stand = self.stand_mut(slot);
                stand.wake();
                &mut stand.pos
            }
            PROPS => self.prop_mut(slot).pos_mut(),
            EYES | CRYSTALS | FANGS | OMINOUS_ITEMS | FRAMES | PAINTINGS | CUSHIONS => {
                return None;
            }
            _ => &mut self.mob_mut(slot).pos,
        })
    }

    /// How far up anything but a mob has its eyes, which commands can look
    /// at and from.
    pub(crate) fn eye_height(&self, slot: Slot) -> f64 {
        const SHARE: f64 = 0.85;
        match slot.pool() {
            ARROWS => 0.13,
            BOATS => 0.5625,
            STANDS => self.stand(slot).eye()[1] - self.stand(slot).pos[1],
            TNT => 0.15,
            WIND_CHARGES | FRAMES | PAINTINGS => 0.,
            PROPS if self.prop(slot).is_knot() => 0.0625,
            PROPS => self.prop(slot).tall() * SHARE,
            EYES | OMINOUS_ITEMS => 0.25 * SHARE,
            FANGS => 0.8 * SHARE,
            _ => self
                .bounds(slot)
                .map_or(0., |b| (b.max[1] - b.min[1]) * SHARE),
        }
    }

    /// Adds the ids of all the entities an entity carries, however deep.
    pub(crate) fn aboard(&self, id: i32, into: &mut Vec<i32>) {
        for rider in self.links.riders(id) {
            if self.by_id(rider).is_some() {
                into.push(rider);
                self.aboard(rider, into);
            }
        }
    }

    /// The yaw and pitch it saves.
    pub(crate) fn rotation(&self, slot: Slot) -> [f32; 2] {
        match slot.pool() {
            ITEMS => [self.item(slot).yaw, self.item(slot).pitch],
            ORBS => self.orb(slot).rotation,
            ARROWS => self.arrow(slot).rotation,
            FALLING_BLOCKS => self.falling_block(slot).rotation,
            TNT => self.tnt(slot).rotation,
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => self.fireball(slot).rotation,
            CARTS => self.cart(slot).rotation,
            BOATS => self.boat(slot).rotation,
            STANDS => [self.stand(slot).yaw, self.stand(slot).pitch],
            PROPS => self.prop(slot).rotation,
            CUSHIONS => self.cushion(slot).rotation,
            CRYSTALS => self.crystal(slot).rotation,
            EYES => self.eye(slot).rotation,
            FANGS => [self.fangs(slot).yaw, self.fangs(slot).sync.pitch],
            FRAMES => self.frame(slot).rotation,
            PAINTINGS => self.painting(slot).rotation,
            OMINOUS_ITEMS => self.ominous_item(slot).rotation,
            CLOUDS => self.cloud(slot).rotation,
            BOBBERS => self.bobber(slot).rotation(),
            _ => [self.mob(slot).yaw, self.mob(slot).pitch],
        }
    }

    /// Faces it another way, if its kind can turn.
    pub(crate) fn turn(&mut self, slot: Slot, rotation: [f32; 2]) {
        match slot.pool() {
            ITEMS => {
                let item = self.item_mut(slot);
                [item.yaw, item.pitch] = rotation;
            }
            ORBS => self.orb_mut(slot).rotation = rotation,
            ARROWS => self.arrow_mut(slot).rotation = rotation,
            FALLING_BLOCKS => self.falling_block_mut(slot).rotation = rotation,
            TNT => self.tnt_mut(slot).rotation = rotation,
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                self.fireball_mut(slot).rotation = rotation;
            }
            CARTS => self.cart_mut(slot).rotation = rotation,
            BOATS => self.boat_mut(slot).rotation = rotation,
            STANDS => {
                let stand = self.stand_mut(slot);
                [stand.yaw, stand.pitch] = rotation;
                stand.set(stand::Flags::URGENT, true);
            }
            PROPS => self.prop_mut(slot).rotation = rotation,
            CUSHIONS => self.cushion_mut(slot).rotation = rotation,
            CRYSTALS => self.crystal_mut(slot).rotation = rotation,
            EYES => self.eye_mut(slot).rotation = rotation,
            FANGS => {
                let f = self.fangs_mut(slot);
                f.sync.changing(f.now());
                [f.yaw, f.sync.pitch] = rotation;
            }
            FRAMES => self.frame_mut(slot).rotation = rotation,
            PAINTINGS => self.painting_mut(slot).rotation = rotation,
            OMINOUS_ITEMS => {
                let item = self.ominous_item_mut(slot);
                item.sync.changing(item.now());
                item.rotation = rotation;
            }
            CLOUDS => {
                let cloud = self.cloud_mut(slot);
                cloud.turned |= cloud.rotation != rotation;
                cloud.rotation = rotation;
            }
            BOBBERS => {
                let extra = self.bobber_mut(slot).extra.get_or_insert_default();
                std::sync::Arc::make_mut(extra)
                    .insert("Rotation", rotation.map(glowberry_nbt::Tag::Float).to_vec());
            }
            _ => {
                let mob = self.mob_mut(slot);
                [mob.yaw, mob.pitch] = rotation;
                mob.head_yaw = mob.yaw;
                mob.sync.mark_urgent();
            }
        }
    }

    /// Calls it on the ground until its next tick finds out.
    pub(crate) fn ground(&mut self, slot: Slot) {
        match slot.pool() {
            FRAMES => self.frame_mut(slot).on_ground = true,
            PAINTINGS => self.painting_mut(slot).on_ground = true,
            ITEMS => self.item_mut(slot).on_ground = true,
            ORBS => self.orb_mut(slot).on_ground = true,
            ARROWS => self.arrow_mut(slot).on_ground = true,
            FALLING_BLOCKS => self.falling_block_mut(slot).on_ground = true,
            TNT => self.tnt_mut(slot).on_ground = true,
            CARTS => self.cart_mut(slot).on_ground = true,
            BOATS => self.boat_mut(slot).on_ground = true,
            STANDS => self.stand_mut(slot).set(stand::Flags::GROUNDED, true),
            PROPS => self.prop_mut(slot).set(prop::flag::GROUNDED, true),
            CUSHIONS => self.cushion_mut(slot).on_ground = true,
            CRYSTALS => self.crystal_mut(slot).on_ground = true,
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                self.fireball_mut(slot).on_ground = true
            }
            CLOUDS => self.cloud_mut(slot).on_ground = true,
            FANGS => self.fangs_mut(slot).on_ground = true,
            OMINOUS_ITEMS => self.ominous_item_mut(slot).on_ground = true,
            EYES | BOBBERS => {}
            _ => self.mob_mut(slot).on_ground = true,
        }
    }

    /// Puts an entity down somewhere else in its dimension, at rest. It
    /// keeps the distance it has fallen. A painting or a frame goes in the
    /// block `to` is in and still faces the same way.
    pub(crate) fn put(&mut self, slot: Slot, to: [f64; 3]) {
        let before = self.identity(slot).2;
        let to = if slot.is_mob()
            && let Some(anchor) = self.mob(slot).ty.hooks.anchored
        {
            (anchor.snap)(to)
        } else {
            to
        };
        match slot.pool() {
            FRAMES => self.frame_mut(slot).anchor = mob::block_at(to),
            PAINTINGS => self.painting_mut(slot).anchor = mob::block_at(to),
            PROPS => {
                let prop = self.prop_mut(slot);
                *prop.pos_mut() = prop.anchored(to);
                if prop.is_knot() {
                    // A following data command sees the new fence even while frozen.
                    let id = prop.id;
                    for lead in &mut self.links.leads {
                        if lead.holder == id {
                            lead.target = riding::LeadTarget::Fence(mob::block_at(to));
                        }
                    }
                }
            }
            CUSHIONS => self.cushion_mut(slot).move_to(to),
            CRYSTALS => self.crystal_mut(slot).pos = to,
            EYES => self.eye_mut(slot).pos = to,
            FANGS => {
                let f = self.fangs_mut(slot);
                f.sync.changing(f.now());
                f.pos = to;
            }
            OMINOUS_ITEMS => {
                let item = self.ominous_item_mut(slot);
                item.sync.changing(item.now());
                item.pos = to;
                // Its motion lives only in the saved fields.
                if let Some(data) = &mut item.saved.extra
                    && data.contains("Motion")
                {
                    Arc::make_mut(data).remove("Motion");
                    item.saved.extra.take_if(|data| data.is_empty());
                }
            }
            _ => *self.position_mut(slot).expect("an entity that moves") = to,
        }
        self.refile(slot, before);
        for axis in 0..3 {
            self.set_velocity(slot, axis, 0.);
        }
        match slot.pool() {
            _ if slot.is_projectile() => self.tracking_mut(slot).teleported(),
            CARTS => self.cart_mut(slot).sync.impulse = true,
            BOATS => {
                let boat = self.boat_mut(slot);
                boat.sync.impulse = true;
                if boat.water == boat::WaterContact::Dry {
                    boat.water = boat::WaterContact::Teleported;
                }
            }
            STANDS => self.stand_mut(slot).set(stand::Flags::URGENT, true),
            FRAMES => self.frame_mut(slot).velocity = [0.; 3],
            PAINTINGS => self.painting_mut(slot).velocity = [0.; 3],
            CRYSTALS => self.crystal_mut(slot).velocity = [0.; 3],
            EYES => self.eye_mut(slot).velocity = [0.; 3],
            _ if slot.is_mob() => {
                let mob = self.mob_mut(slot);
                mob.sync.mark_urgent();
                mob.reset_navigation();
            }
            _ => {}
        }
    }

    pub(crate) fn displace(
        &mut self,
        area: &Aabb,
        mut movement: impl FnMut(&mut Self, Slot, &Aabb) -> Option<[f64; 3]>,
    ) -> smallvec::SmallVec<[Slot; 4]> {
        let mut lifted = smallvec::SmallVec::<[Slot; 4]>::new();
        self.visit_sections(area, |slot| {
            if self
                .bounds(slot)
                .is_some_and(|bounds| intersects(area, &bounds))
                && (!self.intangible(slot) || self.is_knot(slot))
            {
                lifted.push(slot);
            }
        });
        lifted.retain(|&mut slot| {
            let bounds = self.bounds(slot).unwrap();
            let Some(delta) = movement(self, slot, &bounds) else {
                return false;
            };
            // A shove takes a knot off its support instead of moving the anchor.
            if self.is_knot(slot) {
                return true;
            }
            let Some(pos) = self.position_mut(slot) else {
                return slot.is_fixture();
            };
            let before = *pos;
            for i in 0..3 {
                pos[i] += delta[i];
            }
            self.refile(slot, before);
            false
        });
        lifted
    }

    pub fn stand_slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.all_slots().filter(|slot| slot.pool() == STANDS)
    }

    pub fn has_boats(&self) -> bool {
        self.boats.entries.len() != self.boats.free.len()
    }

    pub fn has_carts(&self) -> bool {
        self.carts.entries.len() != self.carts.free.len()
    }

    pub fn has_items(&self) -> bool {
        self.items.entries.len() != self.items.free.len()
    }

    /// Entities whose boxes meet `area`, section by section, each section
    /// in arrival order.
    pub fn items_in(&self, area: &Aabb) -> Vec<Slot> {
        let mut items = Vec::new();
        self.visit_items_in(area, |slot| items.push(slot));
        items
    }

    /// Visits non-removed item entities intersecting `area` without allocating.
    pub fn visit_items_in(&self, area: &Aabb, visit: impl FnMut(Slot)) {
        // Item positions are at the bottom centre of their boxes.
        let lo = [item::HALF_WIDTH, item::HEIGHT, item::HALF_WIDTH];
        let hi = [item::HALF_WIDTH, 0.0, item::HALF_WIDTH];
        let lo = std::array::from_fn(|axis| ((area.min[axis] - lo[axis]).floor() as i64) >> 4);
        let hi = std::array::from_fn(|axis| {
            (((area.max[axis] + hi[axis]).ceil() as i64).saturating_sub(1)) >> 4
        });
        self.visit_items_in_sections(area, lo, hi, visit);
    }

    pub fn hopper_items(&self, pos: BlockPos) -> Vec<Slot> {
        let [x, y, z] = [pos.x, pos.y, pos.z].map(i64::from);
        // An item's centre can be over the edge of the bowl, but its
        // bottom has to be above the hopper's base and below y + 2.
        let lo = [(x - 1) >> 4, y >> 4, (z - 1) >> 4];
        let hi = [(x + 1) >> 4, (y + 1) >> 4, (z + 1) >> 4];
        let [x, y, z] = [pos.x, pos.y, pos.z].map(f64::from);
        let area = Aabb {
            min: [x, y + 11.0 / 16.0, z],
            max: [x + 1.0, y + 2.0, z + 1.0],
        };
        let mut items = Vec::new();
        self.visit_items_in_sections(&area, lo, hi, |slot| items.push(slot));
        items
    }

    fn visit_items_in_sections(
        &self,
        area: &Aabb,
        lo: [i64; 3],
        hi: [i64; 3],
        mut visit: impl FnMut(Slot),
    ) {
        self.visit_section_box(lo, hi, |slot| {
            if slot.pool() == ITEMS {
                let item = self.item(slot);
                if !item.removed && intersects(area, &item.bbox()) {
                    visit(slot);
                }
            }
        });
    }

    /// Where whoever is at `pos` comes among them.
    pub fn section_rank(pos: [f64; 3]) -> SectionRank {
        rank(section_around(pos))
    }

    /// Every section a selector's box covers that has anything in it. Each comes
    /// with its place in vanilla's order, its chunk and its entities in order of
    /// arrival.
    pub fn sections_near(&self, area: &Aabb) -> Vec<(SectionRank, ChunkPos, &[Slot])> {
        let window = Window::around(area);
        let covered: f64 = (0..3)
            .map(|axis| (window.hi[axis] - window.lo[axis] + 1) as f64)
            .product();
        let filed = |section: [i64; 3], slots| {
            let [x, z] = [section[0] as i32, section[2] as i32];
            (rank(section), ChunkPos { x, z }, slots)
        };
        if covered > self.sections.len() as f64 {
            let all = self.sections.iter();
            return all
                .map(|(&key, slots)| (section_at(key), &slots[..]))
                .filter(|&(section, _)| window.covers(section))
                .map(|(section, slots)| filed(section, slots))
                .collect();
        }
        let mut found = Vec::new();
        for x in window.lo[0]..=window.hi[0] {
            for z in window.lo[2]..=window.hi[2] {
                for y in window.lo[1]..=window.hi[1] {
                    if let Some(slots) = self.sections.get(&section_key([x, y, z])) {
                        found.push(filed([x, y, z], &slots[..]));
                    }
                }
            }
        }
        found
    }

    pub fn visit_sections(&self, area: &Aabb, visit: impl FnMut(Slot)) {
        self.visit_sections_inner::<false>(area, |_| false, visit);
    }

    /// Like `visit_sections`, but a run of sixteen slots that `skip`
    /// accepts whole is passed over without visiting any of them. A farm
    /// files hundreds of one kind in a row, so a lookup that can never
    /// use that kind need not walk them one by one. Everything else is
    /// visited in the same order as `visit_sections`.
    pub fn visit_sections_skipping(
        &self,
        area: &Aabb,
        skip: impl Fn(Slot) -> bool,
        visit: impl FnMut(Slot),
    ) {
        self.visit_sections_inner::<true>(area, skip, visit);
    }

    fn visit_sections_inner<const SKIP: bool>(
        &self,
        area: &Aabb,
        skip: impl Fn(Slot) -> bool,
        visit: impl FnMut(Slot),
    ) {
        let lo = std::array::from_fn::<_, 3, _>(|axis| {
            let padding = if axis == 1 { 4.0 } else { 2.0 };
            ((area.min[axis] - padding).floor() as i64) >> 4
        });
        let hi = area.max.map(|v| ((v + 2.0).floor() as i64) >> 4);
        self.visit_section_box_skipping::<SKIP>(lo, hi, &skip, visit);
    }

    fn visit_section_box(&self, lo: [i64; 3], hi: [i64; 3], visit: impl FnMut(Slot)) {
        self.visit_section_box_skipping::<false>(lo, hi, &|_| false, visit);
    }

    fn visit_section_box_skipping<const SKIP: bool>(
        &self,
        lo: [i64; 3],
        hi: [i64; 3],
        skip: &impl Fn(Slot) -> bool,
        mut visit: impl FnMut(Slot),
    ) {
        let covered: f64 = (0..3)
            .map(|axis| (hi[axis] - lo[axis] + 1) as f64)
            .product();
        if covered > 64. && covered > self.sections.len() as f64 {
            // Mostly nothing: go through what there is, in the same order.
            let mut filed: Vec<_> = self
                .sections
                .iter()
                .map(|(&key, slots)| (section_at(key), slots))
                .filter(|(at, _)| (0..3).all(|axis| (lo[axis]..=hi[axis]).contains(&at[axis])))
                .collect();
            filed.sort_unstable_by_key(|&([x, y, z], _)| [x, z, y]);
            for (_, slots) in filed {
                Self::visit_slots::<SKIP>(slots, skip, &mut visit);
            }
            return;
        }
        for x in lo[0]..=hi[0] {
            for z in lo[2]..=hi[2] {
                for y in lo[1]..=hi[1] {
                    let key = section_key([x, y, z]);
                    if let Some(slots) = self.sections.get(&key) {
                        Self::visit_slots::<SKIP>(slots, skip, &mut visit);
                    }
                }
            }
        }
    }

    fn visit_slots<const SKIP: bool>(
        slots: &[Slot],
        skip: &impl Fn(Slot) -> bool,
        visit: &mut impl FnMut(Slot),
    ) {
        if !SKIP {
            slots.iter().copied().for_each(visit);
            return;
        }
        for run in slots.chunks(16) {
            // No short circuit: testing the whole run at once is what
            // lets a farm of one kind be passed over cheaply.
            if run.iter().fold(true, |all, &slot| all & skip(slot)) {
                continue;
            }
            run.iter().copied().for_each(&mut *visit);
        }
    }

    pub fn move_item(
        &mut self,
        slot: Slot,
        terrain: &dyn Terrain,
        rng: &mut Rng,
    ) -> Option<item::Drift> {
        let item = self.item(slot);
        let before = item.pos;
        if item.removed || !terrain.is_loaded(ChunkPos::containing(before[0], before[2])) {
            return None;
        }
        let result = self.item_mut(slot).move_for_tick(terrain, rng);
        self.refile(slot, before);
        Some(result)
    }

    pub fn finish_item_tick(&mut self, slot: Slot, moved: bool) {
        let entity = self.item(slot);
        let rate = if moved { 2 } else { 40 };
        if !entity.removed && entity.ticks.is_multiple_of(rate) && entity.mergeable() {
            self.merge_neighbours(slot);
        }
        self.item_mut(slot).age_after_tick();
    }

    #[cfg(test)]
    fn tick(&mut self, terrain: &dyn Terrain, rng: &mut Rng) {
        for index in 0..self.len() {
            let slot = self.at(index);
            if let Some(drift) = self.move_item(slot, terrain, rng) {
                self.finish_item_tick(slot, drift.moved);
            }
        }
    }

    /// Merges an item with stacks of the same kind close by.
    fn merge_neighbours(&mut self, slot: Slot) {
        let b = self.item(slot).bbox();
        let area = Aabb {
            min: [b.min[0] - 0.5, b.min[1], b.min[2] - 0.5],
            max: [b.max[0] + 0.5, b.max[1], b.max[2] + 0.5],
        };
        for other in self.items_in(&area) {
            if other == slot || !self.item(other).mergeable() {
                continue;
            }
            self.try_merge(slot, other);
            if self.item(slot).removed {
                break;
            }
        }
    }

    fn try_merge(&mut self, this: Slot, other: Slot) {
        let (a, b) = (self.item(this), self.item(other));
        if a.owner != b.owner || !stacks_merge(&a.stack, &b.stack) {
            return;
        }
        // The smaller stack joins the larger one.
        if b.stack.count() < a.stack.count() {
            self.merge_into(this, other);
        } else {
            self.merge_into(other, this);
        }
    }

    fn merge_into(&mut self, to: Slot, from: Slot) {
        let (from_count, from_delay, from_age) = {
            let from = self.item(from);
            (from.stack.count(), from.pickup_delay, from.age)
        };
        let target = self.item_mut(to);
        let max = i32::from(target.stack.max_stack_size()).min(64);
        let moved = (max - target.stack.count()).min(from_count);
        target.stack = target.stack.with_count(target.stack.count() + moved);
        target.sync.stack_changed = true;
        target.pickup_delay = target.pickup_delay.max(from_delay);
        target.age = target.age.min(from_age);
        let source = self.item_mut(from);
        source.stack = source.stack.with_count(from_count - moved);
        source.sync.stack_changed = true;
        if source.stack.is_empty() {
            source.removed = true;
        }
    }
}

pub fn intersects(a: &Aabb, b: &Aabb) -> bool {
    (0..3).all(|i| a.min[i] < b.max[i] && b.min[i] < a.max[i])
}

fn unfile(sections: &mut HashMap<SectionKey, Vec<Slot>>, key: SectionKey, slot: Slot) {
    if let Some(slots) = sections.get_mut(&key) {
        slots.retain(|&s| s != slot);
        if slots.is_empty() {
            sections.remove(&key);
        }
    }
}

/// Whether two item stacks can become one: the same item and components,
/// with room for both.
pub fn stacks_merge(a: &ItemStack, b: &ItemStack) -> bool {
    a.count() + b.count() <= i32::from(b.max_stack_size())
        && a.item() == b.item()
        && match (a.patch(), b.patch()) {
            (None, None) => true,
            // Patches are interned, so equal ones share an allocation.
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            _ => false,
        }
}

#[cfg(test)]
mod turns;

#[cfg(test)]
mod tests {
    use glowberry_data::{ItemId, block};

    use super::*;
    use crate::entity::physics::tests::Grid;

    fn stone(count: i32) -> ItemStack {
        ItemStack::new(ItemId::from_name("minecraft:stone").unwrap(), count, None)
    }

    /// A box too wide to walk is looked through by what is in it instead.
    #[test]
    fn a_wide_box_visits_in_the_order_of_a_narrow_one() {
        let mut entities = Entities::default();
        let mut rng = Rng::seeded(5);
        let spots = [
            [40., 70., -20.],
            [-20., 20., 5.],
            [5., 70., 5.],
            [5., 20., 40.],
            [6., 20., 41.],
            [5., 20., 5.],
        ];
        for (id, pos) in (1..).zip(spots) {
            let item = DroppedItem::new(id, id as u128, pos, [0.; 3], stone(1), &mut rng);
            entities.add_item(item);
        }
        let visited = |lo, hi| {
            let mut ids = Vec::new();
            entities.visit_section_box(lo, hi, |slot| ids.push(entities.identity(slot).0));
            ids
        };
        let narrow: Vec<_> = (-2..=2)
            .flat_map(|x| (-2..=2).flat_map(move |z| (0..=4).map(move |y| [x, y, z])))
            .flat_map(|at| visited(at, at))
            .collect();
        assert_eq!(visited([-(1 << 27); 3], [1 << 27; 3]), narrow);
        assert_eq!(narrow.len(), spots.len());
    }

    #[test]
    fn nearby_stacks_merge_into_the_bigger_one() {
        let grid = Grid::floor(block::STONE, 63);
        let mut rng = Rng::seeded(5);
        let mut entities = Entities::default();
        let small = entities.add_item(DroppedItem::new(
            1,
            1,
            [0.5, 64.0, 0.5],
            [0.0; 3],
            stone(3),
            &mut rng,
        ));
        let big = entities.add_item(DroppedItem::new(
            2,
            2,
            [0.9, 64.0, 0.5],
            [0.0; 3],
            stone(10),
            &mut rng,
        ));
        // Resting items look for neighbours every 40 ticks.
        for _ in 0..40 {
            entities.tick(&grid, &mut rng);
        }
        assert!(entities.item(small).removed);
        assert_eq!(entities.item(big).stack.count(), 13);
        assert_eq!(entities.sweep(), [1]);
        assert_eq!(entities.len(), 1);
    }

    #[test]
    fn full_stacks_and_different_items_stay_apart() {
        let grid = Grid::floor(block::STONE, 63);
        let mut rng = Rng::seeded(6);
        let mut entities = Entities::default();
        let dirt = ItemStack::new(ItemId::from_name("minecraft:dirt").unwrap(), 1, None);
        entities.add_item(DroppedItem::new(
            1,
            1,
            [0.5, 64.0, 0.5],
            [0.0; 3],
            stone(64),
            &mut rng,
        ));
        entities.add_item(DroppedItem::new(
            2,
            2,
            [0.6, 64.0, 0.5],
            [0.0; 3],
            stone(1),
            &mut rng,
        ));
        entities.add_item(DroppedItem::new(
            3,
            3,
            [0.7, 64.0, 0.5],
            [0.0; 3],
            dirt,
            &mut rng,
        ));
        for _ in 0..80 {
            entities.tick(&grid, &mut rng);
        }
        assert!(entities.sweep().is_empty());
    }
}
