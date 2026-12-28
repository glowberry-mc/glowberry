//! Vanilla's redstone components. Each was written against the traces
//! `tools/redstone-probe` records from vanilla, not from its code.

mod analog;
mod catalyst;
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
pub mod sensor;
mod shrieker;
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
    door_changed, door_powered, gate_changed, hopper_changed, placed, swing_event, swing_sound,
    trapdoor_changed,
};
pub use piston::Structure;
pub use plate::{is_plate, stepped_on};
pub use simple::prime;
pub use simple::{notify_switch, switch_power, switch_removed, switch_strong_power};
pub use target::{hit as hit_target, is_target};
pub use tripwire::{entered as entered_tripwire, is_tripwire};

/// Wood sound set shared by buttons, plates, doors and gates.
fn wood_sound(name: &str) -> &'static str {
    if name.contains("bamboo") {
        "bamboo_wood"
    } else if name.contains("cherry") {
        "cherry_wood"
    } else if name.contains("crimson") || name.contains("warped") {
        "nether_wood"
    } else {
        "wooden"
    }
}
