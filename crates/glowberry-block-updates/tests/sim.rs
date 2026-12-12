use glowberry_block_updates::{Error, Event, Pos, Sim};

#[test]
fn edits_are_checked_before_writing() {
    let min = Pos::new(-1, -1, -1);
    let max = Pos::new(1, 1, 1);
    let beyond = Pos::new(2, 1, 1);
    let mut sim = Sim::new(min, max);
    assert_eq!(sim.get(max), "minecraft:air");
    assert_eq!(sim.get(beyond), "minecraft:void_air");
    assert_eq!(
        sim.fill(min, beyond, "stone"),
        Err(Error::OutOfBounds(beyond))
    );
    assert_eq!(sim.use_block(beyond), Err(Error::OutOfBounds(beyond)));
    assert!(matches!(
        sim.place(min, "absent"),
        Err(Error::UnknownBlock(_))
    ));
    assert!(matches!(
        sim.set(min, "repeater[delay=5]"),
        Err(Error::BadState(_))
    ));
    assert!(sim.drain_changes().is_empty());

    sim.set(min, "minecraft:repeater[facing=west]").unwrap();
    sim.use_block(min).unwrap();
    assert_eq!(
        sim.get(min),
        "minecraft:repeater[delay=2,facing=west,locked=false,powered=false]"
    );
    let changes = sim.drain_changes();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[1].tick, 0);
    assert_eq!(changes[1].state, sim.get(min));
}

#[test]
fn pistons_can_break_blocks_but_cannot_push_them_out_of_bounds() {
    let mut sim = Sim::new(Pos::new(-2, 0, 0), Pos::new(0, 1, 0));
    let base = Pos::new(-1, 1, 0);
    let front = Pos::new(0, 1, 0);
    let power = Pos::new(-2, 1, 0);
    sim.set(base, "piston[facing=east]").unwrap();
    sim.set(front, "stone").unwrap();
    sim.set(power, "redstone_block").unwrap();
    sim.step();
    assert!(sim.drain_events().is_empty());
    assert_eq!(sim.get(front), "minecraft:stone");

    sim.set(Pos::new(0, 0, 0), "stone").unwrap();
    sim.set(front, "redstone_wire").unwrap();
    sim.drain_changes();
    sim.step();
    assert!(sim.get(front).starts_with("minecraft:moving_piston["));
    assert_eq!(
        sim.drain_events(),
        [Event {
            tick: 1,
            pos: base,
            kind: 0,
            data: 5
        }]
    );
    sim.step();
    assert_eq!(sim.step(), 4);
    assert!(sim.get(front).starts_with("minecraft:piston_head["));
    let changes = sim.drain_changes();
    assert_eq!(changes.first().unwrap().tick, 2);
    assert_eq!(changes.last().unwrap().tick, 4);
    assert!(sim.drain_events().is_empty());
}
