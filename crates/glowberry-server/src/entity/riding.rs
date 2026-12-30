//! Ordered seats use network ids, including for players. Pool slots can be
//! reused. The reverse link on a mob makes root and despawn checks cheap.
use super::{
    Entities, Slot,
    mob::Mob,
    saved::{EntityTree, StoredEntity, TALLEST, read_uuid, uuid_words},
};
use crate::block_entity::{Retry, StorageKind};
use crate::world::World;
use glowberry_data::game_event;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};
use smallvec::SmallVec;
use std::{collections::BTreeMap, sync::Arc};

/// How far a hull has left to go before its next step or stroke.
#[derive(Clone, Copy, Debug)]
pub struct Stride(f32);

impl Default for Stride {
    fn default() -> Self {
        Self(1.)
    }
}

impl Stride {
    /// It went across by `delta`, over ground, through water or neither.
    /// Returns the game event others can feel, if this was a whole stride.
    pub fn travel(&mut self, [x, _, z]: [f64; 3], grounded: bool, wet: bool) -> Option<u16> {
        self.0 -= x.hypot(z) as f32 * 0.6;
        let event = match (grounded, wet) {
            (true, _) => game_event::STEP,
            (false, true) => game_event::SWIM,
            (false, false) => return None,
        };
        (self.0 < 0.).then(|| {
            self.0 = 1. - (-self.0).fract();
            event
        })
    }
}

/// Container vehicles keep unrolled loot in their saved fields and allocate
/// the slots only on the first write.
#[derive(Clone)]
pub struct Cargo {
    pub kind: Option<StorageKind>,
    pub(crate) retry: Retry,
    pub saved: super::saved::SavedFields,
    pub items: Option<Box<[ItemStack]>>,
}

impl Cargo {
    pub fn new(kind: Option<StorageKind>) -> Self {
        Self {
            kind,
            retry: Retry::new(),
            saved: Default::default(),
            items: None,
        }
    }

    pub fn data(&self) -> Option<&Compound> {
        self.saved.extra.as_deref()
    }

    pub fn data_mut(&mut self) -> &mut Compound {
        Arc::make_mut(self.saved.extra.get_or_insert_with(Default::default))
    }

    pub fn slots_mut(&mut self) -> &mut [ItemStack] {
        let count = self.kind.expect("container vehicle").slots();
        self.items
            .get_or_insert_with(|| vec![ItemStack::EMPTY; count].into_boxed_slice())
    }

    /// Puts something else in, and lets machines at it again.
    pub fn replace(&mut self, items: Option<Box<[ItemStack]>>) {
        self.items = items;
        self.retry = Retry::new();
    }

    pub fn load(&mut self, nbt: &Compound) {
        if self.kind.is_some()
            && !nbt.contains("LootTable")
            && nbt.list("Items").is_some_and(|items| !items.is_empty())
        {
            crate::block_entity::load_items(nbt.get("Items").cloned(), self.slots_mut());
        }
    }
}

#[derive(Default, Clone)]
pub struct MotionSync {
    pub base: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: [f32; 2],
    pub dirty: bool,
    pub impulse: bool,
    pub on_ground: bool,
    pub since_teleport: u16,
}

#[derive(Default)]
pub struct Links {
    seats: Vec<(i32, i32)>,
    /// A function can change the same seats several times before tracking runs.
    pub(crate) previous_seats: BTreeMap<i32, SmallVec<[i32; 2]>>,
    // A boat ride needn't send every loose item looking for passengers.
    root_seats: usize,
    pub leads: Vec<Lead>,
}

#[derive(Clone, Copy)]
pub struct Lead {
    pub mob: i32,
    pub holder: i32,
    pub unresolved_ticks: u8,
    pub target: LeadTarget,
    /// How fast it is turning whatever it pulls, in degrees a tick.
    pub spin: f64,
}

/// A network id is local to a session. Keep the durable address with the
/// pair of ids while either end can unload, without a compound per lead.
#[derive(Clone, Copy)]
pub enum LeadTarget {
    Fence(BlockPos),
    Entity(uuid::Uuid),
}

impl LeadTarget {
    /// Reads the `leash` of a mob's saved data.
    pub(super) fn read(data: &Compound) -> Option<Self> {
        if let Some(&[x, y, z]) = data.int_array("leash") {
            return Some(Self::Fence(BlockPos::new(x, y, z)));
        }
        let uuid = data
            .compound("leash")
            .and_then(|tag| read_uuid(tag, "UUID"))
            .or_else(|| read_uuid(data, "leash"))?;
        Some(Self::Entity(uuid::Uuid::from_u128(uuid)))
    }

    pub(super) fn take(extra: &mut Option<Arc<Compound>>) -> Option<Self> {
        let data = extra.as_mut()?;
        let target = Self::read(data)?;
        let data = Arc::make_mut(data);
        data.remove("leash");
        if data.is_empty() {
            *extra = None;
        }
        Some(target)
    }

    pub(super) fn saved(self) -> Tag {
        match self {
            Self::Fence(pos) => Tag::int_array([pos.x, pos.y, pos.z]),
            Self::Entity(id) => {
                Tag::compound(Compound::new().with("UUID", uuid_words(id.as_u128())))
            }
        }
    }
}

pub(crate) fn knot_position(pos: BlockPos) -> [f64; 3] {
    [
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.375,
        f64::from(pos.z) + 0.5,
    ]
}

impl Links {
    fn seats_of(&self, vehicle: i32) -> std::ops::Range<usize> {
        let first = self.seats.partition_point(|&(id, _)| id < vehicle);
        let count = self.seats[first..].partition_point(|&(id, _)| id == vehicle);
        first..first + count
    }

    pub(crate) fn remember_seats(&mut self, vehicle: i32) {
        let range = self.seats_of(vehicle);
        self.previous_seats
            .entry(vehicle)
            .or_insert_with(|| self.seats[range].iter().map(|&(_, rider)| rider).collect());
    }

    pub fn riders(&self, vehicle: i32) -> impl Iterator<Item = i32> + '_ {
        self.seats[self.seats_of(vehicle)].iter().map(|&(_, id)| id)
    }

    pub fn any_riders(&self) -> bool {
        !self.seats.is_empty()
    }

    pub fn lead(&self, mob: i32) -> Option<usize> {
        self.leads.binary_search_by_key(&mob, |link| link.mob).ok()
    }

    /// Whether it is at either end of a lead.
    pub fn leashed(&self, id: i32) -> bool {
        self.leads
            .iter()
            .any(|link| link.mob == id || link.holder == id)
    }

    pub fn set_lead(&mut self, lead: Lead) {
        match self.leads.binary_search_by_key(&lead.mob, |link| link.mob) {
            Ok(i) => self.leads[i] = lead,
            Err(i) => self.leads.insert(i, lead),
        }
    }

    pub fn vehicle(&self, rider: i32) -> Option<i32> {
        self.seats
            .iter()
            .find_map(|&(parent, id)| (id == rider).then_some(parent))
    }

    pub fn board(&mut self, mount: Slot, vehicle: i32, rider: i32, first: bool) {
        debug_assert!(self.vehicle(rider).is_none());
        let at = self
            .seats
            .partition_point(|&(id, _)| id < vehicle || (!first && id == vehicle));
        self.seats.insert(at, (vehicle, rider));
        if matches!(Vehicle::of(mount), Some(Vehicle::Root(_))) {
            self.root_seats += 1;
        }
    }

    pub fn has_root_riders(&self) -> bool {
        self.root_seats != 0
    }

    pub fn may_have_riders(&self, slot: Slot) -> bool {
        if !self.any_riders() {
            return false;
        }
        match Vehicle::of(slot) {
            Some(Vehicle::Root(_)) => self.has_root_riders(),
            Some(_) => true,
            None => false,
        }
    }
}

/// The body at one end of a lead.
#[derive(Clone, Copy)]
pub struct Post {
    pub pos: [f64; 3],
    pub yaw: f32,
    pub width: f64,
    pub height: f64,
}

impl Post {
    /// A point to tie to has no body.
    pub fn at(pos: [f64; 3], height: f64) -> Self {
        Self {
            pos,
            yaw: 0.,
            width: 0.,
            height,
        }
    }

    pub fn of(mob: &Mob) -> Self {
        let [width, height, _] = mob.dimensions();
        Self {
            pos: mob.pos,
            yaw: mob.yaw,
            width,
            height,
        }
    }
}

/// Only pools that implement the seat and movement rules can be vehicles.
/// Keep the kind with the slot so callers cannot index the wrong pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vehicle {
    /// Carries passengers but has no seat of its own.
    Root(Slot),
    Boat(Slot),
    Cart(Slot),
    Stand(Slot),
    Prop(Slot),
    Cushion(Slot),
    Mob(Slot),
}

impl Vehicle {
    pub fn of(slot: Slot) -> Option<Self> {
        match slot.pool() {
            super::BOATS => Some(Self::Boat(slot)),
            super::CARTS => Some(Self::Cart(slot)),
            super::STANDS => Some(Self::Stand(slot)),
            super::PROPS => Some(Self::Prop(slot)),
            super::CUSHIONS => Some(Self::Cushion(slot)),
            super::TNT
            | super::ITEMS
            | super::ORBS
            | super::ARROWS
            | super::FIREBALLS
            | super::LARGE_FIREBALLS
            | super::ICE_BALLS..=super::WIND_CHARGES
            | super::CRYSTALS
            | super::FRAMES => Some(Self::Root(slot)),
            _ if slot.is_mob() => Some(Self::Mob(slot)),
            _ => None,
        }
    }

    pub fn slot(self) -> Slot {
        match self {
            Self::Root(slot)
            | Self::Boat(slot)
            | Self::Cart(slot)
            | Self::Stand(slot)
            | Self::Prop(slot)
            | Self::Cushion(slot)
            | Self::Mob(slot) => slot,
        }
    }

    pub fn alive(self, entities: &Entities) -> bool {
        match self {
            Self::Root(slot)
            | Self::Boat(slot)
            | Self::Cart(slot)
            | Self::Prop(slot)
            | Self::Cushion(slot) => !entities.removed(slot),
            Self::Stand(slot) => entities.stand(slot).health > 0. && !entities.removed(slot),
            Self::Mob(slot) => entities.mob(slot).health > 0. && !entities.removed(slot),
        }
    }

    pub fn seat(self, entities: &Entities, id: i32) -> [f64; 3] {
        let rider = entities.by_id(id);
        let offset = rider.map_or(0.6, |slot| {
            match Self::of(slot).expect("supported passenger") {
                Self::Root(_)
                | Self::Cart(_)
                | Self::Boat(_)
                | Self::Stand(_)
                | Self::Prop(_)
                | Self::Cushion(_) => 0.,
                Self::Mob(slot) => {
                    let mob = entities.mob(slot);
                    (mob.ty.riding.rider_offset)(mob)
                }
            }
        });
        match self {
            Self::Boat(slot) => {
                let boat = entities.boat(slot);
                let mut seats = entities.links.riders(boat.id);
                let first = seats.next() == Some(id);
                let double = seats.next().is_some();
                let forward = rider
                    .filter(|s| s.is_mob())
                    .map_or(0., |s| entities.mob(s).ty.riding.boat_offset);
                boat.seat(offset, first, double, forward)
            }
            Self::Cart(slot) => {
                let [x, y, z] = entities.cart(slot).pos;
                [x, y + 0.1875 - offset, z]
            }
            Self::Stand(slot) => {
                let stand = entities.stand(slot);
                let [x, y, z] = stand.pos;
                [x, y + stand.dimensions()[1] - offset, z]
            }
            Self::Prop(slot) => {
                let prop = entities.prop(slot);
                let [x, y, z] = prop.pos;
                [x, y + prop.tall() - offset, z]
            }
            Self::Root(slot) => {
                let [x, y, z] = entities.identity(slot).2;
                // The frame's seat stays half a block up whichever way it faces.
                let top = if slot.pool() == super::FRAMES {
                    y + 0.5
                } else {
                    entities.bounds(slot).map_or(y, |b| b.max[1])
                };
                [x, top - offset, z]
            }
            Self::Cushion(slot) => {
                let [x, y, z] = entities.cushion(slot).pos;
                [x, y + super::cushion::HEIGHT - offset, z]
            }
            Self::Mob(slot) => {
                let mount = entities.mob(slot);
                let mut point = seat(mount, offset);
                if let Some(radius) = mount.ty.riding.ring
                    && let Some(place) = entities.links.riders(mount.id).position(|r| r == id)
                {
                    let turn = f64::from(mount.yaw) + 90. * place as f64;
                    let (sin, cos) = turn.to_radians().sin_cos();
                    point[0] -= radius * sin;
                    point[2] += radius * cos;
                }
                if let Some(rear) = mount.ty.riding.rear_seat {
                    let mut seats = entities.links.riders(mount.id);
                    let first = seats.next() == Some(id);
                    if seats.next().is_some() {
                        // With both seats taken, animals sit further forward on either hump.
                        let forward = rider
                            .filter(|s| s.is_mob())
                            .map_or(0., |s| entities.mob(s).ty.riding.boat_offset);
                        let distance = if first { 0. } else { rear } - forward;
                        let (sin, cos) = f64::from(mount.yaw).to_radians().sin_cos();
                        point[0] += distance * sin;
                        point[2] -= distance * cos;
                    }
                }
                point
            }
        }
    }
}

impl Entities {
    /// Where a lead is tied to it, if it can be at the end of one.
    pub fn post(&self, slot: Slot) -> Option<Post> {
        if slot.pool() == super::BOATS {
            let boat = self.boat(slot);
            return Some(Post {
                pos: boat.pos,
                yaw: boat.rotation[0],
                width: super::boat::WIDTH,
                height: super::boat::HEIGHT,
            });
        }
        slot.is_mob().then(|| Post::of(self.mob(slot)))
    }

    /// How far it can be led, if at all.
    pub fn leash(&self, slot: Slot) -> Option<Leash> {
        if slot.pool() == super::BOATS {
            return Some(Leash::BY_FOUR);
        }
        slot.is_mob()
            .then(|| self.mob(slot).ty.riding.leash)
            .flatten()
    }

    pub fn cargo(&self, slot: Slot) -> &Cargo {
        match slot.pool() {
            super::CARTS => &self.cart(slot).cargo,
            super::BOATS => &self.boat(slot).cargo,
            _ => unreachable!("vehicle pool"),
        }
    }

    pub fn cargo_mut(&mut self, slot: Slot) -> &mut Cargo {
        match slot.pool() {
            super::CARTS => &mut self.cart_mut(slot).cargo,
            super::BOATS => &mut self.boat_mut(slot).cargo,
            _ => unreachable!("vehicle pool"),
        }
    }

    pub fn parent(&self, slot: Slot) -> Option<i32> {
        let id = match Vehicle::of(slot)? {
            Vehicle::Root(_) => return None,
            Vehicle::Boat(slot) => self.boat(slot).vehicle,
            Vehicle::Cart(slot) => self.cart(slot).vehicle,
            Vehicle::Stand(slot) => self.stand(slot).vehicle,
            Vehicle::Prop(slot) => self.prop(slot).vehicle,
            Vehicle::Cushion(slot) => self.cushion(slot).vehicle,
            Vehicle::Mob(slot) => self.mob(slot).vehicle,
        };
        (id != 0).then_some(id)
    }

    /// Whether anything can sit on it.
    pub fn carries(&self, slot: Slot) -> bool {
        match Vehicle::of(slot) {
            Some(Vehicle::Prop(slot)) => self.prop(slot).carries(),
            vehicle => vehicle.is_some(),
        }
    }

    pub fn set_parent(&mut self, slot: Slot, id: i32) {
        match Vehicle::of(slot).expect("supported passenger") {
            Vehicle::Root(_) => unreachable!("only a mount"),
            Vehicle::Boat(slot) => self.boat_mut(slot).vehicle = id,
            Vehicle::Cart(slot) => self.cart_mut(slot).vehicle = id,
            Vehicle::Stand(slot) => {
                let stand = self.stand_mut(slot);
                stand.wake();
                stand.vehicle = id;
            }
            Vehicle::Prop(slot) => {
                let prop = self.prop_mut(slot);
                prop.vehicle = id;
                prop.set(super::prop::flag::RODE, true);
            }
            Vehicle::Cushion(slot) => self.cushion_mut(slot).vehicle = id,
            Vehicle::Mob(slot) => self.mob_mut(slot).vehicle = id,
        }
    }

    /// Whether a stack with this rider's own on top of the mount would still
    /// be one that can be saved. Players don't count, as their seats are saved
    /// by name.
    pub fn stacks(&self, mount: Slot, rider: Slot) -> bool {
        let below = std::iter::successors(Some(mount), |&slot| self.by_id(self.parent(slot)?));
        let mut tall = below.take(TALLEST).count();
        let mut level: SmallVec<[Slot; 4]> = SmallVec::from_elem(rider, 1);
        while !level.is_empty() && tall <= TALLEST {
            tall += 1;
            level = level
                .iter()
                .flat_map(|&slot| self.links.riders(self.identity(slot).0))
                .filter_map(|id| self.by_id(id))
                .collect();
        }
        tall <= TALLEST
    }

    /// The caller has checked that it [stacks](Self::stacks) if either could
    /// be part of one already.
    pub fn link_rider(&mut self, mount: Slot, rider: Slot) {
        debug_assert!(self.stacks(mount, rider));
        let id = self.identity(mount).0;
        self.links.board(mount, id, self.identity(rider).0, false);
        self.set_parent(rider, id);
    }

    // A part has no independent turn or save. Its passengers keep the old
    // object even if the dragon returns with the same network ids. Use a
    // private seat key until the last rider leaves, outside normal id lookup.
    pub(super) fn keep_seated_part(&mut self, part: Slot) -> bool {
        let old = self.prop(part).id;
        let range = self.links.seats_of(old);
        if range.is_empty() {
            return false;
        }
        let key = !(part.index() as i32);
        self.prop_mut(part).id = key;
        let start = self
            .links
            .seats
            .partition_point(|&(parent, _)| parent < key);
        for i in range.clone() {
            self.links.seats[i].0 = key;
            if let Some(rider) = self.by_id(self.links.seats[i].1) {
                self.set_parent(rider, key);
            }
        }
        self.links.seats[start..range.end].rotate_right(range.len());
        true
    }

    pub(crate) fn seat_slot(&self, id: i32) -> Option<Slot> {
        if id >= 0 {
            return self.by_id(id);
        }
        let index = (!id) as usize;
        let prop = self.props.entries.get(index)?.as_ref()?;
        (prop.id == id && prop.is_part()).then(|| Slot::new(super::PROPS, index))
    }

    pub(crate) fn has_part_riders(&self) -> bool {
        // Detached seats sort first. Most levels have no multipart mobs.
        self.links.seats.first().is_some_and(|&(id, _)| id < 0)
            || !self.jointed.is_empty()
                && self.links.seats.iter().any(|&(id, _)| {
                    self.by_id(id)
                        .is_some_and(|s| s.pool() == super::PROPS && self.prop(s).is_part())
                })
    }

    pub(crate) fn rides_part(&self, root: Slot) -> bool {
        self.parent(root)
            .and_then(|id| self.seat_slot(id))
            .is_some_and(|seat| seat.pool() == super::PROPS && self.prop(seat).is_part())
    }

    fn release_part(&mut self, id: i32) {
        if id < 0
            && self.links.riders(id).next().is_none()
            && let Some(slot) = self.seat_slot(id)
        {
            if self.pass.is_some() {
                self.discard(slot);
                self.gone.push(slot);
            } else {
                self.props.remove(slot);
            }
        }
    }

    pub fn unlink_rider(&mut self, rider: i32) -> Option<i32> {
        let index = self.links.seats.iter().position(|&(_, id)| id == rider)?;
        let parent = self.links.seats.remove(index).0;
        self.release_part(parent);
        if matches!(
            self.by_id(parent).and_then(Vehicle::of),
            Some(Vehicle::Root(_))
        ) {
            self.links.root_seats -= 1;
        }
        Some(parent)
    }

    pub fn mount(&mut self, mount: Slot, rider: Slot) {
        self.link_rider(mount, rider);
        self.position_rider(Vehicle::of(mount).expect("supported mount"), rider, true);
    }

    pub fn position_rider(&mut self, vehicle: Vehicle, rider: Slot, initial: bool) {
        let (id, _, before) = self.identity(rider);
        let pos = vehicle.seat(self, id);
        // A mob faces the way its boat does. Animals that fill one sit
        // sideways.
        let facing = match vehicle {
            Vehicle::Boat(boat) => {
                let boat = self.boat(boat);
                let seats = if boat.kind.chest() { 1 } else { 2 };
                let full = self.links.riders(boat.id).count() == seats;
                let sideways = full && rider.is_mob() && self.mob(rider).ty.riding.boat_offset > 0.;
                let across = if id % 2 == 0 { 90. } else { 270. };
                Some(boat.rotation[0] + if sideways { across } else { 0. })
            }
            _ => None,
        };
        match Vehicle::of(rider).expect("supported passenger") {
            Vehicle::Root(_) => unreachable!("only a mount"),
            Vehicle::Boat(slot) => {
                let boat = self.boat_mut(slot);
                boat.pos = pos;
                boat.velocity = [0.; 3];
            }
            Vehicle::Cart(slot) => {
                let cart = self.cart_mut(slot);
                cart.pos = pos;
                cart.velocity = [0.; 3];
            }
            Vehicle::Stand(slot) => {
                let stand = self.stand_mut(slot);
                stand.pos = pos;
                if initial {
                    stand.sent_pos = pos;
                }
                stand.fall = 0.;
            }
            Vehicle::Prop(slot) => {
                let prop = self.prop_mut(slot);
                prop.pos = prop.anchored(pos);
                prop.sync_pos();
            }
            Vehicle::Cushion(slot) => self.cushion_mut(slot).move_to(pos),
            Vehicle::Mob(slot) => {
                let mob = self.mob_mut(slot);
                mob.pos = pos;
                if initial {
                    mob.sync.base = pos;
                }
                if !mob.ty.hooks.lifeless {
                    mob.vel = [0.; 3];
                    // A seated rider already has one turn of gravity when
                    // the fuse expires. A rider spawned on that tick has none.
                    if vehicle.slot().pool() == super::TNT
                        && !initial
                        && !mob.no_ai
                        && !mob.flags.no_gravity()
                        && mob.ty.hooks.flight.is_none()
                    {
                        mob.vel[1] = -0.08 * f64::from(0.98_f32);
                    }
                }
                mob.fall = 0.;
                if !mob.ty.hooks.lifeless {
                    mob.yaw = facing.unwrap_or(mob.yaw);
                }
            }
        }
        self.refile(rider, before);
    }

    // A passenger counts again as soon as the vehicle goes, even before
    // the sweep has removed its link. A strider can keep its rider alive.
    pub fn excluded_from_spawn_caps(&self, slot: Slot) -> bool {
        // A lead still waiting for its holder keeps the mob, as it did before loading.
        self.mob(slot).excluded_from_spawn_caps()
            || self.links.lead(self.mob(slot).id).is_some()
            || self
                .parent(slot)
                .and_then(|id| self.by_id(id))
                .is_some_and(|parent| !self.removed(parent))
    }

    pub fn root(&self, mut slot: Slot) -> Slot {
        while let Some(parent) = self
            .parent(slot)
            .and_then(|id| self.by_id(id))
            .and_then(Vehicle::of)
        {
            // Stop below a part. Its rider tree stays in memory only.
            if !parent.alive(self) || matches!(parent, Vehicle::Prop(s) if self.prop(s).is_part()) {
                break;
            }
            slot = parent.slot();
        }
        slot
    }

    pub fn player_count(&self, slot: Slot) -> usize {
        self.links
            .riders(self.identity(slot).0)
            .map(|child| self.by_id(child).map_or(1, |s| self.player_count(s)))
            .sum()
    }

    pub fn snapshot_tree(&self, slot: Slot) -> Option<EntityTree> {
        self.snapshot_tree_with(slot, false)
    }

    fn snapshot_tree_with(&self, slot: Slot, include_dying: bool) -> Option<EntityTree> {
        let entity = self.snapshot_single_with(slot, include_dying)?;
        Some(self.with_riders(self.identity(slot).0, entity, include_dying))
    }

    // Player pearls and their riders belong in the owner's file, never a chunk.
    pub(crate) fn pearl_tree(
        &self,
        pearl: &super::fireball::Fireball,
        include_dying: bool,
    ) -> EntityTree {
        self.with_riders(
            pearl.id,
            StoredEntity::Fireball(pearl.clone()),
            include_dying,
        )
    }

    fn temporary(&self, slot: Slot) -> bool {
        slot.pool() == super::PROPS && self.prop(slot).temporary()
    }

    fn with_riders(&self, id: i32, entity: StoredEntity, include_dying: bool) -> EntityTree {
        let mut passengers = Vec::new();
        for i in self.links.seats_of(id) {
            // Player ids are absent from the pools and have their own files.
            if let Some(child) = self.by_id(self.links.seats[i].1)
                && !self.temporary(child)
                && let Some(tree) = self.snapshot_tree_with(child, include_dying)
            {
                passengers.push(tree);
            }
        }
        EntityTree { entity, passengers }
    }

    /// Encodes a live entity (including its passenger tree and dying mobs) for
    /// `data get entity` and `execute if data`, without the root `id` key.
    pub(crate) fn snapshot_data(&self, slot: Slot) -> Option<glowberry_nbt::Compound> {
        // These two belong to a connection. They are visible to commands
        // without ever becoming part of the chunk's saved passenger trees.
        let mut nbt = match slot.pool() {
            super::BOBBERS if !self.removed(slot) => self.bobber(slot).command_data(),
            super::PEARLS if self.fireball(slot).player_pearl && !self.removed(slot) => {
                self.pearl_tree(self.fireball(slot), true).into_nbt().ok()?
            }
            _ => self.snapshot_tree_with(slot, true)?.into_nbt().ok()?,
        };
        nbt.remove("id");
        if let Some(mount) = self.parent(slot).and_then(|id| self.seat_slot(id)) {
            show_aboard(&mut nbt, self.identity(mount).2);
        }
        Some(nbt)
    }

    pub fn snapshot(&self, slot: Slot) -> Option<StoredEntity> {
        if self.temporary(slot) || self.root(slot) != slot || self.rides_part(slot) {
            return None;
        }
        if !self.links.may_have_riders(slot) {
            return self.snapshot_single(slot);
        }
        let tree = self.snapshot_tree(slot)?;
        Some(if tree.passengers.is_empty() {
            tree.entity
        } else {
            StoredEntity::Tree(Box::new(tree))
        })
    }

    pub(super) fn snapshot_mob_with(
        &self,
        slot: Slot,
        include_dying: bool,
    ) -> Option<StoredEntity> {
        let mob = self.mob(slot);
        // A body is gone within a second, unless its kind has its own way to die.
        let brief = mob.health <= 0. && mob.ty.hooks.turn.is_none();
        if (!include_dying && brief) || self.removed(slot) {
            return None;
        }
        let mut mob = mob.save_snapshot();
        if let Some(i) = self.links.lead(mob.id) {
            let lead = self.links.leads[i];
            let extra = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
            extra.insert("leash", lead.target.saved());
        }
        Some(StoredEntity::Mob(mob))
    }

    pub(super) fn prune_links(&mut self, gone: &mut Vec<i32>) {
        for i in 0..self.links.seats.len() {
            let (parent, rider) = self.links.seats[i];
            if self.seat_slot(parent).is_none()
                && let Some(slot) = self.by_id(rider)
            {
                self.set_parent(slot, 0);
            }
        }
        let count_roots = self.links.has_root_riders();
        let mut root_seats = 0;
        let mut vacated = SmallVec::<[i32; 2]>::new();
        self.links.seats.retain(|&(parent, rider)| {
            if gone.contains(&rider) {
                if parent < 0 && vacated.last() != Some(&parent) {
                    vacated.push(parent);
                }
                return false;
            }
            let Some(&slot) = self.by_id.get(&parent) else {
                return parent < 0;
            };
            if count_roots && matches!(Vehicle::of(slot), Some(Vehicle::Root(_))) {
                root_seats += 1;
            }
            true
        });
        self.links.root_seats = root_seats;
        for id in vacated {
            self.release_part(id);
        }
        for i in 0..gone.len() {
            if let Some(index) = self.links.lead(gone[i]) {
                let lead = self.links.leads.remove(index);
                if let Some(knot) = self.by_id(lead.holder)
                    && self.is_knot(knot)
                    && !self.links.leashed(lead.holder)
                {
                    self.discard(knot);
                    // Untrack it with the last animal, even on a frozen transfer.
                    gone.push(lead.holder);
                }
            }
        }
        for lead in &mut self.links.leads {
            if matches!(lead.target, LeadTarget::Entity(_)) && gone.contains(&lead.holder) {
                lead.holder = 0;
                lead.unresolved_ticks = 0;
            }
        }
    }
}

/// Species data is shared by every instance, including those with no links.
pub struct Riding {
    pub height: fn(&Mob) -> f64,
    pub back: fn(&Mob) -> f64,
    pub rear_seat: Option<f64>,
    /// Seats up to four around it, this far from the middle: in front, to its
    /// right, behind and to its left.
    pub ring: Option<f64>,
    pub rider_offset: fn(&Mob) -> f64,
    pub boat_offset: f64,
    pub leash: Option<Leash>,
    /// Takes a new lead only while this holds.
    pub leash_when: Option<fn(&Mob) -> bool>,
    pub saddle: Option<Saddle>,
    pub jockey: Option<Jockey>,
    pub follows_rider: bool,
    pub despawn_when_far: Option<fn(&Mob) -> bool>,
}

impl Riding {
    pub fn swims(&self) -> bool {
        matches!(&self.saddle, Some(saddle) if matches!(saddle.steering, Steering::Swim))
    }

    pub fn soars(&self) -> bool {
        matches!(&self.saddle, Some(saddle) if matches!(saddle.steering, Steering::Soar))
    }

    pub const DEFAULT: Self = Self {
        height: |mob| mob.dimensions()[1],
        back: |_| 0.,
        rear_seat: None,
        ring: None,
        rider_offset: |_| 0.,
        boat_offset: 0.,
        leash: None,
        leash_when: None,
        saddle: None,
        jockey: None,
        follows_rider: false,
        despawn_when_far: None,
    };
    pub const ANIMAL: Self = Self {
        boat_offset: 0.2,
        leash: Some(Leash::ANIMAL),
        ..Self::DEFAULT
    };
}

#[derive(Clone, Copy)]
pub struct Leash {
    pub elastic: f64,
    pub snap: f64,
    /// Whether a ghast can carry it by its four corners.
    pub by_four: bool,
}

impl Leash {
    pub const ANIMAL: Self = Self {
        elastic: 6.,
        snap: 12.,
        by_four: false,
    };
    pub const BY_FOUR: Self = Self {
        by_four: true,
        ..Self::ANIMAL
    };
}

pub struct Saddle {
    pub distance_stat: u16,
    pub sound: &'static str,
    pub steering: Steering,
    pub exit: Exit,
}

pub enum Steering {
    Jump,
    /// Goes where its rider looks and dashes on the jump key. A tame one
    /// can be ridden bareback, as with `Jump`.
    Swim,
    /// Flies where its first rider looks, once harnessed.
    Soar,
    Stick {
        item: &'static str,
        wear: u16,
        scale: fn(&Mob) -> f32,
    },
}

#[derive(Clone, Copy, PartialEq)]
pub enum Exit {
    Around,
    Side,
    Ahead,
    /// Onto its back.
    Top,
}

#[derive(Clone, Copy)]
pub enum Jockey {
    ZombieHorse,
    BabyZombie,
    Group(&'static MountedGroup),
    Spider,
    Strider,
}

pub struct MountedGroup {
    pub baby_chicken_jockey: bool,
    pub mount: &'static str,
    pub passenger: Option<&'static str>,
    pub requires: Option<&'static str>,
    pub equip: Option<fn(&mut Mob)>,
    pub chance: f32,
}

impl MountedGroup {
    /// Whether there is room for the mount, which comes before the roll for it.
    pub fn has_room(&self, terrain: &World, at: [f64; 3]) -> bool {
        glowberry_data::EntityTypeId::from_name(self.mount)
            .and_then(|id| terrain.mob_registry().get(id))
            .is_some_and(|mount| !super::physics::is_stuck(terrain, &mount.initial_box(at)))
    }
}

/// The rider's feet sit below the anchor. The player's offset is 0.6.
pub fn seat(mount: &Mob, offset: f64) -> [f64; 3] {
    let [x, y, z] = mount.pos;
    let rules = mount.ty.riding;
    let up = (rules.height)(mount);
    let (sin, cos) = f64::from(mount.yaw).to_radians().sin_cos();
    let back = (rules.back)(mount);
    [x + back * sin, y + up - offset, z - back * cos]
}

/// Data shows a rider over the middle of its mount, whichever seat it is in.
pub fn show_aboard(nbt: &mut Compound, [x, _, z]: [f64; 3]) {
    if let Some(&[_, Tag::Double(y), _]) = nbt.list("Pos") {
        nbt.insert("Pos", [x, y, z].map(Tag::Double).to_vec());
    }
}

pub enum Drive {
    Reported,
    Input {
        forward: f64,
        sideways: f64,
        speed: f32,
    },
}

pub fn put_on_saddle(mob: &mut Mob, stack: &ItemStack) -> Option<ItemStack> {
    if !glowberry_data::tags::entity_type::CAN_EQUIP_SADDLE.contains(mob.type_id.0)
        || !crate::entity::mob::vanilla::mounts::bears(mob, "saddle")
        || mob.ty.riding.swims() && mob.age < 0
        || crate::inventory::equipment_slot(stack) != Some(glowberry_data::EquipmentSlot::Saddle)
        || crate::inventory::equipment::wearable(stack, mob.type_id).is_none()
        || !mob.equipment("saddle").is_empty()
    {
        return None;
    }
    let saddle = stack.with_count(1);
    mob.set_equipment("saddle", &saddle, Some(2.0));
    Some(saddle)
}
