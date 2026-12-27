//! Attribute bases from the mob probe's empty-tag summons. Use the registration
//! directly where the simulation already needs the value on the hot path.
use super::*;

impl Mob {
    /// Before saved overrides, equipment, effects and random spawn bonuses.
    /// An absent attribute is distinct from an attribute with a zero base.
    pub(crate) fn default_attribute(&self, name: &str) -> Option<f64> {
        let ty = self.ty;
        let mount = ty.hooks.mount;
        Some(match name {
            "minecraft:max_health" => f64::from(ty.max_health),
            "minecraft:movement_speed" => ty.speed,
            // Nothing without a will looks for anybody.
            "minecraft:follow_range" if ty.hooks.lifeless => return None,
            "minecraft:follow_range" => ty.follow_range,
            "minecraft:knockback_resistance" => ty.hooks.knockback_resistance,
            "minecraft:armor" => ty.hostile.as_ref().map_or(0., |h| f64::from(h.armour)),
            "minecraft:attack_damage" => ty
                .attribute_base(Attribute::AttackDamage)
                .or_else(|| Some(f64::from(ty.hostile.as_ref()?.melee.as_ref()?.damage)))?,
            "minecraft:attack_knockback" => {
                ty.attribute_base(Attribute::AttackKnockback).unwrap_or(0.)
            }
            "minecraft:flying_speed" => ty.attribute_base(Attribute::FlyingSpeed)?,
            "minecraft:camera_distance" => {
                ty.attribute_base(Attribute::CameraDistance).unwrap_or(4.)
            }
            "minecraft:step_height" => self.base_step_height(),
            "minecraft:jump_strength" => mount.map_or(0.42_f32 as f64, mounts::Kind::jump),
            "minecraft:fall_damage_multiplier" => {
                if mount.is_some() {
                    0.5
                } else {
                    1.
                }
            }
            "minecraft:safe_fall_distance" => ty
                .attribute_base(Attribute::SafeFallDistance)
                .unwrap_or(if mount.is_some() { 6. } else { 3. }),
            "minecraft:tempt_range" => ty.attribute_base(Attribute::TemptRange)?,
            "minecraft:spawn_reinforcements" => {
                ty.attribute_base(Attribute::SpawnReinforcements)?
            }
            "minecraft:air_drag_modifier"
            | "minecraft:burning_time"
            | "minecraft:friction_modifier"
            | "minecraft:scale" => 1.,
            "minecraft:below_name_distance" => 10.,
            "minecraft:entity_interaction_range" => 3.,
            "minecraft:gravity" => 0.08,
            "minecraft:name_tag_distance" => 64.,
            "minecraft:armor_toughness"
            | "minecraft:bounciness"
            | "minecraft:explosion_knockback_resistance"
            | "minecraft:max_absorption"
            | "minecraft:movement_efficiency"
            | "minecraft:oxygen_bonus"
            | "minecraft:water_movement_efficiency"
            | "minecraft:waypoint_transmit_range" => 0.,
            _ => return None,
        })
    }

    pub(crate) fn step_height(&self) -> f64 {
        self.attribute("minecraft:step_height", self.base_step_height())
    }

    fn base_step_height(&self) -> f64 {
        if let Some(height) = self.ty.attribute_base(Attribute::StepHeight) {
            return height;
        }
        if let Some(mount) = self.ty.hooks.mount {
            return if mount.camel() { 1.5 } else { 1. };
        }
        self.ty.navigation.step_height()
    }
}

#[test]
fn mob_bases_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_MOB_BASES") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let registry = MobRegistry::vanilla();
    let attributes = StaticRegistry::get("minecraft:attribute").unwrap();
    for name in registry.names() {
        let row = trace
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
            .unwrap_or_else(|| panic!("missing {name}"));
        let mut expected = row
            .split_whitespace()
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap();
                (key, value.parse::<f64>().unwrap())
            })
            .collect::<std::collections::HashMap<_, _>>();
        let Some(saved::StoredEntity::Mob(mob)) =
            saved::summoned(name, [0.; 3], 1, &mut Compound::new(), &registry)
        else {
            panic!("{name}")
        };
        assert_eq!(
            mob.knockback_scale(),
            1. - expected["minecraft:knockback_resistance"],
            "{name}"
        );
        for &key in attributes.entries {
            let base = mob.registered_attribute(key);
            assert_eq!(base, expected.remove(key), "{name} {key}");
        }
        assert!(expected.is_empty(), "{name} {expected:?}");
    }
}
