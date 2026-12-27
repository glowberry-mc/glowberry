use azalea::{BlockPos, entity::metadata::Pig, prelude::*, registry::builtin::BlockKind};

use super::{buckets::wait_for, spider::summoned};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => match check(&bot).await {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("[{}] hopper test failed: {error:#}", bot.username());
                std::process::exit(1)
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] hopper test failed: {event:?}", bot.username());
            std::process::exit(1)
        }
        _ => Ok(()),
    }
}

async fn check(bot: &Client) -> eyre::Result<()> {
    let world = bot.world()?;
    let block = |pos| world.read().get_block_state(pos);
    let output = BlockPos::new(100, -60, 40);
    bot.write_command_packet("tp @s 98.5 -60 40.5");
    wait_for(bot, "Hopper plot did not load", || {
        Ok(bot.position()?.x > 98.0 && block(output).is_some())
    })
    .await?;

    let set = |placement| bot.write_command_packet(&format!("setblock {placement}"));
    set("100 -60 40 barrel");
    set("100 -59 40 hopper[facing=down]");
    set("100 -58 40 furnace");
    set("100 -57 40 hopper[facing=down]");
    set("99 -57 40 hopper[facing=east]");
    set(r#"99 -56 40 chest{Items:[{Slot:0b,id:"minecraft:raw_iron",count:1}]}"#);
    set("100 -58 41 hopper[facing=north]");
    set(r#"100 -57 41 barrel{Items:[{Slot:0b,id:"minecraft:coal",count:1}]}"#);

    let collector = BlockPos::new(97, -60, 41);
    set("97 -60 41 hopper");
    bot.write_command_packet(
        r#"summon item 97.5 -58.8 41.5 {PickupDelay:32767s,Item:{id:"minecraft:diamond",count:3}}"#,
    );
    let locked = BlockPos::new(97, -60, 39);
    set("97 -60 38 redstone_block");
    set("96 -60 39 chest");
    set(r#"97 -60 39 hopper[facing=west]{Items:[{Slot:0b,id:"minecraft:emerald",count:2}]}"#);
    wait_for(bot, "Hoppers did not appear or lock", || {
        Ok(
            block(collector).map(BlockKind::from) == Some(BlockKind::Hopper)
                && block(locked).and_then(|state| state.to_trait().get_property("enabled"))
                    == Some("false"),
        )
    })
    .await?;

    bot.look_at(collector.center());
    let menu = bot
        .open_container_at(collector)
        .await?
        .ok_or_else(|| eyre::eyre!("collection hopper did not open"))?;
    wait_for(bot, "Hopper did not collect the dropped diamonds", || {
        Ok(menu.slots().is_some_and(|slots| {
            slots[0].kind().to_string() == "minecraft:diamond" && slots[0].count() == 3
        }))
    })
    .await?;
    println!("[{}] hopper collected 3 dropped diamonds", bot.username());
    drop(menu);

    bot.wait_ticks(20).await;
    bot.look_at(locked.center());
    let menu = bot
        .open_container_at(locked)
        .await?
        .ok_or_else(|| eyre::eyre!("locked hopper did not open"))?;
    eyre::ensure!(
        menu.slots().is_some_and(
            |slots| slots[0].kind().to_string() == "minecraft:emerald" && slots[0].count() == 2
        ),
        "powered hopper did not retain its emeralds"
    );
    set("97 -60 38 air");
    wait_for(bot, "Hopper did not drain after unlocking", || {
        Ok(menu.slots().is_some_and(|slots| !slots[0].is_present()))
    })
    .await?;
    println!(
        "[{}] powered hopper held 2 emeralds and drained when unlocked",
        bot.username()
    );
    drop(menu);

    carry(bot).await?;

    // The end of the stream is beyond normal block reach of the barrel.
    bot.write_command_packet("tp @s 98.5 -60 40.5");
    wait_for(bot, "back at the barrel", || {
        Ok(bot.position()?.distance_to(output.center()) < 3.)
    })
    .await?;
    bot.look_at(output.center());
    let menu = bot
        .open_container_at(output)
        .await?
        .ok_or_else(|| eyre::eyre!("output barrel did not open"))?;
    for _ in 0..60 {
        if menu.slots().is_some_and(|slots| {
            slots[0].kind().to_string() == "minecraft:iron_ingot" && slots[0].count() == 1
        }) {
            println!(
                "[{}] hopper chain fed ore and side fuel, and collected 1 iron ingot",
                bot.username()
            );
            return Ok(());
        }
        bot.wait_ticks(5).await;
    }
    eyre::bail!("No iron ingot reached the output barrel")
}

/// Water carries eight items along a trench into the hopper at its end, and a
/// pig along another.
async fn carry(bot: &Client) -> eyre::Result<()> {
    let hopper = BlockPos::new(101, -61, 44);
    bot.write_command_packet("fill 94 -60 43 102 -60 47 stone");
    bot.write_command_packet("fill 95 -60 44 101 -60 44 air");
    bot.write_command_packet("fill 95 -60 46 100 -60 46 air");
    bot.write_command_packet("setblock 101 -61 44 hopper");
    bot.write_command_packet("setblock 95 -60 44 water");
    bot.write_command_packet("setblock 95 -60 46 water");
    bot.write_command_packet("tp @s 101.5 -59 45.5");
    bot.wait_ticks(40).await;
    for _ in 0..8 {
        bot.write_command_packet(
            r#"summon item 95.5 -59.5 44.5 {PickupDelay:32767s,Item:{id:"minecraft:oak_log",count:1}}"#,
        );
    }
    let pig = summoned::<Pig>(
        bot,
        r#"summon pig 96.5 -60 46.5 {attributes:[{id:"minecraft:movement_speed",base:0.0d}]}"#,
    )
    .await?;

    bot.look_at(hopper.center());
    let menu = bot
        .open_container_at(hopper)
        .await?
        .ok_or_else(|| eyre::eyre!("hopper at the end of the stream did not open"))?;
    wait_for(
        bot,
        "The stream did not carry the logs into the hopper",
        || {
            Ok(menu.slots().is_some_and(|slots| {
                slots[0].kind().to_string() == "minecraft:oak_log" && slots[0].count() == 8
            }))
        },
    )
    .await?;
    println!("[{}] a stream carried 8 logs into a hopper", bot.username());
    drop(menu);
    wait_for(bot, "The stream did not carry the pig", || {
        Ok(pig.position()?.x > 98.5)
    })
    .await?;
    println!("[{}] a stream carried a pig along", bot.username());
    Ok(())
}
