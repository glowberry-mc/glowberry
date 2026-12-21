//! Two visits to a survival world, with the border still moving on the second.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{
    Vec3,
    prelude::*,
    protocol::{
        common::movements::MoveFlags,
        packets::game::{
            ClientboundGamePacket as Packet, s_client_tick_end::ServerboundClientTickEnd,
            s_move_player_pos::ServerboundMovePlayerPos,
        },
    },
};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static INITIAL: AtomicBool = AtomicBool::new(false);
static SIZE: AtomicBool = AtomicBool::new(false);
static WARNING: AtomicBool = AtomicBool::new(false);
static CORRECTED: AtomicBool = AtomicBool::new(false);
static SHRINKING: AtomicBool = AtomicBool::new(false);

async fn run(bot: &Client, restart: bool) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    wait_for(bot, "initial border", || Ok(INITIAL.load(Relaxed))).await?;
    if restart {
        println!("Moving border survived restart");
        return Ok(());
    }
    for command in [
        "gamerule spawn_mobs false",
        "tp @s 3.5 -60 0.5",
        "worldborder center 0.0 0.0",
        "worldborder set 8",
        "worldborder warning distance 2",
        "worldborder warning time 4s",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, "border updates", || {
        Ok(SIZE.load(Relaxed) && WARNING.load(Relaxed) && (bot.position()?.x - 3.5).abs() < 0.01)
    })
    .await?;
    bot.wait_ticks(3).await;
    CORRECTED.store(false, Relaxed);
    bot.write_packet(ServerboundClientTickEnd {});
    bot.write_packet(ServerboundMovePlayerPos {
        pos: Vec3::new(4.5, -60., 0.5),
        flags: MoveFlags {
            on_ground: true,
            horizontal_collision: false,
        },
    });
    bot.write_packet(ServerboundClientTickEnd {});
    wait_for(bot, "border correction", || Ok(CORRECTED.load(Relaxed))).await?;
    bot.write_command_packet("worldborder damage buffer 0");
    bot.write_command_packet("tp @s 8.5 -60 0.5");
    wait_for(bot, "border damage", || Ok(bot.health()? < 20.)).await?;
    bot.write_command_packet("tp @s 0.5 -60 0.5");
    bot.write_command_packet("worldborder set 4 60s");
    wait_for(bot, "timed shrink", || Ok(SHRINKING.load(Relaxed))).await?;
    bot.wait_ticks(5).await;
    Ok(())
}

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = run(&bot, restart).await {
                eprintln!("Border failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::InitializeBorder(p) => {
                println!("{p:?}");
                INITIAL.store(
                    if restart {
                        (4.0..8.0).contains(&p.old_size)
                            && p.new_size == 4.
                            && (1..1200).contains(&p.lerp_time)
                            && p.warning_blocks == 2
                            && p.warning_time == 80
                    } else {
                        p.old_size == 59_999_968.
                            && p.lerp_time == 0
                            && p.warning_time == 300
                            && p.new_absolute_max_size == 29_999_984
                    },
                    Relaxed,
                )
            }
            Packet::SetBorderSize(p) if p.size == 8. => SIZE.store(true, Relaxed),
            Packet::SetBorderWarningDelay(p) if p.warning_delay == 80 => {
                WARNING.store(true, Relaxed)
            }
            Packet::SetBorderLerpSize(p)
                if p.old_size == 8. && p.new_size == 4. && p.lerp_time == 1200 =>
            {
                SHRINKING.store(true, Relaxed)
            }
            Packet::PlayerPosition(p) if (p.change.pos.x - 3.5).abs() < 0.01 => {
                CORRECTED.store(true, Relaxed)
            }
            _ => {}
        },
        Event::Disconnect(_) | Event::Death(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}
