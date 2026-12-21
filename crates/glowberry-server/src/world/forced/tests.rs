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
