//! Ordered seats use network ids, including for players. Pool slots can be
//! reused. The reverse link on a mob makes root and despawn checks cheap.
use super::{
    Entities, Slot,
    mob::Mob,
    saved::{MobTree, StoredEntity, read_uuid, uuid_words},
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};
use std::sync::Arc;

#[derive(Default)]
pub struct Links {
    seats: Vec<(i32, i32)>,
    pub leads: Vec<Lead>,
    pub knots: Vec<Knot>,
}

#[derive(Clone, Copy)]
pub struct Lead {
    pub mob: i32,
    pub holder: i32,
    pub unresolved_ticks: u8,
    pub target: LeadTarget,
}

/// A network id is local to a session. Keep the durable address with the
/// pair of ids while either end can unload, without a compound per lead.
#[derive(Clone, Copy)]
pub enum LeadTarget {
    Fence(BlockPos),
    Entity(uuid::Uuid),
}

impl LeadTarget {
    pub(super) fn take(mob: &mut Mob) -> Option<Self> {
        let data = mob.extra.as_mut()?;
        let target = if let Some(&[x, y, z]) = data.int_array("leash") {
            Self::Fence(BlockPos::new(x, y, z))
        } else {
            let uuid = data
                .compound("leash")
                .and_then(|tag| read_uuid(tag, "UUID"))
                .or_else(|| read_uuid(data, "leash"))?;
            Self::Entity(uuid::Uuid::from_u128(uuid))
        };
        Arc::make_mut(data).remove("leash");
        if data.is_empty() {
            mob.extra = None;
        }
        Some(target)
    }

    fn saved(self) -> Tag {
        match self {
            Self::Fence(pos) => Tag::int_array([pos.x, pos.y, pos.z]),
            Self::Entity(id) => {
                Tag::compound(Compound::new().with("UUID", uuid_words(id.as_u128())))
            }
        }
    }
}

pub struct Knot {
    pub id: i32,
    pub pos: BlockPos,
    pub uuid: uuid::Uuid,
}

impl Links {
    pub fn riders(&self, vehicle: i32) -> impl Iterator<Item = i32> + '_ {
        self.seats
            .iter()
            .filter_map(move |&(parent, id)| (parent == vehicle).then_some(id))
    }

    pub fn vehicle(&self, rider: i32) -> Option<i32> {
        self.seats
            .iter()
            .find_map(|&(parent, id)| (id == rider).then_some(parent))
    }

    pub fn board(&mut self, vehicle: i32, rider: i32) {
        debug_assert!(self.vehicle(rider).is_none());
        self.seats.push((vehicle, rider));
    }

    pub fn leave(&mut self, rider: i32) -> Option<i32> {
        let index = self.seats.iter().position(|&(_, id)| id == rider)?;
        Some(self.seats.remove(index).0)
    }
}

impl Entities {
    pub fn mount_mob(&mut self, mount: Slot, rider: Slot) {
        let vehicle = self.mob(mount).id;
        let pos = seat(self.mob(mount), Some(self.mob(rider)));
        let before = self.mob(rider).pos;
        self.links.board(vehicle, self.mob(rider).id);
        let mob = self.mob_mut(rider);
        mob.vehicle = vehicle;
        mob.pos = pos;
        mob.sync.base = pos;
        mob.vel = [0.; 3];
        mob.fall = 0.;
        self.refile(rider, before);
    }

    pub fn root(&self, mut slot: Slot) -> Slot {
        while slot.is_mob() && self.mob(slot).vehicle != 0 {
            let Some(parent) = self.by_id(self.mob(slot).vehicle) else {
                break;
            };
            if self.mob(parent).health <= 0. {
                break;
            }
            slot = parent;
        }
        slot
    }

    fn snapshot_tree(&mut self, slot: Slot) -> MobTree {
        let mut mob = self.mob_mut(slot).save_snapshot();
        if mob.flags.leashed()
            && let Some(lead) = self.links.leads.iter().find(|link| link.mob == mob.id)
        {
            Arc::make_mut(mob.extra.get_or_insert_with(Default::default))
                .insert("leash", lead.target.saved());
        }
        let mut passengers = Vec::new();
        for i in 0..self.links.seats.len() {
            let (parent, child) = self.links.seats[i];
            // A player is saved with their own file, never in a mob chunk.
            if parent == mob.id
                && let Some(slot) = self.by_id(child)
                && self.mob(slot).health > 0.
            {
                passengers.push(self.snapshot_tree(slot));
            }
        }
        MobTree { mob, passengers }
    }

    pub(super) fn snapshot_mob(&mut self, slot: Slot) -> Option<StoredEntity> {
        if self.mob(slot).health <= 0. || self.root(slot) != slot {
            return None;
        }
        let tree = self.snapshot_tree(slot);
        Some(if tree.passengers.is_empty() {
            StoredEntity::Mob(tree.mob)
        } else {
            StoredEntity::Tree(Box::new(tree))
        })
    }

    pub(super) fn prune_links(&mut self, gone: &[i32]) {
        self.links.seats.retain(|&(parent, rider)| {
            if gone.contains(&parent) {
                if let Some(&slot) = self.by_id.get(&rider) {
                    self.mobs[slot.pool() - super::FIRST_MOB]
                        .get_mut(slot)
                        .vehicle = 0;
                }
                false
            } else {
                !gone.contains(&rider)
            }
        });
        self.links.leads.retain_mut(|lead| {
            if gone.contains(&lead.holder) {
                lead.holder = 0;
                lead.unresolved_ticks = 0;
            }
            !gone.contains(&lead.mob)
        });
    }
}

/// Passenger attachment relative to the rider's feet. A player sits 0.6
/// blocks below the anchor. A baby zombie sits higher than an adult.
pub fn seat(mount: &Mob, rider: Option<&Mob>) -> [f64; 3] {
    let [x, y, z] = mount.pos;
    let [_, height, _] = mount.dimensions();
    let (up, back) = match mount.type_id.name() {
        "minecraft:pig" => (0.86875, 0.),
        "minecraft:cow" | "minecraft:mooshroom" => (1.36875, 0.),
        "minecraft:chicken" => (0.7, 0.1),
        "minecraft:spider" => (height * 0.85, 0.),
        "minecraft:sheep" => (1.2375, 0.),
        "minecraft:zombie" | "minecraft:frostbite" | "minecraft:piglin" => (2.0125, 0.),
        "minecraft:zombified_piglin" => (2., 0.),
        "minecraft:witch" => (2.2625, 0.),
        "minecraft:ghast" => (4.0625, 0.),
        "minecraft:enderman" => (2.80625, 0.),
        "minecraft:slime" => (height - 0.015625, 0.),
        "minecraft:skeleton_horse" => (1.31875, 0.),
        "minecraft:hoglin" | "minecraft:zoglin" => (1.49375, 0.),
        _ => (height, 0.),
    };
    let offset = match rider {
        None => 0.6,
        Some(mob) => match mob.type_id.name() {
            "minecraft:zombie" | "minecraft:zombified_piglin" | "minecraft:frostbite"
                if mob.age < 0 =>
            {
                0.1875
            }
            "minecraft:skeleton"
            | "minecraft:stray"
            | "minecraft:wither_skeleton"
            | "minecraft:zombie"
            | "minecraft:frostbite"
            | "minecraft:zombified_piglin"
            | "minecraft:piglin" => 0.7,
            _ => 0.,
        },
    };
    let (sin, cos) = f64::from(mount.yaw).to_radians().sin_cos();
    [x + back * sin, y + up - offset, z - back * cos]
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
        || mob.age < 0
        || stack.item().name() != "minecraft:saddle"
        || !mob.equipment("saddle").is_empty()
    {
        return None;
    }
    let saddle = stack.with_count(1);
    let nbt = saddle.to_nbt(|_| {})?;
    let extra = Arc::make_mut(mob.extra.get_or_insert_with(|| Arc::new(Compound::new())));
    set_saddle_field(extra, "equipment", nbt);
    set_saddle_field(extra, "drop_chances", 2.0_f32);
    Some(saddle)
}

fn set_saddle_field(extra: &mut Compound, key: &str, value: impl Into<Tag>) {
    if let Some(slots) = extra.compound_mut(key) {
        slots.insert("saddle", value);
    } else {
        extra.insert(key, Compound::new().with("saddle", value));
    }
}
