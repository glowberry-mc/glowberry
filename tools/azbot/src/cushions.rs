//! Lays a cushion, sits on it and gets up, then shoots the item out of a
//! frame. A restart has to keep both as they were left.
use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    BlockPos, Vec3,
    core::{direction::Direction, entity_id::MinecraftEntityId},
    entity::EntityDataValue,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_interact::{InteractionHand, ServerboundInteract},
        s_player_action::{Action, ServerboundPlayerAction},
        s_player_input::ServerboundPlayerInput,
        s_use_item::ServerboundUseItem,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::EntityKind,
};
use eyre::Result;
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
struct Seen {
    cushion: Option<(MinecraftEntityId, String)>,
    colour: Option<String>,
    frame: Option<(MinecraftEntityId, String)>,
    /// What the frame shows, once it has said.
    shown: Option<String>,
    seated: bool,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

fn seen() -> MutexGuard<'static, Option<Seen>> {
    let mut seen = SEEN.lock().unwrap();
    seen.get_or_insert_default();
    seen
}

fn look<T>(read: impl FnOnce(&Seen) -> T) -> T {
    read(seen().as_ref().unwrap())
}

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot, restart).await {
                eprintln!("[{}] cushions failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => note(&bot, &packet)?,
        Event::Disconnect(_) | Event::ConnectionFailed(_) => eyre::bail!("disconnected: {event:?}"),
        _ => {}
    }
    Ok(())
}

fn note(bot: &Client, packet: &Packet) -> Result<()> {
    let mut guard = seen();
    let seen = guard.as_mut().unwrap();
    match packet {
        Packet::AddEntity(add) => {
            let entity = Some((add.id, add.uuid.to_string()));
            match add.entity_type {
                EntityKind::Cushion => seen.cushion = entity,
                EntityKind::ItemFrame => seen.frame = entity,
                _ => {}
            }
        }
        Packet::SetEntityData(data) => {
            let is = |known: &Option<(MinecraftEntityId, String)>| {
                known.as_ref().is_some_and(|(id, _)| *id == data.id)
            };
            for item in &data.packed_items.0 {
                match &item.value {
                    EntityDataValue::DyeColor(colour) if is(&seen.cushion) => {
                        seen.colour = Some(format!("{colour:?}"));
                    }
                    EntityDataValue::ItemStack(stack) if is(&seen.frame) => {
                        seen.shown = Some(stack.kind().to_string());
                    }
                    _ => {}
                }
            }
        }
        Packet::SetPassengers(seats)
            if seen
                .cushion
                .as_ref()
                .is_some_and(|(id, _)| *id == seats.vehicle) =>
        {
            seen.seated = seats.passengers.contains(&bot.minecraft_id()?);
        }
        _ => {}
    }
    Ok(())
}

fn touch(bot: &Client, entity_id: MinecraftEntityId) {
    bot.write_packet(ServerboundInteract {
        entity_id,
        hand: InteractionHand::MainHand,
        location: Vec3::ZERO.into(),
        using_secondary_action: false,
    });
}

async fn check(bot: &Client, restart: bool) -> Result<()> {
    wait_for_spawn(bot).await?;
    if restart {
        wait_for(bot, "the cushion or the frame is gone", || {
            Ok(look(|s| s.colour.is_some() && s.frame.is_some()))
        })
        .await?;
        bot.wait_ticks(5).await;
        eyre::ensure!(
            look(|s| s
                .shown
                .as_deref()
                .is_none_or(|item| item == "minecraft:air")),
            "the frame got its item back"
        );
        report();
        sit(bot).await?;
        println!("The cushion was still there to sit on after the restart");
        return Ok(());
    }
    for command in [
        "gamerule spawn_mobs false",
        "tp @s 0.5 -60 0.5",
        "fill -2 -60 6 2 -57 6 stone",
        "give @s red_cushion",
        "give @s item_frame",
        "give @s diamond",
        "give @s bow",
        "give @s arrow 8",
    ] {
        bot.write_command_packet(command);
    }
    let slot = select(bot, "minecraft:red_cushion").await?;
    let block_pos = BlockPos::new(2, -61, 1);
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos,
            direction: Direction::Up,
            // It lies at the height that was clicked.
            location: block_pos.center() + Vec3::new(0., 0.5, 0.),
            inside: false,
            world_border: false,
        },
        seq: 1,
    });
    wait_for(bot, "the cushion was not placed", || {
        Ok(bot.menu()?.slots()[slot].is_empty() && look(|s| s.colour.is_some()))
    })
    .await?;
    sit(bot).await?;

    select(bot, "minecraft:item_frame").await?;
    bot.write_command_packet("tp @s 0.5 -60 3.5 0 0");
    bot.wait_ticks(3).await;
    super::farm::click(bot, BlockPos::new(0, -59, 6), Direction::North, 2);
    wait_for(bot, "the frame was not placed", || {
        Ok(look(|s| s.frame.is_some()))
    })
    .await?;
    select(bot, "minecraft:diamond").await?;
    touch(bot, look(|s| s.frame.as_ref().unwrap().0));
    wait_for(bot, "the frame took no diamond", || {
        Ok(look(|s| s.shown.as_deref() == Some("minecraft:diamond")))
    })
    .await?;
    select(bot, "minecraft:bow").await?;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        seq: 3,
        y_rot: 0.,
        x_rot: 0.,
    });
    bot.wait_ticks(24).await;
    bot.write_packet(ServerboundPlayerAction {
        action: Action::ReleaseUseItem,
        pos: Default::default(),
        direction: Direction::Down,
        seq: 0,
    });
    wait_for(bot, "the arrow left the diamond in its frame", || {
        Ok(look(|s| s.shown.as_deref() == Some("minecraft:air")))
    })
    .await?;
    bot.write_command_packet("tp @s 0.5 -60 5");
    wait_for(bot, "the diamond did not drop", || {
        let menu = bot.menu()?;
        Ok(menu
            .slots()
            .iter()
            .any(|stack| stack.kind().to_string() == "minecraft:diamond"))
    })
    .await?;
    report();
    println!("Sat on a cushion and shot a diamond out of its frame");
    Ok(())
}

/// Sits down and gets up again.
async fn sit(bot: &Client) -> Result<()> {
    touch(bot, look(|s| s.cushion.as_ref().unwrap().0));
    wait_for(bot, "the cushion was not sat on", || Ok(look(|s| s.seated))).await?;
    bot.write_packet(ServerboundPlayerInput {
        shift: true,
        ..Default::default()
    });
    wait_for(bot, "sneaking did not get up", || Ok(look(|s| !s.seated))).await?;
    bot.write_packet(ServerboundPlayerInput::default());
    bot.wait_ticks(2).await;
    Ok(())
}

fn report() {
    look(|s| {
        println!(
            "Cushion {} {} Frame {}",
            s.cushion.as_ref().unwrap().1,
            s.colour.as_ref().unwrap(),
            s.frame.as_ref().unwrap().1
        );
    });
}
