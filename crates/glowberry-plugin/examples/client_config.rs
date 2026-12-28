//! Optional fixture for the client-config bot.
#![cfg(target_arch = "wasm32")]

use glowberry_plugin::{ClientReply, Player, plugin, register_command};

plugin!(init = init, command = command, client = reply);

fn init() {
    assert!(register_command("clientconfig", 2, 0));
}

fn command(player: Player, _: i32) {
    assert!(player.remove_pack(None));
    assert!(player.push_pack([42; 16], "https://example.org/a", "", true, Some("Switch")));
}

fn reply(player: Player, reply: ClientReply<'_>) {
    match reply {
        ClientReply::Pack { id, status: 0 } if id == [42; 16] => {
            assert!(player.store_cookie("demo:play", &[0, 255]));
            assert!(player.request_cookie("demo:play"));
        }
        ClientReply::Cookie {
            key: "demo:play",
            value: Some([0, 255]),
        } => {
            assert!(player.reconfigure());
            assert!(player.remove_pack(Some([42; 16])));
            assert!(player.report_details(&[("Build", "42")]));
            assert!(player.request_cookie("demo:missing"));
        }
        ClientReply::Cookie {
            key: "demo:missing",
            value: None,
        } => {
            assert!(player.report_details(&[("Result", "returned")]));
        }
        _ => {}
    }
}
