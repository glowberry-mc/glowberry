//! Strider state and the rules shared by its spawn, movement and interactions.

use super::*;
use crate::entity::physics;

pub const NAME: &str = "minecraft:strider";
const SADDLE: &str = "minecraft:saddle";
const SPEED: f64 = 0.175_f32 as f64;

pub(super) static STRIDER: MobType = MobType {
    translation: "entity.minecraft.strider",
    max_health: 20.0,
    width: 0.9_f32 as f64,
    height: 1.7_f32 as f64,
    eye_height: (1.7_f32 * 0.85) as f64,
    speed: SPEED,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.0,
    panic_speed: 1.65,
    tempt_speed: 1.4,
    breeding: Some(Breeding {
        baby_width: 0.45_f32 as f64,
        baby_height: 0.85_f32 as f64,
        baby_eye_height: 0.4375,
        follow_speed: 1.0,
        offspring: inherit_appearance,
        eating_sound: Some(|_| "minecraft:entity.strider.eat"),
    }),
    hostile: None,
    natural_spawn: Some(NaturalSpawn::LavaCreature),
    food: Some("minecraft:strider_food"),
    tempt_item: Some("minecraft:warped_fungus_on_a_stick"),
    tracking_range: 160.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    loot: None,
    sounds: &sounds!("strider"),
    hooks: MobHooks {
        lava_walker: true,
        fire_immune: true,
        water_sensitive: true,
        speed_bonus: Some(|mob| {
            if cold(mob) {
                -SPEED * f64::from(0.34_f32)
            } else {
                0.0
            }
        }),
        metadata: Some(|mob, values| values.push((19, EntityData::Bool(cold(mob))))),
        sound: Some(|mob, action| {
            if matches!(action, MobSound::Step) && !cold(mob) {
                "minecraft:entity.strider.step_lava"
            } else {
                mob.ty.sounds.get(action)
            }
        }),
        drops: Some(|_, looting, rng| {
            let count =
                2 + rng.below(4) as i32 + (rng.next_f32() * f32::from(looting)).round() as i32;
            smallvec::smallvec![farm_stack("string", count)]
        }),
        ..MobHooks::DEFAULT
    },
};

fn cold(mob: &Mob) -> bool {
    mob.state[0] != 0
}

pub fn update_temperature(mob: &mut Mob, terrain: &dyn physics::Terrain) {
    if mob.no_ai {
        return;
    }
    let [x, y, z] = mob.pos;
    let warm = [y, y - 0.2].into_iter().any(|y| {
        let state = terrain.block(block_at([x, y, z]));
        physics::is_lava(state)
            || tag("minecraft:block", "minecraft:strider_warm_blocks")
                .is_some_and(|blocks| blocks.binary_search(&u32::from(state.block().0)).is_ok())
    });
    let chilled = !warm;
    mob.sync.dirty |= cold(mob) != chilled;
    mob.state[0] = u8::from(chilled);
}

/// Whether the column above `at` lets a strider spawn there. Vanilla goes up
/// from the block over `at`, past any lava (source or flowing, however tall),
/// and wants air next: cave and void air count, water, fire, plants, glass and
/// every other block don't. The top of the world counts as air. `at` itself
/// isn't looked at here, so natural spawning checks it is lava separately.
/// `highest_y` is the highest block y of the dimension.
pub fn has_open_column(terrain: &dyn physics::Terrain, at: BlockPos, highest_y: i32) -> bool {
    (at.y + 1..=highest_y)
        .map(|y| terrain.block(BlockPos::new(at.x, y, at.z)))
        .find(|state| !physics::is_lava(*state))
        .is_none_or(|state| state.data().is_air())
}

pub fn put_on_saddle(mob: &mut Mob, stack: &ItemStack) -> Option<ItemStack> {
    if mob.type_id.name() != NAME
        || mob.age < 0
        || stack.item().name() != SADDLE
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Shore;

    impl physics::Terrain for Shore {
        fn block(&self, pos: BlockPos) -> BlockState {
            match (pos.y, pos.x) {
                (130, _) => block::STONE,
                (131, 5..=8) => block::LAVA,
                _ => block::AIR,
            }
        }
    }

    #[test]
    fn strider_lava_surface_and_cold_speed_match_the_vanilla_probe() {
        let ty = MobRegistry::vanilla()
            .get(EntityTypeId::from_name(NAME).unwrap())
            .unwrap();
        let mut warm = Mob::new(ty, 1, [7.5, 132.0, 8.5]);
        let mut cold_mob = Mob::new(ty, 2, [10.5, 131.0, 8.5]);
        let mut rng = Rng::seeded(1);
        for (expected_y, on_ground) in [
            (132.0, false),
            (131.92160, false),
            (131.76637, true),
            (131.53584, true),
            (131.5, true),
            (131.5, true),
        ] {
            update_temperature(&mut warm, &Shore);
            update_temperature(&mut cold_mob, &Shore);
            warm.tick(&Shore, None, None, &mut rng);
            cold_mob.tick(&Shore, None, None, &mut rng);
            assert!((warm.pos[1] - expected_y).abs() < 0.00001);
            assert_eq!(warm.on_ground, on_ground);
            assert!(!cold(&warm));
            assert!(cold(&cold_mob));
            assert!((warm.speed() - 0.175).abs() < 0.00001);
            assert!((cold_mob.speed() - 0.1155).abs() < 0.00001);
        }
        let saddle = farm_stack("saddle", 1);
        assert!(put_on_saddle(&mut warm, &saddle).is_some());
        assert!(put_on_saddle(&mut warm, &saddle).is_none());
        assert!(
            crate::loot::mob_equipment_drops(&warm, 0.0, &mut rng)
                .iter()
                .any(|stack| stack.item().name() == SADDLE)
        );
    }
}
