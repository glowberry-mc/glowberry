use super::*;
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
        let slot = arrive(&mut game);
        let mob = game.entities.mob(slot);
        assert_eq!(
            (mob.health, game.dragon(slot).phase),
            (health, was),
            "{name}"
        );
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
