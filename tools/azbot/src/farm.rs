use azalea::{
    BlockPos,
    core::direction::Direction,
    prelude::*,
    protocol::packets::game::{
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::BlockKind,
};

use super::buckets::{select, wait_for, wait_for_spawn};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => match farm(&bot).await {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("[{}] farm test failed: {error}", bot.username());
                std::process::exit(1);
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] farm test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

async fn farm(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let soil = BlockPos::new(42, -61, 40);
    let crop = BlockPos::new(42, -60, 40);
    let bin = BlockPos::new(41, -60, 41);
    let world = bot.world()?;
    let kind = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let property = |pos, name: &str| {
        world
            .read()
            .get_block_state(pos)?
            .to_trait()
            .get_property(name)?
            .parse::<u8>()
            .ok()
    };
    let count = |item: &str| -> eyre::Result<i32> {
        Ok(bot
            .menu()?
            .slots()
            .into_iter()
            .filter(|s| s.kind().to_string() == item)
            .map(|s| s.count())
            .sum())
    };
    let mut sequence = 1..;
    let use_on = |pos: BlockPos, seq| {
        bot.write_packet(ServerboundUseItemOn {
            hand: InteractionHand::MainHand,
            block_hit: BlockHit {
                block_pos: pos,
                direction: Direction::Up,
                location: pos.center(),
                inside: false,
                world_border: false,
            },
            seq,
        });
    };
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    wait_for(bot, "Plot did not load", || {
        Ok(bot.position()?.x >= 40.0 && kind(soil).is_some())
    })
    .await?;
    for command in [
        "gamerule random_tick_speed 0",
        "setblock 42 -61 40 dirt",
        "setblock 43 -61 40 water",
        "setblock 41 -60 41 composter",
        "give @s iron_hoe",
        "give @s wheat_seeds 1",
        "give @s bone_meal 8",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, "minecraft:iron_hoe").await?;
    use_on(soil, sequence.next().unwrap());
    wait_for(bot, "Hoe did not till dirt", || {
        Ok(kind(soil) == Some(BlockKind::Farmland) && property(soil, "moisture") == Some(0))
    })
    .await?;
    // Wet the plot first so the accelerated ticks cannot ripen the wheat.
    bot.write_command_packet("gamerule random_tick_speed 4096");
    wait_for(bot, "Water did not hydrate farmland", || {
        Ok(property(soil, "moisture") == Some(7))
    })
    .await?;
    bot.write_command_packet("gamerule random_tick_speed 0");
    select(bot, "minecraft:wheat_seeds").await?;
    use_on(soil, sequence.next().unwrap());
    wait_for(bot, "Seed did not plant on wet soil", || {
        Ok(kind(crop) == Some(BlockKind::Wheat)
            && property(crop, "age") == Some(0)
            && property(soil, "moisture") == Some(7)
            && count("minecraft:wheat_seeds")? == 0)
    })
    .await?;
    select(bot, "minecraft:bone_meal").await?;
    let mut age = 0;
    while age < 7 {
        let before = count("minecraft:bone_meal")?;
        use_on(crop, sequence.next().unwrap());
        wait_for(bot, "Bone meal did not grow the wheat", || {
            Ok(property(crop, "age").is_some_and(|a| a > age)
                && count("minecraft:bone_meal")? == before - 1)
        })
        .await?;
        age = property(crop, "age").unwrap();
    }
    bot.write_packet(ServerboundPlayerAction {
        action: Action::StartDestroyBlock,
        pos: crop,
        direction: Direction::Up,
        seq: sequence.next().unwrap(),
    });
    wait_for(bot, "Harvest did not break wheat", || {
        Ok(kind(crop) == Some(BlockKind::Air))
    })
    .await?;
    bot.write_command_packet("tp @s 42.5 -60 40.5");
    wait_for(bot, "Missing harvest drops", || {
        Ok(count("minecraft:wheat")? == 1 && count("minecraft:wheat_seeds")? >= 1)
    })
    .await?;
    println!(
        "[{}] tilled dirt, moisture 7, grew wheat to age 7, collected wheat and {} seeds",
        bot.username(),
        count("minecraft:wheat_seeds")?
    );

    bot.write_command_packet("give @s wheat_seeds 60");
    wait_for(bot, "Missing seeds", || {
        Ok(count("minecraft:wheat_seeds")? >= 61)
    })
    .await?;
    select(bot, "minecraft:wheat_seeds").await?;
    let mut used = 0;
    while property(bin, "level").is_some_and(|level| level < 7) {
        if count("minecraft:wheat_seeds")? == 0 {
            bot.write_command_packet("give @s wheat_seeds 64");
            select(bot, "minecraft:wheat_seeds").await?;
        }
        let before = count("minecraft:wheat_seeds")?;
        use_on(bin, sequence.next().unwrap());
        wait_for(bot, "Composter did not consume a seed", || {
            Ok(count("minecraft:wheat_seeds")? == before - 1)
        })
        .await?;
        used += 1;
    }
    wait_for(bot, "Composter did not become ready", || {
        Ok(property(bin, "level") == Some(8))
    })
    .await?;
    let before = count("minecraft:bone_meal")?;
    use_on(bin, sequence.next().unwrap());
    bot.write_command_packet("tp @s 41.5 -59 41.5");
    wait_for(bot, "Composter did not yield bone meal", || {
        Ok(property(bin, "level") == Some(0) && count("minecraft:bone_meal")? == before + 1)
    })
    .await?;
    println!(
        "[{}] composted {used} seeds and collected one bone meal",
        bot.username()
    );
    Ok(())
}
