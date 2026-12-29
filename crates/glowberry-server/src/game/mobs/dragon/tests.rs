use super::*;
use crate::entity::attributes;
use crate::game::commands;
use crate::game::dragon_fight::tests::{arrive, copy_world, step, test_world, visit};

/// A mode's recording, if there is one.
fn recording(name: &str) -> Option<String> {
    let folder = std::env::var("GLOWBERRY_FIGHT_TRACE").ok()?;
    std::fs::read_to_string(format!("{folder}/{name}/{name}.txt")).ok()
}

/// An End with nobody's dragon in it and no crystals.
fn empty_end(dir: &crate::game::entity_chunks::tests::TestWorld) -> Game {
    let (mut game, _packets) = visit(dir, 2);
    let slot = arrive(&mut game);
    let mut doomed = vec![slot];
    let slots = game.entities.all_slots();
    doomed.extend(slots.filter(|slot| slot.pool() == crate::entity::CRYSTALS));
    discard(&mut game, &doomed);
    game
}

fn discard(game: &mut Game, slots: &[Slot]) {
    let gone = game.entities.remove_where(|_, slot| slots.contains(&slot));
    game.untrack_entities(&gone);
}

fn summon(game: &mut Game, name: &str, pos: [f64; 3]) -> Slot {
    game.summon_command(name, pos, None).unwrap()
}

/// Holds a dragon where it is, facing north, in one phase.
fn pin(game: &mut Game, id: i32, pos: [f64; 3], phase: Phase) -> Slot {
    let slot = game.entities.by_id(id).unwrap();
    let dragon = game.dragon_mut(slot);
    if dragon.phase != phase {
        dragon.enter(phase);
    }
    let mob = game.entities.mob_mut(slot);
    let before = std::mem::replace(&mut mob.pos, pos);
    (mob.vel, mob.yaw) = ([0.; 3], 0.);
    game.dragon_mut(slot).spin = 0.;
    game.entities.refile(slot, before);
    slot
}

fn phase(text: &str) -> Phase {
    Phase::from_id(text.parse().unwrap()).unwrap()
}

/// Whether two pushes agree. Vanilla looks its sines up in a table, so its
/// boxes are a hair out. A dragon that isn't sitting also drifts to one side
/// or the other, by chance and by up to four hundredths of a block a tick. The
/// nearer its middle, the more that is felt.
fn pushed_alike(ours: [f64; 3], theirs: &[f64], phase: &str) -> bool {
    let force: f64 = theirs.iter().map(|v| v * v).sum();
    let slack = 1e-4 + if phase == "6" { 0. } else { force * 0.01 };
    ours.iter().zip(theirs).all(|(a, b)| (a - b).abs() < slack)
}

/// What each kind of damage does to each part in each phase.
#[test]
fn damage_matches_vanilla() {
    let Some(text) = recording("damage") else {
        return;
    };
    let dir = test_world();
    let mut game = empty_end(&dir);
    let player = &game.players[0];
    let by = Some((player.entity_id, player.position));
    let mut checked = 0;
    for line in text.lines().filter(|line| line.starts_with("hit ")) {
        let row: Vec<&str> = line.split(' ').collect();
        let slot = summon(&mut game, dragon::NAME, [0.5, 100., 0.5]);
        game.dragon_mut(slot).enter(phase(row[1]));
        let arrow = summon(&mut game, "minecraft:arrow", [0., 200., 0.]);
        let pig = summon(&mut game, "minecraft:pig", [0., 200., 0.]);
        let arrow_id = game.entities.arrow(arrow).id;
        let pig_id = game.entities.mob(pig).id;
        let (kind, cause, direct) = match row[2] {
            "player" => ("player_attack", by, by.map(|it| it.0)),
            "arrow" => ("arrow", by, Some(arrow_id)),
            "stray-arrow" => ("arrow", None, Some(arrow_id)),
            "mob-arrow" => ("arrow", Some((pig_id, [0.; 3])), Some(arrow_id)),
            "trident" => ("trident", by, Some(arrow_id)),
            "thrown" => ("thrown", by, Some(arrow_id)),
            "mob" => ("mob_attack", Some((pig_id, [0.; 3])), Some(pig_id)),
            "blast" => ("explosion", None, None),
            "player-blast" => ("player_explosion", by, Some(arrow_id)),
            "magic" => ("magic", None, None),
            "indirect-magic" => ("indirect_magic", by, Some(arrow_id)),
            "generic" => ("generic", None, None),
            "kill" => ("generic_kill", None, None),
            "void" => ("out_of_world", None, None),
            "fall" => ("fall", None, None),
            "bed" => ("bad_respawn_point", None, None),
            "thorns" => ("thorns", by, by.map(|it| it.0)),
            other => panic!("{other}"),
        };
        let kind = DamageKind::named(&format!("minecraft:{kind}")).unwrap();
        let part = match row[3] {
            "head" => HEAD as u8 + 1,
            "body" => dragon::BODY as u8 + 1,
            "wing" => WINGS.start as u8 + 1,
            _ => 0,
        };
        let source = HitSource {
            cause,
            direct,
            part,
            ..HitSource::default()
        };
        let amount = row[4].parse().unwrap();
        let hurt = game.damage_mob_from(slot, amount, kind.registry_name(), source, 0, false);
        let mob = game.entities.mob(slot);
        let ours = format!(
            "{hurt} {:?} {} {} burning {}",
            mob.health,
            game.dragon(slot).phase as i32,
            game.entities.removed(slot),
            game.entities.arrow(arrow).fire > 0,
        );
        assert_eq!(ours, row[5..].join(" "), "{line}");
        checked += 1;
        discard(&mut game, &[slot, arrow, pig]);
    }
    assert!(checked > 1000, "{checked}");
    game.shutdown();
}

/// Whoever stays within reach of its head, body and wings gets hurt and
/// shoved in vanilla's rhythm.
#[test]
fn bites_match_vanilla() {
    let Some(text) = recording("bite") else {
        return;
    };
    let dir = test_world();
    let mut game = empty_end(&dir);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let middle = [0.5, 150., 0.5];
    let mut lines = text
        .lines()
        .filter(|line| line.starts_with("bite "))
        .peekable();
    let mut checked = 0;
    while let Some(first) = lines.peek() {
        let head: Vec<String> = first.split(' ').take(4).map(String::from).collect();
        let dragon = summon(&mut game, dragon::NAME, middle);
        let dragon = game.entities.mob(dragon).id;
        let living = !matches!(&*head[2], "player" | "creative");
        game.players[0].game_mode = match &*head[2] {
            "creative" => GameMode::Creative,
            _ => GameMode::Survival,
        };
        let victim = living.then(|| {
            let name = format!("minecraft:{}", head[2]);
            let tough = Compound::new()
                .with("id", "minecraft:max_health")
                .with("base", 1000.);
            let nbt = Compound::new()
                .with("attributes", vec![glowberry_nbt::Tag::from(tough)])
                .with("Health", 1000_f32);
            let nbt = (head[2] == "pig").then_some(nbt);
            game.summon_command(&name, [0.5, 190., 0.5], nbt).unwrap()
        });
        let spot = match &*head[3] {
            "head" => [0.5, 149., -5.9],
            "neck" => [0.5, 150.5, -2.6],
            "body" => [0.5, 150., 0.3],
            "tail" => [0.5, 151., 8.2],
            _ => [7.2, 151., 0.5],
        };
        let prefix = head.join(" ") + " ";
        while let Some(line) = lines.next_if(|line| line.starts_with(&prefix)) {
            pin(&mut game, dragon, middle, phase(&head[1]));
            game.players[0].position = if living { [0.5, 190., 0.5] } else { spot };
            game.players[0].motion = Default::default();
            game.players[0].on_ground = false;
            game.update_view_centre(0);
            let before = match victim {
                Some(slot) if slot.is_mob() => {
                    let mob = game.entities.mob_mut(slot);
                    let before = std::mem::replace(&mut mob.pos, spot);
                    mob.vel = [0.; 3];
                    game.entities.refile(slot, before);
                    game.entities.mob(slot).health
                }
                Some(slot) => {
                    let stand = game.entities.stand_mut(slot);
                    let before = std::mem::replace(&mut stand.pos, spot);
                    stand.vel = [0.; 3];
                    stand.wake();
                    game.entities.refile(slot, before);
                    game.entities.stand(slot).health
                }
                None => 20.,
            };
            step(&mut game);
            let (health, vel) = match victim {
                Some(slot) if slot.is_mob() => {
                    let mob = game.entities.mob(slot);
                    (mob.health, mob.vel)
                }
                Some(slot) => {
                    let stand = game.entities.stand(slot);
                    (stand.health, stand.vel)
                }
                None => {
                    let player = &game.players[0];
                    (player.vitals.health, player.motion.velocity())
                }
            };
            let row: Vec<&str> = line.split(' ').collect();
            let theirs: Vec<f64> = row[5..9].iter().map(|v| v.parse().unwrap()).collect();
            let near = pushed_alike(vel, &theirs[1..], &head[1]);
            let hurt = f64::from(before - health);
            assert!(near && hurt == theirs[0], "{line}\n{hurt} {vel:?}");
            checked += 1;
        }
        let mut doomed = vec![game.entities.by_id(dragon).unwrap()];
        doomed.extend(victim);
        discard(&mut game, &doomed);
    }
    assert_eq!(checked, 2700);
    game.shutdown();
}

/// Who the wings push away over a grid of places around it, and how hard.
#[test]
fn shoves_match_vanilla() {
    let Some(text) = recording("shove") else {
        return;
    };
    let mut rows = std::collections::HashMap::new();
    for line in text.lines().filter(|line| line.starts_with("shoved ")) {
        let row: Vec<&str> = line.split(' ').collect();
        rows.insert(row[1..6].join(" "), row[6..11].to_vec());
    }
    let dir = test_world();
    let mut game = empty_end(&dir);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let middle = [0.5, 150., 0.5];
    let mut checked = 0;
    for phase_id in ["0", "8", "6"] {
        for kind in [
            "pig",
            "armor_stand",
            "item",
            "enderman",
            "creative",
            "player",
        ] {
            let (reach, heights) = match kind {
                "pig" => (1, &[-2, 0, 2, 4][..]),
                _ => (3, &[-4, 2][..]),
            };
            let grid = heights.iter().flat_map(|&y| {
                let across = (-12..=12).step_by(reach);
                across.flat_map(move |x| (-10..=10).step_by(reach).map(move |z| [x, y, z]))
            });
            for off in grid.map(|off: [i32; 3]| off.map(f64::from)) {
                let dragon = summon(&mut game, dragon::NAME, middle);
                game.dragon_mut(dragon).enter(phase(phase_id));
                let spot = std::array::from_fn(|i| middle[i] + off[i]);
                let player = &mut game.players[0];
                player.position = [0.5, 190., 0.5];
                let victim = match kind {
                    "player" | "creative" => {
                        player.game_mode = match kind {
                            "player" => GameMode::Survival,
                            _ => GameMode::Creative,
                        };
                        player.position = spot;
                        player.vitals.health = 20.;
                        player.motion = Default::default();
                        player.on_ground = false;
                        None
                    }
                    "item" => {
                        let stone = Compound::new().with("id", "minecraft:stone");
                        let nbt = Compound::new().with("Item", stone);
                        Some(
                            game.summon_command("minecraft:item", spot, Some(nbt))
                                .unwrap(),
                        )
                    }
                    _ => Some(summon(&mut game, &format!("minecraft:{kind}"), spot)),
                };
                game.dragon_turn(dragon);
                let (vel, health) = match victim {
                    None => {
                        let player = &game.players[0];
                        (player.motion.velocity(), player.vitals.health)
                    }
                    Some(slot) if slot.is_mob() => {
                        let mob = game.entities.mob(slot);
                        (mob.vel, mob.health)
                    }
                    Some(slot) if slot.pool() == crate::entity::STANDS => {
                        let stand = game.entities.stand(slot);
                        (stand.vel, stand.health)
                    }
                    Some(slot) => (game.entities.item(slot).vel, 0.),
                };
                let key = format!("{phase_id} {kind} {:?} {:?} {:?}", off[0], off[1], off[2]);
                match rows.get(&key) {
                    None => assert_eq!(vel, [0.; 3], "{key}"),
                    // Its wait after a hit doesn't run down here.
                    Some(row) => {
                        let theirs: Vec<f64> =
                            row.iter().take(3).map(|v| v.parse().unwrap()).collect();
                        assert!(
                            pushed_alike(vel, &theirs, phase_id),
                            "{key} {row:?} {vel:?}"
                        );
                        if kind != "player" {
                            assert_eq!(format!("{health:?}"), row[3], "{key}");
                        }
                        checked += 1;
                    }
                }
                let mut doomed = vec![dragon];
                doomed.extend(victim);
                discard(&mut game, &doomed);
            }
        }
    }
    assert_eq!(checked, rows.len());
    game.shutdown();
}

/// What losing a crystal does to the dragon in each phase, by who did it,
/// whether it was feeding on it and how far away the nearest player is.
#[test]
fn lost_crystals_match_vanilla() {
    let Some(text) = recording("crystals") else {
        return;
    };
    let dir = test_world();
    let (mut game, _packets) = visit(&dir, 4);
    let slot = arrive(&mut game);
    let id = game.entities.mob(slot).id;
    let middle = [0.5, 150., 0.5];
    let mut checked = 0;
    for line in text.lines().filter(|line| line.starts_with("lost ")) {
        let row: Vec<&str> = line.split(' ').collect();
        let crystal = summon(&mut game, crate::entity::crystal::NAME, [20.5, 150., 0.5]);
        let crystal_id = game.entities.crystal(crystal).id;
        pin(&mut game, id, middle, Phase::Circling);
        game.entities.mob_mut(slot).health = 200.;
        let dragon = game.dragon_mut(slot);
        dragon.enter(phase(row[1]));
        dragon.crystal = if row[3] == "true" { crystal_id } else { 0 };
        game.players[0].position = [20.5 + row[4].parse::<f64>().unwrap(), 150., 0.5];
        game.players[0].vitals.health = 20.;
        let by = game.players[0].entity_id;
        match row[2] {
            "player" | "arrow" => assert!(game.hit_crystal(crystal, Some(by), false)),
            "mob" => assert!(game.hit_crystal(crystal, None, false)),
            "blast" | "kill" => {
                game.entities.discard(crystal);
                game.crystal_lost(crystal, None);
            }
            _ => game.entities.discard(crystal),
        }
        let dragon = game.dragon(slot);
        let ours = format!(
            "{:?} {} {} {}",
            game.entities.mob(slot).health,
            dragon.phase as i32,
            // Vanilla only forgets it on the dragon's next turn.
            dragon.crystal == 0,
            game.entities.removed(crystal),
        );
        let theirs = [row[5], row[6], "true", row[8]].join(" ");
        let forgot = row[2] == "discard" && row[3] == "true";
        assert_eq!(
            ours,
            if forgot {
                theirs.replacen("true", "false", 1)
            } else {
                theirs
            },
            "{line}"
        );
        if row[1] == "0"
            && row[6] == "1"
            && let Some([x, _, z]) = dragon.target
        {
            assert_eq!(
                [format!("{x:?}"), format!("{z:?}")],
                [row[9], row[11]],
                "{line}"
            );
            checked += 1;
        }
        discard(&mut game, &[crystal]);
    }
    assert!(checked > 30, "{checked}");
    game.shutdown();
}

/// Commands and files can start a dragon's death anywhere.
#[test]
fn a_death_ends_wherever_it_starts() {
    let dir = test_world();
    let mut game = empty_end(&dir);
    let died = |game: &mut Game, time: i32| {
        let data = Compound::new()
            .with("Health", 0f32)
            .with("DragonDeathTime", time);
        let slot = game
            .summon_command(dragon::NAME, [0.5, 150., 0.5], Some(data))
            .unwrap();
        let id = game.entities.mob(slot).id;
        for tick in 1..=220 {
            step(game);
            if game.entities.by_id(id).is_none() {
                let orbs = game.entities.all_slots();
                let orbs: Vec<_> = orbs.filter(|slot| slot.pool() == ORBS).collect();
                let worth = orbs.iter().map(|&slot| game.entities.orb(slot));
                let worth: i32 = worth.map(|orb| orb.points * orb.count).sum();
                discard(game, &orbs);
                return (tick, worth);
            }
        }
        panic!("{time} never ends");
    };
    // Vanilla still pays the fifth tick share at 205, even after the end.
    if let Some(text) = impacts() {
        let mut checked = 0;
        for line in text.lines().filter_map(|line| line.strip_prefix("death ")) {
            let mut numbers = line.split_whitespace().map(|n| n.parse::<i32>().unwrap());
            let [start, ticks, xp] = std::array::from_fn(|_| numbers.next().unwrap());
            assert_eq!(died(&mut game, start), (ticks, xp), "{line}");
            checked += 1;
        }
        assert_eq!(checked, 5);
    } else {
        assert_eq!(died(&mut game, 198), (2, 140));
        assert_eq!(died(&mut game, 200), (1, 100));
        assert_eq!(died(&mut game, 204), (1, 140));
        assert_eq!(died(&mut game, 250), (1, 100));
    }

    assert_eq!(died(&mut game, i32::MAX - 1).0, 1);
    assert_eq!(died(&mut game, i32::MAX).0, 1);
    assert_eq!(died(&mut game, -5), (205, 500));
    game.shutdown();
}

/// Lets the player use commands.
fn promote(game: &mut Game) {
    let player = &game.players[0];
    let (uuid, name) = (player.uuid, player.name.clone());
    game.shared.admin.write().unwrap().op(uuid, name);
}

/// A command can turn a live cloud into a dragon's breath.
#[test]
fn an_edited_cloud_looks_like_breath() {
    let dir = test_world();
    let mut game = empty_end(&dir);
    let cloud = summon(&mut game, "minecraft:area_effect_cloud", [0.5, 150., 0.5]);
    assert!(!game.entities.cloud(cloud).breath);
    promote(&mut game);
    commands::execute(
        &mut game,
        0,
        "data merge entity @e[type=area_effect_cloud,limit=1] \
         {custom_particle:{type:\"minecraft:dragon_breath\"}}",
    );
    assert!(game.entities.cloud(cloud).breath);
    game.shutdown();
}

const BALL_FLOOR: i32 = 149;

/// Lays the floor that the recording drops its fireballs onto.
fn lay_floor(game: &mut Game) {
    for x in -1..=0 {
        for z in -1..=0 {
            crate::game::entity_chunks::tests::load(game, ChunkPos { x, z });
        }
    }
    let obsidian = glowberry_data::BlockId::from_name("minecraft:obsidian").unwrap();
    for x in -12..=12 {
        for z in -12..=12 {
            let at = BlockPos::new(x, BALL_FLOOR, z);
            game.world.set_block(at, obsidian.default_state());
        }
    }
}

/// Drops a dragon's fireball. Returns where it burst and where its breath
/// gathers.
fn drop_ball(game: &mut Game, owner: (i32, u128), height: f64) -> [[f64; 3]; 2] {
    let from = [0.5, height, 0.5];
    let ball = game.launch_fireball(owner, from, [0., -1., 0.], Some(Blast::Breath));
    let mut last = from;
    for _ in 0..60 {
        if game.entities.fireball(ball).removed {
            break;
        }
        game.tick_fireball(ball);
        last = game.entities.fireball(ball).pos;
    }
    let mut clouds = game.entities.all_slots();
    let cloud = clouds
        .find(|slot| slot.pool() == crate::entity::CLOUDS)
        .expect("its breath");
    drop(clouds);
    let gathers = game.entities.cloud(cloud).pos;
    discard(game, &[ball, cloud]);
    [last, gathers]
}

/// Summons something that stays where it is put.
fn thing(game: &mut Game, kind: &str, pos: [f64; 3]) -> Slot {
    let still = Compound::new().with("NoAI", true).with("NoGravity", true);
    game.summon_command(&format!("minecraft:{kind}"), pos, Some(still))
        .unwrap()
}

fn impacts() -> Option<String> {
    let path = std::env::var_os("GLOWBERRY_IMPACT_TRACE")?;
    Some(std::fs::read_to_string(path).unwrap())
}

fn shooter(kind: &str) -> (&'static str, Option<Blast>) {
    match kind {
        "small_fireball" => ("blaze", None),
        "fireball" => ("ghast", Some(Blast::Fireball(1))),
        "wither_skull" => ("wither", Some(Blast::Skull { blue: false })),
        _ => panic!("{kind}"),
    }
}

#[test]
fn mounted_shots_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_MOUNTED_TRACE") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let dir = test_world();
    let mut game = empty_end(&dir);
    game.players[0].game_mode = GameMode::Creative;
    let player = game.players[0].entity_id;
    let mut deflections = text.lines().filter(|line| line.starts_with("deflect "));
    let mut rows = text
        .lines()
        .filter(|line| line.starts_with("mounted ") || line.starts_with("return "));
    let mut checked = 0;
    while let Some(line) = rows.next() {
        let row: Vec<_> = line.split_whitespace().collect();
        assert_eq!(row[0], "mounted");
        let (kind, blast) = shooter(row[2]);
        let case = row[3];
        let below = case == "below";
        let incoming = matches!(case, "deflected" | "side");
        let deflect = incoming || case == "fresh";
        game.players[0].position = [12.5, 180., 0.5];
        let start = [
            if case == "side" { 0.91 } else { 0.5 },
            if incoming {
                186.5
            } else if below {
                178.
            } else {
                182.
            },
            0.5,
        ];
        // Give the shot its turn before any riders move to their seats.
        let ball = game.launch_fireball((0, 0), start, [0., -1., 0.], blast);
        let owner = thing(&mut game, kind, [9.5, 180., 0.5]);
        let (id, uuid, _) = game.entities.identity(owner);
        let shot = game.entities.fireball_mut(ball);
        (shot.owner_id, shot.owner) = (id, uuid);
        if incoming {
            shot.velocity = [0., -4., 0.];
            game.tick_entities();
        }
        let centre = [0.5, 180., 0.5];
        let vehicle = thing(&mut game, row[1], centre);
        let seat = [0.5, 180.4, 0.5];
        if deflect {
            assert!(game.ride(player, game.entities.identity(vehicle).0));
            game.players[0].position = seat;
            game.players[0].pitch = 90.;
            let id = game.entities.identity(ball).0;
            game.players[0].tracking.insert(id);
            let before = game.entities.fireball(ball).left_owner;
            assert!(game.deflect_fireball(0, id));
            let after = game.entities.fireball(ball);
            assert_eq!(after.owner_id, player);
            assert_eq!(
                deflections.next().unwrap(),
                format!("deflect {} {case} {before} {}", row[1], after.left_owner)
            );
        } else if matches!(case, "own" | "passenger") {
            game.entities.link_rider(vehicle, owner);
            game.entities.put(owner, seat);
        }
        if matches!(case, "other" | "below" | "passenger") {
            let pig = thing(&mut game, "pig", [0.5, 180.6, 0.5]);
            game.entities.link_rider(vehicle, pig);
        }
        let check = |game: &Game, line: &str| {
            let row: Vec<_> = line.split_whitespace().collect();
            let shot = game.entities.fireball(ball);
            assert_eq!(shot.removed.to_string(), row[4], "{line}");
            assert!(
                (shot.pos[1] - row[5].parse::<f64>().unwrap()).abs() < 1e-6,
                "{line}: {:?}",
                shot.pos
            );
        };
        game.entities.fireball_mut(ball).velocity = [0., if below { 5. } else { -5. }, 0.];
        game.tick_entities();
        check(&game, line);
        if !game.entities.fireball(ball).removed {
            game.tick_entities();
            // The probe ticks only the projectile. Restore the recorded
            // positions after the full ticks have moved the boat and riders.
            game.entities.put(vehicle, centre);
            if deflect {
                game.players[0].position = seat;
            } else {
                game.entities.put(owner, seat);
            }
            game.entities.fireball_mut(ball).velocity = [0., 12., 0.];
            game.tick_entities();
            check(&game, rows.next().unwrap());
        }
        if deflect {
            game.get_off(player);
        }
        let gone: Vec<_> = game.entities.all_slots().collect();
        discard(&mut game, &gone);
        checked += 1;
    }
    assert_eq!(checked, 27);
    game.shutdown();
}

#[test]
fn solid_impacts_match_vanilla() {
    use crate::game::dragon_fight::tests::{heard, stand};

    let Some(text) = impacts() else { return };
    let dir = test_world();
    let (mut game, mut packets) = visit(&dir, 2);
    let dragon = arrive(&mut game);
    discard(&mut game, &[dragon]);
    stand(&mut game, [16.5, 180., 0.5]);
    let owner = thing(&mut game, "pig", [12.5, 180., 0.5]);
    let (id, uuid, _) = game.entities.identity(owner);
    let mut checked = 0;
    for line in text.lines().filter(|line| line.starts_with("impact ")) {
        let row: Vec<_> = line.split_whitespace().collect();
        let (_, blast) = shooter(row[1]);
        let target = thing(&mut game, row[2], [0.5, 180., 0.5]);
        let target_id = game.entities.identity(target).0;
        let ball = game.launch_fireball((id, uuid), [0.5, 183., 0.5], [0., -1., 0.], blast);
        game.entities.fireball_mut(ball).velocity = [0., -4., 0.];
        let shot_id = game.entities.identity(ball).0;
        heard(&mut packets);
        // Inspect both bodies at the end of the entity tick, before the sweep.
        game.tick_entities();
        let y = game.entities.fireball(ball).pos[1];
        assert!(
            (y - row[4].parse::<f64>().unwrap()).abs() < 1e-6,
            "{line}: {y}"
        );
        let hurt = match target.pool() {
            crate::entity::BOATS => game.entities.boat(target).hurt,
            crate::entity::CARTS => game.entities.cart(target).hurt,
            _ => 0.,
        };
        assert_eq!(hurt, row[6].parse::<f32>().unwrap(), "{line}");
        let gone = |id| {
            game.entities
                .by_id(id)
                .is_none_or(|s| game.entities.removed(s))
        };
        assert_eq!(gone(shot_id).to_string(), row[3], "{line}");
        assert_eq!(gone(target_id).to_string(), row[5], "{line}");
        let events = heard(&mut packets);
        let blasts = events.iter().filter(|event| event.starts_with("blast "));
        assert_eq!(blasts.count().to_string(), row[7], "{line}");
        game.sweep_entities();
        if let Some(slot) = game.entities.by_id(target_id) {
            discard(&mut game, &[slot]);
        }
        checked += 1;
    }
    assert_eq!(checked, 18);
    game.shutdown();
}

/// A dragon's fireball bursts on solid objects and does no harm.
#[test]
fn a_ball_bursts_on_things_and_spares_them() {
    let dir = test_world();
    let mut game = empty_end(&dir);
    lay_floor(&mut game);
    for (kind, top) in [
        ("oak_boat", 150.8625),
        ("end_crystal", 152.3),
        ("cushion", 150.55),
    ] {
        let slot = thing(&mut game, kind, [0.2, 150., 0.4]);
        let [burst, cloud] = drop_ball(&mut game, (0, 0), 160.);
        assert!((burst[1] - top).abs() < 1e-3, "{kind} {burst:?}");
        assert_eq!(burst, cloud);
        assert!(!game.entities.removed(slot), "{kind}");
        discard(&mut game, &[slot]);
    }
    game.shutdown();
}

/// Where a dragon's fireball bursts and its breath gathers, beside and on top
/// of all sorts of things.
#[test]
fn balls_match_vanilla() {
    let Some(text) = recording("balls") else {
        return;
    };
    let dir = test_world();
    let mut game = empty_end(&dir);
    lay_floor(&mut game);
    game.players[0].position = [0.5, 150., 40.5];
    let pig = thing(&mut game, "pig", [10.5, 150., 10.5]);
    let owner = |game: &Game, slot| {
        let (id, uuid, _) = game.entities.identity(slot);
        (id, uuid)
    };
    let nobody = owner(&game, pig);
    let mut lines = text.lines().peekable();
    let mut checked = 0;
    while let Some(line) = lines.next() {
        let Some((what, rest)) = line
            .strip_prefix("ball ")
            .and_then(|line| line.split_once(" gone true at "))
        else {
            continue;
        };
        let theirs: Vec<f64> = rest
            .split(' ')
            .take(7)
            .filter_map(|v| v.parse().ok())
            .collect();
        let row: Vec<&str> = what.split(' ').collect();
        let number = |at: usize| row[at].parse::<f64>().unwrap();
        let near = |x: f64, y: f64, z: f64| [0.5 + x, 150. + y, 0.5 + z];
        let (mut slack, mut from, mut by) = (1e-6, 154., nobody);
        let around: Vec<Slot> = match row[..] {
            ["alone"] => vec![],
            ["own"] => {
                // It drifts a little before it is hit.
                (slack, from) = (0.1, 168.);
                let dragon = summon(&mut game, dragon::NAME, near(0., 0., 0.));
                game.dragon_turn(dragon);
                by = owner(&game, dragon);
                vec![dragon]
            }
            ["on", kind] => {
                from = 160.;
                vec![thing(&mut game, kind, [0.2, 150., 0.4])]
            }
            ["two", ..] => vec![
                thing(&mut game, "pig", near(number(1), 0., 0.)),
                thing(&mut game, "pig", near(0., 0., number(2))),
            ],
            ["player", mode] => {
                let player = &mut game.players[0];
                player.position = [2.5, 150., 0.5];
                player.game_mode = match mode {
                    "creative" => GameMode::Creative,
                    "spectator" => GameMode::Spectator,
                    _ => GameMode::Survival,
                };
                vec![]
            }
            [kind, ..] => vec![thing(
                &mut game,
                kind,
                near(number(1), number(2), number(3)),
            )],
            [] => unreachable!(),
        };
        let ours = drop_ball(&mut game, by, from).concat();
        for (ours, theirs) in ours.iter().zip(&theirs) {
            assert!((ours - theirs).abs() < slack, "{line}: {ours:?}");
        }
        assert_eq!(theirs.len(), 6);
        assert!(!around.iter().any(|&slot| game.entities.removed(slot)));
        if let Some(health) = lines.next_if(|line| line.starts_with("  health "))
            && let Some(&slot) = around.first().filter(|slot| slot.is_mob())
        {
            let health = health.split_whitespace().nth(1).unwrap();
            assert_eq!(format!("{:?}", game.entities.mob(slot).health), health);
        }
        discard(&mut game, &around);
        checked += 1;
    }
    assert!(checked > 75, "{checked}");
    game.shutdown();
}

/// Blows and shots at the head, body and tail of a dragon in the air and on
/// its perch.
#[test]
fn blows_match_vanilla() {
    let Some(text) = recording("blows") else {
        return;
    };
    let dir = test_world();
    let mut game = empty_end(&dir);
    let middle = [0.5, 150., 0.5];
    // The probe strikes without asking how far away it stands.
    let mut list = Compound::new();
    let reach = attributes::Change::Base(64.);
    attributes::change(&mut list, "minecraft:entity_interaction_range", 3., reach);
    game.players[0].attributes = Some(Box::new(list));
    promote(&mut game);
    let mut checked = 0;
    for line in text.lines().filter(|line| line.starts_with("blow ")) {
        let row: Vec<&str> = line.split(' ').collect();
        let number = |at: usize| row[at].parse::<f64>().unwrap();
        let [_, sitting, way, part, ..] = row[..] else {
            panic!("{line}");
        };
        let weapon = match way {
            "sword" | "sprint" | "fall" => "iron_sword",
            "knock" => "iron_sword[enchantments={knockback:2}]",
            "fire" => "iron_sword[enchantments={fire_aspect:1}]",
            "mace" => "mace",
            "fist" | "arrow" | "punch" | "flame" | "trident" => "air",
            _ => continue,
        };
        let part = match part {
            "head" => HEAD,
            "body" => dragon::BODY,
            _ => 4,
        };
        let falls = match way {
            "fall" => 1.,
            "mace" => 4.,
            _ => 0.,
        };
        let give = format!("item replace entity @s weapon.mainhand with {weapon}");
        commands::execute(&mut game, 0, &give);
        let slot = summon(&mut game, dragon::NAME, middle);
        let id = game.entities.mob(slot).id;
        game.players[0].position = [0.5, 190., 0.5];
        for _ in 0..14 {
            pin(&mut game, id, middle, phase(sitting));
            game.dragon_turn(slot);
        }
        pin(&mut game, id, middle, phase(sitting));
        let ticks = game.ticks;
        let player = &mut game.players[0];
        player.position = [0.5, 150., 7.5];
        (player.yaw, player.pitch) = (180., 0.);
        player.motion = Default::default();
        player.known_movement = [0.; 3];
        player.sprinting = way == "sprint";
        player.on_ground = falls == 0.;
        player.vitals.fall_distance = falls;
        player.tracking.insert(id);
        player.last_attack = None;
        player.update_attack_item(ticks.saturating_sub(100));
        let by = (player.entity_id, player.uuid.as_u128());
        let shot = row.iter().position(|&word| word == "shot").map(|at| {
            let bounds = game.dragon(slot).boxes()[part];
            let mut from: [f64; 3] = std::array::from_fn(|i| (bounds.min[i] + bounds.max[i]) / 2.);
            from[1] = bounds.max[1] + 1.2;
            let kind = if way == "trident" { way } else { "arrow" };
            let shot = summon(&mut game, &format!("minecraft:{kind}"), from);
            let arrow = game.entities.arrow_mut(shot);
            (arrow.owner_id, arrow.owner) = by;
            arrow.velocity = [0., -2., 0.];
            arrow.fire = if way == "flame" { 2000 } else { 0 };
            game.tick_arrow(shot);
            (at, shot, from)
        });
        if shot.is_none() {
            game.attack(0, id + part as i32 + 1);
        }
        let mob = game.entities.mob(slot);
        assert_eq!(format!("{:?}", mob.health), row[4], "{line}");
        // A shot straight from above pushes it any way it likes.
        let ours = [mob.vel[0].hypot(mob.vel[2]), mob.vel[1]];
        let theirs = [number(5).hypot(number(7)), number(6)];
        assert!(
            (0..2).all(|i| (ours[i] - theirs[i]).abs() < 1e-6),
            "{line}: {:?}",
            mob.vel
        );
        assert!(shot.is_some() || mob.vel[2] <= 0., "{line}: {:?}", mob.vel);
        assert_eq!(mob.fire.max(0), 0, "{line}");
        let player = &game.players[0];
        let wear = player.inventory.main_hand();
        let wear = wear
            .integer_component("minecraft:damage", Some(0))
            .unwrap_or(0);
        assert_eq!(wear.to_string(), row[13], "{line}");
        assert_eq!(player.vitals.fall_distance, number(15), "{line}");
        assert_eq!(player.sprinting.to_string(), row[17], "{line}");
        if let Some((at, shot, from)) = shot {
            let arrow = game.entities.arrow(shot);
            assert_eq!(arrow.removed.to_string(), row[at + 1], "{line}");
            // Which way its head and tail sway is up to chance, so only the
            // height can be compared.
            let landing = [from[0], number(at + 3), from[2]];
            for i in 0..3 {
                let gap = (arrow.pos[i] - landing[i]).abs();
                assert!(gap < 1e-3, "{line}: {:?}", arrow.pos);
                let gap = (arrow.velocity[i] - number(at + 5 + i)).abs();
                assert!(gap < 1e-6, "{line}: {:?}", arrow.velocity);
            }
            assert_eq!((arrow.fire > 0).to_string(), row[at + 9], "{line}");
            discard(&mut game, &[shot]);
        }
        discard(&mut game, &[slot]);
        checked += 1;
    }
    assert_eq!(checked, 66);
    game.shutdown();
}

// Load the saved phase before the first turn can choose a new one.
fn loaded_dragon(game: &mut Game, [x, _, z]: [f64; 3]) -> Slot {
    crate::game::entity_chunks::tests::load(game, crate::world::chunk::ChunkPos::containing(x, z));
    game.fight_dragon().unwrap()
}

#[test]
fn strafing_dragon_loses_its_target_on_the_first_turn_after_reload() {
    let dir = test_world();
    let (mut game, _packets) = visit(&dir, 2);
    let slot = arrive(&mut game);
    game.dragon_mut(slot).enter(Phase::Strafing);
    let pos = game.entities.mob(slot).pos;
    game.shutdown();

    let (mut game, _packets) = visit(&dir, 2);
    let slot = loaded_dragon(&mut game, pos);
    assert_eq!(game.dragon(slot).phase, Phase::Strafing);
    step(&mut game);
    assert_eq!(game.dragon(slot).phase, Phase::Circling);
    game.shutdown();
}

/// Dragons that vanilla saved in the air, on the perch and halfway through
/// their death.
#[test]
fn vanilla_dragons_load() {
    let Ok(folder) = std::env::var("GLOWBERRY_FIGHT_TRACE") else {
        return;
    };
    for name in ["halt-1", "halt-2", "halt-3"] {
        let text = std::fs::read_to_string(format!("{folder}/{name}/halt.txt")).unwrap();
        let row: Vec<&str> = text.split_whitespace().collect();
        let (was, health) = (phase(row[0]), row[11].parse().unwrap());
        let dir = test_world();
        copy_world(format!("{folder}/{name}/worlds/halt").as_ref(), &dir.0);
        let (mut game, _packets) = visit(&dir, 2);
        let pos = [1, 2, 3].map(|i| row[i].parse().unwrap());
        let slot = loaded_dragon(&mut game, pos);
        let mob = game.entities.mob(slot);
        assert_eq!(
            (mob.health, game.dragon(slot).phase),
            (health, was),
            "{name}"
        );
        step(&mut game);
        if was == Phase::Strafing {
            assert_eq!(game.dragon(slot).phase, Phase::Circling);
        }
        if name == "halt-2" {
            let mut left = 0;
            while !game.battle().record.killed {
                step(&mut game);
                left += 1;
                assert!(left < 150);
            }
            // One of the hundred ticks it had left went by as it loaded.
            assert_eq!(left, 99);
            assert!(game.fight_dragon().is_none());
        }
        game.shutdown();
    }
}

#[test]
fn dragon_wing_carries_vertical_speed_once() {
    let dir = test_world();
    let mut game = empty_end(&dir);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let middle = [0.5, 150., 0.5];
    let slot = summon(&mut game, dragon::NAME, middle);
    let id = game.entities.mob(slot).id;
    pin(&mut game, id, middle, phase("0"));
    let p = &mut game.players[0];
    p.game_mode = GameMode::Survival;
    p.position = [7.2, 151., 0.5];
    p.spawn_protection = 0;
    p.on_ground = false;
    p.motion = Default::default();
    p.nudge([0., 0.25, 0.]);
    game.update_view_centre(0);
    step(&mut game);
    assert!(game.players[0].vitals.health < 20.);
    let vy = game.players[0].motion.velocity()[1];
    let expected = (0.25 + 0.2 - 0.08) * 0.98;
    assert!((vy - expected).abs() < 1e-6, "{vy}");
    game.shutdown();
}
