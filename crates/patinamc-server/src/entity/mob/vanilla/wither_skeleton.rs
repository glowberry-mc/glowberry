use std::sync::{Arc, OnceLock};

use super::*;
use crate::loot::farm_stack;
use hostile::{Despawn, Hostile, Melee, PlayerTargeting};

const WITHER: &str = "minecraft:wither";

pub(super) static WITHER_SKELETON: MobType = MobType {
    translation: "entity.minecraft.wither_skeleton",
    max_health: 20.0,
    width: 0.7_f32 as f64,
    height: 2.4_f32 as f64,
    eye_height: 2.1_f32 as f64,
    speed: 0.25,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 5,
            unseen_updates: 30,
            disguise: Some("minecraft:wither_skeleton_skull"),
        },
        despawn: Despawn::MONSTER,
        // The bare-hand damage of any monster. Spawning raises it to 4 in the
        // saved attributes, and the stone sword adds its own 4 on top.
        melee: Some(Melee {
            damage: 2.0,
            speed: 1.2,
            interval: 20,
            reach: 0.828_285_648_512_600_4,
            raise_arms_after: 5,
        }),
        ranged: None,
        burns_in_daylight: false,
        water_breathing: false,
        baby: None,
        armour: 0.0,
        experience: 5,
        loot: None,
    }),
    natural_spawn: None,
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    loot: None,
    sounds: &sounds!("wither_skeleton"),
    hooks: MobHooks {
        summoned: Some(|mob, nbt, _| {
            if !nbt.contains("equipment") {
                arm(mob);
            }
        }),
        generated: Some(|mob, _, _| arm(mob)),
        fire_immune: true,
        drops: Some(drops),
        hit_effect: Some((WITHER, 200)),
        immune_effects: &[WITHER],
        ..MobHooks::DEFAULT
    },
};

/// What a spawning wither skeleton gets: a stone sword and an attack damage
/// of 4, saved the way vanilla's attribute list is. Its follow range bonus,
/// if it has one, moves into that list too.
pub fn arm(mob: &mut Mob) {
    static DEFAULT: OnceLock<Arc<Compound>> = OnceLock::new();
    let default = DEFAULT.get_or_init(|| {
        Arc::new(
            Compound::new()
                .with(
                    "equipment",
                    Compound::new().with(
                        "mainhand",
                        Compound::new()
                            .with("id", "minecraft:stone_sword")
                            .with("count", 1_i32),
                    ),
                )
                .with(
                    "attributes",
                    vec![Tag::compound(
                        Compound::new()
                            .with("id", "minecraft:attack_damage")
                            .with("base", 4.0),
                    )],
                ),
        )
    });
    let follow = mob
        .follow_bonus
        .is_finite()
        .then(|| saved::follow_entry(mob.ty.follow_range, mob.follow_bonus));
    if follow.is_some() {
        mob.follow_bonus = f64::NAN;
    }
    let extra = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    extra.insert("equipment", default.get("equipment").unwrap().clone());
    // Keep any attributes that are already saved, replacing only the damage.
    let mut attributes: Vec<Tag> = extra
        .list("attributes")
        .map(<[Tag]>::to_vec)
        .unwrap_or_default();
    attributes.retain(|entry| {
        entry.as_compound().and_then(|entry| entry.str("id")) != Some("minecraft:attack_damage")
    });
    attributes.extend(follow);
    attributes.extend(default.list("attributes").unwrap().iter().cloned());
    extra.insert("attributes", attributes);
}

/// Coal (as often nothing as a lump), bones, and rarely its skull when a
/// player killed it. Looting adds up to one per level to each count.
fn drops(mob: &Mob, looting: u8, rng: &mut Rng) -> SmallVec<[ItemStack; 4]> {
    let bonus = |rng: &mut Rng| (rng.next_f32() * f32::from(looting)).round() as i32;
    let mut stacks = SmallVec::new();
    let coal = rng.between(-1, 1) as i32 + bonus(rng);
    stacks.push(farm_stack("coal", coal));
    let bones = rng.between(0, 2) as i32 + bonus(rng);
    stacks.push(farm_stack("bone", bones));
    if mob.player_damage_ticks > 0 {
        let chance = if looting == 0 {
            0.025
        } else {
            0.035 + f32::from(looting - 1) * 0.01
        };
        if rng.next_f32() < chance {
            stacks.push(farm_stack("wither_skeleton_skull", 1));
        }
    }
    stacks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::mob::test_type;

    #[test]
    fn spawns_with_a_stone_sword_and_four_attack_damage() {
        let mut mob = Mob::new(test_type("minecraft:wither_skeleton"), 1, [0.0; 3]);
        mob.follow_bonus = 0.02;
        arm(&mut mob);
        assert_eq!(
            mob.equipment("mainhand").item().name(),
            "minecraft:stone_sword"
        );
        assert_eq!(mob.attribute("minecraft:attack_damage", 2.0), 4.0);
        // The follow range bonus travels in the same attribute list, as it saves.
        assert!(mob.follow_bonus.is_nan());
        let saved = saved::StoredEntity::Mob(mob).into_nbt().unwrap();
        let ids: Vec<_> = saved
            .list("attributes")
            .unwrap()
            .iter()
            .filter_map(|entry| entry.as_compound()?.str("id"))
            .collect();
        assert_eq!(ids, ["minecraft:follow_range", "minecraft:attack_damage"]);
    }

    #[test]
    fn skull_needs_a_player_and_coal_is_never_negative() {
        let mut mob = Mob::new(test_type("minecraft:wither_skeleton"), 1, [0.0; 3]);
        let mut rng = Rng::seeded(7);
        let mut skulls = 0;
        for _ in 0..4000 {
            mob.player_damage_ticks = 0;
            assert!(
                drops(&mob, 0, &mut rng)
                    .iter()
                    .all(|stack| stack.item().name() != "minecraft:wither_skeleton_skull")
            );
            mob.player_damage_ticks = 100;
            let stacks = drops(&mob, 0, &mut rng);
            assert!(stacks.iter().all(|stack| stack.count() >= 0));
            skulls += stacks
                .iter()
                .filter(|stack| stack.item().name() == "minecraft:wither_skeleton_skull")
                .count();
        }
        // 2.5 per cent of 4000 is 100.
        assert!((60..=140).contains(&skulls), "{skulls} skulls");
    }
}
