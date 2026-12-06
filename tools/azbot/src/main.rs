//! Joins a server, chats, walks forward for a few seconds and reports.
//!
//! Usage: `cargo run --release -- <name> [address]`. Exits 0 once done, 1 if
//! the server disconnects it. Azalea logs any packet it fails to parse.
use std::sync::atomic::{AtomicU32, Ordering};

use azalea::{WalkDirection, prelude::*};

static TICKS: AtomicU32 = AtomicU32::new(0);

#[tokio::main]
async fn main() -> AppExit {
    let name = std::env::args().nth(1).unwrap_or("bot".into());
    let addr = std::env::args().nth(2).unwrap_or("127.0.0.1:25599".into());
    ClientBuilder::new()
        .set_handler(handle)
        .start(Account::offline(&name), addr.as_str())
        .await
}

#[derive(Clone, Component, Default)]
pub struct State {}

async fn handle(bot: Client, event: Event, _state: State) -> eyre::Result<()> {
    match event {
        Event::Login => println!("[{}] login", bot.username()),
        Event::Spawn => {
            println!("[{}] spawned at {:?}", bot.username(), bot.position());
            bot.chat(format!("hello from {}", bot.username()));
            bot.walk(WalkDirection::Forward);
        }
        Event::Chat(m) => println!("[{}] chat: {}", bot.username(), m.message()),
        Event::Tick => {
            let t = TICKS.fetch_add(1, Ordering::Relaxed);
            if t == 100 {
                bot.walk(WalkDirection::None);
                println!("[{}] after walking: {:?}", bot.username(), bot.position());
            }
            if t == 200 {
                println!("[{}] done", bot.username());
                std::process::exit(0);
            }
        }
        Event::Disconnect(reason) => {
            println!("[{}] disconnected: {reason:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}
