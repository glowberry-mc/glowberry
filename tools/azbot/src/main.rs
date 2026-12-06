//! Joins a server, chats, walks forward for a few seconds and reports.
//!
//! Usage: `cargo run --release -- <name> [address]`. Exits 0 once done, 1 if
//! the server disconnects it. Azalea logs any packet it fails to parse.
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

use azalea::{ClientInformation, WalkDirection, core::position::ChunkPos, prelude::*};

static TICKS: AtomicU32 = AtomicU32::new(0);
static RAM_READY: AtomicBool = AtomicBool::new(false);

#[tokio::main]
async fn main() -> AppExit {
    let name = std::env::args().nth(1).unwrap_or("bot".into());
    let addr = std::env::args().nth(2).unwrap_or("127.0.0.1:25599".into());
    let mut args = std::env::args().skip(3);
    let mut state = State::default();
    if args.next().as_deref() == Some("--ram") {
        let coordinates = args.next().and_then(|x| {
            let z = args.next()?;
            Some((x.parse().ok()?, z.parse().ok()?))
        });
        let Some(coordinates) = coordinates else {
            eprintln!("usage: azbot <name> <address> --ram <x> <z>");
            std::process::exit(2);
        };
        state.ram_position = Some(coordinates);
    }
    ClientBuilder::new()
        .set_handler(handle)
        .set_state(state)
        .start(Account::offline(&name), addr.as_str())
        .await
}

#[derive(Clone, Component, Default)]
pub struct State {
    ram_position: Option<(f64, f64)>,
    ram_chunks: Arc<Mutex<HashSet<ChunkPos>>>,
}

async fn handle(bot: Client, event: Event, state: State) -> eyre::Result<()> {
    if let Some((x, z)) = state.ram_position {
        match event {
            Event::Init => bot.set_client_information(ClientInformation {
                view_distance: 10,
                ..Default::default()
            })?,
            Event::Spawn => bot.write_command_packet(&format!("tp {x} -60 {z}")),
            Event::Tick => {
                if let Ok(position) = bot.position()
                    && (position.x - x).abs() < 0.1
                    && (position.z - z).abs() < 0.1
                    && !RAM_READY.swap(true, Ordering::Relaxed)
                {
                    println!("ram ready");
                }
            }
            Event::ReceiveChunk(chunk) => {
                let mut received = state.ram_chunks.lock().expect("chunk log");
                // Both servers send this inner square at view distance 10.
                // Check it before starting the quiet period, even on a slow JVM.
                let centre_x = (x.floor() as i32).div_euclid(16);
                let centre_z = (z.floor() as i32).div_euclid(16);
                if chunk.x.abs_diff(centre_x) <= 6
                    && chunk.z.abs_diff(centre_z) <= 6
                    && received.insert(chunk)
                    && received.len() == 13 * 13
                {
                    println!("ram inner view ready");
                }
                println!("ram chunk");
            }
            Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
                eprintln!("benchmark bot failed: {event:?}");
                std::process::exit(1);
            }
            _ => {}
        }
        return Ok(());
    }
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
