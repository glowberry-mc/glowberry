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

const ORDERS: [&str; 6] = ["brc", "bcr", "rcb", "rbc", "crb", "cbr"];

fn overlap_targets(game: &mut Game, order: &str) -> [Slot; 3] {
    let mut targets = [None; 3];
    for part in order.chars() {
        let (index, kind, pos) = match part {
            'b' => (0, "minecraft:oak_boat", BODY),
            'r' => (1, "minecraft:ravager", BODY),
            'c' => (2, "minecraft:chicken", [8.5, 100., 8.3]),
            _ => panic!("unknown target {part}"),
        };
        targets[index] = game.summon(kind, pos, Compound::new()).ok();
    }
    targets.map(Option::unwrap)
}

#[test]
fn vehicle_shots_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_VEHICLE_SHOTS") else {
        return;
    };
    let (mut _dir, mut game) = fixture();
    let mut count = 0;
    let mut fuse = None;
    let mut repeated: Option<Slot> = None;
    for row in fs::read_to_string(path).unwrap().lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        if let ["fuse", _, value] = f.as_slice() {
            fuse = Some(value.parse::<i32>().unwrap());
        }
        if f.len() < 12 || !matches!(f[1], "arrow" | "spectral_arrow" | "trident") {
            continue;
        }
        count += 1;
        let case = f[2];
        let tnt = f[0] == "tnt_minecart" && case != "normal";
        let blast = tnt && matches!(case, "credit" | "flame" | "immuneFlame");
        if tnt {
            game.shutdown();
            (_dir, game) = fixture();
            crate::game::commands::console(&mut game, &format!("gamerule tnt_explodes {blast}"));
        }
        let overlap = ORDERS.contains(&case);
        let vehicle = if overlap {
            game.entities.remove_where(|_, _| true);
            overlap_targets(&mut game, case)[0]
        } else if let Some(previous) = repeated.take() {
            if previous.pool() == BOATS {
                game.tick_boat(previous);
            } else {
                game.tick_cart(previous);
            }
            previous
        } else {
            game.entities.remove_where(|_, _| true);
            let tag = Compound::new().with(
                "Invulnerable",
                matches!(
                    case,
                    "both" | "immune" | "immuneFlame" | "litImmuneOff" | "creativeAway"
                ),
            );
            let tag = if case.starts_with("lit") {
                tag.with("fuse", 20)
            } else {
                tag
            };
            game.summon(&format!("minecraft:{}", f[0]), BODY, tag)
                .unwrap()
        };
        if case == "repeat" && f[5] == "false" {
            repeated = Some(vehicle);
        }
        let id = game.entities.identity(vehicle).0;
        if matches!(case, "mounted" | "returning" | "shared") {
            assert!(game.ride(game.players[0].entity_id, id));
        }
        if matches!(case, "passenger" | "rider" | "shared") {
            let pig = game.summon("minecraft:pig", BODY, Compound::new()).unwrap();
            assert!(game.ride(game.entities.mob(pig).id, id));
            game.entities.position_rider(
                crate::entity::riding::Vehicle::of(vehicle).unwrap(),
                pig,
                true,
            );
        }
        if case == "credit" {
            game.summon("minecraft:pig", [9.5, 100., 8.5], Compound::new())
                .unwrap();
        }
        if f[2] == "cargo" {
            game.entities.cargo_mut(vehicle).slots_mut()[0] =
                ItemStack::new(ItemId::from_name("minecraft:apple").unwrap(), 3, None);
        }
        let slot = shot(&mut game, f[1], f[3].parse().unwrap());
        game.players[0].game_mode = if case.starts_with("creative") || case == "both" {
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
            edge if edge.starts_with("edge:") => {
                let mut values = edge.split(':').skip(1);
                arrow.flight_ticks = values.next().unwrap().parse().unwrap();
                arrow.pos[0] = values.next().unwrap().parse().unwrap();
                arrow.pos[1] = values.next().unwrap().parse().unwrap();
                arrow.velocity[1] = values.next().unwrap().parse().unwrap();
            }
            "rider" => arrow.pos[1] = 100.7,
            "returning" => arrow.left_owner = true,
            _ if overlap || case == "vertical" => arrow.velocity[1] = 0.1,
            "bow20" => arrow.critical = true,
            "pierce" => arrow.pierce = 1,
            _ if tnt || matches!(case, "flame" | "flameBow" | "immuneFlame") => arrow.fire = 100,
            "power" | "punch" => arrow.weapon = enchanted("bow", f[2], 1),
            "impaling" | "loyalty" if f[1] == "trident" => {
                arrow.stack = enchanted("trident", f[2], 1);
                arrow.kind = Kind::trident(&arrow.stack, false);
            }
            _ => {}
        }
        if case == "creativeAway" {
            game.change_dimension(0, crate::world::Dimension::Nether, START, None, false);
            game.enter(crate::world::Dimension::Overworld);
        }
        game.tick_arrow(slot);
        if case == "creativeAway" {
            game.enter(crate::world::Dimension::Nether);
            game.change_dimension(0, crate::world::Dimension::Overworld, START, None, false);
        }
        if matches!(case, "mounted" | "returning" | "shared") {
            game.dismount(0);
            game.players[0].position = START;
        }
        if f[0] == "tnt_minecart" {
            let expected = fuse.take().unwrap();
            let got = game.entities.cart(vehicle).fuse;
            if matches!(case, "off" | "creativeOff") {
                assert!((0..=38).contains(&got) && (0..=38).contains(&expected));
            } else {
                assert_eq!(got, expected, "{row}");
            }
        }
        if f[2] == "bow20" {
            // Both draws roll an independent critical bonus.
            let base = (f[3].parse::<f32>().unwrap() * 2.).ceil();
            for value in [damage(&game, vehicle), f[4].parse().unwrap()] {
                assert!((base..=base + (base / 2.).floor() + 1.).contains(&(value / 10.)));
            }
        } else {
            assert_eq!(
                damage(&game, vehicle),
                f[4].parse::<f32>().unwrap(),
                "{row}"
            );
        }
        if f[2] == "vertical" {
            close(game.entities.arrow(slot).velocity[1], "-0.0599");
        }
        assert_eq!(game.entities.removed(vehicle), f[5] == "true", "{row}");
        let arrow = game.entities.arrow(slot);
        assert_eq!(arrow.removed, f[6] == "true", "{row}");
        if case.starts_with("edge:") {
            assert!(
                (arrow.pos[2] - f[7].parse::<f64>().unwrap()).abs() < 1e-10,
                "{row}"
            );
        } else {
            close(arrow.pos[2], f[7]);
        }
        if !blast {
            close(arrow.velocity[2], f[8]);
        }
        assert_eq!(
            game.entities.cargo(vehicle).saved.fire.max(0),
            f[9].parse::<i16>().unwrap(),
            "{row}"
        );
        if blast {
            continue;
        }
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
    assert_eq!(count, 224);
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
    for (enabled, immune, lit) in [
        (true, false, false),
        (true, true, false),
        (false, false, false),
        (false, false, true),
        (false, true, true),
    ] {
        let (_dir, mut game) = fixture();
        crate::game::commands::console(&mut game, &format!("gamerule tnt_explodes {enabled}"));
        let cart = game
            .summon(
                "minecraft:tnt_minecart",
                BODY,
                Compound::new()
                    .with("Invulnerable", immune)
                    .with("fuse", if lit { 20 } else { -1 }),
            )
            .unwrap();
        let arrow = shot(&mut game, "arrow", 3.);
        game.entities.arrow_mut(arrow).fire = 100;
        game.tick_arrow(arrow);
        let cart = game.entities.cart(cart);
        assert_eq!(cart.removed, enabled || lit);
        assert_eq!(cart.hurt, if enabled || lit { 0. } else { 60. });
        if !enabled && !lit {
            assert!((0..=38).contains(&cart.fuse));
        }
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

#[test]
fn trident_hits_first_surface_in_every_spawn_order() {
    let (_dir, mut game) = fixture();
    for order in ORDERS {
        game.entities.remove_where(|_, _| true);
        let targets = overlap_targets(&mut game, order);
        let slot = shot(&mut game, "trident", 3.);
        game.entities.arrow_mut(slot).velocity[1] = 0.1;
        game.tick_arrow(slot);
        close(game.entities.arrow(slot).velocity[1], "-0.0599");
        assert_eq!(damage(&game, targets[0]), 0., "{order}");
        assert_eq!(game.entities.mob(targets[1]).health, 92., "{order}");
        assert_eq!(game.entities.mob(targets[2]).health, 4., "{order}");
    }
    game.shutdown();
}

#[test]
fn shots_spare_the_other_passenger() {
    let (_dir, mut game) = fixture();
    let boat = game
        .summon("minecraft:oak_boat", BODY, Compound::new())
        .unwrap();
    let id = game.entities.identity(boat).0;
    assert!(game.ride(game.players[0].entity_id, id));
    let pig = game
        .summon("minecraft:pig", [8.5, 100.1875, 8.1], Compound::new())
        .unwrap();
    assert!(game.ride(game.entities.mob(pig).id, id));
    for kind in ["arrow", "trident"] {
        let slot = shot(&mut game, kind, 1.);
        game.entities.arrow_mut(slot).owner = game.players[0].uuid.as_u128();
        game.tick_arrow(slot);
        assert_eq!(game.entities.mob(pig).health, 10.);
        assert_eq!(damage(&game, boat), 0.);
        close(game.entities.arrow(slot).pos[2], "8.3");
    }
    game.shutdown();
}

#[test]
fn creative_shooter_changed_dimension() {
    use crate::world::Dimension;
    let (_dir, mut game) = fixture();
    game.players[0].game_mode = GameMode::Creative;
    let uuid = game.players[0].uuid.as_u128();
    game.change_dimension(0, Dimension::Nether, START, None, false);
    game.enter(Dimension::Overworld);
    for kind in ["arrow", "trident"] {
        let boat = game
            .summon(
                "minecraft:oak_boat",
                BODY,
                Compound::new().with("Invulnerable", true),
            )
            .unwrap();
        let slot = shot(&mut game, kind, 1.);
        game.entities.arrow_mut(slot).owner = uuid;
        game.tick_arrow(slot);
        assert!(game.entities.removed(boat));
        assert!(!game.entities.all_slots().any(|s| s.pool() == ITEMS));
        game.sweep_entities();
    }
    game.shutdown();
}

#[test]
fn shooter_gets_credit_for_cart_blast() {
    let (_dir, mut game) = fixture();
    game.summon("minecraft:tnt_minecart", BODY, Compound::new())
        .unwrap();
    let pig = game
        .summon("minecraft:pig", [9.5, 100., 8.5], Compound::new())
        .unwrap();
    let slot = shot(&mut game, "arrow", 1.);
    let arrow = game.entities.arrow_mut(slot);
    arrow.fire = 100;
    arrow.owner = game.players[0].uuid.as_u128();
    game.tick_arrow(slot);
    assert_eq!(game.entities.mob(pig).health, 0.);
    assert!(game.entities.mob(pig).player_damage_ticks > 0);
    game.shutdown();
}

#[test]
fn arrow_damage_tag_bypasses_vehicle_invulnerability() {
    use crate::packs::tests::{Server, alone};
    if !alone() {
        return;
    }
    let server = Server::new("vehicle-arrow");
    server.pack(
        "world/datapacks/arrow",
        &[(
            "data/minecraft/tags/damage_type/bypasses_invulnerability.json",
            r#"{"values":["minecraft:arrow"]}"#,
        )],
    );
    let mut game = open_game(&server.config().world);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for kind in ["minecraft:oak_boat", "minecraft:minecart"] {
        game.entities.remove_where(|_, _| true);
        let target = game
            .summon(kind, BODY, Compound::new().with("Invulnerable", true))
            .unwrap();
        let slot = shot(&mut game, "arrow", 1.);
        game.tick_arrow(slot);
        assert_eq!(damage(&game, target), 20.);
        assert!(game.entities.removed(slot));
    }
    game.shutdown();
}

fn thrown(game: &mut Game, name: &str, speed: f64, owner: u128) -> Slot {
    let pos = [8.5, 100.2, 7.8 - speed * 0.5];
    let slot = game
        .summon(&format!("minecraft:{name}"), pos, Compound::new())
        .unwrap();
    let ball = game.entities.fireball_mut(slot);
    ball.velocity = [0., 0., speed];
    ball.owner = owner;
    slot
}

#[test]
fn thrown_vehicle_shots_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_VEHICLE_SHOTS") else {
        return;
    };
    let (_dir, mut game) = fixture();
    let mut count = 0;
    let mut chicks = 0;
    let mut hatches = 0;
    for row in fs::read_to_string(path).unwrap().lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        if f.len() < 15
            || !matches!(
                f[1],
                "snowball"
                    | "egg"
                    | "ender_pearl"
                    | "wind_charge"
                    | "breeze_wind_charge"
                    | "experience_bottle"
                    | "splash_potion"
                    | "lingering_potion"
                    | "llama_spit"
            )
        {
            continue;
        }
        let case = f[2];
        if matches!(case, "dead" | "offline") {
            continue;
        }
        count += 1;
        game.entities.remove_where(|_, _| true);
        game.players[0].position = START;
        game.players[0].game_mode = if case == "creative" {
            GameMode::Creative
        } else {
            GameMode::Survival
        };
        let overlap = ORDERS.contains(&case);
        let target = if overlap {
            overlap_targets(&mut game, case)[0]
        } else {
            game.summon(
                &format!("minecraft:{}", f[0]),
                BODY,
                Compound::new().with("Invulnerable", case == "immune"),
            )
            .unwrap()
        };
        let id = game.entities.identity(target).0;
        let mounted = matches!(
            case,
            "mounted" | "shared" | "sharedBack" | "returning" | "other"
        );
        if mounted {
            assert!(game.ride(game.players[0].entity_id, id));
        }
        if matches!(case, "shared" | "sharedBack" | "passenger") {
            let pig = game
                .summon("minecraft:pig", [8.5, 100.1875, 8.1], Compound::new())
                .unwrap();
            assert!(game.ride(game.entities.mob(pig).id, id));
            game.entities.position_rider(
                crate::entity::riding::Vehicle::of(target).unwrap(),
                pig,
                true,
            );
        }
        let owner = match (case, f[1]) {
            ("normal" | "dispenser" | "other", _) => 0,
            ("owner", "llama_spit" | "breeze_wind_charge") => {
                let mob = game
                    .summon(
                        if f[1] == "llama_spit" {
                            "minecraft:llama"
                        } else {
                            "minecraft:breeze"
                        },
                        START,
                        Compound::new(),
                    )
                    .unwrap();
                game.entities.mob(mob).uuid.as_u128()
            }
            _ => game.players[0].uuid.as_u128(),
        };
        let slot = thrown(&mut game, f[1], f[3].parse().unwrap(), owner);
        let ball = game.entities.fireball_mut(slot);
        ball.left_owner = matches!(case, "returning" | "sharedBack");
        if overlap {
            ball.velocity[1] = 0.1;
        }
        if let ["edge", age, x, y, vy] = case.split(':').collect::<Vec<_>>().as_slice() {
            ball.no_gravity = true;
            ball.flight_ticks = age.parse().unwrap();
            ball.pos[0] = x.parse().unwrap();
            ball.pos[1] = y.parse().unwrap();
            ball.velocity[1] = vy.parse().unwrap();
        }
        if case == "hatch" {
            if hatches == 0 {
                game.rng = crate::rng::Rng::seeded(42);
            }
            hatches += 1;
            assert!(matches!(
                ball.thrown(),
                Some(crate::entity::projectile::Thrown::Egg(_))
            ));
        }
        if case == "away" {
            game.change_dimension(0, crate::world::Dimension::Nether, START, None, false);
            game.enter(crate::world::Dimension::Overworld);
        }
        game.tick_fireball(slot);
        if case == "hatch" {
            for chick in game.entities.all_slots().filter(|s| s.is_mob()) {
                let mob = game.entities.mob(chick);
                assert_eq!(mob.type_id.name(), "minecraft:chicken");
                close(mob.pos[1], "99.9787");
                close(mob.pos[2], f[7]);
                chicks += 1;
            }
        }
        let ball = game.entities.fireball(slot);
        assert_eq!(ball.removed, f[6] == "true", "{row}");
        assert!(
            (ball.pos[2] - f[7].parse::<f64>().unwrap()).abs() < 1e-6,
            "{row} got {:?}",
            ball.pos
        );
        assert_eq!(damage(&game, target), f[4].parse::<f32>().unwrap(), "{row}");
        assert_eq!(game.entities.removed(target), f[5] == "true", "{row}");
        if f[0] == "tnt_minecart" {
            assert_eq!(game.entities.cart(target).fuse, -1);
        }
        for (actual, expected) in game.entities.velocity(target).into_iter().zip(&f[11..14]) {
            let expected = expected
                .trim_matches(['(', ')', ','])
                .parse::<f64>()
                .unwrap();
            assert!((actual - expected).abs() < 1e-6, "{row} got {actual}");
        }
        if f[1] == "ender_pearl" && matches!(case, "owner" | "returning" | "sharedBack" | "away") {
            assert_eq!(game.players[0].position, [8.5, 100.2, 7.3]);
            assert!(
                game.entities
                    .links
                    .vehicle(game.players[0].entity_id)
                    .is_none()
            );
        }
        if mounted {
            game.dismount(0);
        }
    }
    assert_eq!(hatches, 64);
    assert!(chicks > 0);
    assert_eq!(count, 29 * 9 + 13 * 9 + 6 + 10 + 64 + 1);
    game.shutdown();
}

#[test]
fn thrown_hits_wobble_vehicles_and_wind_does_not_light_tnt() {
    let (_dir, mut game) = fixture();
    for name in [
        "snowball",
        "egg",
        "ender_pearl",
        "wind_charge",
        "breeze_wind_charge",
    ] {
        game.entities.remove_where(|_, _| true);
        let cart = game
            .summon("minecraft:tnt_minecart", BODY, Compound::new())
            .unwrap();
        let slot = thrown(&mut game, name, 1., 0);
        game.tick_fireball(slot);
        assert!(game.entities.removed(slot), "{name}");
        let cart = game.entities.cart(cart);
        assert_eq!(cart.hurt_ticks, 10, "{name}");
        assert_eq!(cart.fuse, -1);
        assert_eq!(
            cart.hurt,
            if name.ends_with("wind_charge") {
                10.
            } else {
                0.
            }
        );
    }
    game.shutdown();
}
