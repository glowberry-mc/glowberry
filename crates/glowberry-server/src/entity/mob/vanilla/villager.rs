use super::*;
use crate::entity::mob::villager::{self, Villager};
use glowberry_protocol::packets::{
    entity::EntityPose,
    play::{ENTITY_POSE, LIVING_SLEEPING_POS},
};

pub(super) const VILLAGER: MobType = MobType {
    attributes: &[],
    riding: &Riding::DEFAULT,
    translation: "entity.minecraft.villager",
    max_health: 20.0,
    width: 0.6_f32 as f64,
    height: 1.95_f32 as f64,
    eye_height: 1.62_f32 as f64,
    speed: 0.5,
    navigation: &navigation::VILLAGE_GROUND,
    follow_range: 16.0,
    // Villagers walk at half their speed and run from danger at three quarters.
    panic_speed: 0.75,
    tempt_speed: 0.0,
    breeding: None,
    hostile: None,
    natural_spawn: None,
    food: None,
    tempt_item: None,
    tracking_range: 160.0,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &MobSounds {
        ambient: "minecraft:entity.villager.ambient",
        hurt: "minecraft:entity.villager.hurt",
        death: "minecraft:entity.villager.death",
        ..MobSounds::BLOCK
    },
    hooks: MobHooks {
        land_stroll: LandStroll::Roam,
        stroll_interval: 20,
        alert: true,
        route_range: 48.,
        experience: Some(|_, _| 0),
        item_components: &[MobComponent(
            "minecraft:villager/variant",
            "VillagerData",
            |mob| i32::from(mob.villager().unwrap().kind),
            |mob, value| mob.villager_mut().unwrap().inherit_kind(value as u8),
        )],
        tidy: Some(|data, kept| {
            if data.get("VillagerData") == kept.and_then(|old| old.get("VillagerData")) {
                return;
            }
            let Some(job) = data.compound_mut("VillagerData") else {
                data.remove("VillagerData");
                return;
            };
            if let Some(kind) = job.str("type") {
                let full = crate::game::normalise_id(kind);
                if villager::registry_id("minecraft:villager_type", &full).is_none() {
                    data.remove("VillagerData");
                } else if let std::borrow::Cow::Owned(name) = full {
                    job.insert("type", name);
                }
            }
        }),
        data: Some(|| Box::new(Villager::new())),
        pickup_on_spawn: true,
        equipment_pickup: EquipmentPickup::None,
        baby_dimensions: Some([0.49_f32 as f64, 0.98_f32 as f64, 0.63_f32 as f64]),
        stroll_speed: Some(0.5),
        initial_metadata: Some(|mob, values| {
            let villager = mob.villager().expect("villager data");
            values.push((20, EntityData::Bool(villager.finalized)));
        }),
        metadata: Some(|mob, values| {
            let villager = mob.villager().expect("villager data");
            let pose = if villager.sleeping.is_some() {
                EntityPose::Sleeping
            } else {
                EntityPose::Standing
            };
            values.push((ENTITY_POSE, EntityData::Pose(pose)));
            values.push((
                LIVING_SLEEPING_POS,
                EntityData::OptionalBlockPos(villager.sleeping),
            ));
            values.push((18, EntityData::VarInt(i32::from(villager.unhappy))));
            values.push((
                19,
                EntityData::VillagerData {
                    kind: villager.kind,
                    profession: villager.profession,
                    level: villager.level,
                },
            ));
        }),
        tick: Some(|mob, _| {
            let villager = mob.villager_mut().expect("villager data");
            if villager.unhappy > 0 {
                villager.unhappy -= 1;
                mob.sync.dirty = true;
            }
            None
        }),
        read_field: Some(villager::read_field),
        write_fields: Some(villager::write_fields),
        sound: Some(|mob, sound| match sound {
            MobSound::Ambient if mob.villager().is_some_and(|v| v.customer.is_some()) => {
                "minecraft:entity.villager.trade"
            }
            _ => mob.ty.sounds.get(sound),
        }),
        is_sleeping: Some(|mob| mob.villager().is_some_and(|v| v.sleeping.is_some())),
        ..MobHooks::DEFAULT
    },
};
