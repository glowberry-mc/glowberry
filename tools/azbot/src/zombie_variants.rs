use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::interact,
    spider::summon_attacker,
};
use azalea::{
    ecs::query::With,
    entity::{
        ActiveEffects,
        metadata::{Bogged, BoggedSheared, Husk, Parched, Trident},
    },
    prelude::*,
    registry::builtin::MobEffect,
};

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Zombie variants failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Zombie variants interrupted: {event:?}");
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
        "time set midnight",
        "give @s shears",
    ] {
        bot.write_command_packet(command);
    }
    bot.wait_ticks(45).await;
    select(bot, "minecraft:shears").await?;
    for (kind, effect) in [
        ("husk", MobEffect::Hunger),
        ("bogged", MobEffect::Poison),
        ("parched", MobEffect::Weakness),
    ] {
        bot.write_command_packet("effect clear @s");
        bot.write_command_packet("effect give @s instant_health 1 3");
        bot.write_command_packet("tp @s 8.5 -60 8.5");
        bot.wait_ticks(15).await;
        // Summoning with data leaves out the usual weapon.
        let still = r#"attributes:[{id:"minecraft:movement_speed",base:0.0d}]"#;
        let archer = format!("summon {kind} ~ ~ ~2 {{equipment:{{mainhand:{{id:bow}}}},{still}}}");
        let mob = match effect {
            MobEffect::Hunger => {
                let husk = summon_attacker::<Husk>(bot, &format!("summon husk ~ ~ ~3 {{{still}}}"))
                    .await?;
                bot.write_command_packet("tp @e[type=husk,limit=1] 8.5 -60 9.5");
                husk
            }
            MobEffect::Poison => summon_attacker::<Bogged>(bot, &archer).await?,
            _ => summon_attacker::<Parched>(bot, &archer).await?,
        };
        wait_for(bot, &format!("missing {kind} effect"), || {
            Ok(bot.component::<ActiveEffects>()?.get(effect).is_some())
        })
        .await?;
        if kind == "bogged" {
            interact(bot, &mob)?;
            wait_for(bot, "bogged still has mushrooms", || {
                Ok(mob.component::<BoggedSheared>()?.0)
            })
            .await?;
        }
        bot.write_command_packet(&format!("kill @e[type={kind}]"));
        bot.wait_ticks(25).await;
    }
    bot.write_command_packet("effect clear @s");
    bot.write_command_packet("effect give @s instant_health 1 3");
    bot.write_command_packet("fill 6 -62 10 10 -61 15 water");
    bot.write_command_packet(
        r#"summon drowned 8.5 -62 12.5 {equipment:{mainhand:{id:"minecraft:trident",count:1}}}"#,
    );
    // It notices the bot on a random roll, then takes two seconds to draw.
    let mut ticks = 0;
    while bot
        .nearest_entity_by::<(), With<Trident>>(|_| true)?
        .is_none()
    {
        eyre::ensure!(ticks < 400, "no thrown trident");
        bot.wait_ticks(2).await;
        ticks += 2;
    }
    println!("Observed Hunger, Poison, shearing, Weakness and a thrown trident");
    Ok(())
}
