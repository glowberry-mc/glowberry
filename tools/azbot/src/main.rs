//! Joins a server, chats, walks forward for a few seconds and reports.
//!
//! Usage: `cargo run --release -- <name> [address]`. Exits 0 once done, 1 if
//! the server disconnects it. Azalea logs any packet it fails to parse.
//!
//! With `--survival` it digs the block under its feet by hand instead, then
//! checks the drop landed in its inventory.
//!
//! With `--craft` it runs `/give @s oak_log 1`, crafts oak planks and then a
//! crafting table in the 2x2 player grid, and verifies `crafting_table x1`
//! landed in its inventory.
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
    let mut args = std::env::args().skip(3).peekable();
    let mut state = State::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ram" => {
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
            "--survival" => state.survival = true,
            "--craft" => state.craft = true,
            "--cmd" => {
                let Some(cmd) = args.next() else {
                    eprintln!("usage: azbot <name> <address> --cmd <command>");
                    std::process::exit(2);
                };
                state.commands.push(cmd);
            }
            _ => {}
        }
    }
    ClientBuilder::new()
        .set_handler(handle)
        .set_state(state)
        .start(Account::offline(&name), addr.as_str())
        .await
}

#[derive(Clone, Component, Default)]
pub struct State {
    survival: bool,
    craft: bool,
    ram_position: Option<(f64, f64)>,
    ram_chunks: Arc<Mutex<HashSet<ChunkPos>>>,
    commands: Vec<String>,
}

async fn handle(bot: Client, event: Event, state: State) -> eyre::Result<()> {
    if let Some((x, z)) = state.ram_position {
        match event {
            Event::Init | Event::Spawn => {
                // The configuration packet can go out before the Init handler.
                // Repeat in play so both servers use the same requested distance.
                bot.set_client_information(ClientInformation {
                    view_distance: 10,
                    ..Default::default()
                })?;
                if matches!(event, Event::Spawn) {
                    bot.write_command_packet(&format!("tp {x} -60 {z}"));
                }
            }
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
                let centre_x = (x.floor() as i32).div_euclid(16);
                let centre_z = (z.floor() as i32).div_euclid(16);
                let dx = chunk.x.abs_diff(centre_x);
                let dz = chunk.z.abs_diff(centre_z);
                // Require the inner square for progress and the four edges to
                // catch a client that fell back to its default distance of eight.
                let required = (dx <= 6 && dz <= 6) || matches!((dx, dz), (10, 0) | (0, 10));
                if required && received.insert(chunk) && received.len() == 13 * 13 + 4 {
                    println!("ram view ready");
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
    if state.survival {
        return survival(bot, event).await;
    }
    if state.craft {
        return craft(bot, event).await;
    }
    match event {
        Event::Login => println!("[{}] login", bot.username()),
        Event::Spawn => {
            println!("[{}] spawned at {:?}", bot.username(), bot.position());
            if state.commands.is_empty() {
                bot.chat(format!("hello from {}", bot.username()));
                bot.walk(WalkDirection::Forward);
            } else {
                for cmd in &state.commands {
                    bot.write_command_packet(cmd);
                }
            }
        }
        Event::Chat(m) => println!("[{}] chat: {}", bot.username(), m.message()),
        Event::Tick => {
            let t = TICKS.fetch_add(1, Ordering::Relaxed);
            if !state.commands.is_empty() {
                if t == 60 {
                    println!("[{}] done", bot.username());
                    std::process::exit(0);
                }
                return Ok(());
            }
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

/// Digs the block underfoot, waits for the drop to be picked up and reports
/// the inventory, health and food.
async fn survival(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            let feet = bot.position()?;
            let below = azalea::BlockPos::new(
                feet.x.floor() as i32,
                feet.y.floor() as i32 - 1,
                feet.z.floor() as i32,
            );
            println!(
                "[{}] spawned at {feet:?}, digging {below:?}",
                bot.username()
            );
            bot.look_at(below.center());
            // Mining aborts unless the bot already faces the block. Waiting
            // also lets the server's digging clock run: a late stop is timed
            // by the tick digging started, as in vanilla.
            bot.wait_ticks(40).await;
            let started = TICKS.load(Ordering::Relaxed);
            bot.mine(below).await;
            let took = TICKS.load(Ordering::Relaxed) - started;
            println!("[{}] dug in {took} ticks", bot.username());
            // This Azalea predates 26.x's change destroy direction action, so
            // its stop goes out as 2, which is now abort. Id 3, its drop all,
            // is the real stop.
            use azalea::protocol::packets::game::s_player_action::{
                Action, ServerboundPlayerAction,
            };
            bot.write_packet(ServerboundPlayerAction {
                action: Action::DropAllItems,
                pos: below,
                direction: azalea::core::direction::Direction::Up,
                seq: 100,
            });
        }
        Event::Tick => {
            let t = TICKS.fetch_add(1, Ordering::Relaxed);
            if t == 240 {
                let items: Vec<_> = bot
                    .menu()?
                    .slots()
                    .into_iter()
                    .filter(|stack| stack.is_present())
                    .map(|stack| format!("{} x{}", stack.kind(), stack.count()))
                    .collect();
                let hunger = bot.hunger()?;
                println!(
                    "[{}] inventory {items:?}, health {}, food {} saturation {}",
                    bot.username(),
                    bot.health()?,
                    hunger.food,
                    hunger.saturation
                );
                std::process::exit(if items.is_empty() { 1 } else { 0 });
            }
        }
        Event::Death(_) | Event::Disconnect(_) => {
            println!("[{}] failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

/// Gives itself an oak log via `/give`, crafts oak planks and then a crafting
/// table in the 2x2 inventory grid, and verifies `crafting_table x1` is in the
/// inventory.
async fn craft(bot: Client, event: Event) -> eyre::Result<()> {
    use azalea::inventory::operations::{ClickOperation, PickupClick, QuickMoveClick};

    match event {
        Event::Spawn => {
            println!("[{}] spawned, running /give @s oak_log 1", bot.username());
            bot.write_command_packet("give @s oak_log 1");
            bot.wait_ticks(15).await;

            // Player inventory (container 0): 0 = result, 1..5 = 2x2 grid, 36 = hotbar 0.
            let Some(menu) = bot.open_inventory()? else {
                eprintln!("[{}] failed to open inventory", bot.username());
                std::process::exit(1);
            };
            menu.click(ClickOperation::Pickup(PickupClick::Left { slot: Some(36) }));
            menu.click(ClickOperation::Pickup(PickupClick::Left { slot: Some(1) }));
            bot.wait_ticks(10).await;

            // Take 4 oak planks from result slot 0, then place one in each of slots 1..5.
            menu.click(ClickOperation::Pickup(PickupClick::Left { slot: Some(0) }));
            for slot in 1..=4 {
                menu.click(ClickOperation::Pickup(PickupClick::Right {
                    slot: Some(slot),
                }));
            }
            bot.wait_ticks(10).await;

            // Shift-click result slot 0 to move the crafting table into the inventory.
            menu.click(ClickOperation::QuickMove(QuickMoveClick::Left { slot: 0 }));
            bot.wait_ticks(10).await;
            drop(menu);
            bot.wait_ticks(10).await;

            let items: Vec<_> = bot
                .menu()?
                .slots()
                .into_iter()
                .filter(|stack| stack.is_present())
                .map(|stack| format!("{} x{}", stack.kind(), stack.count()))
                .collect();
            println!("[{}] craft inventory {items:?}", bot.username());
            let ok = items
                .iter()
                .any(|s| s.contains("crafting_table") && s.ends_with(" x1"));
            std::process::exit(if ok { 0 } else { 1 });
        }
        Event::Chat(m) => println!("[{}] chat: {}", bot.username(), m.message()),
        Event::Death(_) | Event::Disconnect(_) => {
            println!("[{}] failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}
