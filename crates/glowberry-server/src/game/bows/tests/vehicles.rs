use super::*;
use crate::entity::{BOATS, ITEMS};

const BODY: [f64; 3] = [8.5, 100., 8.5];

fn shot(game: &mut Game, kind: &str, speed: f64) -> Slot {
    let start = [8.5, 100.2, 7.8 - speed * 0.5];
    let slot = game
        .summon(&format!("minecraft:{kind}"), start, Compound::new())
        .unwrap();
    game.entities.arrow_mut(slot).velocity = [0., 0., speed];
    slot
}

fn damage(game: &Game, slot: Slot) -> f32 {
    if slot.pool() == BOATS {
        game.entities.boat(slot).hurt
    } else {
        game.entities.cart(slot).hurt
    }
}

#[test]
fn vehicle_shots_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_VEHICLE_SHOTS") else {
        return;
    };
    let (_dir, mut game) = fixture();
    let mut baseline = 0;
    for row in fs::read_to_string(path).unwrap().lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        if f.len() < 12
            || !matches!(f[1], "arrow" | "spectral_arrow" | "trident")
            || !matches!(
                f[2],
                "normal"
                    | "speed"
                    | "creative"
                    | "both"
                    | "immune"
                    | "flame"
                    | "flameBow"
                    | "immuneFlame"
                    | "power"
                    | "punch"
                    | "pierce"
                    | "cargo"
                    | "dispenser"
                    | "impaling"
                    | "mob"
                    | "loyalty"
                    | "save"
            )
        {
            continue;
        }
        if f[0] == "tnt_minecart" && f[2] != "normal" {
            continue;
        }
        if f[2] == "normal" {
            baseline += 1;
        }
        game.entities.remove_where(|_, _| true);
        let tag = Compound::new().with(
            "Invulnerable",
            matches!(f[2], "both" | "immune" | "immuneFlame"),
        );
        let vehicle = game
            .summon(&format!("minecraft:{}", f[0]), BODY, tag)
            .unwrap();
        if f[2] == "cargo" {
            game.entities.cargo_mut(vehicle).slots_mut()[0] =
                ItemStack::new(ItemId::from_name("minecraft:apple").unwrap(), 3, None);
        }
        let slot = shot(&mut game, f[1], f[3].parse().unwrap());
        game.players[0].game_mode = if matches!(f[2], "creative" | "both") {
            GameMode::Creative
        } else {
            GameMode::Survival
        };
        let owner = match f[2] {
            "mob" => {
                let mob = game
                    .summon("minecraft:skeleton", START, Compound::new())
                    .unwrap();
                game.entities.mob(mob).uuid.as_u128()
            }
            "normal" | "dispenser" => 0,
            _ => game.players[0].uuid.as_u128(),
        };
        let arrow = game.entities.arrow_mut(slot);
        arrow.owner = owner;
        match f[2] {
            "pierce" => arrow.pierce = 1,
            "flame" | "flameBow" | "immuneFlame" => arrow.fire = 100,
            "power" | "punch" => arrow.weapon = enchanted("bow", f[2], 1),
            "impaling" | "loyalty" if f[1] == "trident" => {
                arrow.stack = enchanted("trident", f[2], 1);
                arrow.kind = Kind::trident(&arrow.stack, false);
            }
            _ => {}
        }
        game.tick_arrow(slot);
        assert_eq!(
            damage(&game, vehicle),
            f[4].parse::<f32>().unwrap(),
            "{row}"
        );
        assert_eq!(game.entities.removed(vehicle), f[5] == "true", "{row}");
        let arrow = game.entities.arrow(slot);
        assert_eq!(arrow.removed, f[6] == "true", "{row}");
        close(arrow.pos[2], f[7]);
        close(arrow.velocity[2], f[8]);
        assert_eq!(
            game.entities.cargo(vehicle).saved.fire.max(0),
            f[9].parse::<i16>().unwrap(),
            "{row}"
        );
        let mut drops = game
            .entities
            .all_slots()
            .filter(|s| s.pool() == ITEMS)
            .map(|s| {
                let stack = &game.entities.item(s).stack;
                format!("{} {}", stack.count(), stack.item().name())
            })
            .collect::<Vec<_>>();
        drops.sort();
        let mut expected = row
            .split_once('[')
            .unwrap()
            .1
            .trim_end_matches(']')
            .split(", ")
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        expected.sort();
        assert_eq!(drops, expected, "{row}");
        if f[2] == "loyalty" && f[1] == "trident" {
            game.tick_arrow(slot);
            assert!(game.entities.arrow(slot).kind.returning());
        }
    }
    assert_eq!(baseline, 87);
    game.shutdown();
}

#[test]
fn repeated_arrows_break_vehicles_but_damage_is_not_saved() {
    for kind in ["minecraft:oak_boat", "minecraft:minecart"] {
        let (dir, mut game) = fixture();
        let vehicle = game.summon(kind, BODY, Compound::new()).unwrap();
        let arrow = shot(&mut game, "arrow", 1.);
        game.tick_arrow(arrow);
        assert_eq!(damage(&game, vehicle), 20.);
        let packets = if vehicle.pool() == BOATS {
            crate::game::boats::pairing(game.entities.boat(vehicle)).into_vec()
        } else {
            crate::game::carts::pairing(game.entities.cart(vehicle)).into_vec()
        };
        let mut packet = Reader::new(&packets[1]);
        assert_eq!(packet.varint().unwrap(), ids::SET_ENTITY_DATA);
        assert_eq!(packet.varint().unwrap(), game.entities.identity(vehicle).0);
        // Wobble time, direction and accumulated damage for a late viewer.
        for (key, value) in [(8, 10), (9, -1)] {
            assert_eq!(packet.u8().unwrap(), key);
            assert_eq!(packet.varint().unwrap(), 1);
            assert_eq!(packet.varint().unwrap(), value);
        }
        assert_eq!(packet.u8().unwrap(), 10);
        assert_eq!(packet.varint().unwrap(), 3);
        assert_eq!(packet.f32().unwrap(), 20.);
        game.sweep_entities();
        game.shutdown();
        let mut game = open_game(&dir.0);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        let vehicle = game.entities.at(0);
        assert_eq!(damage(&game, vehicle), 0.);
        for expected in [20., 39., 58.] {
            let arrow = shot(&mut game, "arrow", 1.);
            game.tick_arrow(arrow);
            assert_eq!(damage(&game, vehicle), expected);
            assert_eq!(game.entities.removed(vehicle), expected > 40.);
            if expected < 40. {
                if vehicle.pool() == BOATS {
                    game.tick_boat(vehicle);
                } else {
                    game.tick_cart(vehicle);
                }
            }
        }
        game.shutdown();
    }
}

#[test]
fn burning_arrow_and_tnt_cart() {
    for (enabled, immune) in [(true, false), (true, true), (false, false)] {
        let (_dir, mut game) = fixture();
        crate::game::commands::console(&mut game, &format!("gamerule tnt_explodes {enabled}"));
        let cart = game
            .summon(
                "minecraft:tnt_minecart",
                BODY,
                Compound::new().with("Invulnerable", immune),
            )
            .unwrap();
        let arrow = shot(&mut game, "arrow", 3.);
        game.entities.arrow_mut(arrow).fire = 100;
        game.tick_arrow(arrow);
        let cart = game.entities.cart(cart);
        assert_eq!(cart.removed, enabled);
        assert_eq!(cart.hurt, if enabled { 0. } else { 60. });
        assert_eq!(cart.fuse, -1);
        assert!(game.entities.arrow(arrow).removed);
        game.shutdown();
    }
}

#[test]
fn mounted_shooter_is_protected_until_the_shot_leaves() {
    for kind in ["minecraft:oak_boat", "minecraft:minecart"] {
        let (_dir, mut game) = fixture();
        let vehicle = game.summon(kind, BODY, Compound::new()).unwrap();
        let id = game.entities.identity(vehicle).0;
        assert!(game.ride(game.players[0].entity_id, id));
        for left in [false, true] {
            let slot = shot(&mut game, "arrow", 1.);
            let arrow = game.entities.arrow_mut(slot);
            arrow.owner = game.players[0].uuid.as_u128();
            arrow.left_owner = left;
            game.tick_arrow(slot);
            assert_eq!(game.entities.removed(slot), left);
            assert_eq!(damage(&game, vehicle), if left { 20. } else { 0. });
        }
        game.shutdown();
    }
}

#[test]
fn channeling_strikes_the_broken_cart() {
    let (_dir, mut game) = fixture();
    game.world.set_weather(0, 6000, true, true);
    for _ in 0..100 {
        game.world.step_time_and_weather();
    }
    let cart = game
        .summon("minecraft:minecart", BODY, Compound::new())
        .unwrap();
    let slot = shot(&mut game, "trident", 1.);
    game.entities.arrow_mut(slot).stack = enchanted("trident", "channeling", 1);
    game.tick_arrow(slot);
    assert!(game.entities.removed(cart));
    assert_eq!(game.bolts.len(), 1);
    game.shutdown();
}

#[test]
fn rider_and_hull_overlap() {
    for kind in ["minecraft:oak_boat", "minecraft:minecart"] {
        for projectile in ["arrow", "trident"] {
            let (_dir, mut game) = fixture();
            let vehicle = game.summon(kind, BODY, Compound::new()).unwrap();
            let pig = game.summon("minecraft:pig", BODY, Compound::new()).unwrap();
            let id = game.entities.identity(vehicle).0;
            assert!(game.ride(game.entities.mob(pig).id, id));
            game.entities.position_rider(
                crate::entity::riding::Vehicle::of(vehicle).unwrap(),
                pig,
                true,
            );
            let slot = shot(&mut game, projectile, 1.);
            game.tick_arrow(slot);
            let broken = projectile == "trident";
            assert_eq!(
                game.entities.removed(vehicle),
                broken,
                "{kind} {projectile}"
            );
            assert_eq!(game.entities.parent(pig).is_none(), broken);
            assert_eq!(game.entities.mob(pig).health, if broken { 10. } else { 8. });
            game.shutdown();
        }
    }
}

#[test]
fn burning_trident_rebounds_after_the_cart_blast() {
    let (_dir, mut game) = fixture();
    let cart = game
        .summon("minecraft:tnt_minecart", BODY, Compound::new())
        .unwrap();
    let trident = shot(&mut game, "trident", 1.);
    game.entities.arrow_mut(trident).fire = 100;
    game.tick_arrow(trident);
    assert!(game.entities.removed(cart));
    let arrow = game.entities.arrow(trident);
    assert!(!arrow.removed);
    // The blast pushes against the incoming shot before the bounce.
    assert!((-0.003..-0.001).contains(&arrow.velocity[2]));
    game.shutdown();
}
