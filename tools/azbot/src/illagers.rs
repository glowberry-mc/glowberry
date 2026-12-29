use super::buckets::{select, wait_for, wait_for_spawn, wait_for_ticks};
use azalea::{
    ecs::query::With,
    entity::metadata::{
        Aggressive, EvokerFangs, Health, Item, ItemItem, Pillager, PillagerIsChargingCrossbow, Vex,
        Vindicator,
    },
    prelude::*,
    registry::builtin::ItemKind,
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
        "summon pillager 8.5 -60 10.5 {equipment:{mainhand:{id:crossbow}},PatrolLeader:1b,Patrolling:1b,Health:4.0f}",
    );
    let mut charged = false;
    for _ in 0..180 {
        if let Some(captain) = bot.nearest_entity_by::<(), With<Pillager>>(|_| true)? {
            charged |= captain.component::<PillagerIsChargingCrossbow>()?.0;
            if charged && bot.health()? < health {
                break;
            }
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(charged && bot.health()? < health, "no crossbow hit");
    // A crossbow hit can push us out of sword reach. Close the gap before swinging.
    for _ in 0..14 {
        if bot
            .menu()?
            .slots()
            .iter()
            .any(|stack| stack.kind() == ItemKind::OminousBottle)
        {
            break;
        }
        if let Some(captain) = bot.nearest_entity_by::<(), With<Pillager>>(|_| true)?
            && captain.health()? > 0.
        {
            let at = captain.position()?;
            if at.distance_to(bot.position()?) > 2.5 {
                bot.write_command_packet(&format!("tp @s {} -60 {}", at.x, at.z));
            } else if !bot.has_attack_cooldown() {
                captain.look_at()?;
                captain.attack();
            }
        } else if let Some(drop) =
            bot.nearest_entity_by::<&ItemItem, With<Item>>(|item: &ItemItem| {
                item.0.kind() == ItemKind::OminousBottle
            })?
            && let Ok(at) = drop.position()
        {
            bot.write_command_packet(&format!("tp @s {} -60 {}", at.x, at.z));
        }
        bot.wait_ticks(6).await;
    }
    eyre::ensure!(
        bot.menu()?
            .slots()
            .iter()
            .any(|stack| stack.kind() == ItemKind::OminousBottle),
        "missing captain bottle"
    );
    println!("Captain charged, hit and dropped the ominous bottle");
    bot.write_command_packet("tp @s 8.5 -60 8.5");
    bot.write_command_packet("effect give @s instant_health 1 3");
    wait_for(bot, "health did not recover", || Ok(bot.health()? >= 20.)).await?;
    // Target selection is random. Keep the full seven-block chase separate
    // from the wait for the vindicator to notice us.
    let guard = super::spider::summoned::<Vindicator>(
        bot,
        r#"summon vindicator 8.5 -60 15.5 {equipment:{mainhand:{id:iron_axe}},Health:4.0f,attributes:[{id:"minecraft:movement_speed",base:0.0d}]}"#,
    )
    .await?;
    wait_for_ticks(bot, 200, "vindicator never targeted the player", || {
        Ok(guard.component::<Aggressive>()?.0)
    })
    .await?;
    let health = bot.health()?;
    bot.write_command_packet("attribute @e[type=vindicator,limit=1] movement_speed base reset");
    wait_for(bot, "vindicator never reached the player", || {
        Ok(bot.health()? < health)
    })
    .await?;
    guard.look_at()?;
    guard.attack();
    wait_for(bot, "vindicator survived", || {
        Ok(guard.get_component::<Health>().is_none_or(|hp| hp.0 <= 0.))
    })
    .await?;
    bot.write_command_packet("effect give @s resistance 30 4");
    bot.write_command_packet("tp @s 8.5 -60 4.5");
    wait_for(bot, "not in position for the evoker", || {
        Ok(bot
            .position()?
            .distance_to(azalea::Vec3::new(8.5, -60., 4.5))
            < 0.1)
    })
    .await?;
    // Keep the caster in sight while it rolls for a target.
    bot.write_command_packet(
        r#"summon evoker 8.5 -60 7.5 {attributes:[{id:"minecraft:movement_speed",base:0.0d}]}"#,
    );
    let mut vex = false;
    // Vex hits can knock the player away between casts.
    for tick in 0..240 {
        if vex && tick % 15 == 0 {
            bot.write_command_packet("tp @s 8.5 -60 4.5");
        }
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
