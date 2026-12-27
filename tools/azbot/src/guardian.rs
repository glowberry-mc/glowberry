use azalea::{
    ecs::query::With,
    entity::{
        ActiveEffects,
        metadata::{AttackTarget, Guardian, Moving},
    },
    prelude::*,
    registry::builtin::MobEffect,
};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] guardian test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] guardian test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    for command in [
        "gamerule spawn_mobs false",
        "difficulty peaceful",
        "give @s diamond_sword",
        "fill -3 -61 -1 3 -60 9 stone",
        "fill -2 -60 0 2 -60 8 water",
        "tp @s 0.5 -60 1.5",
    ] {
        bot.write_command_packet(command);
    }
    bot.wait_ticks(65).await;
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("summon guardian 0.5 -60 7.5");
    let mut charged = false;
    let health = bot.health()?;
    for _ in 0..800 {
        if let Some(guardian) = bot.nearest_entity_by::<(), With<Guardian>>(|_| true)? {
            // A guardian cannot start or sustain a beam within three blocks.
            let at = guardian.position()?;
            if at.distance_to(bot.position()?) <= 3. {
                let z = if at.z < 4.5 { 7.5 } else { 1.5 };
                bot.write_command_packet(&format!("tp @s 0.5 -60 {z}"));
            }
            charged |= guardian.component::<AttackTarget>()?.0 == bot.minecraft_id()?.0;
            if charged && bot.health()? < health {
                break;
            }
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(
        charged && bot.health()? < health,
        "beam did not land (charged {charged}, health {})",
        bot.health()?
    );
    bot.write_command_packet("effect give @s instant_health 1 3");
    bot.wait_ticks(22).await;
    let mut spikes = false;
    for _ in 0..60 {
        let Some(guardian) = bot.nearest_entity_by::<(), With<Guardian>>(|_| true)? else {
            break;
        };
        if guardian.health()? <= 0. {
            break;
        }
        if !spikes {
            for _ in 0..40 {
                let Some(current) = bot.nearest_entity_by::<(), With<Guardian>>(|_| true)? else {
                    break;
                };
                if !current.component::<Moving>()?.0 {
                    break;
                }
                bot.wait_ticks(1).await;
            }
        }
        let Some(guardian) = bot.nearest_entity_by::<(), With<Guardian>>(|_| true)? else {
            break;
        };
        if guardian.health()? <= 0. {
            break;
        }
        let pos = guardian.position()?;
        let z = if pos.z > 4.0 {
            pos.z - 1.4
        } else {
            pos.z + 1.4
        };
        bot.write_command_packet(&format!("tp @s {} {} {}", pos.x, pos.y, z));
        bot.wait_ticks(3).await;
        // It may have swum off since. Its spikes only hurt while it holds still.
        if !spikes && guardian.component::<Moving>()?.0 {
            continue;
        }
        let before = bot.health()?;
        guardian.look_at()?;
        guardian.attack();
        bot.wait_ticks(15).await;
        spikes |= bot.health()? < before;
        bot.write_command_packet("effect give @s instant_health 1 3");
    }
    eyre::ensure!(spikes, "extended spikes never hurt the attacker");
    eyre::ensure!(
        bot.nearest_entity_by::<(), With<Guardian>>(|_| true)?
            .is_none_or(|mob| mob.health().is_ok_and(|health| health <= 0.)),
        "guardian survived"
    );
    bot.write_command_packet("tp @s 0.5 -60 1.5");
    bot.write_command_packet("fill -2 -60 23 3 -57 28 stone");
    bot.write_command_packet("fill -1 -60 24 2 -58 27 water");
    bot.write_command_packet("summon elder_guardian 0.5 -60 25.5");
    for _ in 0..1250 {
        if bot
            .component::<ActiveEffects>()?
            .get(MobEffect::MiningFatigue)
            .is_some()
        {
            println!(
                "[{}] guardian beam, spikes, kill and elder curse passed",
                bot.username()
            );
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("elder did not apply Mining Fatigue")
}
