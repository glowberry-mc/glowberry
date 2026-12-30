use super::*;

fn pos(x: i32, z: i32) -> ChunkPos {
    ChunkPos { x, z }
}

/// Tickets of kinds Glowberry doesn't use go back to vanilla as they came.
#[test]
fn other_tickets_are_kept() {
    let ticket = |kind: &str, at: [i32; 2]| {
        Tag::compound(
            Compound::new()
                .with("type", kind)
                .with("level", LEVEL)
                .with("chunk_pos", Tag::int_array(at.to_vec())),
        )
    };
    let portal = ticket("minecraft:portal", [9, 9]);
    let data = Compound::new().with(
        "tickets",
        Tag::list(vec![portal.clone(), ticket(KIND, [-1, 0])]),
    );
    let mut forced = Forced::decode(&data);
    assert_eq!(forced.chunks(), [pos(-1, 0)]);
    assert!(forced.snapshot().is_none(), "nothing has changed");
    assert!(forced.set(pos(0, 0), true));
    assert!(!forced.set(pos(0, 0), true));
    let tickets = [ticket(KIND, [0, 0]), ticket(KIND, [-1, 0]), portal.clone()];
    let saved = forced.snapshot().unwrap();
    assert_eq!(saved.list("tickets").unwrap(), tickets);
    forced.clear();
    let saved = forced.snapshot().unwrap();
    assert_eq!(saved.list("tickets").unwrap(), [portal]);
}

/// A chunk in someone's view ticks in full whatever forces it.
#[test]
fn views_wake_the_edges() {
    let mut forced = Forced::default();
    forced.set(pos(0, 0), true);
    forced.refresh(&[View {
        center: pos(3, 0),
        radius: 1,
    }]);
    assert!(!forced.entities_wait(pos(0, 0)));
    assert!(forced.entities_wait(pos(-1, 0)) && !forced.still(pos(-1, 0)));
    assert!(forced.still(pos(-2, 0)));
    assert!(!forced.entities_wait(pos(2, 0)));
    assert!(!forced.holds(pos(3, 0)));
}

#[test]
fn player_and_forced_rings_use_the_strongest_ticket() {
    let area = PlayerArea {
        view: 8,
        simulation: 5,
    };
    let players = [0, 12].map(|x| View {
        center: pos(x, 0),
        radius: 2,
    });
    let mut forced = Forced::default();
    forced.set(pos(8, 0), true);
    forced.refresh_players(area, [(1, players[0])], &players[1..]);
    assert!(!forced.entities_wait(pos(5, 5)));
    assert!(forced.entities_wait(pos(6, 0)) && !forced.still(pos(6, 0)));
    assert!(forced.entities_wait(pos(7, 0)) && !forced.still(pos(7, 0)));
    assert!(!forced.entities_wait(pos(8, 0)));
    assert!(forced.still(pos(7, 7)));
    forced.refresh_players(area, [(1, players[0]), (2, players[1])], &[]);
    assert!(!forced.entities_wait(pos(7, 0)));
    assert!(forced.entities_wait(pos(6, 0)));
}

#[test]
fn ticket_strength_matches_all_nearby_views() {
    crate::checks::compare(
        0..128,
        |rng| {
            (0..12)
                .map(|_| {
                    (
                        rng.below(4),
                        pos(rng.between(-9, 9) as i32, rng.between(-9, 9) as i32),
                        rng.between(2, 12) as u8,
                        rng.between(2, 12) as u8,
                    )
                })
                .collect()
        },
        |_| vec![],
        |steps| {
            let Some(&(_, _, view, simulation)) = steps.first() else {
                return Ok(());
            };
            let area = PlayerArea { view, simulation };
            let mut forced = Forced::default();
            let mut views = vec![];
            let mut exits = vec![];
            for &(kind, center, radius, _) in steps {
                match kind {
                    0 => {
                        forced.set(center, true);
                    }
                    1 => exits.push(View { center, radius: 1 }),
                    _ => views.push(View {
                        center,
                        radius: i32::from(radius.min(view)),
                    }),
                }
            }
            forced.refresh_players(area, (0..).zip(views.iter().copied()), &exits);
            for x in -12..=12 {
                for z in -12..=12 {
                    let at = pos(x, z);
                    let distance = |c: ChunkPos| c.x.abs_diff(x).max(c.z.abs_diff(z));
                    let player = views
                        .iter()
                        .filter(|&&v| area.contains(v, at) || v.sends(at))
                        .map(|v| distance(v.center))
                        .min();
                    let ticket = forced
                        .chunks
                        .iter()
                        .copied()
                        .map(distance)
                        .filter(|&d| d <= 2)
                        .min();
                    let edge = u32::from(simulation.min(view));
                    for (activity, radius, reach) in [
                        (Activity::Block, edge + 1, 1),
                        (Activity::Entity, edge, 0),
                        (Activity::LoadedCondition, u32::from(view), 0),
                    ] {
                        let waits = player.is_none_or(|d| d > radius)
                            && ticket.is_none_or(|d| d > reach)
                            && !exits.iter().any(|v| v.contains(at));
                        if waits != forced.waits(at, activity) {
                            return Err(format!(
                                "at {at:?}, radius {radius}, reach {reach}, expected wait {waits}"
                            ));
                        }
                    }
                }
            }
            Ok(())
        },
    )
}

#[test]
fn loaded_condition_follows_each_connection_across_a_view_change() {
    let area = PlayerArea {
        view: 3,
        simulation: 2,
    };
    let at = |x| View {
        center: pos(x, 0),
        radius: 3,
    };
    let alice = (1, at(0));
    let moved = (1, at(20));
    let arrival = (3, at(20));
    for bob in [None, Some((2, at(40)))] {
        // Old and new sites during the next tick function, then after it.
        for (case, before, after, during, later) in [
            (
                "stay",
                Some(alice),
                Some(alice),
                [true, false],
                [true, false],
            ),
            (
                "move",
                Some(alice),
                Some(moved),
                [true, false],
                [false, true],
            ),
            ("leave", Some(alice), None, [false, false], [false, false]),
            ("arrive", None, Some(arrival), [false, true], [false, true]),
            (
                "replace",
                Some(alice),
                Some(arrival),
                [false, true],
                [false, true],
            ),
        ] {
            let mut forced = Forced::default();
            forced.refresh_players(area, before.into_iter().chain(bob), &[]);
            forced.advance_loaded_condition();
            forced.refresh_players(area, bob.into_iter().chain(after), &[]);
            let loaded =
                |f: &Forced| [0, 20].map(|x| !f.waits(pos(x, 0), Activity::LoadedCondition));
            assert_eq!(
                loaded(&forced),
                during,
                "{case}, second player {}",
                bob.is_some()
            );
            forced.advance_loaded_condition();
            assert_eq!(
                loaded(&forced),
                later,
                "{case}, second player {}",
                bob.is_some()
            );
        }
    }
}
