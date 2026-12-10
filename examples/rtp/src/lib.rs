#![cfg(target_arch = "wasm32")]

use glowberry_plugin::{Player, random_f64, register_command};

const REACH: f64 = 10_000.0;
const HEIGHT: f64 = 150.0;

glowberry_plugin::plugin!(init = init, command = rtp);

fn init() {
    assert!(register_command("rtp", 2, 0));
}

fn rtp(player: Player, _handler: i32) {
    let coordinate = || (-REACH + random_f64() * (2.0 * REACH)).floor() + 0.5;
    player.teleport([coordinate(), HEIGHT, coordinate()], true);
}
