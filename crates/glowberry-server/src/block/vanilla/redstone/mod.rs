//! Vanilla's redstone components. Each was written against the traces
//! `tools/redstone-probe` records from vanilla, not from its code.

mod analog;
mod daylight;
mod diode;
pub(crate) mod dispenser;
mod note;
mod observer;
mod openable;
mod piston;
mod plate;
mod rod;
mod simple;
pub use rod::strike_rod;
mod target;
mod torch;
mod tripwire;
mod wire;

#[cfg(test)]
pub(in crate::block) use self::{
    analog::TRAPPED_CHEST,
    diode::{COMPARATOR, REPEATER},
    observer::OBSERVER,
    rod::ROD,
    torch::{REDSTONE_TORCH, REDSTONE_WALL_TORCH},
};
pub use analog::{inventory_signal, read as read_analog};
pub use daylight::{is_detector as is_daylight_detector, measure as measure_daylight};
pub(in crate::block) use diode::refresh_output;
pub use dispenser::{Dispense, dispense_slot};
pub use openable::{
    door_changed, door_powered, gate_changed, hopper_changed, placed, swing_sound, trapdoor_changed,
};
pub use piston::{Structure, advance as advance_moving_block};
pub use plate::{is_plate, stepped_on};
pub(super) use simple::prime;
pub use simple::{notify_switch, switch_power, switch_removed, switch_strong_power};
pub use target::{hit as hit_target, is_target};
pub use tripwire::{entered as entered_tripwire, is_tripwire};

use crate::block::Behaviour;

pub(super) fn family(name: &str) -> Option<&'static Behaviour> {
    Some(match name {
        "redstone_wire" => &wire::WIRE,
        "redstone_torch" => &torch::REDSTONE_TORCH,
        "redstone_wall_torch" => &torch::REDSTONE_WALL_TORCH,
        "repeater" => &diode::REPEATER,
        "comparator" => &diode::COMPARATOR,
        "redstone_block" => &simple::REDSTONE_BLOCK,
        "redstone_lamp" => &simple::LAMP,
        "daylight_detector" => &daylight::DETECTOR,
        "tnt" => &simple::TNT,
        "trapped_chest" => &analog::TRAPPED_CHEST,
        _ if name.ends_with("lightning_rod") => &rod::ROD,
        "target" => &target::TARGET,
        "tripwire" => &tripwire::TRIPWIRE,
        "tripwire_hook" => &tripwire::HOOK,
        _ if name.ends_with("_pressure_plate") => &plate::PLATE,
        "dispenser" | "dropper" => &dispenser::DISPENSER,
        "note_block" => &note::NOTE_BLOCK,
        "piston" | "sticky_piston" => &piston::PISTON,
        "piston_head" => &piston::PISTON_HEAD,
        "observer" => &observer::OBSERVER,
        _ => return None,
    })
}
