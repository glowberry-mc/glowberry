//! Vanilla's redstone components. Each was written against the traces
//! `tools/redstone-probe` records from vanilla, not from its code.

mod analog;
mod daylight;
mod diode;
pub mod doors;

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

mod switch;
pub use analog::{Fill, held, inventory_signal, read as read_analog};
pub use daylight::{is_detector as is_daylight_detector, measure as measure_daylight};
pub use diode::refresh_output;
pub use switch::{press_button, pull_lever};

pub use openable::{
    door_changed, door_powered, gate_changed, hopper_changed, placed, swing_sound, trapdoor_changed,
};
pub use piston::Structure;
pub use plate::{is_plate, stepped_on};
pub use simple::prime;
pub use simple::{notify_switch, switch_power, switch_removed, switch_strong_power};
pub use target::{hit as hit_target, is_target};
pub use tripwire::{entered as entered_tripwire, is_tripwire};

use crate::block::Behaviour;

pub fn family<W: crate::block::Host>(name: &str) -> Option<&'static Behaviour<W>> {
    Some(match name {
        "lever" => &Behaviour::LEVER,
        _ if name.ends_with("_button") => &Behaviour::BUTTON,
        "redstone_wire" => &Behaviour::WIRE,
        "redstone_torch" => &Behaviour::REDSTONE_TORCH,
        "redstone_wall_torch" => &Behaviour::REDSTONE_WALL_TORCH,
        "repeater" => &Behaviour::REPEATER,
        "comparator" => &Behaviour::COMPARATOR,
        "redstone_block" => &Behaviour::REDSTONE_BLOCK,
        _ if name.ends_with("copper_bulb") => &Behaviour::BULB,
        "redstone_lamp" => &Behaviour::LAMP,
        "daylight_detector" => &Behaviour::DETECTOR,
        "tnt" => &Behaviour::TNT,
        "trapped_chest" => &Behaviour::TRAPPED_CHEST,
        _ if name.ends_with("lightning_rod") => &Behaviour::ROD,
        "target" => &Behaviour::TARGET,
        "tripwire" => &Behaviour::TRIPWIRE,
        "tripwire_hook" => &Behaviour::HOOK,
        _ if name.ends_with("_pressure_plate") => &Behaviour::PLATE,
        "dispenser" | "dropper" => &Behaviour::DISPENSER,
        "note_block" => &Behaviour::NOTE_BLOCK,
        "piston" | "sticky_piston" => &Behaviour::PISTON,
        "piston_head" => &Behaviour::PISTON_HEAD,
        "observer" => &Behaviour::OBSERVER,
        _ => return None,
    })
}
