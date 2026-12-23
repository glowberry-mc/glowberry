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
fn isolated_dust_starts_as_a_cross_and_powers_a_lamp() {
    let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(4, 4, 4));
    let wire = Pos::new(2, 3, 2);
    let lamp = Pos::new(3, 3, 2);
    sim.set(Pos::new(2, 0, 2), "stone").unwrap();
    sim.set(Pos::new(2, 1, 2), "redstone_torch").unwrap();
    sim.set(Pos::new(2, 2, 2), "stone").unwrap();
    sim.set(lamp, "redstone_lamp").unwrap();
    sim.place(wire, "redstone_wire").unwrap();
    assert_eq!(
        sim.get(wire),
        "minecraft:redstone_wire[east=side,north=side,power=15,south=side,west=side]"
    );
    for _ in 0..4 {
        sim.step();
    }
    assert_eq!(sim.get(lamp), "minecraft:redstone_lamp[lit=true]");
}

#[test]
fn refused_placement_leaves_the_target_alone() {
    let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(4, 4, 4));
    let pos = Pos::new(2, 2, 2);
    for original in ["air", "stone"] {
        sim.set(pos, original).unwrap();
        sim.drain_changes();
        assert!(matches!(
            sim.place(pos, "redstone_wire"),
            Err(Error::BadState(_))
        ));
        assert_eq!(sim.get(pos), format!("minecraft:{original}"));
        assert!(sim.drain_changes().is_empty());
    }
}

#[test]
fn diodes_placed_against_power_switch_on_next_tick() {
    for (diode, props) in [("repeater", "delay=3"), ("comparator", "mode=subtract")] {
        let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(4, 2, 4));
        let pos = Pos::new(3, 1, 2);
        sim.set(Pos::new(3, 0, 2), "stone").unwrap();
        sim.set(Pos::new(2, 1, 2), "redstone_block").unwrap();
        sim.place(pos, &format!("{diode}[facing=west,{props}]"))
            .unwrap();
        let placed = sim.get(pos);
        assert!(
            placed.contains(props) && placed.contains("powered=false"),
            "{placed}"
        );
        sim.step();
        assert_eq!(
            sim.get(pos),
            placed.replace("powered=false", "powered=true")
        );
    }
}

#[test]
fn detector_reads_open_sky_before_the_first_step() {
    let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(16, 2, 1));
    for x in [0, 16] {
        let pos = Pos::new(x, 1, 0);
        sim.set(pos, "daylight_detector").unwrap();
        sim.use_block(pos).unwrap();
        assert_eq!(
            sim.get(pos),
            "minecraft:daylight_detector[inverted=true,power=0]"
        );
        assert_eq!(sim.tick(), 0);
    }
}

#[test]
fn fill_orders_each_axis_and_writes_x_first() {
    let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(4, 4, 4));
    sim.fill(Pos::new(3, 1, 3), Pos::new(2, 2, 2), "stone")
        .unwrap();
    let positions: Vec<_> = sim
        .drain_changes()
        .into_iter()
        .map(|change| change.pos)
        .collect();
    assert_eq!(
        positions,
        [
            Pos::new(2, 1, 2),
            Pos::new(3, 1, 2),
            Pos::new(2, 2, 2),
            Pos::new(3, 2, 2),
            Pos::new(2, 1, 3),
            Pos::new(3, 1, 3),
            Pos::new(2, 2, 3),
            Pos::new(3, 2, 3),
        ]
    );
}

#[test]
fn only_executed_events_are_reported_in_order() {
    let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(5, 2, 5));
    let base = Pos::new(2, 1, 2);
    let power = Pos::new(2, 1, 1);
    let note = Pos::new(4, 1, 4);
    sim.set(base, "sticky_piston[facing=east]").unwrap();
    sim.set(Pos::new(3, 1, 2), "stone").unwrap();
    sim.set(power, "redstone_block").unwrap();
    sim.set(power, "air").unwrap();
    sim.step();
    assert!(sim.drain_events().is_empty());

    sim.set(note, "note_block").unwrap();
    sim.use_block(note).unwrap();
    sim.set(power, "redstone_block").unwrap();
    // Request the same stroke again while the first one is still queued.
    sim.set(Pos::new(2, 1, 3), "stone").unwrap();
    assert!(sim.drain_events().is_empty());
    let tick = sim.step();
    assert_eq!(
        sim.drain_events(),
        [
            Event {
                tick,
                pos: note,
                kind: 0,
                data: 0
            },
            Event {
                tick,
                pos: base,
                kind: 0,
                data: 5
            },
        ]
    );
    let moving = sim
        .drain_changes()
        .into_iter()
        .find(|change| change.state.starts_with("minecraft:moving_piston["))
        .unwrap();
    assert_eq!(moving.tick, tick);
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
            tick: 2,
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

#[test]
fn falling_sand_releases_the_plate_on_top() {
    let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(2, 4, 2));
    let sand = Pos::new(1, 2, 1);
    let plate = Pos::new(1, 3, 1);
    sim.set(sand, "sand").unwrap();
    sim.place(plate, "stone_pressure_plate").unwrap();
    sim.drain_changes();
    sim.step();
    assert!(sim.drain_changes().is_empty());
    sim.step();
    let changes = sim.drain_changes();
    assert_eq!(
        changes.iter().map(|c| c.pos).collect::<Vec<_>>(),
        [sand, plate]
    );
    assert!(
        changes
            .iter()
            .all(|c| c.tick == 2 && c.state == "minecraft:air")
    );
}

#[test]
fn connecting_blocks_pulse_a_watching_observer() {
    for name in ["oak_fence", "glass_pane", "iron_bars"] {
        let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(4, 4, 4));
        let observer = Pos::new(1, 1, 1);
        let watched = Pos::new(2, 1, 1);
        sim.set(observer, "observer[facing=east]").unwrap();
        sim.place(watched, name).unwrap();
        for _ in 0..4 {
            sim.step();
        }
        sim.drain_changes();
        sim.place(Pos::new(2, 1, 2), name).unwrap();
        assert!(sim.get(watched).contains("south=true"), "{name}");
        for _ in 0..4 {
            sim.step();
        }
        let pulses: Vec<_> = sim
            .drain_changes()
            .into_iter()
            .filter(|change| change.pos == observer)
            .map(|change| (change.tick, change.state.contains("powered=true")))
            .collect();
        assert_eq!(pulses, [(6, true), (8, false)], "{name}");
    }
}

#[test]
fn sniffer_eggs_hatch_in_three_stages_and_faster_on_moss() {
    for (floor, stage) in [("stone", 8000), ("moss_block", 4000)] {
        let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(2, 3, 2));
        let egg = Pos::new(1, 1, 1);
        sim.set(Pos::new(1, 0, 1), floor).unwrap();
        sim.place(egg, "sniffer_egg").unwrap();
        sim.drain_changes();
        for _ in 0..stage * 3 + 900 {
            sim.step();
        }
        let changes = sim.drain_changes();
        let states: Vec<_> = changes.iter().map(|c| c.state.as_str()).collect();
        assert_eq!(
            states,
            [
                "minecraft:sniffer_egg[hatch=1]",
                "minecraft:sniffer_egg[hatch=2]",
                "minecraft:air"
            ]
        );
        let mut last = 0;
        for change in changes {
            let took = change.tick - last;
            assert!((stage..=stage + 300).contains(&took), "{floor} {took}");
            last = change.tick;
        }
    }
}
