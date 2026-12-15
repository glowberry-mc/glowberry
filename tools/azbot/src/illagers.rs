use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    ecs::query::With,
    entity::metadata::{EvokerFangs, Pillager, PillagerIsChargingCrossbow, Vex, Vindicator},
    prelude::*,
};

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Illagers failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Illagers interrupted: {event:?}");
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
        "difficulty normal",
        "tp @s 8.5 -60 8.5",
        "give @s diamond_sword",
    ] {
        bot.write_command_packet(command);
    }
    bot.wait_ticks(65).await;
    select(bot, "minecraft:diamond_sword").await?;
    let health = bot.health()?;
    bot.write_command_packet(
        "summon pillager 8.5 -60 10.5 {PatrolLeader:1b,Patrolling:1b,Health:4.0f}",
    );
    let mut charged = false;
    for _ in 0..180 {
        if let Some(captain) = bot.nearest_entity_by::<(), With<Pillager>>(|_| true)? {
            charged |= captain.component::<PillagerIsChargingCrossbow>()?.0;
            if charged && bot.health()? < health {
                captain.look_at()?;
                captain.attack();
                break;
            }
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(charged && bot.health()? < health, "no crossbow hit");
    bot.wait_ticks(15).await;
    bot.write_command_packet("tp @s 8.5 -60 10.5");
    wait_for(bot, "missing captain drops", || {
        let slots = bot.menu()?.slots();
        Ok(["minecraft:white_banner", "minecraft:ominous_bottle"]
            .iter()
            .all(|id| slots.iter().any(|stack| stack.kind().to_string() == *id)))
    })
    .await?;
    println!("Captain charged, hit and dropped the banner and ominous bottle");
    bot.write_command_packet("effect give @s instant_health 1 3");
    bot.wait_ticks(10).await;
    let health = bot.health()?;
    bot.write_command_packet("summon vindicator 8.5 -60 15.5 {Health:4.0f}");
    wait_for(bot, "vindicator never reached the player", || {
        Ok(bot.health()? < health)
    })
    .await?;
    let guard = bot
        .nearest_entity_by::<(), With<Vindicator>>(|_| true)?
        .ok_or_else(|| eyre::eyre!("missing vindicator"))?;
    guard.look_at()?;
    guard.attack();
    wait_for(bot, "vindicator survived", || {
        Ok(guard.health().is_ok_and(|hp| hp <= 0.) || guard.health().is_err())
    })
    .await?;
    bot.write_command_packet("effect give @s resistance 30 4");
    bot.write_command_packet("tp @s 8.5 -60 5.5");
    bot.wait_ticks(10).await;
    bot.write_command_packet("summon evoker 8.5 -60 14.5");
    let mut vex = false;
    for _ in 0..240 {
        vex |= bot.nearest_entity_by::<(), With<Vex>>(|_| true)?.is_some();
        if vex
            && bot
                .nearest_entity_by::<(), With<EvokerFangs>>(|_| true)?
                .is_some()
        {
            println!("Vindicator fought back and evoker summoned vexes and fangs");
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("missing evoker spells, saw vexes {vex}")
}
