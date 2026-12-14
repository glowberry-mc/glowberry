//! Bucket data has its own allowlist. In particular an item cannot supply
//! an entity id, UUID, position or passenger tree.

use super::*;
use glowberry_protocol::item::{
    Component, ComponentPatch, ComponentType, ComponentValue, CompoundData,
};

const BUCKETS: [(Species, &str, &str); 6] = [
    (Cod, "minecraft:cod_bucket", "minecraft:cod"),
    (Salmon, "minecraft:salmon_bucket", "minecraft:salmon"),
    (
        Tropical,
        "minecraft:tropical_fish_bucket",
        "minecraft:tropical_fish",
    ),
    (
        Puffer,
        "minecraft:pufferfish_bucket",
        "minecraft:pufferfish",
    ),
    (Axolotl, "minecraft:axolotl_bucket", "minecraft:axolotl"),
    (Tadpole, "minecraft:tadpole_bucket", "minecraft:tadpole"),
];

impl Species {
    pub fn in_bucket(item: ItemId) -> Option<Self> {
        BUCKETS
            .iter()
            .find(|(_, name, _)| *name == item.name())
            .map(|entry| entry.0)
    }

    pub fn fill_sound(self) -> &'static str {
        match self {
            Axolotl => "minecraft:item.bucket.fill_axolotl",
            Tadpole => "minecraft:item.bucket.fill_tadpole",
            _ => "minecraft:item.bucket.fill_fish",
        }
    }

    pub fn empty_sound(self) -> &'static str {
        match self {
            Axolotl => "minecraft:item.bucket.empty_axolotl",
            Tadpole => "minecraft:item.bucket.empty_tadpole",
            _ => "minecraft:item.bucket.empty_fish",
        }
    }
}

pub fn catch(mob: &Mob) -> Option<ItemStack> {
    let kind = mob.ty.hooks.swimmer?;
    let (_, item, _) = BUCKETS.iter().find(|entry| entry.0 == kind)?;
    let mut data = Compound::new().with("Health", mob.health);
    for (name, enabled) in [
        ("NoAI", mob.no_ai),
        ("Silent", mob.flags.silent()),
        ("NoGravity", mob.flags.no_gravity()),
        ("Invulnerable", mob.flags.invulnerable()),
        (
            "Glowing",
            mob.extra.as_ref().and_then(|v| v.bool("Glowing")) == Some(true),
        ),
    ] {
        if enabled {
            data.insert(name, true);
        }
    }
    if matches!(kind, Axolotl | Tadpole) {
        data.insert("Age", mob.age);
        data.insert("AgeLocked", mob.flags.age_locked());
    }
    if kind == Axolotl && hunting_delay(mob) != 0 {
        data.insert("HuntingCooldown", i64::from(hunting_delay(mob)));
    }
    let mut changes = SmallVec::<[_; 5]>::new();
    let mut add =
        |name, component| changes.push((ComponentType::from_name(name).unwrap(), Some(component)));
    if let Some(name) = mob.extra.as_ref().and_then(|v| v.get("CustomName")) {
        add("minecraft:custom_name", Component::Text(name.clone()));
    }
    add(
        "minecraft:bucket_entity_data",
        Component::CustomData(CompoundData::new(data)),
    );
    let mut field = |name, value| add(name, Component::Other(ComponentValue::VarInt(value)));
    match kind {
        Tropical => {
            let packed = pattern(mob);
            field("minecraft:tropical_fish/pattern", packed & 0xffff);
            field("minecraft:tropical_fish/base_color", (packed >> 16) & 15);
            field("minecraft:tropical_fish/pattern_color", (packed >> 24) & 15);
        }
        Salmon => field("minecraft:salmon/size", i32::from(mob.state[1])),
        Axolotl => field("minecraft:axolotl/variant", i32::from(mob.variant)),
        _ => {}
    }
    Some(ItemStack::new(
        ItemId::from_name(item)?,
        1,
        ComponentPatch::from_changes(changes).ok()?,
    ))
}

pub fn release(stack: &ItemStack, at: BlockPos, mobs: &MobRegistry, rng: &mut Rng) -> Option<Mob> {
    let (_, _, name) = BUCKETS
        .iter()
        .find(|entry| entry.1 == stack.item().name())?;
    let ty = mobs.get(EntityTypeId::from_name(name)?)?;
    let pos = [
        f64::from(at.x) + 0.5,
        f64::from(at.y),
        f64::from(at.z) + 0.5,
    ];
    let mut mob = Mob::new(ty, crate::host::uuid().as_u128(), pos);
    let kind = mob.ty.hooks.swimmer?;
    initialise(&mut mob, rng);
    mob.state[0] = 1;
    mob.yaw = rng.next_f32() * 360.0;
    mob.head_yaw = mob.yaw;
    let component = |name| stack.patch()?.get(ComponentType::from_name(name)?)?;
    let field = |name, default| match component(name) {
        Some(Component::Other(ComponentValue::VarInt(value))) => *value,
        _ => default,
    };
    match kind {
        Salmon => mob.state[1] = field("minecraft:salmon/size", 1).clamp(0, 2) as u8,
        Tropical => {
            let default = pattern(&mob);
            let shape = field("minecraft:tropical_fish/pattern", default & 0xffff);
            let base = field("minecraft:tropical_fish/base_color", default >> 16 & 15);
            let spots = field("minecraft:tropical_fish/pattern_color", default >> 24 & 15);
            if matches!(shape & 255, 0 | 1) && (0..6).contains(&(shape >> 8)) {
                set_pattern(&mut mob, shape | (base & 15) << 16 | (spots & 15) << 24);
            }
        }
        Axolotl => {
            mob.variant =
                field("minecraft:axolotl/variant", i32::from(mob.variant)).clamp(0, 4) as u8
        }
        _ => {}
    }
    let mut extra = Compound::new();
    if let Some(Component::Text(name)) = component("minecraft:custom_name") {
        extra.insert("CustomName", name.clone());
    }
    if let Some(Component::CustomData(data)) = component("minecraft:bucket_entity_data") {
        let data = data.as_compound();
        mob.no_ai = data.bool("NoAI").unwrap_or(false);
        mob.flags = MobFlags::new(
            data.bool("Invulnerable").unwrap_or(false),
            data.bool("Silent").unwrap_or(false),
        );
        mob.flags.load(data);
        if data.bool("Glowing") == Some(true) {
            extra.insert("Glowing", true);
        }
        if let Some(health) = data.float("Health").filter(|v| v.is_finite()) {
            mob.health = health.clamp(0.0, mob.ty.max_health);
        }
        if matches!(kind, Axolotl | Tadpole) {
            mob.age = data.int("Age").unwrap_or_default();
        }
        if kind == Axolotl {
            set_hunting_delay(
                &mut mob,
                data.long("HuntingCooldown")
                    .unwrap_or(0)
                    .clamp(0, i64::from(HUNTING_DELAY)) as u16,
            );
        }
    }
    if !extra.is_empty() {
        mob.extra = Some(Arc::new(extra));
    }
    Some(mob)
}
