//! Size and linear memory probe. Keep a real circuit reachable in the bare
//! Wasm binary without imposing a binding or an allocator ABI on library users.

#![cfg_attr(target_arch = "wasm32", no_main)]

use glowberry_block_updates::{Pos, Sim};

// The piston_qc layout, with the floor at y = 0. A zero length run measures
// construction alone. Use a fresh Wasm instance for each measurement.
#[cfg_attr(target_arch = "wasm32", allow(unsafe_code))]
#[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
pub extern "C" fn piston_qc(steps: u32) -> u32 {
    let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(15, 15, 15));
    if steps == 0 {
        return sim.tick() as u32;
    }

    sim.fill(Pos::new(0, 0, 0), Pos::new(15, 0, 15), "stone")
        .unwrap();
    sim.set(Pos::new(4, 1, 4), "piston[facing=east]").unwrap();
    sim.set(Pos::new(5, 1, 4), "stone").unwrap();
    sim.drain_changes();
    let mut events = 0;
    for tick in 1..=steps {
        match tick {
            2 => sim.set(Pos::new(3, 2, 4), "redstone_block").unwrap(),
            6 => sim.set(Pos::new(4, 1, 5), "stone").unwrap(),
            12 => sim.set(Pos::new(3, 2, 4), "air").unwrap(),
            16 => sim.set(Pos::new(4, 1, 5), "air").unwrap(),
            _ => {}
        }
        sim.step();
        sim.drain_changes();
        events += sim.drain_events().len() as u32;
    }
    if steps >= 18 {
        assert_eq!(sim.get(Pos::new(6, 1, 4)), "minecraft:stone");
        assert_eq!(sim.state_id(Pos::new(5, 1, 4)), 0);
    }
    events
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    assert_eq!(piston_qc(200), 2);
}
