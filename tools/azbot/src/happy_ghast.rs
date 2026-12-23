//! Soaks a dried ghast, feeds up the ghastling, then harnesses and flies it.
//! Azalea does not move a passenger, so the seat comes from the packets.
use std::sync::Mutex;

use azalea::{
    BlockPos, EntityRef, Vec3,
    core::direction::Direction,
    ecs::query::With,
    entity::metadata::{AbstractAgeableBaby, HappyGhast, StaysStill},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, s_move_vehicle::ServerboundMoveVehicle,
        s_player_input::ServerboundPlayerInput,
    },
    registry::builtin::{BlockKind, ItemKind},
};
use eyre::{Result, ensure};

use super::{
    buckets::{select, use_at, visit_plot, wait_for, wait_for_spawn},
    ride::interact,
};

const DRIED: BlockPos = BlockPos::new(98, -60, 40);
/// Where the ride ends, well above the plot.
const ALOFT: Vec3 = Vec3::new(96.5, -45., 44.5);

#[derive(Default)]
struct Seat {
    vehicle: i32,
    harnessed: bool,
}
static SEAT: Mutex<Seat> = Mutex::new(Seat {
    vehicle: 0,
    harnessed: false,
});

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            let done = if restart {
                land(&bot).await
            } else {
                raise(&bot).await
            };
            if let Err(error) = done {
                eprintln!("Happy ghasts failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            let mut seat = SEAT.lock().unwrap();
            match &*packet {
                Packet::SetPassengers(p) => {
                    if p.passengers.contains(&bot.minecraft_id()?) {
                        seat.vehicle = p.vehicle.0;
                    } else if seat.vehicle == p.vehicle.0 {
                        seat.vehicle = 0;
                    }
                }
                Packet::SetEquipment(p) => {
                    seat.harnessed |= p
                        .slots
                        .slots
                        .iter()
                        .any(|(_, stack)| stack.kind() == ItemKind::WhiteHarness);
                }
                _ => {}
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Happy ghasts failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

fn ghast(bot: &Client) -> Result<Option<EntityRef>> {
    Ok(bot.nearest_entity_by::<(), With<HappyGhast>>(|_: ()| true)?)
}

/// Waits longer than one wait for something that takes a sprint.
async fn sprint(
    bot: &Client,
    ticks: u32,
    message: &str,
    mut done: impl FnMut() -> Result<bool>,
) -> Result<()> {
    bot.write_command_packet(&format!("tick sprint {ticks}"));
    for _ in 0..15 {
        if wait_for(bot, message, &mut done).await.is_ok() {
            bot.write_command_packet("tick sprint stop");
            return Ok(());
        }
    }
    eyre::bail!("{message}")
}

async fn raise(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("gamerule random_tick_speed 100");
    visit_plot(bot, 96, 40).await?;
    for item in [
        "dried_ghast",
        "water_bucket",
        "snowball 48",
        "white_harness",
    ] {
        bot.write_command_packet(&format!("give @s {item}"));
    }
    select(bot, "minecraft:dried_ghast").await?;
    bot.block_interact(DRIED.offset_with_direction(Direction::Down));
    let block = |kind: BlockKind| {
        let world = bot.world()?;
        let state = world.read().get_block_state(DRIED);
        eyre::Ok(state.is_some_and(|state| BlockKind::from(state) == kind))
    };
    wait_for(bot, "It put no dried ghast down", || {
        block(BlockKind::DriedGhast)
    })
    .await?;
    let bucket = select(bot, "minecraft:water_bucket").await?;
    use_at(bot, Vec3::new(98.5, -59.75, 40.5), 2)?;
    wait_for(bot, "The dried ghast took no water", || {
        Ok(bot.menu()?.slots()[bucket].kind() == ItemKind::Bucket)
    })
    .await?;
    // Four stages of 5,000 ticks and the wait for each to begin.
    sprint(bot, 25_000, "No ghastling hatched", || {
        Ok(ghast(bot)?.is_some())
    })
    .await?;
    ensure!(block(BlockKind::Water)?, "it took its water with it");
    let ghastling = ghast(bot)?.expect("a ghastling");
    ensure!(
        **ghastling.component::<AbstractAgeableBaby>()?,
        "it hatched full grown"
    );

    for _ in 0..3 {
        let slot = select(bot, "minecraft:snowball").await?;
        while bot.menu()?.slots()[slot].kind() == ItemKind::Snowball {
            bot.write_command_packet("tp @e[type=happy_ghast] 96.5 -59 42.5");
            for _ in 0..4 {
                interact(bot, &ghastling)?;
            }
            bot.wait_ticks(4).await;
        }
    }
    let baby = || Ok::<_, eyre::Report>(**ghastling.component::<AbstractAgeableBaby>()?);
    // All that is left of 24,000 after losing a tenth of it 48 times.
    sprint(bot, 400, "It didn't grow up on snowballs", || Ok(!baby()?)).await?;
    println!("Soaked a dried ghast and raised its ghastling on snowballs");

    select(bot, "minecraft:white_harness").await?;
    bot.write_command_packet("tp @e[type=happy_ghast] 96.5 -60 44.5");
    bot.wait_ticks(4).await;
    interact(bot, &ghastling)?;
    wait_for(bot, "It took no harness", || {
        Ok(SEAT.lock().unwrap().harnessed)
    })
    .await?;
    bot.write_command_packet("tp @e[type=happy_ghast] 96.5 -60 44.5");
    bot.wait_ticks(2).await;
    interact(bot, &ghastling)?;
    let id = ghastling.minecraft_id()?.0;
    wait_for(bot, "No seat", || Ok(SEAT.lock().unwrap().vehicle == id)).await?;
    for y in -59..=ALOFT.y as i32 {
        bot.write_packet(ServerboundMoveVehicle {
            pos: Vec3::new(ALOFT.x, f64::from(y), ALOFT.z),
            look_direction: Default::default(),
            on_ground: false,
        });
        bot.wait_ticks(2).await;
    }
    ensure!(SEAT.lock().unwrap().vehicle == id, "it lost its rider");
    println!("Harnessed the grown ghast and flew it up");
    Ok(())
}

/// Finds itself still aboard, up where it logged out, and steps off on top.
async fn land(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    wait_for(bot, "The seat was lost over the restart", || {
        Ok(ghast(bot)?.is_some() && SEAT.lock().unwrap().vehicle != 0)
    })
    .await?;
    let ghast = ghast(bot)?.expect("a happy ghast");
    ensure!(ghast.minecraft_id()?.0 == SEAT.lock().unwrap().vehicle);
    let at = ghast.position()?;
    ensure!(at.distance_to(ALOFT) < 2., "it came back at {at:?}");
    bot.write_packet(ServerboundPlayerInput {
        shift: true,
        ..Default::default()
    });
    wait_for(bot, "It didn't stand still for its rider", || {
        let on_top = (bot.position()?.y - ghast.position()?.y - 4.).abs() < 0.1;
        Ok(SEAT.lock().unwrap().vehicle == 0 && **ghast.component::<StaysStill>()? && on_top)
    })
    .await?;
    bot.write_packet(ServerboundPlayerInput::default());
    bot.wait_ticks(20).await;
    ensure!(**ghast.component::<StaysStill>()?, "it flew off");
    println!("Kept the seat over the restart and stood on a still ghast");
    Ok(())
}
