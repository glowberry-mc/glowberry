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

pub(super) async fn handle(bot: Client, event: Event, growth: bool) -> eyre::Result<()> {
    let mode = if growth { "growth" } else { "farm" };
    match event {
        Event::Init => match if growth {
            grow(&bot).await
        } else {
            farm(&bot).await
        } {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("[{}] {mode} test failed: {error}", bot.username());
                std::process::exit(1);
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] {mode} test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

fn count_item(bot: &Client, item: &str) -> eyre::Result<i32> {
    Ok(bot
        .menu()?
        .slots()
        .into_iter()
        .filter(|s| s.kind().to_string() == item)
        .map(|s| s.count())
        .sum())
}

fn click(bot: &Client, pos: BlockPos, direction: Direction, seq: u32) {
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: pos,
            direction,
            location: pos.center(),
            inside: false,
            world_border: false,
        },
        seq,
    });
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
    let count = |item| count_item(bot, item);
    let mut sequence = 1..;
    let use_on = |pos, seq| click(bot, pos, Direction::Up, seq);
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

async fn grow(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let soil = BlockPos::new(42, -61, 40);
    let stem = BlockPos::new(42, -60, 40);
    let bush = BlockPos::new(40, -60, 42);
    let vine = BlockPos::new(42, -59, 42);
    let world = bot.world()?;
    let kind = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let property = |pos, name: &str| {
        world
            .read()
            .get_block_state(pos)?
            .to_trait()
            .get_property(name)
    };
    let mut sequence = 1..;
    let mut use_on = |pos, face| click(bot, pos, face, sequence.next().unwrap());
    let meal = "minecraft:bone_meal";
    let sweet = "minecraft:sweet_berries";
    let glow = "minecraft:glow_berries";
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    wait_for(bot, "Plot did not load", || {
        Ok(bot.position()?.x >= 40.0 && kind(soil).is_some())
    })
    .await?;
    for command in [
        "gamerule random_tick_speed 0",
        "fill 41 -61 39 43 -61 41 farmland[moisture=7]",
        "setblock 44 -61 40 water",
        "give @s pumpkin_seeds",
        "give @s bone_meal 10",
        "give @s stick",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, "minecraft:pumpkin_seeds").await?;
    use_on(soil, Direction::Up);
    wait_for(bot, "Seed did not plant", || {
        Ok(kind(stem) == Some(BlockKind::PumpkinStem)
            && property(stem, "age") == Some("0")
            && count_item(bot, "minecraft:pumpkin_seeds")? == 0)
    })
    .await?;
    select(bot, meal).await?;
    while let Some(age) = property(stem, "age") {
        if age == "7" {
            break;
        }
        let before = count_item(bot, meal)?;
        use_on(stem, Direction::Up);
        wait_for(bot, "Bone meal did not grow the stem", || {
            Ok(property(stem, "age") != Some(age) && count_item(bot, meal)? == before - 1)
        })
        .await?;
    }
    // Bone meal gives a newly mature stem one fruit attempt. Further
    // attempts need natural ticks, even with all four sides clear.
    if kind(stem) == Some(BlockKind::PumpkinStem) {
        bot.write_command_packet("gamerule random_tick_speed 4096");
        // Give a slow test server time to tick the field under load.
        for _ in 0..200 {
            if kind(stem) == Some(BlockKind::AttachedPumpkinStem) {
                break;
            }
            bot.wait_ticks(2).await;
        }
        bot.write_command_packet("gamerule random_tick_speed 0");
    }
    wait_for(bot, "No pumpkin on the side the stem faces", || {
        let (dx, dz) = match property(stem, "facing") {
            Some("north") => (0, -1),
            Some("south") => (0, 1),
            Some("west") => (-1, 0),
            Some("east") => (1, 0),
            _ => return Ok(false),
        };
        let fruit = BlockPos::new(stem.x + dx, stem.y, stem.z + dz);
        Ok(kind(stem) == Some(BlockKind::AttachedPumpkinStem)
            && kind(fruit) == Some(BlockKind::Pumpkin))
    })
    .await?;
    println!(
        "[{}] pumpkin attached facing {}",
        bot.username(),
        property(stem, "facing").unwrap()
    );

    for command in [
        "setblock 42 -58 42 stone",
        "give @s sweet_berries",
        "give @s glow_berries",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, sweet).await?;
    use_on(BlockPos::new(40, -61, 42), Direction::Up);
    select(bot, glow).await?;
    use_on(BlockPos::new(42, -58, 42), Direction::Down);
    wait_for(bot, "Berries did not plant", || {
        Ok(kind(bush) == Some(BlockKind::SweetBerryBush)
            && property(bush, "age") == Some("0")
            && kind(vine) == Some(BlockKind::CaveVines)
            && property(vine, "berries") == Some("false")
            && count_item(bot, sweet)? == 0
            && count_item(bot, glow)? == 0)
    })
    .await?;
    select(bot, meal).await?;
    for (at, name, value) in [
        (bush, "age", "1"),
        (bush, "age", "2"),
        (bush, "age", "3"),
        (vine, "berries", "true"),
    ] {
        let before = count_item(bot, meal)?;
        use_on(at, Direction::Up);
        wait_for(bot, "Bone meal did not grow berries", || {
            Ok(property(at, name) == Some(value) && count_item(bot, meal)? == before - 1)
        })
        .await?;
    }
    select(bot, "minecraft:stick").await?;
    use_on(bush, Direction::Up);
    use_on(vine, Direction::Up);
    wait_for(bot, "Harvest did not reset the bush and vine", || {
        Ok(property(bush, "age") == Some("1") && property(vine, "berries") == Some("false"))
    })
    .await?;
    bot.write_command_packet("tp @s 40.5 -60 42.5");
    wait_for(bot, "Missing sweet berries", || {
        Ok((2..=3).contains(&count_item(bot, sweet)?))
    })
    .await?;
    bot.write_command_packet("tp @s 42.5 -60 42.5");
    wait_for(
        bot,
        "Missing glow berry",
        || Ok(count_item(bot, glow)? == 1),
    )
    .await?;
    println!(
        "[{}] picked {} sweet berries and one glow berry",
        bot.username(),
        count_item(bot, sweet)?
    );
    Ok(())
}
