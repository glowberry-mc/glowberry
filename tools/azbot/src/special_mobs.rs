use crate::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    BlockPos,
    core::direction::Direction,
    ecs::query::With,
    entity::metadata::{Creaking, HomePos, Phantom, Silverfish},
    prelude::*,
    protocol::packets::game::s_player_action::{Action, ServerboundPlayerAction},
    registry::builtin::BlockKind,
};

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Special mob test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("{}", message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Special mob test interrupted: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    for command in [
        "gamerule spawn_mobs false",
        "gamerule advance_time false",
        "difficulty hard",
        "time set 1938000",
        "tp @s 40.5 -60 0.5",
        "give @s diamond_pickaxe",
        "give @s diamond_axe",
    ] {
        bot.write_command_packet(command);
    }

    let stone = BlockPos::new(42, -60, 0);
    let world = bot.world()?;
    wait_for(bot, "plot not loaded", || {
        Ok(bot.position()?.x > 40. && world.read().get_block_state(stone).is_some())
    })
    .await?;
    bot.write_command_packet("setblock 42 -60 0 infested_stone");
    wait_for(bot, "infested stone missing", || {
        Ok(world.read().get_block_state(stone).map(BlockKind::from)
            == Some(BlockKind::InfestedStone))
    })
    .await?;
    select(bot, "minecraft:diamond_pickaxe").await?;
    mine(bot, stone, 1).await;
    wait_for(bot, "no silverfish after mining", || {
        Ok(bot
            .nearest_entity_by::<(), With<Silverfish>>(|_| true)?
            .is_some())
    })
    .await?;
    bot.write_command_packet("kill @e[type=silverfish]");
    bot.write_command_packet("fill 20 79 -20 60 79 20 stone");
    bot.write_command_packet("tp @s 40.5 80 0.5");
    bot.wait_ticks(20).await;
    bot.write_command_packet("gamerule spawn_mobs true");
    let mut high = false;
    let mut swoop = false;
    for _ in 0..2700 {
        if let Some(mob) = bot.nearest_entity_by::<(), With<Phantom>>(|_| true)? {
            let pos = mob.position()?;
            high |= pos.y > 95.;
            if high && pos.distance_to(bot.position()?) < 4. {
                swoop = true;
                break;
            }
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(swoop, "no phantom dived from above the platform");
    bot.write_command_packet("kill @e[type=phantom]");
    bot.write_command_packet("setblock 43 80 0 pale_oak_log");
    bot.write_command_packet("setblock 43 81 0 creaking_heart");
    bot.write_command_packet("setblock 43 82 0 pale_oak_log");
    let heart = BlockPos::new(43, 81, 0);
    wait_for(bot, "no linked creaking", || {
        Ok(bot
            .nearest_entity_by::<(), With<Creaking>>(|_| true)?
            .is_some_and(|m| m.component::<HomePos>().is_ok_and(|p| p.0 == Some(heart))))
    })
    .await?;
    select(bot, "minecraft:diamond_axe").await?;
    mine(bot, heart, 3).await;
    wait_for(bot, "heart was not mined", || {
        Ok(world.read().get_block_state(heart).map(BlockKind::from) == Some(BlockKind::Air))
    })
    .await?;
    wait_for(bot, "creaking survived its heart", || {
        Ok(bot
            .nearest_entity_by::<(), With<Creaking>>(|_| true)?
            .is_none())
    })
    .await?;
    println!("Checked silverfish, phantom dive and heart removal");
    Ok(())
}

async fn mine(bot: &Client, pos: BlockPos, first: u32) {
    bot.look_at(pos.center());
    for (seq, action) in [
        (first, Action::StartDestroyBlock),
        (first + 1, Action::StopDestroyBlock),
    ] {
        bot.write_packet(ServerboundPlayerAction {
            action,
            pos,
            direction: Direction::West,
            seq,
        });
        bot.wait_ticks(30).await;
    }
}
