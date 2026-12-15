use azalea::{
    ecs::query::With,
    entity::metadata::{Cow, Item, ItemItem, Mooshroom, Sheep, SheepSheared},
    prelude::*,
    registry::builtin::ItemKind,
};

use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::interact,
    spider::summoned,
};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Farm animals failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Farm animals failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("fill 4 -51 4 12 -51 12 grass_block");
    bot.write_command_packet("tp @s 8.5 -50 8.5");
    for item in ["bucket", "bowl", "shears", "red_dye 24"] {
        bot.write_command_packet(&format!("give @s {item}"));
    }
    let cow = summoned::<Cow>(bot, "summon cow 8.5 -50 6.5 {NoAI:1b}").await?;
    let bucket = select(bot, "minecraft:bucket").await?;
    interact(bot, &cow)?;
    wait_for(bot, "No milk", || {
        Ok(bot.menu()?.slots()[bucket].kind() == ItemKind::MilkBucket)
    })
    .await?;

    let mushroom = summoned::<Mooshroom>(bot, "summon mooshroom 8.5 -50 10.5 {NoAI:1b}").await?;
    let bowl = select(bot, "minecraft:bowl").await?;
    interact(bot, &mushroom)?;
    wait_for(bot, "No stew", || {
        Ok(bot.menu()?.slots()[bowl].kind() == ItemKind::MushroomStew)
    })
    .await?;
    select(bot, "minecraft:shears").await?;
    interact(bot, &mushroom)?;
    wait_for(bot, "Mooshroom did not become a cow", || {
        Ok(bot
            .nearest_entity_by::<(), With<Mooshroom>>(|_| true)?
            .is_none()
            && bot.nearest_entities_by::<(), With<Cow>>(|_| true)?.len() == 2)
    })
    .await?;

    // A flock keeps the wait for the first random grazing roll short.
    for x in 6..=10 {
        for z in 6..=10 {
            if (x, z) != (8, 8) {
                bot.write_command_packet(&format!("summon sheep {x}.5 -50 {z}.5 {{attributes:[{{id:'minecraft:movement_speed',base:0.0d}}]}}"));
            }
        }
    }
    let sheep = || bot.nearest_entities_by::<(), With<Sheep>>(|_| true);
    wait_for(bot, "Missing sheep", || Ok(sheep()?.len() == 24)).await?;
    let flock = sheep()?;
    let dye = select(bot, "minecraft:red_dye").await?;
    for animal in &flock {
        interact(bot, animal)?;
    }
    wait_for(bot, "Dye left over", || {
        Ok(bot.menu()?.slots()[dye].count() == 0)
    })
    .await?;
    select(bot, "minecraft:shears").await?;
    for animal in &flock {
        interact(bot, animal)?;
    }
    let sheared =
        || bot.nearest_entities_by::<&SheepSheared, With<Sheep>>(|flag: &SheepSheared| flag.0);
    wait_for(bot, "Missing red wool or sheared sheep", || {
        Ok(!sheared()?.is_empty()
            && bot
                .nearest_entity_by::<&ItemItem, With<Item>>(|stack: &ItemItem| {
                    stack.0.kind() == ItemKind::RedWool
                })?
                .is_some())
    })
    .await?;
    let count = sheared()?.len();
    for _ in 0..400 {
        bot.wait_ticks(2).await;
        if sheared()?.len() < count && sheep()?.len() == flock.len() {
            println!(
                "Milked a cow, collected stew, converted a mooshroom and watched dyed sheep regrow wool"
            );
            return Ok(());
        }
    }
    eyre::bail!("No sheep regrew wool on grass")
}
