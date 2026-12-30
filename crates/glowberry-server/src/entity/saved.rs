//! Vanilla 26.4 entity NBT. Unknown entity types, including their passenger
//! trees, stay encoded between the IO thread's read and write.

use std::sync::Arc;

use glowberry_data::{EntityTypeId, spawns::Counts};
use glowberry_nbt::{Compound, Limits, Tag};
use glowberry_protocol::{
    item::{ItemStack, dye_id},
    packets::block::BlockPos,
};

use super::{
    arrow::{self, Arrow, Pickup},
    attributes,
    boat::{self, Boat},
    bobber::{self, Bobber},
    cart::{Cart, Kind},
    cloud::{self, Cloud},
    crystal::{self, Crystal},
    current::Soaked,
    cushion::{self, Cushion},
    eye::{self, Eye},
    falling_block::{self, FallingBlock},
    fireball::{self, Fireball},
    item::{DroppedItem, SyncState},
    mob::{
        AttackGoal, Mob, MobRegistry, RegisteredMob,
        vanilla::{
            cube,
            mounts::Bases,
            zombie::{self, SpawnBonuses},
        },
    },
    ominous::{self, OminousItem},
    orb::Orb,
    painting::{self, Painting},
    physics::Snare,
    projectile,
    prop::{self, Prop},
    stand::{self, Flags, Stand},
    tnt::{self, PrimedTnt},
};

pub(crate) const ITEM: &str = "minecraft:item";
pub(crate) const ORB: &str = "minecraft:experience_orb";
/// What saves the block it is in beside its position.
const FIXTURES: [&str; 4] = [
    painting::NAME,
    cushion::NAME,
    "minecraft:item_frame",
    "minecraft:glow_item_frame",
];

#[derive(Clone)]
pub struct SavedFields {
    pub portal_cooldown: u16,
    health: i16,
    pub fire: i16,
    /// The last burning flag sent before movement and block contact.
    pub fire_visible: bool,
    pub no_gravity: bool,
    pub(super) extra: Option<Arc<Compound>>,
}

impl Default for SavedFields {
    fn default() -> Self {
        Self {
            portal_cooldown: 0,
            health: 5,
            fire: 0,
            fire_visible: false,
            no_gravity: false,
            extra: None,
        }
    }
}

impl SavedFields {
    pub(crate) fn invulnerable(&self) -> bool {
        self.extra
            .as_ref()
            .and_then(|extra| extra.bool("Invulnerable"))
            == Some(true)
    }

    pub(crate) fn set_invulnerable(&mut self, on: bool) {
        if self.invulnerable() != on {
            let extra = Arc::make_mut(self.extra.get_or_insert_default());
            extra.insert("Invulnerable", on);
        }
    }

    /// Takes what an edit changed between two readings of an entity.
    pub(super) fn take(&mut self, old: &Self, new: &Self) {
        if old.portal_cooldown != new.portal_cooldown {
            self.portal_cooldown = new.portal_cooldown;
        }
        if old.health != new.health {
            self.health = new.health;
        }
        if old.fire != new.fire {
            self.fire = new.fire;
        }
        if old.no_gravity != new.no_gravity {
            self.no_gravity = new.no_gravity;
        }
        super::edit::merge(&mut self.extra, &old.extra, &new.extra);
    }

    /// Items and orbs truncate their remaining health to an integer after a hit.
    /// Returns whether the hit killed it, or nothing if it did not take damage.
    pub fn hurt(&mut self, amount: f32, bypass: bool) -> Option<bool> {
        if !bypass && self.invulnerable() {
            return None;
        }
        self.health = (f32::from(self.health) - amount) as i16;
        Some(self.health <= 0)
    }
}

/// How many entities can sit on one another. Vanilla has no limit, but saves
/// NBT 512 levels deep and each rider takes two of them. It loses a stack that
/// goes over, 255 bare ones or fewer with nested data of their own. This leaves
/// a good hundred levels for that, and bounds every walk down a stack.
pub const TALLEST: usize = 200;

/// Only a snapshot or an incoming tree owns its children. The live pools
/// store ids so riding does not displace a mob's species-specific state.
pub struct EntityTree {
    pub entity: StoredEntity,
    pub passengers: Vec<EntityTree>,
}

impl EntityTree {
    pub fn contains_uuid(&self, uuid: u128) -> bool {
        self.entity.uuid() == Some(uuid) || self.passengers.iter().any(|p| p.contains_uuid(uuid))
    }

    pub fn read(nbt: &Compound, mobs: &MobRegistry, depth: usize) -> Option<Self> {
        // Keep excessively deep or partially unsupported trees intact on disk.
        if depth >= TALLEST {
            return None;
        }
        let entity = StoredEntity::read_single(nbt, mobs)?;
        Self::with_passengers(entity, nbt, mobs, depth)
    }

    fn with_passengers(
        entity: StoredEntity,
        nbt: &Compound,
        mobs: &MobRegistry,
        depth: usize,
    ) -> Option<Self> {
        // These pools can carry a tree but cannot themselves be passengers.
        let mount = depth == 0
            && matches!(
                entity,
                StoredEntity::Tnt(_)
                    | StoredEntity::Item(_)
                    | StoredEntity::Orb(_)
                    | StoredEntity::Arrow(_)
                    | StoredEntity::Fireball(_)
                    | StoredEntity::Crystal(_)
                    | StoredEntity::Frame(_)
            );
        if !mount
            && !matches!(
                entity,
                StoredEntity::Mob(_)
                    | StoredEntity::Cart(_)
                    | StoredEntity::Boat(_)
                    | StoredEntity::Stand(_)
                    | StoredEntity::Prop(_)
                    | StoredEntity::Cushion(_)
            )
        {
            return None;
        }
        let mut passengers = Vec::new();
        // Vanilla lets nothing ride a marker, even in a save.
        let seats = !matches!(&entity, StoredEntity::Prop(prop) if !prop.carries());
        if seats && nbt.contains("Passengers") {
            for child in nbt.list("Passengers")? {
                passengers.push(Self::read(child.as_compound()?, mobs, depth + 1)?);
            }
        }
        Some(Self { entity, passengers })
    }

    pub fn into_nbt(self) -> glowberry_anvil::Result<Compound> {
        self.encode(false)
    }

    pub(crate) fn into_disk_nbt(self) -> glowberry_anvil::Result<Compound> {
        self.encode(true)
    }

    fn encode(self, disk: bool) -> glowberry_anvil::Result<Compound> {
        let mut nbt = if disk {
            self.entity.into_disk_nbt()?
        } else {
            self.entity.into_nbt()?
        };
        if !self.passengers.is_empty() {
            nbt.insert(
                "Passengers",
                self.passengers
                    .into_iter()
                    .map(|child| child.encode(disk).map(Tag::compound))
                    .collect::<glowberry_anvil::Result<Vec<_>>>()?,
            );
        }
        Ok(nbt)
    }
}

pub enum StoredEntity {
    Item(DroppedItem),
    Orb(Orb),
    Arrow(Arrow),
    FallingBlock(FallingBlock),
    Tnt(PrimedTnt),
    Cart(Cart),
    Boat(Boat),
    Fireball(Fireball),
    Cloud(Cloud),
    Crystal(Crystal),
    Painting(Painting),
    Frame(super::frame::Frame),
    Eye(Eye),
    OminousItem(OminousItem),
    Fangs(super::Fangs),
    Stand(Stand),
    Prop(Prop),
    Cushion(Cushion),
    Mob(Mob),
    Tree(Box<EntityTree>),
    Raw(Arc<[u8]>),
}

impl StoredEntity {
    /// Adds this entity's UUID and its passengers'. Dormant entries stay
    /// encoded, so they have none to give.
    pub fn uuids(&self, into: &mut Vec<u128>) {
        fn tree(node: &EntityTree, into: &mut Vec<u128>) {
            node.entity.uuids(into);
            node.passengers.iter().for_each(|p| tree(p, into));
        }
        match self {
            Self::Tree(root) => tree(root, into),
            _ => into.extend(self.uuid()),
        }
    }

    /// Adds what `keep` wants of this entity and its riders. The riders of
    /// one it refuses stay where they are with their own riders, no longer
    /// mounted.
    pub fn keep(self, keep: &mut impl FnMut(u128) -> bool, into: &mut Vec<Self>) {
        fn tree(
            node: EntityTree,
            keep: &mut dyn FnMut(u128) -> bool,
            into: &mut Vec<StoredEntity>,
        ) -> Option<EntityTree> {
            let EntityTree { entity, passengers } = node;
            let stays = entity.uuid().is_none_or(&mut *keep);
            let mut seated = Vec::with_capacity(passengers.len());
            for rider in passengers {
                let Some(rider) = tree(rider, keep, into) else {
                    continue;
                };
                if stays {
                    seated.push(rider);
                } else {
                    into.push(StoredEntity::Tree(Box::new(rider)));
                }
            }
            stays.then_some(EntityTree {
                entity,
                passengers: seated,
            })
        }
        match self {
            Self::Tree(root) => {
                let root = tree(*root, keep, into);
                into.extend(root.map(|root| Self::Tree(Box::new(root))));
            }
            _ => {
                if self.uuid().is_none_or(keep) {
                    into.push(self);
                }
            }
        }
    }

    pub fn uuid(&self) -> Option<u128> {
        Some(match self {
            Self::Mob(mob) => mob.uuid.as_u128(),
            Self::Item(item) => item.uuid,
            Self::Orb(orb) => orb.uuid,
            Self::Arrow(arrow) => arrow.uuid,
            Self::FallingBlock(entity) => entity.uuid,
            Self::Tnt(entity) => entity.uuid,
            Self::Cart(cart) => cart.uuid,
            Self::Boat(boat) => boat.uuid,
            Self::Fireball(entity) => entity.uuid,
            Self::Cloud(entity) => entity.uuid,
            Self::Painting(entity) => entity.uuid,
            Self::Frame(entity) => entity.uuid,
            Self::Crystal(entity) => entity.uuid,
            Self::Eye(entity) => entity.uuid,
            Self::OminousItem(entity) => entity.uuid,
            Self::Fangs(entity) => entity.uuid,
            Self::Stand(entity) => entity.uuid,
            Self::Prop(entity) => entity.uuid,
            Self::Cushion(entity) => entity.uuid,
            Self::Tree(tree) => return tree.entity.uuid(),
            Self::Raw(_) => return None,
        })
    }

    pub fn read_counting(
        nbt: Compound,
        mobs: &MobRegistry,
        counts: &mut Counts,
    ) -> glowberry_anvil::Result<Self> {
        if let Some(entity) = Self::read_live(&nbt, mobs, false) {
            return Ok(entity);
        }
        count_dormant(&nbt, counts);
        let encoded = glowberry_nbt::to_disk_bytes("", &Tag::compound(nbt))?;
        Ok(Self::Raw(encoded.into()))
    }

    fn read_live(nbt: &Compound, mobs: &MobRegistry, summoned: bool) -> Option<Self> {
        let entity = Self::read_body(nbt, mobs, summoned)?;
        if nbt.contains("Passengers") {
            let tree = EntityTree::with_passengers(entity, nbt, mobs, 0)?;
            return Some(Self::Tree(Box::new(tree)));
        }
        Some(entity)
    }

    /// Reads back one entity whose saved data a command has changed.
    pub(super) fn read_edited(nbt: &Compound, mobs: &MobRegistry) -> Option<Self> {
        Self::read_single(nbt, mobs)
    }

    fn read_single(nbt: &Compound, mobs: &MobRegistry) -> Option<Self> {
        Self::read_body(nbt, mobs, false)
    }

    fn read_body(nbt: &Compound, mobs: &MobRegistry, summoned: bool) -> Option<Self> {
        let name = nbt.str("id")?;
        if prop::NAMES.contains(&name) {
            let prop = read_prop(nbt, [0.0; 3], [0.0; 2]);
            return prop.filter(|prop| !prop.is_lost()).map(Self::Prop);
        }
        let base = Base::read(nbt)?;
        match name {
            ITEM => read_item(nbt, base, summoned).map(Self::Item),
            ORB => Some(Self::Orb(read_orb(nbt, base))),
            falling_block::NAME => read_falling_block(nbt, base).map(Self::FallingBlock),
            tnt::NAME => Some(Self::Tnt(read_tnt(nbt, base))),
            name if projectile::TYPES
                .iter()
                .any(|ty| ty.name == name && ty.pool == super::ARROWS) =>
            {
                Some(Self::Arrow(read_arrow(nbt, base, name)))
            }
            name if projectile::TYPES.iter().any(|ty| ty.name == name) => {
                Some(Self::Fireball(read_fireball(nbt, base, name)))
            }
            cloud::NAME => read_cloud(nbt, base).map(Self::Cloud),
            "minecraft:item_frame" | "minecraft:glow_item_frame" => {
                read_frame(nbt, base).map(Self::Frame)
            }
            stand::NAME => read_stand(nbt, base).map(Self::Stand),
            painting::NAME => Some(Self::Painting(read_painting(nbt, base))),
            cushion::NAME => Some(Self::Cushion(read_cushion(nbt, base))),
            crystal::NAME => read_crystal(nbt, base).map(Self::Crystal),
            "minecraft:evoker_fangs" => Some(Self::Fangs(super::Fangs {
                sync: super::StationarySync {
                    pitch: base.rotation[1],
                    ..Default::default()
                },
                id: 0,
                uuid: base.uuid,
                pos: base.pos,
                yaw: base.rotation[0],
                owner: read_uuid(nbt, "Owner").unwrap_or(0),
                on_ground: base.on_ground,
                warmup: nbt.int("Warmup").unwrap_or(0),
                saved: SavedFields::read(nbt, &["Warmup", "Owner"], None)
                    .with_motion(base.velocity),
            })),
            eye::NAME => read_eye(nbt, base).map(Self::Eye),
            ominous::NAME => read_ominous_item(nbt, base).map(Self::OminousItem),
            name if let Some(kind) = Kind::parse(name) => {
                Some(Self::Cart(read_cart(kind, nbt, base)))
            }
            name if let Some(kind) = boat::Kind::parse(name) => {
                Some(Self::Boat(read_boat(kind, nbt, base)))
            }
            name if name.contains(':') => {
                let ty = mobs.get(EntityTypeId::from_name(name)?)?;
                Some(Self::Mob(read_mob(nbt, base, ty)))
            }
            _ => None,
        }
    }

    /// Contact affects the next tick even if the body is already clear of
    /// the block. Save it on disk without exposing it to entity commands.
    pub(crate) fn into_disk_nbt(self) -> glowberry_anvil::Result<Compound> {
        if let Self::Tree(tree) = self {
            return tree.into_disk_nbt();
        }
        let snare = match &self {
            Self::Item(body) => body.snare,
            Self::Orb(body) => body.snare,
            Self::FallingBlock(body) => body.snare,
            Self::Tnt(body) => body.snare,
            Self::Cart(body) => body.snare,
            Self::Boat(body) => body.snare,
            Self::Fireball(body) => body.snare,
            Self::Stand(body) => body.snare(),
            _ => return self.into_nbt(),
        };
        let soaked = matches!(&self,Self::FallingBlock(body) if body.soaked);
        let mut nbt = self.into_nbt()?;
        snare.write(&mut nbt);
        if soaked {
            nbt.insert("glowberry:soaked", true);
        }
        Ok(nbt)
    }

    pub fn into_nbt(self) -> glowberry_anvil::Result<Compound> {
        match self {
            Self::Item(item) => Ok(write_item(item)),
            Self::Orb(orb) => Ok(write_orb(orb)),
            Self::Arrow(arrow) => Ok(write_arrow(arrow)),
            Self::FallingBlock(entity) => Ok(write_falling_block(entity)),
            Self::Tnt(entity) => Ok(write_tnt(entity)),
            Self::Cart(cart) => Ok(write_cart(cart)),
            Self::Boat(boat) => Ok(write_boat(boat)),
            Self::Fireball(entity) => Ok(write_fireball(entity)),
            Self::Cloud(entity) => Ok(write_cloud(entity)),
            Self::Painting(entity) => Ok(write_painting(entity)),
            Self::Frame(entity) => Ok(write_frame(entity)),
            Self::Crystal(entity) => Ok(write_crystal(entity)),
            Self::Eye(entity) => Ok(write_eye(entity)),
            Self::OminousItem(entity) => Ok(write_ominous_item(entity)),
            Self::Fangs(f) => {
                let mut nbt = Base {
                    uuid: f.uuid,
                    pos: f.pos,
                    velocity: [0.; 3],
                    rotation: [f.yaw, f.sync.pitch],
                    on_ground: f.on_ground,
                }
                .write("minecraft:evoker_fangs", f.saved);
                nbt.remove("Health");
                nbt.insert("Warmup", f.warmup);
                if f.owner != 0 {
                    nbt.insert("Owner", uuid_words(f.owner));
                }
                Ok(nbt)
            }
            Self::Stand(entity) => Ok(write_stand(entity)),
            Self::Prop(entity) => Ok(write_prop(entity)),
            Self::Cushion(entity) => Ok(write_cushion(entity)),
            Self::Mob(mob) => Ok(write_mob(mob)),
            Self::Tree(tree) => tree.into_nbt(),
            Self::Raw(bytes) => Ok(glowberry_nbt::read_disk_compound_slice(
                &mut &bytes[..],
                Limits::unlimited(),
            )?),
        }
    }
}

pub(super) fn excluded_from_spawn_caps(nbt: &Compound) -> bool {
    nbt.bool("PersistenceRequired") == Some(true) || nbt.contains("leash")
}

// Mounted mobs have custom persistence and do not count.
fn count_dormant(nbt: &Compound, counts: &mut Counts) {
    if !excluded_from_spawn_caps(nbt)
        && let Some(category) = nbt
            .str("id")
            .and_then(EntityTypeId::from_name)
            .and_then(glowberry_data::spawns::category)
    {
        counts[category as usize] += 1;
    }
}

/// Package command input into the same format as a loaded entity. The
/// command's type and resolved position take precedence over its NBT.
pub fn summoned(
    kind: &str,
    pos: [f64; 3],
    uuid: u128,
    nbt: &mut Compound,
    mobs: &MobRegistry,
) -> Option<StoredEntity> {
    // It goes in the block it is summoned to, whatever its data says.
    if FIXTURES.contains(&kind) {
        nbt.remove("block_pos");
    }
    if let Some(item) = nbt.compound_mut("Item")
        && matches!(kind, "minecraft:item_frame" | "minecraft:glow_item_frame")
    {
        item.insert("count", 1);
    }
    if kind == painting::NAME
        && nbt
            .str("variant")
            .and_then(painting::Variant::named)
            .is_none()
    {
        nbt.remove("variant");
    }
    nbt.insert("id", kind);
    fill_summon(nbt, pos, uuid, mobs, 0)?;
    StoredEntity::read_live(nbt, mobs, true)
}

fn fill_summon(
    nbt: &mut Compound,
    pos: [f64; 3],
    uuid: u128,
    mobs: &MobRegistry,
    depth: usize,
) -> Option<()> {
    if depth >= TALLEST {
        return None;
    }
    if let Some(Tag::List(children)) = nbt.get_mut("Passengers") {
        for child in children.iter_mut() {
            let child = child.as_compound_mut()?;
            let name = EntityTypeId::from_name(child.str("id")?)?.name();
            child.insert("id", name);
            fill_summon(child, pos, crate::host::uuid().as_u128(), mobs, depth + 1)?;
        }
    }
    if nbt.str("id") == Some(Kind::Spawner.name()) {
        crate::game::edit_spawner(nbt, &Compound::new());
    }
    let uuid = read_uuid(nbt, "UUID").unwrap_or(uuid);
    nbt.insert("UUID", uuid_words(uuid));
    nbt.insert("Pos", pos.map(Tag::Double).to_vec());
    if !nbt.contains("Motion") {
        nbt.insert("Motion", vec![Tag::Double(0.0); 3]);
    }
    if !nbt.contains("Rotation") {
        nbt.insert("Rotation", vec![Tag::Float(0.0); 2]);
    }
    if let Some(name) = nbt.str("id").map(str::to_owned) {
        prop::forget(&name, nbt, None);
        let ty = EntityTypeId::from_name(&name).and_then(|id| mobs.get(id));
        // An invalid summon falls back to the default. Saved names may come back.
        if let Some(ty) = ty {
            ty.tidy_variants(nbt);
        }
        if let Some(tidy) = ty.and_then(|ty| ty.hooks().tidy) {
            tidy(nbt, None);
        }
    }
    Some(())
}

fn portal_cooldown(nbt: &Compound) -> u16 {
    nbt.int("PortalCooldown")
        .unwrap_or_default()
        .clamp(0, i32::from(u16::MAX)) as u16
}

struct Base {
    uuid: u128,
    pos: [f64; 3],
    velocity: [f64; 3],
    rotation: [f32; 2],
    on_ground: bool,
}

impl Bobber {
    pub(super) fn command_data(&self) -> Compound {
        let mut nbt = Base {
            uuid: self.uuid,
            pos: self.pos,
            velocity: self.velocity,
            rotation: self.rotation(),
            on_ground: self.grounded(),
        }
        .write(
            bobber::NAME,
            SavedFields {
                extra: self.extra.clone(),
                ..SavedFields::default()
            },
        );
        nbt.remove("Health");
        nbt.insert("fall_distance", self.fall);
        nbt
    }

    pub(super) fn apply_data(&mut self, mut data: Compound) -> Option<()> {
        let base = Base::read(&data)?;
        // One nobody turned keeps facing the way it flies.
        if self
            .extra
            .as_ref()
            .is_none_or(|nbt| !nbt.contains("Rotation"))
            && base.rotation == self.rotation()
        {
            data.remove("Rotation");
        }
        self.pos = base.pos;
        self.velocity = base.velocity;
        self.set_grounded(base.on_ground);
        self.fall = fall_distance(&data);
        data.remove("fall_distance");
        for key in ["id", "UUID", "Pos", "Motion", "OnGround", "Owner", "Item"] {
            data.remove(key);
        }
        self.extra = Some(Arc::new(data));
        Some(())
    }
}

impl Base {
    fn read(nbt: &Compound) -> Option<Self> {
        let mut pos = doubles(nbt, "Pos")?;
        if !pos.into_iter().all(f64::is_finite) {
            return None;
        }
        for (value, limit) in pos.iter_mut().zip(FARTHEST) {
            *value = value.clamp(-limit, limit);
        }
        let velocity = doubles(nbt, "Motion")
            .or_else(|| {
                // Earlier generators omitted motion on crystals and mansion occupants.
                (matches!(
                    nbt.str("id")?,
                    crystal::NAME | "minecraft:vindicator" | "minecraft:evoker"
                ) && !nbt.contains("Motion"))
                .then_some([0.0; 3])
            })?
            .map(|v| {
                if v.is_finite() && v.abs() <= 10.0 {
                    v
                } else {
                    0.0
                }
            });
        let [yaw, pitch] = nbt.list("Rotation")? else {
            return None;
        };
        let (yaw, pitch) = (yaw.as_float()?, pitch.as_float()?);
        if !yaw.is_finite() || !pitch.is_finite() {
            return None;
        }
        Some(Self {
            uuid: read_uuid(nbt, "UUID")?,
            pos,
            velocity,
            rotation: [yaw % 360.0, (pitch % 360.0).clamp(-90.0, 90.0)],
            on_ground: nbt.bool("OnGround").unwrap_or(false),
        })
    }

    fn write(self, kind: &str, saved: SavedFields) -> Compound {
        let mut nbt = Compound::new()
            .with("id", kind)
            .with("Pos", self.pos.map(Tag::Double).to_vec())
            .with("Motion", self.velocity.map(Tag::Double).to_vec())
            .with("Rotation", self.rotation.map(Tag::Float).to_vec())
            .with("fall_distance", 0.0_f64)
            .with("Fire", saved.fire)
            .with("Air", 300_i16)
            .with("OnGround", self.on_ground)
            .with("Invulnerable", false)
            .with("PortalCooldown", i32::from(saved.portal_cooldown))
            .with("UUID", uuid_words(self.uuid))
            .with("Health", saved.health);
        if saved.no_gravity {
            nbt.insert("NoGravity", true);
        }
        if let Some(extra) = saved.extra {
            for (key, value) in extra.iter() {
                nbt.insert(key, value.clone());
            }
        }
        nbt
    }
}

impl SavedFields {
    fn read(nbt: &Compound, specific: &[&str], item_extra: Option<Compound>) -> Self {
        let mut extra = Compound::new();
        for (key, tag) in nbt.iter() {
            let covered = match (key, tag) {
                (
                    "id" | "UUID" | "Pos" | "Motion" | "Rotation" | "OnGround" | "Health" | "Age"
                    | "NoGravity",
                    _,
                )
                | ("Fire", Tag::Short(_))
                | ("Air", Tag::Short(300))
                | ("Invulnerable", Tag::Byte(0))
                | ("PortalCooldown", Tag::Int(_))
                | ("fall_distance", Tag::Double(0.0)) => true,
                _ => specific.contains(&key),
            };
            if !covered {
                extra.insert(key, tag.clone());
            }
        }
        if let Some(item_extra) = item_extra
            && !item_extra.is_empty()
        {
            extra.insert("Item", item_extra);
        }
        Self {
            portal_cooldown: portal_cooldown(nbt),
            health: nbt.short("Health").unwrap_or(5),
            fire: nbt.short("Fire").unwrap_or(0),
            fire_visible: false,
            no_gravity: nbt.bool("NoGravity").unwrap_or(false),
            extra: (!extra.is_empty()).then(|| Arc::new(extra)),
        }
    }

    // Clouds, fangs and ominous item spawners save velocity without moving.
    // Keep the unusual case out of the entity pool's fixed cost.
    pub(crate) fn motion(&self) -> [f64; 3] {
        self.extra
            .as_deref()
            .and_then(|nbt| doubles(nbt, "Motion"))
            .unwrap_or_default()
    }

    fn with_motion(mut self, velocity: [f64; 3]) -> Self {
        if velocity != [0.; 3] {
            Arc::make_mut(self.extra.get_or_insert_default())
                .insert("Motion", velocity.map(Tag::Double).to_vec());
        }
        self
    }

    /// Everything here for an entity with no use for its fire but to save it.
    fn with_fire(self) -> Option<Arc<Compound>> {
        let mut extra = self.extra;
        if self.fire != 0 {
            Arc::make_mut(extra.get_or_insert_default()).insert("Fire", self.fire);
        }
        extra
    }
}

/// Whether an item can be made out, and there is something of it.
pub(super) fn readable_stack(nbt: &Compound) -> bool {
    ItemStack::from_nbt(nbt).is_ok_and(|stack| !stack.is_empty())
}

// The body can be clear of a web by the time the chunk is saved.
const SNARE: &str = "glowberry:snare";

impl Snare {
    fn read(nbt: &Compound) -> Self {
        Self::from_code(nbt.byte(SNARE).unwrap_or_default() as u64)
    }

    fn write(self, nbt: &mut Compound) {
        if self != Self::Free {
            nbt.insert(SNARE, self as i8);
        }
    }
}

fn fall_distance(nbt: &Compound) -> f64 {
    nbt.double("fall_distance")
        .filter(|v| v.is_finite() && *v > 0.)
        .unwrap_or(0.)
}

fn read_item(nbt: &Compound, base: Base, summoned: bool) -> Option<DroppedItem> {
    // An unreadable saved stack must survive a reload. A summon still
    // succeeds with its passengers when the stack cannot be created.
    let empty = Compound::new();
    let item = nbt.compound("Item").unwrap_or(&empty);
    let stack = ItemStack::from_nbt(item)
        .ok()
        .or_else(|| summoned.then_some(ItemStack::EMPTY))?;
    let item_extra = item
        .iter()
        .filter(|(key, _)| !matches!(*key, "id" | "count" | "components"))
        .map(|(key, tag)| (key, tag.clone()))
        .collect();
    Some(DroppedItem {
        id: 0, // Assigned on the game thread when the chunk arrives.
        uuid: base.uuid,
        pos: base.pos,
        vel: base.velocity,
        snare: Snare::read(nbt),
        fall: fall_distance(nbt),
        yaw: base.rotation[0],
        pitch: base.rotation[1],
        stack,
        age: nbt.short("Age").unwrap_or(0),
        pickup_delay: nbt.short("PickupDelay").unwrap_or(0),
        on_ground: base.on_ground,
        settling: false,
        soaked: Soaked::default(),
        ticks: 0,
        thrower: read_uuid(nbt, "Thrower"),
        owner: read_uuid(nbt, "Owner"),
        removed: false,
        sync: SyncState {
            base: base.pos,
            velocity: base.velocity,
            on_ground: base.on_ground,
            ..SyncState::default()
        },
        saved: SavedFields::read(
            nbt,
            &[
                "Item",
                "PickupDelay",
                "Owner",
                "Thrower",
                SNARE,
                "fall_distance",
            ],
            Some(item_extra),
        ),
    })
}

fn write_item(item: DroppedItem) -> Compound {
    let mut nbt = Base {
        uuid: item.uuid,
        pos: item.pos,
        velocity: item.vel,
        rotation: [item.yaw, item.pitch],
        on_ground: item.on_ground,
    }
    .write(ITEM, item.saved)
    .with("fall_distance", item.fall)
    .with("Age", item.age)
    .with("PickupDelay", item.pickup_delay);
    if let Some(owner) = item.owner {
        nbt.insert("Owner", uuid_words(owner));
    }
    if let Some(thrower) = item.thrower {
        nbt.insert("Thrower", uuid_words(thrower));
    }
    if let Some(stack) = item.stack.to_nbt(|component| {
        tracing::warn!(
            component = component.name(),
            "item entity component has no saved form"
        );
    }) {
        let mut saved = nbt
            .remove("Item")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        for (key, tag) in stack {
            saved.insert(key, tag);
        }
        nbt.insert("Item", saved);
    }
    nbt
}

fn read_orb(nbt: &Compound, base: Base) -> Orb {
    Orb {
        id: 0,
        uuid: base.uuid,
        pos: base.pos,
        velocity: base.velocity,
        rotation: base.rotation,
        points: i32::from(nbt.short("Value").unwrap_or(0)),
        count: nbt.int("Count").filter(|&count| count > 0).unwrap_or(1),
        age: nbt.short("Age").unwrap_or(0),
        ticks: 0,
        target: None,
        on_ground: base.on_ground,
        snare: Snare::read(nbt),
        fall: fall_distance(nbt),
        saved: SavedFields::read(nbt, &["Value", "Count", SNARE, "fall_distance"], None),
    }
}

fn write_orb(orb: Orb) -> Compound {
    Base {
        uuid: orb.uuid,
        pos: orb.pos,
        velocity: orb.velocity,
        rotation: orb.rotation,
        on_ground: orb.on_ground,
    }
    .write(ORB, orb.saved)
    .with("fall_distance", orb.fall)
    .with("Age", orb.age)
    .with("Value", orb.points as i16)
    .with("Count", orb.count)
}

// Vanilla resets the sound to the ordinary arrow hit after embedding.
fn saved_hit_sound(arrow: &Arrow) -> &'static str {
    if arrow.in_ground {
        "minecraft:entity.arrow.hit"
    } else {
        arrow.hit_sound()
    }
}

fn read_arrow(nbt: &Compound, base: Base, name: &str) -> Arrow {
    let mut arrow = Arrow::new(base.uuid, base.pos, base.velocity);
    arrow.portal_cooldown = portal_cooldown(nbt);
    arrow.fall = fall_distance(nbt);
    arrow.rotation = base.rotation;
    arrow.on_ground = base.on_ground;
    arrow.owner = read_uuid(nbt, "Owner").unwrap_or(0);
    arrow.left_owner = nbt.bool("LeftOwner").unwrap_or(false);
    arrow.has_been_shot = nbt.bool("HasBeenShot").unwrap_or(false);
    arrow.life = nbt.short("life").unwrap_or(0);
    arrow.shake = nbt.byte("shake").unwrap_or(0) as u8;
    arrow.in_ground = nbt.bool("inGround").unwrap_or(false);
    arrow.base_damage = nbt
        .double("damage")
        .filter(|damage| damage.is_finite())
        .unwrap_or(2.0);
    arrow.pickup = Pickup::from_saved(nbt.byte("pickup").unwrap_or(0));
    arrow.critical = nbt.bool("crit").unwrap_or(false);
    arrow.pierce = nbt.byte("PierceLevel").unwrap_or(0) as u8;
    arrow.fire = nbt.short("Fire").unwrap_or(0);
    arrow.fire_visible = arrow.fire > 0;
    arrow.no_gravity = nbt.bool("NoGravity").unwrap_or(false);
    if let Some(stack) = nbt
        .compound("item")
        .and_then(|stack| ItemStack::from_nbt(stack).ok())
        && !stack.is_empty()
    {
        arrow.set_stack(stack);
    }
    if name != arrow::NAME {
        if !nbt.contains("item") {
            arrow.set_stack(ItemStack::new(
                glowberry_data::ItemId::from_name(name).unwrap(),
                1,
                None,
            ));
        }
        arrow.kind = if name == projectile::SPECTRAL.name {
            arrow::Kind::Spectral {
                duration: nbt.int("Duration").unwrap_or(200),
            }
        } else {
            arrow::Kind::trident(&arrow.stack, nbt.bool("DealtDamage").unwrap_or(false))
        };
    }
    arrow.weapon = nbt
        .compound("weapon")
        .and_then(|stack| ItemStack::from_nbt(stack).ok())
        .unwrap_or_default();
    arrow.last_block = nbt
        .get("inBlockState")
        .and_then(|state| glowberry_anvil::BlockStateEntry::from_tag(state.clone()).ok())
        .and_then(|state| crate::world::block_state(&state).ok());
    let mut extra = SavedFields::read(
        nbt,
        &[
            "Owner",
            "LeftOwner",
            "HasBeenShot",
            "life",
            "shake",
            "inGround",
            "damage",
            "pickup",
            "crit",
            "fall_distance",
            "PierceLevel",
            "Fire",
            "item",
            "weapon",
        ],
        None,
    )
    .extra;
    if let Some(extra) = &mut extra {
        let extra = Arc::make_mut(extra);
        if arrow.last_block.is_some() {
            extra.remove("inBlockState");
        }
        match arrow.kind {
            arrow::Kind::Spectral { .. } => {
                extra.remove("Duration");
            }
            arrow::Kind::Trident { .. } => {
                extra.remove("DealtDamage");
            }
            arrow::Kind::Arrow => {}
        }
        if extra.str("SoundEvent") == Some(saved_hit_sound(&arrow)) {
            extra.remove("SoundEvent");
        }
    }
    arrow.extra = extra.filter(|nbt| !nbt.is_empty());
    arrow
}

fn write_arrow(arrow: Arrow) -> Compound {
    let sound = saved_hit_sound(&arrow);
    let mut nbt = Base {
        uuid: arrow.uuid,
        pos: arrow.pos,
        velocity: arrow.velocity,
        rotation: arrow.rotation,
        on_ground: arrow.on_ground,
    }
    .write(
        arrow.kind.name(),
        SavedFields {
            portal_cooldown: arrow.portal_cooldown,
            no_gravity: arrow.no_gravity,
            extra: arrow.extra,
            ..SavedFields::default()
        },
    );
    nbt.remove("Health");
    nbt.insert("fall_distance", arrow.fall);
    nbt.insert("HasBeenShot", arrow.has_been_shot);
    nbt.insert("life", arrow.life);
    nbt.insert("shake", arrow.shake as i8);
    nbt.insert("inGround", arrow.in_ground);
    nbt.insert("damage", arrow.base_damage);
    nbt.insert("pickup", arrow.pickup as i8);
    nbt.insert("crit", arrow.critical);
    nbt.insert("PierceLevel", arrow.pierce as i8);
    nbt.insert("Fire", arrow.fire);
    if !nbt.contains("SoundEvent") {
        nbt.insert("SoundEvent", sound);
    }
    match arrow.kind {
        arrow::Kind::Spectral { duration } => {
            nbt.insert("Duration", duration);
        }
        arrow::Kind::Trident { dealt, .. } => {
            nbt.insert("DealtDamage", dealt);
        }
        arrow::Kind::Arrow => {}
    }
    if arrow.owner != 0 {
        nbt.insert("Owner", uuid_words(arrow.owner));
    }
    if arrow.left_owner {
        nbt.insert("LeftOwner", true);
    }
    if let Some(state) = arrow.last_block {
        nbt.insert("inBlockState", crate::world::block_entry(state).into_tag());
    }
    for (key, stack) in [("item", arrow.stack), ("weapon", arrow.weapon)] {
        if let Some(stack) = stack.to_nbt(|component| {
            tracing::warn!(
                component = component.name(),
                "arrow component has no saved form"
            );
        }) {
            nbt.insert(key, stack);
        }
    }
    nbt
}

pub(crate) fn read_state(tag: &Tag) -> Option<glowberry_data::BlockState> {
    let entry = glowberry_anvil::BlockStateEntry::from_tag(tag.clone()).ok()?;
    crate::world::block_state(&entry).ok()
}

fn read_falling_block(nbt: &Compound, base: Base) -> Option<FallingBlock> {
    let state = nbt
        .get("BlockState")
        .and_then(read_state)
        .unwrap_or(glowberry_data::block::SAND);
    let mut entity = FallingBlock::new(base.uuid, base.pos, state);
    // Only a block that started falling in the world has a tracked origin.
    entity.origin = Default::default();
    entity.portal_cooldown = portal_cooldown(nbt);
    entity.velocity = base.velocity;
    entity.rotation = base.rotation;
    entity.on_ground = base.on_ground;
    entity.age = nbt.int("Time").unwrap_or(0);
    entity.soaked = nbt.bool("glowberry:soaked").unwrap_or(false);
    entity.snare = Snare::read(nbt);
    entity.fall_distance = nbt
        .double("fall_distance")
        .filter(|value| value.is_finite())
        .unwrap_or(0.0);
    entity.hurt_entities = nbt.bool("HurtEntities").unwrap_or_else(|| entity.anvil());
    entity.damage_per_block = nbt
        .float("FallHurtAmount")
        .filter(|amount| amount.is_finite())
        .unwrap_or(if entity.hurt_entities { 2.0 } else { 0.0 });
    entity.max_damage = nbt.int("FallHurtMax").unwrap_or(40);
    entity.drop_item = nbt.bool("DropItem").unwrap_or(true);
    entity.cancel_drop = nbt.bool("CancelDrop").unwrap_or(false);
    entity.block_entity = nbt
        .compound("TileEntityData")
        .map(|data| Arc::new(data.clone()));
    let saved = SavedFields::read(
        nbt,
        &[
            "BlockState",
            "Time",
            "glowberry:soaked",
            SNARE,
            "fall_distance",
            "DropItem",
            "CancelDrop",
            "HurtEntities",
            "FallHurtAmount",
            "FallHurtMax",
            "TileEntityData",
        ],
        None,
    );
    entity.no_gravity = saved.no_gravity;
    entity.fire = saved.fire;
    entity.extra = saved.extra;
    Some(entity)
}

fn read_boat(kind: boat::Kind, nbt: &Compound, base: Base) -> Boat {
    let mut boat = Boat::new(kind, base.uuid, base.pos, base.rotation);
    boat.velocity = base.velocity;
    boat.sync.velocity = base.velocity;
    boat.on_ground = base.on_ground;
    boat.snare = Snare::read(nbt);
    boat.fall = nbt
        .double("fall_distance")
        .filter(|d| d.is_finite() && *d > 0.)
        .unwrap_or_default();
    boat.cargo.saved =
        SavedFields::read(nbt, &["Passengers", SNARE, "fall_distance", "Items"], None);
    boat.cargo.load(nbt);
    boat
}

fn write_boat(boat: Boat) -> Compound {
    let mut nbt = Base {
        uuid: boat.uuid,
        pos: boat.pos,
        velocity: boat.velocity,
        rotation: boat.rotation,
        on_ground: boat.on_ground,
    }
    .write(boat.kind.name(), boat.cargo.saved);
    nbt.remove("Health");
    nbt.insert("fall_distance", boat.fall);
    if boat.kind.chest() && !nbt.contains("LootTable") {
        nbt.insert("Items", Tag::list(vec![]));
        crate::block_entity::save_items(&mut nbt, boat.cargo.items.as_deref().unwrap_or_default());
    }
    nbt
}

fn read_cart(kind: Kind, nbt: &Compound, base: Base) -> Cart {
    let mut cart = Cart::new(kind, base.uuid, base.pos);
    cart.velocity = base.velocity;
    cart.rotation = base.rotation;
    cart.sync.rotation = base.rotation;
    cart.sync.velocity = base.velocity;
    cart.on_ground = base.on_ground;
    cart.snare = Snare::read(nbt);
    cart.fall = nbt
        .double("fall_distance")
        .filter(|d| d.is_finite() && *d > 0.)
        .unwrap_or_default();
    cart.flipped = nbt.bool("FlippedRotation").unwrap_or(false);
    cart.first = nbt.bool("HasTicked").unwrap_or(true);
    cart.soaked = Soaked::default();
    cart.cargo.saved = SavedFields::read(
        nbt,
        &[
            "Passengers",
            "HasTicked",
            "FlippedRotation",
            SNARE,
            "fall_distance",
            "Items",
            "Fuel",
            "PushX",
            "PushZ",
            "Enabled",
            "fuse",
        ],
        None,
    );
    cart.cargo.load(nbt);
    match kind {
        Kind::Hopper => cart.enabled = nbt.bool("Enabled").unwrap_or(true),
        Kind::Furnace => {
            cart.fuel = nbt.short("Fuel").unwrap_or_default().max(0);
            let [x, z] = ["PushX", "PushZ"].map(|key| {
                nbt.double(key)
                    .filter(|v| v.is_finite())
                    .unwrap_or_default()
            });
            cart.push = [x, 0., z];
        }
        Kind::Spawner if nbt.contains("Delay") => crate::game::read_delay(cart.data_mut()),
        Kind::Tnt => cart.fuse = nbt.int("fuse").unwrap_or(-1),
        // Reading a command counts as giving a new one.
        Kind::Command if nbt.str("Command").is_some_and(|c| !c.is_empty()) => {
            cart.data_mut().insert("SuccessCount", 0);
        }
        _ => {}
    }
    cart
}

/// A cart placed with data from its item, where `placed` was going.
pub fn furnished_cart(kind: Kind, nbt: &Compound, placed: Cart) -> Cart {
    let base = Base {
        uuid: placed.uuid,
        pos: placed.pos,
        velocity: placed.velocity,
        rotation: placed.rotation,
        on_ground: placed.on_ground,
    };
    Cart {
        soaked: placed.soaked,
        ..read_cart(kind, nbt, base)
    }
}

fn write_cart(cart: Cart) -> Compound {
    let mut nbt = Base {
        uuid: cart.uuid,
        pos: cart.pos,
        velocity: cart.velocity,
        rotation: cart.rotation,
        on_ground: cart.on_ground,
    }
    .write(cart.kind.name(), cart.cargo.saved);
    nbt.remove("Health");
    nbt.insert("fall_distance", cart.fall);
    nbt.insert("HasTicked", cart.first);
    nbt.insert("FlippedRotation", cart.flipped);
    if cart.kind.storage().is_some() && !nbt.contains("LootTable") {
        nbt.insert("Items", Tag::list(vec![]));
        crate::block_entity::save_items(&mut nbt, cart.cargo.items.as_deref().unwrap_or_default());
    }
    match cart.kind {
        Kind::Hopper => {
            nbt.insert("Enabled", cart.enabled);
        }
        Kind::Furnace => {
            nbt.insert("Fuel", cart.fuel);
            nbt.insert("PushX", cart.push[0]);
            nbt.insert("PushZ", cart.push[2]);
        }
        Kind::Tnt => {
            nbt.insert("fuse", cart.fuse);
        }
        Kind::Spawner => crate::game::save_spawner(&mut nbt),
        // One that has yet to run keeps only what it was given.
        Kind::Command if !nbt.contains("UpdateLastExecution") => {
            crate::block_entity::command::Orders::read(&nbt).write(&mut nbt);
        }
        _ => {}
    }
    nbt
}

fn read_tnt(nbt: &Compound, base: Base) -> PrimedTnt {
    let mut entity = PrimedTnt::new(base.uuid, base.pos, nbt.short("fuse").unwrap_or(tnt::FUSE));
    entity.portal_cooldown = portal_cooldown(nbt);
    entity.rotation = base.rotation;
    entity.velocity = base.velocity;
    entity.on_ground = base.on_ground;
    entity.snare = Snare::read(nbt);
    entity.fall = fall_distance(nbt);
    let saved = SavedFields::read(
        nbt,
        &["fuse", SNARE, "fall_distance", "explosion_power"],
        None,
    );
    let floats = saved.no_gravity;
    entity.fire = saved.fire;
    entity.extra = saved.extra;
    if floats {
        Arc::make_mut(entity.extra.get_or_insert_default()).insert("NoGravity", true);
    }
    if let Some(power) = nbt.float("explosion_power").filter(|v| !v.is_nan()) {
        let power = power.clamp(0., 128.);
        if power != tnt::POWER {
            Arc::make_mut(entity.extra.get_or_insert_default()).insert("explosion_power", power);
        }
    }
    if nbt
        .get("block_state")
        .is_some_and(|state| read_state(state).is_none())
        && let Some(extra) = &mut entity.extra
    {
        Arc::make_mut(extra).remove("block_state");
    }
    entity
}

fn write_tnt(entity: PrimedTnt) -> Compound {
    let mut nbt = Base {
        uuid: entity.uuid,
        pos: entity.pos,
        velocity: entity.velocity,
        rotation: entity.rotation,
        on_ground: entity.on_ground,
    }
    .write(
        tnt::NAME,
        SavedFields {
            fire: entity.fire,
            portal_cooldown: entity.portal_cooldown,
            extra: entity.extra,
            ..SavedFields::default()
        },
    );
    nbt.remove("Health");
    nbt.insert("fall_distance", entity.fall);
    nbt.insert("fuse", entity.fuse);
    if !nbt.contains("block_state") {
        nbt.insert("block_state", tnt::NAME);
    }
    nbt
}

/// The block a fixture is in. One that is missing or nowhere near where it
/// says it is gives way to that place.
fn fixture_block(nbt: &Compound, pos: [f64; 3]) -> BlockPos {
    const REACH: f64 = 16.0;
    let at = pos.map(f64::floor);
    if let Some(&[x, y, z]) = nbt.int_array("block_pos") {
        let gaps = at.iter().zip([x, y, z]).map(|(at, n)| at - f64::from(n));
        if gaps.map(|gap| gap * gap).sum::<f64>() < REACH * REACH {
            return BlockPos::new(x, y, z);
        }
    }
    let [x, y, z] = at.map(|n| n as i32);
    BlockPos::new(x, y, z)
}

/// Display the first painting for an unknown name, keeping the name in
/// the extra fields in case the pack that supplies it comes back.
fn read_painting(nbt: &Compound, base: Base) -> Painting {
    let name = nbt.str("variant");
    let variant = name.and_then(painting::Variant::named);
    let fields: &[&str] = if name.is_some() && variant.is_none() {
        &["block_pos", "facing"]
    } else {
        &["block_pos", "facing", "variant"]
    };
    let facing = (nbt.byte("facing").unwrap_or(0) % 4).unsigned_abs();
    Painting {
        id: 0,
        uuid: base.uuid,
        anchor: fixture_block(nbt, base.pos),
        face: painting::FACES[usize::from(facing)],
        velocity: base.velocity,
        on_ground: base.on_ground,
        rotation: [f32::from(facing) * 90., base.rotation[1]],
        variant: variant.unwrap_or_else(painting::Variant::first),
        support_ticks: 0,
        removed: false,
        saved: SavedFields::read(nbt, fields, None),
    }
}

fn read_cushion(nbt: &Compound, base: Base) -> Cushion {
    let [yaw, pitch] = base.rotation;
    Cushion {
        id: 0,
        uuid: base.uuid,
        pos: base.pos,
        block: fixture_block(nbt, base.pos),
        rotation: [yaw % 360.0, (pitch % 360.0).clamp(-90.0, 90.0)],
        velocity: base.velocity,
        colour: nbt
            .str("color")
            .and_then(dye_id)
            .map_or(0, |colour| colour as u8),
        on_ground: base.on_ground,
        removed: false,
        support_ticks: 0,
        vehicle: 0,
        saved: SavedFields::read(nbt, &["block_pos", "color"], None),
    }
}

fn write_cushion(cushion: Cushion) -> Compound {
    let colour = cushion.colour_name();
    let BlockPos { x, y, z } = cushion.block;
    let mut nbt = Base {
        uuid: cushion.uuid,
        pos: cushion.pos,
        velocity: cushion.velocity,
        rotation: cushion.rotation,
        on_ground: cushion.on_ground,
    }
    .write(cushion::NAME, cushion.saved);
    nbt.remove("Health");
    nbt.insert("block_pos", Tag::int_array([x, y, z]));
    nbt.insert("color", colour);
    nbt
}

fn write_painting(p: Painting) -> Compound {
    let facing = p.facing();
    let mut nbt = Base {
        uuid: p.uuid,
        pos: p.position(),
        velocity: p.velocity,
        rotation: p.rotation,
        on_ground: p.on_ground,
    }
    .write(painting::NAME, p.saved);
    nbt.remove("Health");
    nbt.insert(
        "block_pos",
        Tag::int_array([p.anchor.x, p.anchor.y, p.anchor.z]),
    );
    nbt.insert("facing", facing as i8);
    if !nbt.contains("variant") || p.variant.id != painting::Variant::first().id {
        nbt.insert(
            "variant",
            painting::variants().entries[usize::from(p.variant.id)],
        );
    }
    nbt
}

/// How far from the middle of the world an entity can be put, on each axis.
pub(super) const FARTHEST: [f64; 3] = [30_000_512.0, 20_000_000.0, 30_000_512.0];

/// Reads a display, an interaction or a marker. `velocity` and `rotation` are
/// what it had, which a number that isn't real leaves as it was. The caller
/// has to deal with one that is lost.
pub fn read_prop(nbt: &Compound, velocity: [f64; 3], rotation: [f32; 2]) -> Option<Prop> {
    let mut pos = doubles(nbt, "Pos")?;
    for (n, limit) in pos.iter_mut().zip(FARTHEST) {
        *n = n.clamp(-limit, limit);
    }
    let mut prop = Prop::read(nbt.str("id")?, nbt, read_uuid(nbt, "UUID")?, pos)?;
    let [yaw, pitch] = match nbt.list("Rotation") {
        Some([yaw, pitch]) => {
            let angle = |tag: &Tag, old| match tag.as_float() {
                Some(angle) if !angle.is_finite() => old,
                angle => angle.unwrap_or(0.0),
            };
            [angle(yaw, rotation[0]), angle(pitch, rotation[1])]
        }
        _ => [0.0; 2],
    };
    prop.rotation = [yaw % 360.0, (pitch % 360.0).clamp(-90.0, 90.0)];
    prop.set(prop::flag::GROUNDED, nbt.bool("OnGround").unwrap_or(false));
    prop.set_velocity(match doubles(nbt, "Motion") {
        Some(motion) if motion.iter().any(|n| n.is_nan()) => velocity,
        Some(motion) => motion.map(|n| if n.abs() <= 10.0 { n } else { 0.0 }),
        None => [0.0; 3],
    });
    prop.set(prop::flag::PUSHED, false);
    Some(prop)
}

fn write_prop(prop: Prop) -> Compound {
    let mut nbt = Base {
        uuid: prop.uuid,
        pos: prop.pos,
        velocity: [0.0; 3],
        rotation: prop.rotation,
        on_ground: prop.is(prop::flag::GROUNDED),
    }
    .write(prop.name(), SavedFields::default());
    nbt.remove("Health");
    prop.write(&mut nbt);
    nbt
}

/// NBT flags of a stand. `NoGravity`, `Silent` and `Marker` are only saved
/// while set.
const STAND_FLAGS: [(&str, Flags, bool); 8] = [
    ("Small", Flags::SMALL, true),
    ("ShowArms", Flags::ARMS, true),
    ("NoBasePlate", Flags::NO_BASE, true),
    ("Invisible", Flags::INVISIBLE, true),
    ("Invulnerable", Flags::INVULNERABLE, true),
    ("Marker", Flags::MARKER, false),
    ("NoGravity", Flags::NO_GRAVITY, false),
    ("Silent", Flags::SILENT, false),
];

/// Every stand walks at this speed, or would.
const STAND_SPEED: (&str, f64) = ("minecraft:movement_speed", 0.7);

/// None keeps the stand as saved, when it wears something unreadable.
fn read_stand(nbt: &Compound, base: Base) -> Option<Stand> {
    let [yaw, pitch] = base.rotation;
    let mut stand = Stand::new(base.uuid, base.pos, yaw % 360.0);
    stand.pitch = (pitch % 360.0).clamp(-90.0, 90.0);
    stand.vel = base.velocity;
    stand.sent_vel = base.velocity.map(|v| v as f32);
    stand.set(Flags::GROUNDED, base.on_ground);
    for (key, flag, _) in STAND_FLAGS {
        stand.set(flag, nbt.bool(key).unwrap_or(false));
    }
    stand.effects = crate::effects::Effects::load(nbt);
    stand.set_snare(Snare::read(nbt));
    stand.fall = nbt
        .double("fall_distance")
        .filter(|n| n.is_finite())
        .unwrap_or(0.0);
    stand.fire = nbt.short("Fire").unwrap_or(0);
    stand.air = nbt.short("Air").unwrap_or(stand.air);
    stand.frozen_ticks = nbt
        .int("TicksFrozen")
        .unwrap_or(0)
        .clamp(0, i32::from(crate::effects::FULLY_FROZEN)) as u8;
    stand.death_ticks = nbt.short("DeathTime").unwrap_or(0).clamp(0, 20) as u8;
    stand.portal_cooldown = portal_cooldown(nbt);
    stand.disabled = nbt.int("DisabledSlots").unwrap_or(0);
    if let Some(pose) = nbt.compound("Pose") {
        for (part, (key, _)) in stand::PARTS.into_iter().enumerate() {
            if let Some([x, y, z, ..]) = pose.list(key)
                && let (Some(x), Some(y), Some(z)) = (x.as_float(), y.as_float(), z.as_float())
            {
                let angle = |v: f32| if v.is_finite() { v % 360.0 } else { 0.0 };
                stand.turn(part, [x, y, z].map(angle));
            }
        }
    }
    if let Some(equipment) = nbt.compound("equipment") {
        for (slot, key) in stand::SLOTS.into_iter().enumerate() {
            if let Some(item) = equipment.compound(key).filter(|item| !item.is_empty()) {
                stand.wear(slot, ItemStack::from_nbt(item).ok()?);
            }
        }
    }
    let mut extra = Compound::new();
    for (key, value) in nbt.iter() {
        let kept = match key {
            "attributes" => {
                extra.insert(key, attributes::in_full(value).into_owned());
                false
            }
            "CustomName" | "Tags" | "data" | "locator_bar_icon" => true,
            "CustomNameVisible" | "Glowing" | "HasVisualFire" => value.as_bool() == Some(true),
            _ => false,
        };
        if kept {
            extra.insert(key, value.clone());
        }
    }
    stand.extra = (!extra.is_empty()).then(|| Arc::new(extra));
    stand.read_attributes();
    let max = stand.max_health();
    stand.health = nbt
        .float("Health")
        .filter(|health| health.is_finite())
        .unwrap_or(max)
        .clamp(0.0, max);
    Some(stand)
}

fn write_stand(stand: Stand) -> Compound {
    let mut nbt = Base {
        uuid: stand.uuid,
        pos: stand.pos,
        velocity: stand.vel,
        rotation: [stand.yaw, stand.pitch],
        on_ground: stand.grounded(),
    }
    .write(stand::NAME, SavedFields::default());
    for (key, flag, always) in STAND_FLAGS {
        if always || stand.is(flag) {
            nbt.insert(key, stand.is(flag));
        }
    }
    let mut pose = Compound::new();
    for (part, angles) in stand.turned() {
        pose.insert(stand::PARTS[part].0, angles.map(Tag::Float).to_vec());
    }
    let mut equipment = Compound::new();
    for (slot, stack) in stand.gear() {
        if let Some(item) = stack.to_nbt(|_| {}) {
            equipment.insert(stand::SLOTS[slot], item);
        }
    }
    if !equipment.is_empty() {
        nbt.insert("equipment", equipment);
    }
    let mut attributes = Vec::new();
    if let Some(extra) = &stand.extra {
        for (key, value) in extra.iter() {
            if key == "attributes" {
                attributes = value.as_list().unwrap_or_default().to_vec();
            } else {
                nbt.insert(key, value.clone());
            }
        }
    }
    let (speed, value) = STAND_SPEED;
    if stand.ticks > 0
        && !attributes
            .iter()
            .any(|row| row.as_compound().and_then(|row| row.str("id")) == Some(speed))
    {
        let row = Compound::new().with("id", speed).with("base", value);
        attributes.push(Tag::compound(row));
    }
    stand.effects.save(&mut nbt);
    if stand.frozen_ticks > 0 {
        nbt.insert("TicksFrozen", i32::from(stand.frozen_ticks));
    }
    nbt.with("Pose", pose)
        .with("DisabledSlots", stand.disabled)
        .with("Health", stand.health)
        .with("DeathTime", i16::from(stand.death_ticks))
        .with("Fire", stand.fire)
        .with("Air", stand.air)
        .with("fall_distance", stand.fall)
        .with("PortalCooldown", i32::from(stand.portal_cooldown))
        .with("attributes", attributes)
        .with("Brain", Compound::new().with("memories", Compound::new()))
        .with("FallFlying", false)
        .with("current_impulse_context_reset_grace_time", 0_i32)
        .with("HurtTime", 0_i16)
}

fn read_frame(nbt: &Compound, base: Base) -> Option<super::frame::Frame> {
    use glowberry_protocol::packets::block::DIRECTIONS_3D;
    let facing = nbt.byte("Facing").unwrap_or(0) % 6;
    let face = DIRECTIONS_3D[usize::from(facing.unsigned_abs())];
    Some(super::frame::Frame {
        id: 0,
        uuid: base.uuid,
        anchor: fixture_block(nbt, base.pos),
        face,
        velocity: base.velocity,
        on_ground: base.on_ground,
        rotation: super::frame::Frame::aligned(face),
        glow: nbt.str("id")? == "minecraft:glow_item_frame",
        item: nbt
            .compound("Item")
            .and_then(|item| ItemStack::from_nbt(item).ok())
            .map(|stack| stack.with_count(stack.count().min(1)))
            .unwrap_or_default(),
        support_ticks: 0,
        turn: nbt.byte("ItemRotation").unwrap_or_default() % 8,
        chance: nbt.float("ItemDropChance").unwrap_or(1.),
        fixed: nbt.bool("Fixed").unwrap_or(false),
        invisible: nbt.bool("Invisible").unwrap_or(false),
        removed: false,
        saved: SavedFields::read(
            nbt,
            &[
                "block_pos",
                "Facing",
                "Item",
                "ItemRotation",
                "ItemDropChance",
                "Fixed",
                "Invisible",
            ],
            None,
        ),
    })
}

fn write_frame(frame: super::frame::Frame) -> Compound {
    let mut nbt = Base {
        uuid: frame.uuid,
        pos: frame.position(),
        velocity: frame.velocity,
        rotation: frame.rotation,
        on_ground: frame.on_ground,
    }
    .write(frame.name(), frame.saved);
    nbt.remove("Health");
    let pos = frame.anchor;
    nbt.insert("block_pos", Tag::int_array([pos.x, pos.y, pos.z]));
    nbt.insert(
        "Facing",
        glowberry_protocol::packets::block::direction_id(frame.face) as i8,
    );
    nbt.insert("Fixed", frame.fixed);
    nbt.insert("Invisible", frame.invisible);
    nbt.insert("ItemRotation", frame.turn);
    nbt.insert("ItemDropChance", frame.chance);
    if let Some(item) = frame.item.to_nbt(|_| {}) {
        nbt.insert("Item", item);
    }
    nbt
}

fn read_crystal(nbt: &Compound, base: Base) -> Option<Crystal> {
    let beam = if nbt.contains("beam_target") {
        let &[x, y, z] = nbt.int_array("beam_target")? else {
            return None;
        };
        Some(BlockPos::new(x, y, z))
    } else {
        None
    };
    Some(Crystal {
        sent_velocity: None,
        id: 0,
        uuid: base.uuid,
        pos: base.pos,
        velocity: base.velocity,
        rotation: base.rotation,
        on_ground: base.on_ground,
        beam,
        base: nbt.bool("ShowBottom").unwrap_or(true),
        removed: false,
        saved: SavedFields::read(nbt, &["beam_target", "ShowBottom"], None),
    })
}

fn write_crystal(entity: Crystal) -> Compound {
    let mut nbt = Base {
        uuid: entity.uuid,
        pos: entity.pos,
        velocity: entity.velocity,
        rotation: entity.rotation,
        on_ground: entity.on_ground,
    }
    .write(crystal::NAME, entity.saved);
    nbt.remove("Health");
    nbt.insert("ShowBottom", entity.base);
    if let Some(pos) = entity.beam {
        nbt.insert("beam_target", Tag::int_array([pos.x, pos.y, pos.z]));
    }
    nbt
}

fn read_ominous_item(nbt: &Compound, base: Base) -> Option<OminousItem> {
    let stack = nbt
        .compound("item")
        .map_or(Ok(ItemStack::EMPTY), ItemStack::from_nbt)
        .ok()?;
    let delay = nbt.long("spawn_item_after_ticks").unwrap_or(0);
    Some(OminousItem {
        rotation: base.rotation,
        on_ground: base.on_ground,
        saved: SavedFields::read(nbt, &["item", "spawn_item_after_ticks"], None)
            .with_motion(base.velocity),
        ..OminousItem::new(base.uuid, base.pos, stack, delay)
    })
}

fn write_ominous_item(entity: OminousItem) -> Compound {
    let mut nbt = Base {
        uuid: entity.uuid,
        pos: entity.pos,
        velocity: [0.; 3],
        rotation: entity.rotation,
        on_ground: entity.on_ground,
    }
    .write(ominous::NAME, entity.saved);
    nbt.remove("Health");
    nbt.insert("spawn_item_after_ticks", entity.delay);
    if let Some(stack) = entity.stack.to_nbt(|component| {
        tracing::warn!(
            component = component.name(),
            "ominous item component has no saved form"
        );
    }) {
        nbt.insert("item", stack);
    }
    nbt
}

fn read_eye(nbt: &Compound, base: Base) -> Option<Eye> {
    let stack = nbt
        .compound("Item")
        .map_or_else(|| Ok(eye::default_stack()), ItemStack::from_nbt)
        .ok()?;
    Some(Eye {
        id: 0,
        uuid: base.uuid,
        pos: base.pos,
        velocity: base.velocity,
        rotation: base.rotation,
        target: None,
        stack,
        ticks: 0,
        drops: false,
        saved: SavedFields::read(nbt, &["Item"], None),
    })
}

fn write_eye(entity: Eye) -> Compound {
    let mut nbt = Base {
        uuid: entity.uuid,
        pos: entity.pos,
        velocity: entity.velocity,
        rotation: entity.rotation,
        on_ground: false,
    }
    .write(eye::NAME, entity.saved);
    nbt.remove("Health");
    if let Some(stack) = entity.stack.to_nbt(|component| {
        tracing::warn!(
            component = component.name(),
            "eye of ender component has no saved form"
        );
    }) {
        nbt.insert("Item", stack);
    }
    nbt
}

fn read_cloud(nbt: &Compound, base: Base) -> Option<Cloud> {
    // Preserve specialised particles as dormant entities.
    let particle = nbt.get("custom_particle").map(|tag| {
        let particle = tag.as_compound();
        particle.is_some_and(|it| {
            it.str("type") == Some("minecraft:dragon_breath")
                && it.float("power").unwrap_or(1.) == 1.
        })
    });
    if particle == Some(false) {
        return None;
    }
    let scale = nbt.float("potion_duration_scale").unwrap_or(1.0);
    let contents = match nbt.get("potion_contents") {
        None if scale == 1.0 => ItemStack::EMPTY,
        None => crate::potion::cloud_contents(Compound::new(), scale)?,
        Some(tag) => crate::potion::cloud_contents(tag.as_compound()?.clone(), scale)?,
    };
    let mut cloud = Cloud::new(
        base.uuid,
        base.pos,
        read_uuid(nbt, "Owner").unwrap_or(0),
        contents,
    );
    cloud.rotation = base.rotation;
    cloud.on_ground = base.on_ground;
    cloud.age = nbt.int("Age").unwrap_or_default();
    cloud.duration = nbt.int("Duration").unwrap_or(-1);
    cloud.wait = nbt.int("WaitTime").unwrap_or(20);
    cloud.delay = nbt.int("ReapplicationDelay").unwrap_or(20);
    cloud.duration_on_use = nbt.int("DurationOnUse").unwrap_or(0);
    cloud.radius = nbt.float("Radius").unwrap_or(3.0).clamp(0.0, 32.0);
    cloud.radius_on_use = nbt.float("RadiusOnUse").unwrap_or_default();
    cloud.shrink = nbt.float("RadiusPerTick").unwrap_or_default();
    if ![cloud.radius, cloud.shrink, cloud.radius_on_use, scale]
        .iter()
        .all(|v| v.is_finite())
    {
        return None;
    }
    cloud.breath = particle.is_some();
    cloud.saved = SavedFields::read(
        nbt,
        &[
            "custom_particle",
            "Owner",
            "Duration",
            "WaitTime",
            "ReapplicationDelay",
            "DurationOnUse",
            "Radius",
            "RadiusOnUse",
            "RadiusPerTick",
            "potion_contents",
            "potion_duration_scale",
        ],
        None,
    )
    .with_motion(base.velocity);
    Some(cloud)
}

fn write_cloud(cloud: Cloud) -> Compound {
    let mut nbt = Base {
        uuid: cloud.uuid,
        pos: cloud.pos,
        velocity: [0.0; 3],
        rotation: cloud.rotation,
        on_ground: cloud.on_ground,
    }
    .write(cloud::NAME, cloud.saved);
    nbt.remove("Health");
    nbt.insert("Age", cloud.age);
    nbt.insert("Duration", cloud.duration);
    nbt.insert("WaitTime", cloud.wait);
    nbt.insert("ReapplicationDelay", cloud.delay);
    nbt.insert("DurationOnUse", cloud.duration_on_use);
    nbt.insert("Radius", cloud.radius);
    nbt.insert("RadiusOnUse", cloud.radius_on_use);
    nbt.insert("RadiusPerTick", cloud.shrink);
    if cloud.breath {
        let particle = Compound::new()
            .with("type", "minecraft:dragon_breath")
            .with("power", 1_f32);
        nbt.insert("custom_particle", particle);
    }
    if cloud.owner != 0 {
        nbt.insert("Owner", uuid_words(cloud.owner));
    }
    let scale = crate::potion::scale(&cloud.contents);
    if scale != 1.0 {
        nbt.insert("potion_duration_scale", scale);
    }
    if let Some(contents) = cloud
        .contents
        .to_nbt(|_| {})
        .and_then(|mut stack| stack.remove("components"))
        .and_then(Tag::into_compound)
        .and_then(|mut patch| patch.remove("minecraft:potion_contents"))
    {
        nbt.insert("potion_contents", contents);
    }
    nbt
}

fn read_fireball(nbt: &Compound, base: Base, name: &str) -> Fireball {
    let mut entity = Fireball::new(base.uuid, base.pos, base.velocity);
    entity.portal_cooldown = portal_cooldown(nbt);
    entity.on_ground = base.on_ground;
    // A saved shot keeps the speed it had, not the one a new shot starts at.
    entity.velocity = base.velocity;
    entity.rotation = base.rotation;
    let power = nbt
        .double("acceleration_power")
        .filter(|power| power.is_finite())
        .unwrap_or(fireball::DEFAULT_POWER);
    entity.owner = read_uuid(nbt, "Owner").unwrap_or(0);
    entity.left_owner = nbt.bool("LeftOwner").unwrap_or(false);
    entity.has_been_shot = nbt.bool("HasBeenShot").unwrap_or(false);
    let mut thrown =
        glowberry_data::ItemId::from_name(name).and_then(projectile::Thrown::from_item);
    if name == projectile::SPIT.name {
        thrown = Some(projectile::Thrown::Spit);
    }
    if name == projectile::GUST.name {
        thrown = Some(projectile::Thrown::Gust);
    }
    if matches!(thrown, Some(projectile::Thrown::Egg(_)))
        && let Some(egg @ projectile::Thrown::Egg(_)) = nbt
            .compound("Item")
            .and_then(|item| item.str("id"))
            .and_then(glowberry_data::ItemId::from_name)
            .and_then(projectile::Thrown::from_item)
    {
        thrown = Some(egg);
    }
    if name == projectile::ROCKET.name {
        thrown = Some(projectile::Thrown::Rocket {
            flight: if nbt.bool("ShotAtAngle").unwrap_or(false) {
                projectile::RocketFlight::Shot
            } else {
                // The attachment is a network id, never part of the save.
                projectile::RocketFlight::Rising
            },
            age: nbt.int("Life").unwrap_or_default().clamp(0, 65534) as u16,
            lifetime: nbt.int("LifeTime").unwrap_or_default().clamp(0, 65534) as u16,
        });
    }
    let blast = match name {
        fireball::LARGE_NAME => Some(fireball::Blast::Fireball(
            nbt.byte("ExplosionPower").unwrap_or(1),
        )),
        fireball::SKULL_NAME => Some(fireball::Blast::Skull {
            blue: nbt.bool("dangerous").unwrap_or(false),
        }),
        fireball::BREATH_NAME => Some(fireball::Blast::Breath),
        _ => None,
    };
    entity.payload = if name == fireball::BULLET_NAME {
        fireball::Payload::Guided(Box::new(fireball::Guidance {
            target: read_uuid(nbt, "Target").unwrap_or(0),
            direction: nbt
                .byte("Dir")
                .filter(|d| (0..6).contains(d))
                .map(|d| d as u8),
            remaining: nbt.int("Steps").unwrap_or_default(),
            course: ["TXD", "TYD", "TZD"].map(|key| {
                nbt.double(key)
                    .filter(|v| v.is_finite())
                    .unwrap_or_default()
            }),
        }))
    } else if let Some(kind) = thrown {
        fireball::Payload::Item { kind, power }
    } else {
        fireball::Payload::Ball {
            blast,
            power,
            show_item: true,
        }
    };
    entity.snare = Snare::read(nbt);
    entity.fall = fall_distance(nbt);
    let fields: &[&str] = if entity.guided() {
        &[
            SNARE,
            "fall_distance",
            "Owner",
            "LeftOwner",
            "HasBeenShot",
            "Target",
            "Dir",
            "Steps",
            "TXD",
            "TYD",
            "TZD",
        ]
    } else {
        &[
            "Owner",
            "LeftOwner",
            "HasBeenShot",
            SNARE,
            "fall_distance",
            "Passengers",
            "ender_pearl_dimension",
            "acceleration_power",
            "ExplosionPower",
        ]
    };
    let saved = SavedFields::read(nbt, fields, None);
    entity.no_gravity = saved.no_gravity;
    entity.extra = saved.with_fire();
    entity
}

pub(crate) fn read_pearl(
    nbt: &Compound,
    mobs: &MobRegistry,
) -> Option<(Fireball, Vec<EntityTree>)> {
    let name = nbt.str("id")?;
    if name != projectile::PEARL.name {
        return None;
    }
    let tree = EntityTree::read(nbt, mobs, 0)?;
    let StoredEntity::Fireball(pearl) = tree.entity else {
        return None;
    };
    Some((pearl, tree.passengers))
}

pub(crate) fn write_fireball(mut entity: Fireball) -> Compound {
    let mut nbt = Base {
        uuid: entity.uuid,
        pos: entity.pos,
        velocity: entity.velocity,
        rotation: entity.rotation,
        on_ground: entity.on_ground,
    }
    .write(
        entity.name(),
        SavedFields {
            no_gravity: entity.no_gravity,
            portal_cooldown: entity.portal_cooldown,
            extra: entity.extra.take(),
            ..SavedFields::default()
        },
    );
    nbt.remove("Health");
    nbt.insert("fall_distance", entity.fall);
    if let fireball::Payload::Guided(guide) = &entity.payload {
        if guide.target != 0 {
            nbt.insert("Target", uuid_words(guide.target));
        }
        if let Some(dir) = guide.direction {
            nbt.insert("Dir", dir as i8);
        }
        nbt.insert("Steps", guide.remaining);
        for (key, value) in ["TXD", "TYD", "TZD"].into_iter().zip(guide.course) {
            nbt.insert(key, value);
        }
    } else if entity.thrown().is_none_or(projectile::Thrown::is_wind) {
        nbt.insert("acceleration_power", entity.power());
    }
    match entity.blast() {
        Some(fireball::Blast::Fireball(power)) => {
            nbt.insert("ExplosionPower", power);
        }
        Some(fireball::Blast::Skull { blue }) => {
            nbt.insert("dangerous", blue);
        }
        Some(fireball::Blast::Breath) | None => {}
    }
    nbt.insert("HasBeenShot", entity.has_been_shot);
    if entity.owner != 0 {
        nbt.insert("Owner", uuid_words(entity.owner));
    }
    if entity.left_owner {
        nbt.insert("LeftOwner", true);
    }
    if let Some(projectile::Thrown::Rocket {
        flight,
        age,
        lifetime,
    }) = entity.thrown()
    {
        nbt.insert("Life", i32::from(age));
        nbt.insert("LifeTime", i32::from(lifetime));
        nbt.insert("ShotAtAngle", flight == projectile::RocketFlight::Shot);
        if !nbt.contains("FireworksItem") {
            nbt.insert(
                "FireworksItem",
                Compound::new()
                    .with("id", projectile::ROCKET.name)
                    .with("count", 1_i32),
            );
        }
        return nbt;
    }
    // A ball saves the stack it is drawn as.
    if !entity.guided()
        && entity.blast().is_none_or(fireball::Blast::holds_item)
        && !matches!(
            entity.thrown(),
            Some(projectile::Thrown::Wind | projectile::Thrown::Gust | projectile::Thrown::Spit)
        )
        && !nbt.contains("Item")
    {
        nbt.insert(
            "Item",
            Compound::new()
                .with(
                    "id",
                    if let Some(kind) = entity.thrown() {
                        kind.item().name()
                    } else {
                        "minecraft:fire_charge"
                    },
                )
                .with("count", 1_i32),
        );
    }
    nbt
}

fn write_falling_block(entity: FallingBlock) -> Compound {
    let mut nbt = Base {
        uuid: entity.uuid,
        pos: entity.pos,
        velocity: entity.velocity,
        rotation: entity.rotation,
        on_ground: entity.on_ground,
    }
    .write(
        falling_block::NAME,
        SavedFields {
            no_gravity: entity.no_gravity,
            fire: entity.fire,
            portal_cooldown: entity.portal_cooldown,
            extra: entity.extra,
            ..SavedFields::default()
        },
    );
    nbt.remove("Health");
    nbt.insert(
        "BlockState",
        crate::world::block_entry(entity.state).into_tag(),
    );
    nbt.insert("Time", entity.age);
    nbt.insert("fall_distance", entity.fall_distance);
    nbt.insert("DropItem", entity.drop_item);
    nbt.insert("CancelDrop", entity.cancel_drop);
    nbt.insert("HurtEntities", entity.hurt_entities);
    nbt.insert("FallHurtAmount", entity.damage_per_block);
    nbt.insert("FallHurtMax", entity.max_damage);
    if let Some(data) = entity.block_entity {
        nbt.insert("TileEntityData", (*data).clone());
    }
    nbt
}

pub(crate) fn read_age(mob: &mut Mob, age: i32) {
    if saves_age(mob) {
        // Wandering traders keep a breeding cooldown but cannot become babies.
        mob.set_age(
            if mob.type_id.name() == super::mob::vanilla::mounts::WANDERER {
                age.max(0)
            } else {
                age
            },
        );
    }
}

fn saves_age(mob: &Mob) -> bool {
    !mob.ty.hooks.lifeless
        && !matches!(
            mob.type_id.name(),
            "minecraft:iron_golem" | super::mob::vanilla::copper::NAME
        )
        && !mob
            .ty
            .hooks
            .flight
            .is_some_and(super::mob::FlightGoal::ageless)
        && (mob.ty.hostile.is_none() || mob.ty.breeding.is_some())
        && !mob
            .ty
            .hooks
            .swimmer
            .is_some_and(|s| s.growth == super::mob::vanilla::aquatic::Growth::Fixed)
}

/// Saved for a mob but not for anything else that lives.
const MOB_ONLY: [&str; 9] = [
    "Age",
    "AgeLocked",
    "CanBreakDoors",
    "CanPickUpLoot",
    "ForcedAge",
    "InLove",
    "LeftHanded",
    "NoAI",
    "PersistenceRequired",
];

fn read_mob(nbt: &Compound, base: Base, ty: RegisteredMob) -> Mob {
    let pos = ty
        .hooks()
        .anchored
        .map_or(base.pos, |anchor| (anchor.snap)(base.pos));
    let mut mob = Mob::new(ty, base.uuid, pos);
    // One saved without its size is small, whatever size a new one starts at.
    if matches!(mob.ty.hooks.attack, Some(AttackGoal::Hop(_))) {
        cube::set_size(&mut mob, 1);
    }
    if ty.hooks().anchored.is_none() {
        mob.vel = base.velocity;
    }
    [mob.yaw, mob.pitch] = base.rotation;
    mob.head_yaw = mob.yaw;
    mob.on_ground = base.on_ground;
    mob.hurt_ticks = nbt.short("HurtTime").unwrap_or(0).clamp(0, 10) as u8;
    mob.death_ticks = nbt.short("DeathTime").unwrap_or(0).clamp(0, 20) as u8;
    mob.air = nbt.short("Air").unwrap_or(mob.air);
    mob.frozen_ticks = nbt
        .int("TicksFrozen")
        .unwrap_or(0)
        .clamp(0, i32::from(crate::effects::FULLY_FROZEN)) as u8;
    mob.effects = crate::effects::Effects::load(nbt);
    mob.fall = nbt
        .double("fall_distance")
        .filter(|n| n.is_finite())
        .unwrap_or(0.0);
    mob.fire = nbt.short("Fire").unwrap_or(0);
    let lifeless = mob.ty.hooks.lifeless;
    mob.no_ai = !lifeless && nbt.bool("NoAI").unwrap_or(false);
    mob.flags = super::mob::MobFlags::new(
        nbt.bool("Invulnerable").unwrap_or(false),
        nbt.bool("Silent").unwrap_or(false),
    );
    mob.flags.load(nbt);
    read_age(&mut mob, nbt.int("Age").unwrap_or(0));
    if mob.ty.can_love() {
        mob.goals.set_in_love(nbt.int("InLove").unwrap_or(0));
    }
    let defaults = mob_defaults();
    let mut extra = Compound::new();
    for (key, value) in nbt.iter() {
        let handled = match key {
            // It has no use for these, but they came with the save.
            _ if lifeless && MOB_ONLY.contains(&key) => false,
            "id" | "UUID" | "Pos" | "Motion" | "Rotation" | "OnGround" | "Health" | "HurtTime"
            | "DeathTime" | "Air" | "fall_distance" | "Fire" | "TicksFrozen" | "Invulnerable"
            | "NoGravity" | "AbsorptionAmount" | "active_effects" | "NoAI" | "Silent" | "Age"
            | "PortalCooldown" | "AgeLocked" | "Passengers" => true,
            "InLove" if mob.ty.can_love() => true,
            "LeftHanded" if value.as_bool() == Some(true) => {
                mob.flags.set_left_handed(true);
                true
            }
            "CanBreakDoors" if mob.ty.hooks.breaks_doors && value.as_bool() == Some(true) => {
                mob.flags.set_breaks_doors(true);
                true
            }
            "CanPickUpLoot" => {
                // Older Glowberry villager saves always wrote false and included
                // the animal-only InLove field. Vanilla never writes it.
                if mob
                    .ty
                    .hooks
                    .read_field
                    .is_some_and(|read| read(&mut mob, key, value))
                {
                    true
                } else if value.as_bool() == Some(true)
                    || (value.as_bool() == Some(false)
                        && mob.villager().is_some()
                        && nbt.int("InLove") == Some(0))
                {
                    mob.flags.set_pickup(true);
                    true
                } else {
                    value.as_bool() == Some(false) && !mob.ty.hooks.picks_up_loot
                }
            }
            "ForcedAge" | "InLove" if mob.ty.hostile.is_none() => *value == Tag::Int(0),
            "variant" | "sound_variant" => {
                let sound = key == "sound_variant";
                value
                    .as_str()
                    .and_then(|name| mob.ty.variant_id(name, sound))
                    .is_some_and(|id| {
                        if sound {
                            mob.voice = id;
                        } else {
                            mob.variant = id;
                        }
                        true
                    })
            }
            "attributes" => true, // Read once the size is known.
            _ => {
                mob.ty
                    .hooks
                    .read_field
                    .is_some_and(|read| read(&mut mob, key, value))
                    || defaults.get(key) == Some(value)
            }
        };
        if !handled {
            extra.insert(key, value.clone());
        }
    }
    if let Some(mut attributes) = nbt.get("attributes").map(attributes::in_full) {
        if let Some(anchor) = ty.hooks().anchored {
            (anchor.read_attributes)(&mut mob, attributes.to_mut());
        }
        if let Some(read) = ty.hooks().read_field {
            read(&mut mob, "attributes", &attributes);
        }
        if !inline_attributes(&mut mob, &attributes) {
            extra.insert("attributes", attributes.into_owned());
        }
    }
    // Size and other type-specific fields can determine the health limit.
    mob.extra = (!extra.is_empty()).then(|| Arc::new(extra));
    mob.effects
        .set_body_scale(mob.attribute("minecraft:scale", 1.) as f32);
    mob.dressed();
    if let ticks @ 1.. = portal_cooldown(nbt) {
        mob.set_portal_cooldown(ticks);
    }
    let max_health = mob.max_health();
    mob.health = nbt
        .float("Health")
        .filter(|value| value.is_finite())
        .unwrap_or(max_health)
        .clamp(0.0, max_health);
    mob.sync.base = mob.pos;
    mob.sync.velocity = mob.vel;
    mob.sync.set_on_ground(mob.on_ground);
    mob.sync.angles =
        [mob.yaw, mob.pitch, mob.head_yaw].map(glowberry_protocol::packets::play::pack_angle);
    mob
}

fn write_mob(mob: Mob) -> Compound {
    let mut nbt = Base {
        uuid: mob.uuid.as_u128(),
        pos: mob.pos,
        velocity: mob.vel,
        rotation: [mob.yaw, mob.pitch],
        on_ground: mob.on_ground,
    }
    .write(mob.type_id.name(), SavedFields::default());
    let lifeless = mob.ty.hooks.lifeless;
    for (key, value) in mob_defaults().iter() {
        if !(lifeless && MOB_ONLY.contains(&key)) {
            nbt.insert(key, value.clone());
        }
    }
    nbt.insert("PortalCooldown", i32::from(mob.portal_cooldown()));
    nbt.insert("fall_distance", mob.fall);
    nbt.insert("Fire", mob.fire);
    if !lifeless {
        nbt.insert("CanPickUpLoot", mob.picks_up_loot());
    }
    nbt.insert("Air", mob.air);
    if mob.frozen_ticks > 0 {
        nbt.insert("TicksFrozen", i32::from(mob.frozen_ticks));
    }
    mob.effects.save(&mut nbt);
    nbt.insert("Invulnerable", mob.flags.invulnerable());
    nbt.insert("Health", mob.health);
    nbt.insert("HurtTime", i16::from(mob.hurt_ticks));
    nbt.insert("DeathTime", i16::from(mob.death_ticks));
    if saves_age(&mob) {
        nbt.insert("Age", mob.age);
        nbt.insert("AgeLocked", mob.flags.age_locked());
        nbt.insert("ForcedAge", 0_i32);
        let hooks = &mob.ty.hooks;
        let unloving = hooks.swimmer.is_some() || hooks.scoop.is_some();
        if mob.villager().is_none() && (!unloving || mob.ty.breeding.is_some()) {
            nbt.insert("InLove", mob.goals.in_love());
        }
    } else if mob.ty.can_love() {
        nbt.insert("InLove", mob.goals.in_love());
    }
    for (key, value) in [
        ("NoAI", mob.no_ai && !lifeless),
        ("NoGravity", mob.flags.no_gravity()),
        ("Silent", mob.flags.silent()),
    ] {
        if value {
            nbt.insert(key, value);
        }
    }
    if let Some(write) = mob.ty.hooks.write_fields {
        write(&mob, &mut nbt);
    }
    if mob.flags.left_handed() {
        nbt.insert("LeftHanded", true);
    }
    if mob.ty.hooks.breaks_doors && mob.flags.breaks_doors() {
        nbt.insert("CanBreakDoors", true);
    }
    if !mob.follow_bonus.is_nan() {
        nbt.insert(
            "attributes",
            follow_attribute(mob.ty.follow_range, mob.follow_bonus),
        );
    }
    if let Some(variant) = mob.ty.variant_name(mob.variant, false) {
        nbt.insert("variant", variant);
    }
    if let Some(voice) = mob.ty.variant_name(mob.voice, true) {
        nbt.insert("sound_variant", voice);
    }
    if let Some(extra) = &mob.extra {
        for (key, value) in extra.iter() {
            nbt.insert(key, value.clone());
        }
    }
    if let Some(merge) = mob.ty.hooks.write_memories {
        merge(&mob, &mut nbt);
    }
    if let Some(anchor) = mob.ty.hooks.anchored {
        (anchor.write_attributes)(&mob, &mut nbt);
    }
    // Build ordinary attribute lists only when saving. Preserve custom bases and modifiers.
    let scaled = mob.saved_scales();
    let rolled = mob.data::<Bases>();
    let bonuses = SpawnBonuses::get(&mob);
    if (!scaled.is_empty() || rolled.is_some() || bonuses.is_some())
        && let Some(Tag::List(entries)) = nbt.get_mut("attributes")
    {
        let mut attrs = std::mem::take(entries).into_vec();
        for (name, base) in scaled
            .iter()
            .map(|&(name, base)| (name, base(&mob)))
            .chain(rolled.into_iter().flat_map(Bases::entries))
            .chain(bonuses.into_iter().flat_map(SpawnBonuses::entries))
        {
            if !attrs
                .iter()
                .any(|tag| tag.as_compound().and_then(|c| c.str("id")) == Some(name))
            {
                attrs.push(Tag::compound(
                    Compound::new().with("id", name).with("base", base),
                ));
            }
        }
        *entries = attrs.into_boxed_slice();
    }
    nbt
}

// Keep rarely changed breeding data in the same sparse allocation as other NBT.
pub(super) fn add_forced_age(mob: &mut Mob, ticks: i32) -> i32 {
    let old = mob
        .extra
        .as_ref()
        .and_then(|nbt| nbt.int("ForcedAge"))
        .unwrap_or(0);
    let age = old.saturating_add(ticks);
    if ticks != 0 {
        Arc::make_mut(mob.extra.get_or_insert_with(Default::default)).insert("ForcedAge", age);
    }
    age
}

pub fn record_love_cause(mob: &mut Mob, player: uuid::Uuid) {
    Arc::make_mut(mob.extra.get_or_insert_with(Default::default))
        .insert("LoveCause", uuid_words(player.as_u128()));
}

fn mob_defaults() -> &'static Compound {
    static DEFAULTS: std::sync::LazyLock<Compound> = std::sync::LazyLock::new(|| {
        Compound::new()
            .with("Brain", Compound::new().with("memories", Compound::new()))
            .with("attributes", Vec::<Tag>::new())
            .with("FallFlying", false)
            .with("AbsorptionAmount", 0.0_f32)
            .with("current_impulse_context_reset_grace_time", 0_i32)
            .with("PersistenceRequired", false)
            .with("CanPickUpLoot", false)
            .with("LeftHanded", false)
    });
    &DEFAULTS
}

/// Size, rolled bases and the follow bonus fit in the mob. Retain other attribute
/// lists intact, including modifiers and modded attributes we don't simulate.
fn inline_attributes(mob: &mut Mob, value: &Tag) -> bool {
    let Some(mut entries) = value.as_list() else {
        return false;
    };
    for &(name, base) in mob.saved_scales().iter().rev() {
        let Some((last, rest)) = entries.split_last() else {
            break;
        };
        let Some(attr) = last.as_compound() else {
            return false;
        };
        if attr.len() != 2 || attr.str("id") != Some(name) || attr.double("base") != Some(base(mob))
        {
            break;
        }
        entries = rest;
    }
    if entries.is_empty() {
        return true;
    }
    // Changed bases and custom modifiers keep the full list.
    if let [follow, bonuses @ ..] = entries
        && (zombie::infects(mob.type_id.name())
            || mob.type_id.name() == super::mob::nether::ZOMBIFIED)
        && let Some(amount) = follow_amount(follow, mob.ty.follow_range)
        && SpawnBonuses::restore(mob, bonuses)
    {
        mob.follow_bonus = amount;
        return true;
    }
    let mut bases = Bases::EMPTY;
    let mut follow = None;
    for entry in entries {
        if let Some(amount) = follow_amount(entry, mob.ty.follow_range) {
            if follow.replace(amount).is_some() {
                return false;
            }
        } else if !mob.ty.hooks.mount.is_some_and(|kind| !kind.camel())
            || entry
                .as_compound()
                .and_then(|attr| bases.read(attr))
                .is_none()
        {
            return false;
        }
    }
    if bases.entries().next().is_some() {
        mob.data = Some(Box::new(bases));
    }
    if let Some(amount) = follow {
        mob.follow_bonus = amount;
    }
    true
}

fn follow_amount(entry: &Tag, base: f64) -> Option<f64> {
    let amount = entry
        .as_compound()
        .and_then(|attr| attr.list("modifiers"))
        .and_then(|list| list.first())
        .and_then(Tag::as_compound)
        .and_then(|modifier| modifier.double("amount"))?;
    (*entry == follow_entry(base, amount)).then_some(amount)
}

fn follow_attribute(base: f64, amount: f64) -> Tag {
    Tag::list(vec![follow_entry(base, amount)])
}

/// The follow range entry of a saved attribute list, with the spawn bonus.
pub(crate) fn follow_entry(base: f64, amount: f64) -> Tag {
    Tag::compound(
        Compound::new()
            .with("id", "minecraft:follow_range")
            .with("base", base)
            .with(
                "modifiers",
                vec![Tag::compound(
                    Compound::new()
                        .with("id", "minecraft:random_spawn_bonus")
                        .with("amount", amount)
                        .with("operation", "add_multiplied_base"),
                )],
            ),
    )
}

fn doubles(nbt: &Compound, key: &str) -> Option<[f64; 3]> {
    match nbt.list(key)? {
        [x, y, z] => Some([x.as_double()?, y.as_double()?, z.as_double()?]),
        _ => None,
    }
}

pub(crate) fn read_uuid(nbt: &Compound, key: &str) -> Option<u128> {
    uuid_from_words(nbt.int_array(key)?)
}

pub(crate) fn uuid_from_words(words: &[i32]) -> Option<u128> {
    let words: &[i32; 4] = words.try_into().ok()?;
    Some(
        words
            .iter()
            .fold(0, |uuid, &word| (uuid << 32) | u128::from(word as u32)),
    )
}

pub(crate) fn uuid_words(uuid: u128) -> Vec<i32> {
    [96, 64, 32, 0].map(|shift| (uuid >> shift) as i32).to_vec()
}

#[cfg(test)]
mod tests {
    mod random;

    use std::{fs, path::Path};

    use glowberry_anvil::{EntityChunk, RegionFile, entities::overworld_folder};

    use super::*;

    #[test]
    fn shulker_armour_round_trips_without_stacking_or_allocating_a_side_record() {
        use crate::entity::mob::vanilla::shulker;
        let registry = MobRegistry::vanilla();
        let mut shell = Mob::new(
            crate::entity::mob::test_type(shulker::NAME),
            16,
            [0.5, 100., 0.5],
        );
        shell.follow_bonus = 0.03;
        for peek in [0, 30, 0] {
            shulker::peek(&mut shell, peek);
            shulker::animate(&mut shell);
            let expected = if peek == 0 { 20. } else { 0. };
            let saved = write_mob(shell);
            let armor = attributes::entry(Some(&saved), "minecraft:armor").unwrap();
            assert_eq!(armor.double("base"), Some(0.));
            let modifiers = attributes::modifiers(Some(armor)).collect::<Vec<_>>();
            assert_eq!(modifiers.len(), usize::from(peek == 0));
            if peek == 0 {
                assert_eq!(modifiers[0].id, "minecraft:covered");
                assert_eq!(modifiers[0].amount, 20.);
                assert_eq!(modifiers[0].operation, 0);
            }
            let Some(StoredEntity::Mob(loaded)) = StoredEntity::read_single(&saved, &registry)
            else {
                panic!("expected shulker");
            };
            assert!(loaded.data.is_none() && loaded.extra.is_none());
            assert_eq!(
                loaded.registered_attribute("minecraft:armor"),
                Some(expected)
            );
            assert_eq!(write_mob(loaded.clone()), saved);
            shell = loaded;
        }
    }

    #[test]
    fn extreme_saved_positions_are_clamped_before_block_lookups() {
        let registry = MobRegistry::vanilla();
        for name in [
            "minecraft:shulker",
            "minecraft:shulker_bullet",
            "minecraft:pig",
        ] {
            for y in [1e20, -1e20] {
                let pos = [4.5, y, 4.5];
                let entity = summoned(name, pos, 16, &mut Compound::new(), &registry).unwrap();
                let saved = entity.into_nbt().unwrap();
                assert_eq!(doubles(&saved, "Pos").unwrap()[1], y.signum() * 20_000_000.);
            }
        }
    }

    #[test]
    fn spawn_flags_round_trip_without_extra_nbt() {
        let registry = MobRegistry::vanilla();
        for factor in [0., 1.] {
            let mut zombie = Mob::new(crate::entity::mob::test_type("zombie"), 16, [0.; 3]);
            zombie.follow_bonus = 0.03;
            SpawnBonuses::apply(&mut zombie, factor);
            let expected = SpawnBonuses::get(&zombie).unwrap().entries();
            zombie.flags.set_left_handed(true);
            assert_eq!(zombie.flags.breaks_doors(), factor > 0.);
            zombie.flags.set_pickup(true);
            let saved = write_mob(zombie);
            let Some(StoredEntity::Mob(loaded)) = StoredEntity::read_single(&saved, &registry)
            else {
                panic!("expected zombie");
            };
            assert!(
                loaded.flags.left_handed()
                    && loaded.flags.breaks_doors() == (factor > 0.)
                    && loaded.picks_up_loot()
            );
            assert!(loaded.data.is_none());
            for (id, value) in expected {
                assert_eq!(loaded.attribute(id, 0.).to_bits(), value.to_bits());
            }
            assert_eq!(write_mob(loaded.clone()), saved);
            assert_eq!(loaded.follow_bonus, 0.03);
            assert!(loaded.extra.is_none(), "{:?}", loaded.extra);
        }
    }

    #[test]
    fn rolled_bases_round_trip_with_follow_bonus_and_custom_modifiers() {
        let registry = MobRegistry::vanilla();
        let mut horse = Mob::new(crate::entity::mob::test_type("horse"), 42, [0.; 3]);
        horse.follow_bonus = 0.02;
        crate::entity::mob::vanilla::mounts::generate(
            &mut horse,
            &mut None,
            &mut glowberry_features::random::FeatureRandom::new(42),
        );
        let speed = horse.speed();
        let mut nbt = write_mob(horse);
        let load = |nbt: &Compound| {
            let Some(StoredEntity::Mob(mob)) = StoredEntity::read_single(nbt, &registry) else {
                panic!("expected horse");
            };
            mob
        };
        let loaded = load(&nbt);
        assert_eq!(loaded.follow_bonus, 0.02);
        assert_eq!(loaded.speed(), speed);
        assert!(
            !loaded
                .extra
                .as_ref()
                .is_some_and(|extra| extra.contains("attributes"))
        );
        assert_eq!(write_mob(loaded).get("attributes"), nbt.get("attributes"));

        let Tag::List(entries) = nbt.get_mut("attributes").unwrap() else {
            unreachable!()
        };
        let movement = entries
            .iter_mut()
            .filter_map(Tag::as_compound_mut)
            .find(|a| a.str("id") == Some("minecraft:movement_speed"))
            .unwrap();
        movement.insert(
            "modifiers",
            vec![Tag::compound(
                Compound::new()
                    .with("id", "test:haste")
                    .with("amount", 0.125)
                    .with("operation", "add_value"),
            )],
        );
        let loaded = load(&nbt);
        assert_eq!(loaded.speed(), speed + 0.125);
        assert_eq!(write_mob(loaded).get("attributes"), nbt.get("attributes"));
    }

    #[test]
    fn ghast_nbt_matches_vanilla_probe() {
        let Some(dir) = std::env::var_os("GLOWBERRY_GHAST_PROBE") else {
            return;
        };
        let bytes = fs::read(Path::new(&dir).join("ghast.nbt")).unwrap();
        let fixtures =
            glowberry_nbt::read_disk_compound_slice(&mut &bytes[..], Limits::unlimited()).unwrap();
        let registry = MobRegistry::vanilla();
        for (kind, fields) in [
            ("ghast", &["ExplosionPower", "Health", "NoAI"][..]),
            (
                "fireball",
                &["ExplosionPower", "Owner", "Motion", "Item"][..],
            ),
        ] {
            let nbt = fixtures.compound(kind).unwrap();
            let entity =
                StoredEntity::read_counting(nbt.clone(), &registry, &mut Counts::default())
                    .unwrap();
            assert!(!matches!(entity, StoredEntity::Raw(_)));
            let written = entity.into_nbt().unwrap();
            for field in fields {
                assert_eq!(written.get(field), nbt.get(field), "{kind} {field}");
            }
        }
    }

    #[test]
    fn strider_nbt_matches_vanilla_probe() {
        let Some(dir) = std::env::var_os("GLOWBERRY_STRIDER_PROBE") else {
            return;
        };
        let bytes = fs::read(Path::new(&dir).join("strider.nbt")).unwrap();
        let fixtures =
            glowberry_nbt::read_disk_compound_slice(&mut &bytes[..], Limits::unlimited()).unwrap();
        let registry = MobRegistry::vanilla();
        for kind in ["warm", "baby"] {
            let nbt = fixtures.compound(kind).unwrap();
            let entity =
                StoredEntity::read_counting(nbt.clone(), &registry, &mut Counts::default())
                    .unwrap();
            let StoredEntity::Mob(mob) = entity else {
                panic!("strider stayed dormant");
            };
            assert_eq!(mob.age < 0, kind == "baby");
            let written = StoredEntity::Mob(mob).into_nbt().unwrap();
            for field in ["Age", "Health", "equipment", "drop_chances"] {
                assert_eq!(written.get(field), nbt.get(field), "{kind} {field}");
            }
        }
    }

    #[test]
    fn nether_mob_nbt_matches_vanilla_probe() {
        let Some(dir) = std::env::var_os("GLOWBERRY_NETHER_MOB_PROBE") else {
            return;
        };
        let bytes = fs::read(Path::new(&dir).join("nether-mobs.nbt")).unwrap();
        let fixtures =
            glowberry_nbt::read_disk_compound_slice(&mut &bytes[..], Limits::unlimited()).unwrap();
        assert_eq!(fixtures.len(), 5);
        let registry = MobRegistry::vanilla();
        for (_, saved) in fixtures.iter() {
            let nbt = saved.as_compound().unwrap();
            let name = nbt.str("id").unwrap();
            let entity =
                StoredEntity::read_counting(nbt.clone(), &registry, &mut Counts::default())
                    .unwrap();
            assert!(
                matches!(&entity, StoredEntity::Mob(_)),
                "{name} stayed dormant"
            );
            let written = entity.into_nbt().unwrap();
            for key in [
                "UUID",
                "Health",
                "Pos",
                "equipment",
                "Inventory",
                "Brain",
                "TimeInOverworld",
                "IsImmuneToZombification",
                "anger_end_time",
                "angry_at",
                "Age",
                "InLove",
                "IsBaby",
            ] {
                if let Some(value) = nbt.get(key) {
                    assert_eq!(written.get(key), Some(value), "{name} {key}");
                }
            }
        }
    }

    /// A new sulphur cube is of size 2, but not one saved without its size.
    #[test]
    fn a_cube_without_a_size_is_small() {
        let registry = MobRegistry::vanilla();
        for (name, health) in [
            ("minecraft:slime", 1.),
            ("minecraft:magma_cube", 1.),
            ("minecraft:sulfur_cube", 4.),
        ] {
            let mut data = Compound::new();
            let Some(StoredEntity::Mob(mob)) = summoned(name, [0.; 3], 1, &mut data, &registry)
            else {
                panic!("{name}")
            };
            assert_eq!((cube::size(&mob), mob.health), (1, health), "{name}");
        }
    }

    #[test]
    fn one_unknown_passenger_keeps_the_whole_tree_dormant() {
        let registry = MobRegistry::vanilla();
        let mob = |name, uuid| {
            let mut data = Compound::new();
            summoned(name, [0.; 3], uuid, &mut data, &registry).unwrap();
            data
        };
        let unknown = mob("minecraft:pig", 3)
            .with("id", "example:unknown")
            .with("custom", 42);
        let root = mob("minecraft:cow", 1).with(
            "Passengers",
            vec![
                Tag::compound(mob("minecraft:chicken", 2)),
                Tag::compound(unknown),
            ],
        );
        let stored =
            StoredEntity::read_counting(root.clone(), &registry, &mut Counts::default()).unwrap();
        assert!(matches!(stored, StoredEntity::Raw(_)));
        assert_eq!(stored.into_nbt().unwrap(), root);
    }

    #[test]
    fn dormant_mobs_count_as_in_the_vanilla_spawn_probe() {
        use glowberry_data::spawns::Category;
        let mobs = MobRegistry::vanilla();
        let mut counts = Counts::default();
        let spider = |uuid| {
            Compound::new()
                .with("id", "minecraft:spider")
                .with("UUID", uuid_words(uuid))
                .with(
                    "Pos",
                    vec![Tag::Double(70.5), Tag::Double(-60.0), Tag::Double(7.5)],
                )
        };
        for nbt in [
            spider(1),
            spider(2).with("CustomName", "Probe"),
            spider(3).with("PersistenceRequired", true),
            spider(4).with("leash", uuid_words(5)),
        ] {
            let stored = StoredEntity::read_counting(nbt.clone(), &mobs, &mut counts).unwrap();
            assert!(matches!(stored, StoredEntity::Raw(_)));
            assert_eq!(stored.into_nbt().unwrap(), nbt);
        }
        let mount = Compound::new()
            .with("id", "minecraft:chicken")
            .with("UUID", uuid_words(5))
            .with(
                "Pos",
                vec![Tag::Double(70.5), Tag::Double(-60.0), Tag::Double(7.5)],
            )
            .with("Passengers", vec![Tag::compound(spider(6))]);
        StoredEntity::read_counting(mount, &mobs, &mut counts).unwrap();
        assert_eq!(counts[Category::Monster as usize], 2);
        assert_eq!(counts[Category::Creature as usize], 1);
    }

    #[test]
    fn vanilla_entity_nbt_survives_the_server_codec() {
        let Some(world) = std::env::var_os("GLOWBERRY_VANILLA_WORLD") else {
            eprintln!("GLOWBERRY_VANILLA_WORLD is not set, skipping");
            return;
        };
        let dir = overworld_folder(Path::new(&world));
        if !dir.exists() {
            eprintln!("no entity regions in {}, skipping", dir.display());
            return;
        }
        let registry = MobRegistry::vanilla();
        let (mut items, mut orbs, mut mobs, mut paintings, mut raw) = (0, 0, 0, 0, 0);
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "mca") {
                continue;
            }
            let name = path.file_stem().unwrap().to_str().unwrap();
            let mut parts = name
                .split('.')
                .skip(1)
                .map(|part| part.parse::<i32>().unwrap());
            let (rx, rz) = (parts.next().unwrap(), parts.next().unwrap());
            let region = RegionFile::open(&path, false).unwrap().unwrap();
            for i in 0..1024 {
                let (x, z) = (rx * 32 + i % 32, rz * 32 + i / 32);
                let Some(bytes) = region.read(x, z).unwrap() else {
                    continue;
                };
                for nbt in EntityChunk::from_bytes(&bytes).unwrap().entities {
                    let entry =
                        StoredEntity::read_counting(nbt.clone(), &registry, &mut Counts::default())
                            .unwrap();
                    if matches!(
                        nbt.str("id"),
                        Some(
                            "minecraft:pig"
                                | "minecraft:cow"
                                | "minecraft:sheep"
                                | "minecraft:chicken"
                        )
                    ) && !nbt.contains("Passengers")
                    {
                        assert!(
                            matches!(entry, StoredEntity::Mob(_)),
                            "farm animal in chunk {x} {z} stayed dormant"
                        );
                    }
                    match &entry {
                        StoredEntity::Item(_) => items += 1,
                        StoredEntity::Orb(_) => orbs += 1,
                        StoredEntity::Painting(_) => paintings += 1,
                        StoredEntity::Mob(_) | StoredEntity::Tree(_) => mobs += 1,
                        StoredEntity::Arrow(_)
                        | StoredEntity::FallingBlock(_)
                        | StoredEntity::Fireball(_)
                        | StoredEntity::Cloud(_)
                        | StoredEntity::Crystal(_)
                        | StoredEntity::Frame(_)
                        | StoredEntity::Cushion(_)
                        | StoredEntity::Eye(_)
                        | StoredEntity::OminousItem(_)
                        | StoredEntity::Fangs(_)
                        | StoredEntity::Cart(_)
                        | StoredEntity::Boat(_)
                        | StoredEntity::Stand(_)
                        | StoredEntity::Prop(_)
                        | StoredEntity::Tnt(_) => {}
                        StoredEntity::Raw(_) => raw += 1,
                    }
                    assert_eq!(entry.into_nbt().unwrap(), nbt, "entity in chunk {x} {z}");
                }
            }
        }
        eprintln!(
            "{items} items, {orbs} orbs, {mobs} mobs, {paintings} paintings and {raw} dormant roots matched vanilla NBT"
        );
    }
}

#[cfg(test)]
mod hostile_tests {
    use super::*;

    #[test]
    fn arrow_and_stray_round_trip_vanilla_fields() {
        let registry = MobRegistry::vanilla();
        let mut nbt = Compound::new()
            .with("inGround", true)
            .with("inBlockState", "minecraft:stone")
            .with("life", 1199_i16)
            .with("shake", 3_i8)
            .with("pickup", 2_i8)
            .with("damage", 3.5)
            .with("Owner", vec![1_i32, 2, 3, 4])
            .with("LeftOwner", true)
            .with(
                "item",
                arrow::slowness_arrow(false, 1).to_nbt(|_| {}).unwrap(),
            );
        let entry = summoned(arrow::NAME, [0.0, 64.0, 0.0], 13, &mut nbt, &registry).unwrap();
        let StoredEntity::Arrow(arrow) = &entry else {
            panic!("arrow stayed dormant")
        };
        assert_eq!(arrow.colour as u32, 0xff8b_afe0);
        assert_eq!(arrow.pickup, Pickup::Creative);
        let saved = entry.into_nbt().unwrap();
        for key in [
            "inGround",
            "inBlockState",
            "life",
            "shake",
            "pickup",
            "damage",
            "Owner",
            "LeftOwner",
        ] {
            assert_eq!(saved.get(key), nbt.get(key), "{key}");
        }
        assert_eq!(saved.compound("item"), nbt.compound("item"));

        let mut nbt = Compound::new().with("StrayConversionTime", 78_i32);
        let entry = summoned(
            "minecraft:skeleton",
            [0.0, 64.0, 0.0],
            15,
            &mut nbt,
            &registry,
        )
        .unwrap();
        assert_eq!(
            entry.into_nbt().unwrap().int("StrayConversionTime"),
            Some(78)
        );
    }

    #[test]
    fn an_animal_walks_at_its_saved_speed() {
        let registry = MobRegistry::vanilla();
        for (kind, base) in [("minecraft:pig", 0.0), ("minecraft:cow", 0.5)] {
            let mut speed = Compound::new().with(
                "attributes",
                vec![Tag::compound(
                    Compound::new()
                        .with("id", "minecraft:movement_speed")
                        .with("base", base),
                )],
            );
            let entity = summoned(kind, [0.5, -60.0, 0.5], 42, &mut speed, &registry);
            let Some(StoredEntity::Mob(mob)) = entity else {
                panic!("expected a live animal")
            };
            assert_eq!(mob.speed(), base, "{kind}");
        }
    }

    #[test]
    fn baby_zombie_round_trips_vanilla_conversion_and_equipment_tags() {
        let registry = MobRegistry::vanilla();
        let mut snbt = Compound::new()
            .with("IsBaby", true)
            .with("CanBreakDoors", true)
            .with("InWaterTime", 600)
            .with("DrownedConversionTime", 235)
            .with("PersistenceRequired", true)
            .with(
                "equipment",
                Compound::new().with(
                    "head",
                    Compound::new()
                        .with("id", "minecraft:carved_pumpkin")
                        .with("count", 1),
                ),
            );
        let entity = summoned(
            "minecraft:zombie",
            [0.5, -60.0, 0.5],
            42,
            &mut snbt,
            &registry,
        )
        .unwrap();
        let StoredEntity::Mob(mut mob) = entity else {
            panic!("expected live zombie")
        };
        assert_eq!(
            mob.dimensions(),
            [0.49_f32 as f64, 0.98_f32 as f64, 0.775_f32 as f64]
        );
        assert_eq!(mob.speed(), 0.23_f32 as f64 * 1.5);
        let mut tick = crate::entity::mob::MobTick::default();
        mob.advance_life(&mut crate::rng::Rng::seeded(42), &mut tick);
        assert!(mob.age < 0);
        assert_eq!(
            mob.equipment("head").item().name(),
            "minecraft:carved_pumpkin"
        );
        let saved = StoredEntity::Mob(mob).into_nbt().unwrap();
        for key in [
            "IsBaby",
            "CanBreakDoors",
            "InWaterTime",
            "DrownedConversionTime",
            "PersistenceRequired",
            "equipment",
        ] {
            assert_eq!(saved.get(key), snbt.get(key), "{key}");
        }
    }

    #[test]
    fn small_fireball_round_trips_vanilla_fields() {
        let registry = MobRegistry::vanilla();
        let mut nbt = Compound::new()
            .with("acceleration_power", 0.1)
            .with("HasBeenShot", true)
            .with("LeftOwner", true)
            .with("Owner", vec![1_i32, 2, 3, 4]);
        let entry = summoned(
            fireball::SMALL_NAME,
            [0.0, 64.0, 0.0],
            17,
            &mut nbt,
            &registry,
        )
        .unwrap();
        let StoredEntity::Fireball(shot) = &entry else {
            panic!("small fireball stayed dormant")
        };
        assert!(shot.left_owner && shot.has_been_shot);
        let saved = entry.into_nbt().unwrap();
        for key in ["acceleration_power", "HasBeenShot", "LeftOwner", "Owner"] {
            assert_eq!(saved.get(key), nbt.get(key), "{key}");
        }
        assert_eq!(
            saved.compound("Item").and_then(|item| item.str("id")),
            Some("minecraft:fire_charge")
        );
    }

    #[test]
    fn projectiles_clouds_and_fangs_keep_the_ground_flag() {
        let registry = MobRegistry::vanilla();
        for kind in [
            "minecraft:snowball",
            "minecraft:egg",
            cloud::NAME,
            "minecraft:evoker_fangs",
        ] {
            let mut nbt = Compound::new().with("OnGround", true);
            let entry = summoned(kind, [0., 64., 0.], 17, &mut nbt, &registry).unwrap();
            assert!(!matches!(entry, StoredEntity::Raw(_)), "{kind}");
            assert_eq!(
                entry.into_nbt().unwrap().bool("OnGround"),
                Some(true),
                "{kind}"
            );
        }
    }

    #[test]
    fn ominous_items_and_gusts_round_trip_vanilla_fields() {
        let registry = MobRegistry::vanilla();
        let item = Compound::new()
            .with("id", "minecraft:fire_charge")
            .with("count", 1);
        for (name, mut nbt) in [
            (
                ominous::NAME,
                Compound::new()
                    .with("spawn_item_after_ticks", 101_i64)
                    .with("item", item),
            ),
            (
                projectile::GUST.name,
                Compound::new()
                    .with("acceleration_power", 0.1)
                    .with("HasBeenShot", true)
                    .with("Owner", vec![1_i32, 2, 3, 4]),
            ),
        ] {
            let entry = summoned(name, [0.0, 64.0, 0.0], 17, &mut nbt, &registry).unwrap();
            assert!(!matches!(entry, StoredEntity::Raw(_)), "{name}");
            let saved = entry.into_nbt().unwrap();
            assert_eq!(saved.str("id"), Some(name));
            for (key, value) in nbt.iter() {
                assert_eq!(saved.get(key), Some(value), "{name} {key}");
            }
        }
    }
}

#[cfg(test)]
mod villager_tests {
    use super::*;

    /// A villager as vanilla 26.3 saves one that has traded, gossiped and
    /// claimed a bed, with a memory Glowberry doesn't use.
    fn vanilla_villager() -> Compound {
        let place = |x| {
            Compound::new().with(
                "value",
                Compound::new()
                    .with("dimension", "minecraft:overworld")
                    .with("pos", Tag::int_array(vec![x, 64, -3])),
            )
        };
        let stack = |id: &str, count: i32| Compound::new().with("id", id).with("count", count);
        let offer = Compound::new()
            .with("buy", stack("minecraft:wheat", 20))
            .with("sell", stack("minecraft:emerald", 1))
            .with("uses", 3)
            .with("maxUses", 16)
            .with("specialPrice", -2)
            .with("demand", 5)
            .with("priceMultiplier", 0.05_f32)
            .with("xp", 2);
        Compound::new()
            .with(
                "VillagerData",
                Compound::new()
                    .with("type", "minecraft:taiga")
                    .with("profession", "minecraft:farmer")
                    .with("level", 2),
            )
            .with("VillagerDataFinalized", true)
            .with("Age", 5920)
            .with("CanPickUpLoot", true)
            .with("FoodLevel", 3_i8)
            .with(
                "Gossips",
                vec![Tag::compound(
                    Compound::new()
                        .with("Target", uuid_words(99))
                        .with("Type", "trading")
                        .with("Value", 4),
                )],
            )
            .with("Xp", 12)
            .with("LastRestock", 25_000_i64)
            .with("LastGossipDecay", 24_000_i64)
            .with("RestocksToday", 1)
            .with(
                "Offers",
                Compound::new().with("Recipes", vec![Tag::compound(offer)]),
            )
            .with(
                "Brain",
                Compound::new().with(
                    "memories",
                    Compound::new()
                        .with("minecraft:home", place(5))
                        .with("minecraft:job_site", place(7))
                        .with(
                            "minecraft:last_slept",
                            Compound::new().with("value", 13_000_i64),
                        )
                        .with(
                            "minecraft:golem_detected_recently",
                            Compound::new().with("value", true).with("ttl", 300_i64),
                        ),
                ),
            )
            .with(
                "Inventory",
                vec![
                    Tag::compound(stack("minecraft:bread", 3)),
                    Tag::compound(stack("minecraft:beetroot_seeds", 2)),
                ],
            )
    }

    #[test]
    fn villager_round_trips_vanilla_fields() {
        let registry = MobRegistry::vanilla();
        let mut nbt = vanilla_villager();
        let original = nbt.clone();
        let entry = summoned(
            "minecraft:villager",
            [0.5, 64.0, 0.5],
            7,
            &mut nbt,
            &registry,
        )
        .unwrap();
        let StoredEntity::Mob(mob) = &entry else {
            panic!("villager stayed dormant")
        };
        assert!(mob.extra.is_none(), "unread villager NBT: {:?}", mob.extra);
        let villager = mob.villager().unwrap();
        assert_eq!(villager.profession_name(), "minecraft:farmer");
        assert_eq!(villager.kind_name(), "minecraft:taiga");
        assert_eq!(villager.memories.home.unwrap().pos.x, 5);
        assert_eq!(mob.age, 5920);
        assert_eq!(villager.inventory.food_points(), 12);
        assert_eq!(villager.offers.as_ref().unwrap()[0].cost_a(), 20 + 5 - 2);
        let saved = entry.into_nbt().unwrap();
        for (key, value) in original.iter() {
            assert_eq!(saved.get(key), Some(value), "{key}");
        }
    }

    #[test]
    fn old_glowberry_villager_gains_pickup_but_a_vanilla_override_survives() {
        let registry = MobRegistry::vanilla();
        for legacy in [false, true] {
            let mut nbt = vanilla_villager().with("CanPickUpLoot", false);
            if legacy {
                nbt.insert("InLove", 0_i32);
            }
            let saved = summoned(
                "minecraft:villager",
                [0.5, 64.0, 0.5],
                7,
                &mut nbt,
                &registry,
            )
            .unwrap()
            .into_nbt()
            .unwrap();
            assert_eq!(saved.bool("CanPickUpLoot"), Some(legacy));
            assert!(saved.get("InLove").is_none());
        }
    }

    #[test]
    fn village_template_villager_goes_live() {
        // The data a village template carries, from before vanilla renamed
        // some keys: they stay as they were, and the villager still lives.
        let registry = MobRegistry::vanilla();
        let mut nbt = Compound::new()
            .with(
                "VillagerData",
                Compound::new()
                    .with("profession", "minecraft:none")
                    .with("level", 1)
                    .with("type", "minecraft:desert"),
            )
            .with("Age", -21_359)
            .with("food_level", 0_i8)
            .with("Gossips", Vec::<Tag>::new());
        let entry = summoned(
            "minecraft:villager",
            [0.5, 64.0, 0.5],
            8,
            &mut nbt,
            &registry,
        )
        .unwrap();
        let StoredEntity::Mob(mob) = entry else {
            panic!("villager stayed dormant")
        };
        assert!(mob.age < 0);
        assert_eq!(
            mob.dimensions(),
            [0.49_f32 as f64, 0.98_f32 as f64, 0.63_f32 as f64]
        );
        assert!(mob.villager().unwrap().finalized);
        assert_eq!(mob.extra.as_ref().unwrap().byte("food_level"), Some(0));
    }
}
