//! Vanilla's redstone components. Each was written against the traces
//! `tools/redstone-probe` records from vanilla, not from its code.

mod analog;
mod diode;
mod dispenser;
mod note;
mod observer;
mod openable;
mod piston;
mod simple;
mod torch;
mod wire;

pub use analog::read as read_analog;
pub(in crate::block) use diode::refresh_output;
pub use dispenser::{Dispense, dispense_slot};
pub use openable::{
    door_changed, door_powered, gate_changed, hopper_changed, placed, swing_sound, trapdoor_changed,
};
pub use piston::{Structure, advance as advance_moving_block};
pub use simple::{notify_switch, switch_power, switch_removed, switch_strong_power};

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
        "tnt" => &simple::TNT,
        "trapped_chest" => &analog::TRAPPED_CHEST,
        "dispenser" | "dropper" => &dispenser::DISPENSER,
        "note_block" => &note::NOTE_BLOCK,
        "piston" | "sticky_piston" => &piston::PISTON,
        "piston_head" => &piston::PISTON_HEAD,
        "observer" => &observer::OBSERVER,
        _ => return None,
    })
}
