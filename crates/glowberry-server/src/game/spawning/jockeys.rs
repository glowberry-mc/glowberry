//! Jockey selection and attachment for natural groups.
use super::{BABY_AGE, CarverRandom, FeatureRandom, Mob, SpawnWorld};
use crate::entity::{
    Slot,
    mob::nether,
    riding::{Jockey, MountedGroup, put_on_saddle},
};
use glowberry_data::EntityTypeId;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Partner {
    Chicken,
    NearbyChicken,
    Zombie,
    Skeleton,
    Strider,
    Piglin,
}

pub(super) fn roll(
    kind: Option<Jockey>,
    baby: bool,
    random: &mut glowberry_features::random::Random<impl glowberry_features::random::Bits>,
) -> Option<Partner> {
    match kind? {
        Jockey::ZombieHorse => Some(Partner::Zombie),
        Jockey::BabyZombie
        | Jockey::Group(MountedGroup {
            baby_chicken_jockey: true,
            ..
        }) if baby => {
            if random.next_f32() < 0.05 {
                Some(Partner::NearbyChicken)
            } else if random.next_f32() < 0.05 {
                Some(Partner::Chicken)
            } else {
                None
            }
        }
        Jockey::Spider if random.below(100) == 0 => Some(Partner::Skeleton),
        Jockey::Strider if !baby => {
            if random.below(30) == 0 {
                Some(Partner::Piglin)
            } else if random.below(10) == 0 {
                Some(Partner::Strider)
            } else {
                None
            }
        }
        _ => None,
    }
}

impl SpawnWorld<'_> {
    pub(super) fn mounted_group(
        &mut self,
        rider: Slot,
        biome: u16,
        random: &mut FeatureRandom,
        group: &MountedGroup,
        level: &mut CarverRandom,
    ) {
        let registry = self.terrain.mob_registry();
        let mob = self.entities.mob(rider);
        let (pos, yaw) = (mob.pos, mob.yaw);
        let mut spawn = |name: &str| {
            let ty = registry.get(EntityTypeId::from_name(name)?)?;
            let mut other = Mob::new(ty, crate::host::uuid().as_u128(), pos);
            other.id = *self.next_id;
            *self.next_id += 1;
            other.yaw = yaw;
            other.head_yaw = yaw;
            super::setup::Group::default().prepare(
                self.terrain,
                &mut other,
                biome,
                0,
                level,
                random,
            );
            Some(self.entities.add_mob(other, registry))
        };
        let Some(mount) = spawn(group.mount) else {
            return;
        };
        let passenger = group.passenger.and_then(spawn);
        if let Some(equip) = group.equip {
            equip(self.entities.mob_mut(rider));
        }
        let mob = self.entities.mob_mut(rider);
        mob.flags.set_breaks_doors(false);
        // A baby may already be riding a chicken when the group forms.
        if mob.vehicle != 0 {
            let id = mob.id;
            self.entities.unlink_rider(id);
        }
        self.entities.mount(mount, rider);
        if let Some(passenger) = passenger {
            self.entities.mount(mount, passenger);
        }
    }

    pub(super) fn attach(
        &mut self,
        slot: Slot,
        biome: u16,
        random: &mut FeatureRandom,
        partner: Partner,
        level: &mut CarverRandom,
    ) {
        let mob = self.entities.mob(slot);
        if partner == Partner::NearbyChicken {
            let mut area = mob.bbox();
            for (i, d) in [5., 3., 5.].into_iter().enumerate() {
                area.min[i] -= d;
                area.max[i] += d;
            }
            let mut found = None;
            self.entities.visit_sections(&area, |other| {
                if !other.is_mob() || found.is_some() {
                    return;
                }
                let chicken = self.entities.mob(other);
                if chicken.type_id.name() == "minecraft:chicken"
                    && chicken.health > 0.
                    && chicken.vehicle == 0
                    && self.entities.links.riders(chicken.id).next().is_none()
                    && crate::entity::intersects(&area, &chicken.bbox())
                {
                    found = Some(other);
                }
            });
            if let Some(chicken) = found {
                self.entities.mob_mut(chicken).state[4] = 1;
                self.entities.mount(chicken, slot);
            }
            return;
        }
        let name = match partner {
            Partner::Chicken | Partner::NearbyChicken => "minecraft:chicken",
            Partner::Skeleton => "minecraft:skeleton",
            Partner::Zombie => "minecraft:zombie",
            Partner::Strider => "minecraft:strider",
            Partner::Piglin => nether::ZOMBIFIED,
        };
        let registry = self.terrain.mob_registry();
        let Some(ty) = registry.get(EntityTypeId::from_name(name).unwrap()) else {
            return;
        };
        if !ty.can_hatch(self.terrain.difficulty()) {
            return;
        }
        let mut other = Mob::new(ty, crate::host::uuid().as_u128(), mob.pos);
        other.id = *self.next_id;
        *self.next_id += 1;
        other.yaw = mob.yaw;
        other.head_yaw = mob.yaw;
        if partner == Partner::Strider {
            other.roll_spawn_traits(level);
        } else {
            if partner == Partner::Piglin {
                level.next_f32();
            }
            super::setup::Group::default().prepare(
                self.terrain,
                &mut other,
                biome,
                u8::from(partner == Partner::Piglin),
                level,
                random,
            );
        }
        match partner {
            Partner::Chicken => other.state[4] = 1,
            Partner::Strider => other.set_age(BABY_AGE),
            Partner::Piglin => {
                static STICK: OnceLock<Arc<glowberry_nbt::Compound>> = OnceLock::new();
                nether::equip_mainhand(&mut other, &STICK, "minecraft:warped_fungus_on_a_stick");
                put_on_saddle(
                    self.entities.mob_mut(slot),
                    &crate::loot::farm_stack("saddle", 1),
                );
            }
            _ => {}
        }
        let extra = self.entities.add_mob(other, registry);
        if partner == Partner::Chicken {
            self.entities.mount(extra, slot);
        } else {
            self.entities.mount(slot, extra);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jockey(kind: &str) -> Option<Jockey> {
        Mob::new(crate::entity::mob::test_type(kind), 1, [0.; 3])
            .ty
            .riding
            .jockey
    }

    #[test]
    fn a_husk_changes_from_its_chicken_to_the_group_mount() {
        use crate::game::entity_chunks::tests::{TestWorld, open_game};
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        let pos = [8.5, -60., 8.5];
        let husk = game
            .summon(
                "minecraft:husk",
                pos,
                glowberry_nbt::Compound::new().with("IsBaby", true),
            )
            .unwrap();
        let chicken = game
            .summon("minecraft:chicken", pos, Default::default())
            .unwrap();
        game.entities.mount(chicken, husk);
        let Some(Jockey::Group(group)) = jockey("minecraft:husk") else {
            unreachable!()
        };
        let mut world = SpawnWorld {
            terrain: &game.world,
            entities: &mut game.entities,
            next_id: &mut game.next_entity_id,
            entity_chunks: &game.entity_chunks,
        };
        world.mounted_group(
            husk,
            0,
            &mut FeatureRandom::new(1),
            group,
            &mut CarverRandom::new(1),
        );
        let entities = &game.entities;
        let camel = entities.mob(entities.root(husk));
        assert_eq!(camel.type_id.name(), "minecraft:camel_husk");
        assert_eq!(entities.links.riders(entities.mob(chicken).id).count(), 0);
        assert_eq!(
            entities.links.riders(camel.id).next(),
            Some(entities.mob(husk).id)
        );
        assert_eq!(entities.links.riders(camel.id).count(), 2);
    }

    #[test]
    fn natural_jockeys_install_both_mobs_with_their_equipment() {
        use crate::game::entity_chunks::tests::{TestWorld, open_game};
        use glowberry_nbt::Compound;
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        for (index, (kind, partner, mount, passenger)) in [
            (
                "minecraft:zombie",
                Partner::Chicken,
                "minecraft:chicken",
                "minecraft:zombie",
            ),
            (
                "minecraft:spider",
                Partner::Skeleton,
                "minecraft:spider",
                "minecraft:skeleton",
            ),
            (
                "minecraft:strider",
                Partner::Strider,
                "minecraft:strider",
                "minecraft:strider",
            ),
            (
                "minecraft:strider",
                Partner::Piglin,
                "minecraft:strider",
                nether::ZOMBIFIED,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let baby = partner == Partner::Chicken;
            let seed = (0..10000)
                .find(|&seed| {
                    roll(jockey(kind), baby, &mut FeatureRandom::new(seed)) == Some(partner)
                })
                .unwrap();
            let pos = [8.5, -60., 4.5 + index as f64];
            let slot = game
                .summon(kind, pos, Compound::new().with("IsBaby", baby))
                .unwrap();
            let mut world = SpawnWorld {
                terrain: &game.world,
                entities: &mut game.entities,
                next_id: &mut game.next_entity_id,
                entity_chunks: &game.entity_chunks,
            };
            world.attach(
                slot,
                0,
                &mut FeatureRandom::new(seed),
                partner,
                &mut CarverRandom::new(seed),
            );
            let root = game.entities.root(slot);
            let vehicle = game.entities.mob(root);
            let id = game.entities.links.riders(vehicle.id).next().unwrap();
            let rider = game.entities.mob(game.entities.by_id(id).unwrap());
            assert_eq!(
                (vehicle.type_id.name(), rider.type_id.name()),
                (mount, passenger)
            );
            assert_eq!(rider.vehicle, vehicle.id);
            match partner {
                Partner::Chicken => assert!(rider.age < 0 && vehicle.state[4] != 0),
                Partner::Skeleton => {
                    assert_eq!(rider.equipment("mainhand").item().name(), "minecraft:bow")
                }
                Partner::Strider => assert!(rider.age < 0),
                Partner::Piglin => {
                    assert_eq!(
                        rider.equipment("mainhand").item().name(),
                        "minecraft:warped_fungus_on_a_stick"
                    );
                    assert_eq!(
                        vehicle.equipment("saddle").item().name(),
                        "minecraft:saddle"
                    );
                }
                Partner::Zombie | Partner::NearbyChicken => unreachable!(),
            }
        }
        game.world.shutdown();
    }

    #[test]
    fn jockey_rates_match_vanilla() {
        let Some(path) = std::env::var_os("GLOWBERRY_JOCKEY_TRACE") else {
            return;
        };
        let mut random = FeatureRandom::new(42);
        let mut rows = 0;
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [
                "jockey",
                kind,
                count,
                babies,
                chicken,
                skeleton,
                strider,
                piglin,
            ] = fields[..]
            else {
                panic!("{line}");
            };
            let samples = count.parse::<usize>().unwrap();
            let young = babies.parse::<usize>().unwrap();
            let mut observed = [0.; 4];
            let rule = jockey(kind);
            for i in 0..samples {
                match roll(rule, i < young, &mut random) {
                    Some(Partner::Chicken) => observed[0] += 1.,
                    Some(Partner::Skeleton) => observed[1] += 1.,
                    Some(Partner::Strider) => observed[2] += 1.,
                    Some(Partner::Piglin) => observed[3] += 1.,
                    _ => {}
                }
            }
            for (got, value) in observed
                .into_iter()
                .zip([chicken, skeleton, strider, piglin])
            {
                let expected = value.parse::<f64>().unwrap();
                // Two independent samples, with the measured number of baby
                // zombies as the population eligible to ride a chicken.
                assert!(
                    (got - expected).abs() <= 5. * (expected + got).sqrt(),
                    "{kind}: {got} vs {expected}"
                );
            }
            rows += 1;
        }
        assert_eq!(rows, 5);
    }
}
